//! Deep analytics, granular charts, network/transcoding analysis, and peak
//! demand predictions.
//!
//! Mirrors Go's `internal/stats/analytics.go`.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{Datelike, Days, Duration, Timelike, Utc};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, format_utc, list_text, parse_time};
use jellytrack_jellyfin::media::{excluded_libraries_clause, library_name_sql};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::client_ecosystem::{ApplicationPoint, application_point};
use crate::dashboard::{DashboardNamedValue, normalize_resolution};
use crate::error::{StatsError, StatsResult};
use crate::filter::{
    DashboardFilter, SqlParam, analytics_conditions, bind_postgres_query, bind_sqlite_query,
    configured_timezone,
};
use crate::history::zapping_clause;
use crate::parity::{
    get_cumulative_completion, invalid_telemetry_token, normalize_language_tag, round_decimals,
    visual_telemetry,
};
use crate::stats::{CreditStatItem, HeatmapCell, parse_list};

/// Granular analysis response dataset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GranularResult {
    /// Daily play/duration breakdown with dynamic per-library columns.
    pub daily_data: Vec<serde_json::Map<String, serde_json::Value>>,
    /// 24-hour play and watch-hour breakdown.
    pub hourly_data: Vec<GranularHourly>,
    /// Distinct resolved library names present in the period.
    pub collections: Vec<String>,
    /// Average completion percentage per library.
    pub drop_off_data: Vec<GranularDropOff>,
    /// Completion segment counts (`skipped`, `abandoned`, `almost`, `finished`).
    pub drop_segments: Vec<DashboardNamedValue>,
    /// Top 5 lowest-completion abandoned/partial media items.
    pub top_abandoned: Vec<GranularAbandoned>,
    /// Top 6 normalized audio languages.
    pub audio_data: Vec<DashboardNamedValue>,
    /// Top 6 normalized subtitle languages (plus `OFF` / `UNKNOWN`).
    pub subtitle_data: Vec<DashboardNamedValue>,
    /// 7x24 weekday/hour activity heatmap.
    pub heatmap_data: Vec<HeatmapCell>,
}

/// Hourly aggregate for granular analysis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GranularHourly {
    /// Hour label (`"00:00"` .. `"23:00"`).
    pub time: String,
    /// Play count.
    pub plays: i64,
    /// Total duration in hours (rounded to 2 decimals).
    pub duration: f64,
}

/// Average completion percentage for one library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GranularDropOff {
    /// Library display name.
    pub time: String,
    /// Mean completion percentage (`0..=100`).
    pub completion: i32,
}

/// Media item ranked in the top abandoned list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GranularAbandoned {
    /// Truncated title (max 25 chars + ellipsis).
    pub title: String,
    /// Unabbreviated media title.
    pub full_title: String,
    /// Media record ID.
    pub media_id: String,
    /// Mean completion percentage (`0..=100`).
    pub completion: i32,
    /// Number of abandoned/partial distinct keys.
    pub count: i64,
}

/// Network and transcoding analysis dataset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkResult {
    /// High-level play method counters.
    pub stats: NetworkStats,
    /// 24-hour breakdown by play method.
    pub hourly_data: Vec<NetworkHourly>,
    /// Top 8 clients by transcode percentage (min 2 sessions).
    pub client_transcode_data: Vec<ClientTranscodePoint>,
    /// Top 10 media items triggering transcodes.
    pub coupable_table: Vec<CoupableMediaRow>,
}

/// Network summary counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkStats {
    /// Total sessions in period.
    pub total_sessions: i64,
    /// DirectPlay session count.
    pub direct_play_sessions: i64,
    /// Rounded percentage of transcoded sessions (`0..=100`).
    pub transcode_percent: i32,
    /// Transcode session count.
    pub transcode_sessions: i64,
    /// DirectStream/remux session count.
    pub direct_stream_sessions: i64,
    /// Total transcoded watch duration in seconds.
    pub total_transcode_duration: i64,
}

/// Hourly play method distribution with exact Go PascalCase + camelCase dual fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkHourly {
    /// Hour label (`"00h"` .. `"23h"`).
    #[serde(rename = "time")]
    pub time: String,
    /// Alias hour label (`"00h"` .. `"23h"`).
    #[serde(rename = "hour")]
    pub hour: String,
    /// DirectPlay count (PascalCase legacy field).
    #[serde(rename = "DirectPlay")]
    pub direct_play: i64,
    /// Transcode count (PascalCase legacy field).
    #[serde(rename = "Transcode")]
    pub transcode: i64,
    /// DirectStream count (PascalCase legacy field).
    #[serde(rename = "DirectStream")]
    pub direct_stream: i64,
    /// DirectPlay count (camelCase field).
    #[serde(rename = "directPlay")]
    pub direct_play_val: i64,
    /// Transcode count (camelCase field).
    #[serde(rename = "transcode")]
    pub transcode_val: i64,
    /// DirectStream count (camelCase field).
    #[serde(rename = "directStream")]
    pub direct_stream_val: i64,
}

/// Per-client transcode ratio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientTranscodePoint {
    /// Client application name.
    pub name: String,
    /// Total sessions for this client.
    pub total: i64,
    /// Transcode sessions for this client.
    pub transcode: i64,
    /// Rounded transcode percentage (`0..=100`).
    pub transcode_percent: i32,
}

/// Media item contributing to transcode load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoupableMediaRow {
    /// Truncated title (max 35 chars + ellipsis).
    pub title: String,
    /// Full media title.
    pub full_title: String,
    /// Normalized video resolution.
    pub resolution: String,
    /// Number of transcode sessions.
    pub count: i64,
    /// Total transcoded duration in rounded minutes.
    pub duration_min: i64,
    /// Most frequent inferred transcode reason.
    pub main_reason: String,
    /// Client most frequently transcoding this item.
    pub top_client: String,
    /// All observed reasons formatted as `"{reason} (×{count})"`.
    pub all_reasons: Vec<String>,
}

/// Predicted peak concurrency slot based on 4-week exponential moving average.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeakPrediction {
    /// Day of week (`0` = Sunday .. `6` = Saturday).
    pub day_of_week: i32,
    /// Hour of day (`0..=23`).
    pub hour: i32,
    /// EMA-predicted sessions rounded to 1 decimal.
    pub predicted_sessions: f64,
    /// Confidence score (`0..=100`).
    pub confidence: i32,
}

/// Deep analytics dataset for the Analytics tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailedDeepInsights {
    /// Top 5 items per category (`"movie"`, `"series"`, `"album"`, `"book"`).
    pub categorized: BTreeMap<String, Vec<CategorizedItem>>,
    /// Top 10 genres by play count.
    pub top_genres: Vec<GenreStatItem>,
    /// Top 8 clients by play count.
    pub top_clients: Vec<ClientStatItem>,
    /// Top 4 play methods (`DirectPlay`, `DirectStream`, `Transcode`).
    pub stream_methods_chart_data: Vec<DashboardNamedValue>,
    /// Top 8 normalized video resolutions.
    pub resolution_chart_data: Vec<DashboardNamedValue>,
    /// Top 8 raw devices.
    pub device_chart_data: Vec<DashboardNamedValue>,
    /// Top 8 client applications (with recorded browser labels for web clients).
    pub application_chart_data: Vec<ApplicationPoint>,
    /// Top 8 audio language/codec combinations.
    pub audio_chart_data: Vec<DashboardNamedValue>,
    /// Top 8 subtitle language/codec combinations.
    pub subtitle_chart_data: Vec<DashboardNamedValue>,
    /// Top 10 directors.
    pub top_directors: Vec<CreditStatItem>,
    /// Top 10 actors.
    pub top_actors: Vec<CreditStatItem>,
    /// Top 10 studios.
    pub top_studios: Vec<CreditStatItem>,
}

/// Top media item within a category.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CategorizedItem {
    /// Display title.
    pub title: String,
    /// Alias for display title.
    pub name: String,
    /// Category type (`"Movie"`, `"Series"`, `"Music"`, `"Book"`).
    #[serde(rename = "type")]
    pub item_type: String,
    /// Play count.
    pub plays: i64,
    /// Total duration in hours (rounded to 1 decimal).
    pub duration: f64,
}

/// Genre watch metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenreStatItem {
    /// Genre display name.
    pub name: String,
    /// Play count.
    pub plays: i64,
    /// Total duration in hours (rounded to 1 decimal).
    pub duration: f64,
}

/// Client play count item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientStatItem {
    /// Client application name.
    pub client_name: String,
    /// Play count.
    pub count: i64,
}

/// Selects the credits of a playback as JSON text. An episode without its own
/// credits inherits from its season, then from its series.
pub fn credits_sql(driver: DatabaseDriver, column: &str) -> String {
    let list = |table: &str| {
        format!(
            r"NULLIF({},'[]')",
            list_text(driver, &format!(r#"{table}."{column}""#))
        )
    };
    format!(
        r#"COALESCE({m},CASE WHEN m."type"='Episode' THEN COALESCE(CASE WHEN parent."type" IN ('Season','Series') THEN {parent} END,CASE WHEN grandparent."type"='Series' THEN {grand} END) END,'[]')"#,
        m = list("m"),
        parent = list("parent"),
        grand = list("grandparent"),
    )
}

#[derive(Default)]
struct DailyAccumulator {
    total_plays: i64,
    total_duration: f64,
    lib_plays: BTreeMap<String, i64>,
    lib_duration: BTreeMap<String, f64>,
}

struct GranularRow {
    started_at: String,
    duration_watched: i64,
    audio_lang: String,
    sub_lang: String,
    sub_codec: String,
    lib_name: String,
    media_type: String,
}

struct GranularAccumulator {
    daily_map: HashMap<String, DailyAccumulator>,
    daily_keys: Vec<String>,
    hourly_plays: [i64; 24],
    hourly_dur: [f64; 24],
    collection_set: HashSet<String>,
    audio_map: HashMap<String, i64>,
    subtitle_map: HashMap<String, i64>,
    heatmap_matrix: [[(i64, i64); 24]; 7],
}

fn accumulate_granular_rows(
    rows: Vec<GranularRow>,
    tz: chrono_tz::Tz,
    start: Option<chrono::DateTime<chrono_tz::Tz>>,
    days: i32,
) -> GranularAccumulator {
    let mut daily_map: HashMap<String, DailyAccumulator> = HashMap::new();
    let mut daily_keys: Vec<String> = Vec::new();
    if let Some(since) = start
        && days > 0
        && days <= 366
    {
        for d in 0..u64::try_from(days).unwrap_or(0) {
            if let Some(day_dt) = since.checked_add_days(Days::new(d)) {
                let day_key = day_dt.format("%Y-%m-%d").to_string();
                if !daily_map.contains_key(&day_key) {
                    daily_map.insert(day_key.clone(), DailyAccumulator::default());
                    daily_keys.push(day_key);
                }
            }
        }
    }

    let mut hourly_plays = [0_i64; 24];
    let mut hourly_dur = [0.0_f64; 24];
    let mut collection_set: HashSet<String> = HashSet::new();
    let mut audio_map: HashMap<String, i64> = HashMap::new();
    let mut subtitle_map: HashMap<String, i64> = HashMap::new();
    let mut heatmap_matrix = [[(0_i64, 0_i64); 24]; 7];

    for row in rows {
        let Ok(utc_dt) = parse_time(&row.started_at) else {
            continue;
        };
        let local_dt = utc_dt.with_timezone(&tz);
        collection_set.insert(row.lib_name.clone());

        let day_key = local_dt.format("%Y-%m-%d").to_string();
        let hr = local_dt.hour() as usize;
        let dow = local_dt.weekday().num_days_from_sunday() as usize;
        #[allow(clippy::cast_precision_loss)]
        let dur_hours = row.duration_watched as f64 / 3600.0;

        if !daily_map.contains_key(&day_key) {
            daily_map.insert(day_key.clone(), DailyAccumulator::default());
            daily_keys.push(day_key.clone());
        }
        if let Some(entry) = daily_map.get_mut(&day_key) {
            entry.total_plays += 1;
            entry.total_duration += dur_hours;
            *entry.lib_plays.entry(row.lib_name.clone()).or_insert(0) += 1;
            *entry
                .lib_duration
                .entry(row.lib_name.clone())
                .or_insert(0.0) += dur_hours;
        }

        if hr < 24 {
            hourly_plays[hr] += 1;
            hourly_dur[hr] += dur_hours;
        }
        if dow < 7 && hr < 24 {
            heatmap_matrix[dow][hr].0 += 1;
            heatmap_matrix[dow][hr].1 += row.duration_watched;
        }

        let audio_lang = normalize_language_tag(&row.audio_lang);
        if !audio_lang.is_empty() {
            *audio_map.entry(audio_lang).or_insert(0) += 1;
        }
        if visual_telemetry(&row.media_type) {
            let sub_lang = normalize_language_tag(&row.sub_lang);
            if !sub_lang.is_empty() {
                *subtitle_map.entry(sub_lang).or_insert(0) += 1;
            } else if !invalid_telemetry_token(&row.sub_codec) {
                *subtitle_map.entry("UNKNOWN".to_owned()).or_insert(0) += 1;
            } else {
                *subtitle_map.entry("OFF".to_owned()).or_insert(0) += 1;
            }
        }
    }

    GranularAccumulator {
        daily_map,
        daily_keys,
        hourly_plays,
        hourly_dur,
        collection_set,
        audio_map,
        subtitle_map,
        heatmap_matrix,
    }
}

/// Aggregates fine-grained daily, hourly, completion, language, and heatmap
/// analytics. Short sessions are intentionally preserved here.
pub async fn get_granular_analysis(
    db: &Database,
    filter: &DashboardFilter,
) -> StatsResult<GranularResult> {
    let driver = db.driver();
    let tz = configured_timezone();
    let now = Utc::now().with_timezone(&tz);
    let mut cond = analytics_conditions(filter, now)?;
    let excluded = excluded_libraries_clause(driver, "m");
    if !excluded.is_empty() {
        cond.clauses.push(excluded);
    }
    let where_sql = if cond.clauses.is_empty() {
        "1=1".to_owned()
    } else {
        cond.clauses.join(" AND ")
    };

    let raw_sql = format!(
        r#"
        SELECT CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), p."mediaId",
               COALESCE(p."audioLanguage", ''), COALESCE(p."subtitleLanguage", ''), COALESCE(p."subtitleCodec", ''),
               {lib_sql},
               COALESCE(m."durationMs", 0), COALESCE(m."title", 'Unknown'), COALESCE(m."type",'Unknown')
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId"
        WHERE {where_sql}
        ORDER BY p."startedAt" ASC
        "#,
        lib_sql = library_name_sql("m", driver),
    );
    let sql = db.bind(&raw_sql);
    let rows = fetch_granular_rows(db, &sql, &cond.params).await?;
    let acc = accumulate_granular_rows(rows, tz, cond.start, cond.days);

    let completions = get_cumulative_completion(db, filter).await?;
    let (drop_off_data, drop_segments, top_abandoned) =
        summarize_granular_completions(&completions);

    let daily_data = build_daily_json_rows(&acc.daily_keys, &acc.daily_map);
    let hourly_data = (0..24)
        .map(|i| GranularHourly {
            time: format!("{i:02}:00"),
            plays: acc.hourly_plays[i],
            duration: round_decimals(acc.hourly_dur[i], 2),
        })
        .collect();

    let mut collections: Vec<String> = acc.collection_set.into_iter().collect();
    collections.sort();

    let mut heatmap_data = Vec::with_capacity(7 * 24);
    for (d, day_row) in acc.heatmap_matrix.iter().enumerate() {
        for (h, &(views, duration)) in day_row.iter().enumerate() {
            let d_i32 = i32::try_from(d).unwrap_or(0);
            let h_i32 = i32::try_from(h).unwrap_or(0);
            heatmap_data.push(HeatmapCell {
                day_of_week: d_i32,
                day: d_i32,
                hour: h_i32,
                views,
                value: views,
                duration,
            });
        }
    }

    Ok(GranularResult {
        daily_data,
        hourly_data,
        collections,
        drop_off_data,
        drop_segments,
        top_abandoned,
        audio_data: to_named_values(&acc.audio_map, 6),
        subtitle_data: to_named_values(&acc.subtitle_map, 6),
        heatmap_data,
    })
}

fn summarize_granular_completions(
    completions: &[crate::parity::CompletionEntry],
) -> (
    Vec<GranularDropOff>,
    Vec<DashboardNamedValue>,
    Vec<GranularAbandoned>,
) {
    struct DropInfo {
        media_id: String,
        title: String,
        total_completion: f64,
        sessions: i64,
    }

    let mut media_drop_map: HashMap<String, DropInfo> = HashMap::new();
    let mut lib_completion_map: HashMap<String, (f64, i64)> = HashMap::new();
    let (mut drop_skipped, mut drop_abandoned, mut drop_almost, mut drop_finished) =
        (0_i64, 0_i64, 0_i64, 0_i64);

    for entry in completions {
        match entry.bucket.as_str() {
            "skipped" => drop_skipped += 1,
            "abandoned" => drop_abandoned += 1,
            "partial" => drop_almost += 1,
            "completed" => drop_finished += 1,
            _ => {}
        }
        let lib_acc = lib_completion_map
            .entry(entry.library.clone())
            .or_insert((0.0, 0));
        lib_acc.0 += entry.percent;
        lib_acc.1 += 1;

        if entry.bucket == "completed" || entry.bucket == "skipped" {
            continue;
        }
        let key = format!("{}::{}", entry.server_id, entry.media_id);
        let md = media_drop_map.entry(key).or_insert_with(|| DropInfo {
            media_id: entry.media_id.clone(),
            title: entry.title.clone(),
            total_completion: 0.0,
            sessions: 0,
        });
        md.total_completion += entry.percent;
        md.sessions += 1;
    }

    let mut drop_off_data: Vec<GranularDropOff> = lib_completion_map
        .into_iter()
        .map(|(lib, (tot, cnt))| {
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let avg = if cnt > 0 {
                (tot / cnt as f64).round() as i32
            } else {
                0
            };
            GranularDropOff {
                time: lib,
                completion: avg,
            }
        })
        .collect();
    drop_off_data.sort_by(|a, b| {
        b.completion
            .cmp(&a.completion)
            .then_with(|| a.time.cmp(&b.time))
    });

    #[allow(clippy::cast_precision_loss)]
    let drop_segments = vec![
        DashboardNamedValue {
            name: "skipped".to_owned(),
            value: drop_skipped as f64,
        },
        DashboardNamedValue {
            name: "abandoned".to_owned(),
            value: drop_abandoned as f64,
        },
        DashboardNamedValue {
            name: "almost".to_owned(),
            value: drop_almost as f64,
        },
        DashboardNamedValue {
            name: "finished".to_owned(),
            value: drop_finished as f64,
        },
    ];

    let mut abandoned_list: Vec<GranularAbandoned> = media_drop_map
        .into_values()
        .map(|md| {
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let avg_comp = (md.total_completion / md.sessions as f64).round() as i32;
            GranularAbandoned {
                title: truncate_title(&md.title, 25),
                full_title: md.title,
                media_id: md.media_id,
                completion: avg_comp,
                count: md.sessions,
            }
        })
        .collect();
    abandoned_list.sort_by(|a, b| {
        a.completion
            .cmp(&b.completion)
            .then_with(|| a.media_id.cmp(&b.media_id))
    });
    abandoned_list.truncate(5);

    (drop_off_data, drop_segments, abandoned_list)
}

fn build_daily_json_rows(
    daily_keys: &[String],
    daily_map: &HashMap<String, DailyAccumulator>,
) -> Vec<serde_json::Map<String, serde_json::Value>> {
    let mut out = Vec::with_capacity(daily_keys.len());
    for key in daily_keys {
        if let Some(acc) = daily_map.get(key) {
            let mut obj = serde_json::Map::new();
            obj.insert("time".to_owned(), serde_json::Value::String(key.clone()));
            obj.insert(
                "totalPlays".to_owned(),
                serde_json::Value::Number(acc.total_plays.into()),
            );
            obj.insert(
                "totalDuration".to_owned(),
                serde_json::json!(round_decimals(acc.total_duration, 2)),
            );
            for (lib, &plays) in &acc.lib_plays {
                obj.insert(
                    format!("{lib}_plays"),
                    serde_json::Value::Number(plays.into()),
                );
            }
            for (lib, &dur) in &acc.lib_duration {
                obj.insert(
                    format!("{lib}_duration"),
                    serde_json::json!(round_decimals(dur, 2)),
                );
            }
            out.push(obj);
        }
    }
    out
}

struct NetworkRow {
    play_method: String,
    client_name: String,
    audio_codec: String,
    sub_lang: String,
    sub_codec: String,
    started_at: String,
    duration_watched: i64,
    title: String,
    resolution: String,
}

struct CoupableInfo {
    title: String,
    resolution: String,
    count: i64,
    duration_sec: i64,
    reasons: HashMap<&'static str, i64>,
    reason_order: Vec<&'static str>,
    clients: HashMap<String, i64>,
    client_order: Vec<String>,
}

/// Aggregates network play methods, per-client transcode rates, and top
/// transcoding culprits. Short sessions are intentionally preserved here.
pub async fn get_network_analysis(
    db: &Database,
    filter: &DashboardFilter,
) -> StatsResult<NetworkResult> {
    let driver = db.driver();
    let tz = configured_timezone();
    let now = Utc::now().with_timezone(&tz);
    let mut cond = analytics_conditions(filter, now)?;
    let excluded = excluded_libraries_clause(driver, "m");
    if !excluded.is_empty() {
        cond.clauses.push(excluded);
    }
    let where_sql = if cond.clauses.is_empty() {
        "1=1".to_owned()
    } else {
        cond.clauses.join(" AND ")
    };

    let raw_sql = format!(
        r#"
        SELECT p."id", COALESCE(p."playMethod", 'DirectPlay'), COALESCE(p."clientName", '?'),
               COALESCE(p."deviceName", '?'), COALESCE(p."audioCodec", ''),
               COALESCE(p."subtitleLanguage", ''), COALESCE(p."subtitleCodec", ''),
               CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT),
               COALESCE(m."title", 'Unknown'), COALESCE(m."type", 'Unknown'), COALESCE(m."resolution", 'Unknown')
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId"
        WHERE {where_sql}
        ORDER BY p."startedAt" ASC
        "#
    );
    let sql = db.bind(&raw_sql);
    let rows = fetch_network_rows(db, &sql, &cond.params).await?;
    Ok(aggregate_network_rows(rows, tz))
}

fn aggregate_network_rows(rows: Vec<NetworkRow>, tz: chrono_tz::Tz) -> NetworkResult {
    let (
        mut total_sessions,
        mut direct_play_sessions,
        mut transcode_sessions,
        mut direct_stream_sessions,
        mut total_transcode_duration,
    ) = (0_i64, 0_i64, 0_i64, 0_i64, 0_i64);

    let mut hourly_method = [(0_i64, 0_i64, 0_i64); 24];
    let mut client_transcode_map: HashMap<String, (i64, i64)> = HashMap::new();
    let mut coupable_map: HashMap<String, CoupableInfo> = HashMap::new();

    for row in rows {
        let Ok(utc_dt) = parse_time(&row.started_at) else {
            continue;
        };
        total_sessions += 1;
        let hr = utc_dt.with_timezone(&tz).hour() as usize;
        let method_lower = row.play_method.to_ascii_lowercase();

        let ct = client_transcode_map
            .entry(row.client_name.clone())
            .or_insert((0, 0));
        ct.0 += 1;

        if method_lower.contains("transcode") {
            transcode_sessions += 1;
            total_transcode_duration += row.duration_watched;
            if hr < 24 {
                hourly_method[hr].1 += 1;
            }
            ct.1 += 1;
            record_coupable(&mut coupable_map, &row);
        } else if method_lower.contains("directstream") || method_lower.contains("remux") {
            direct_stream_sessions += 1;
            if hr < 24 {
                hourly_method[hr].2 += 1;
            }
        } else {
            direct_play_sessions += 1;
            if hr < 24 {
                hourly_method[hr].0 += 1;
            }
        }
    }

    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let transcode_percent = if total_sessions > 0 {
        ((transcode_sessions as f64 / total_sessions as f64) * 100.0).round() as i32
    } else {
        0
    };

    let hourly_data = (0..24)
        .map(|i| {
            let (dp, tc, ds) = hourly_method[i];
            let label = format!("{i:02}h");
            NetworkHourly {
                time: label.clone(),
                hour: label,
                direct_play: dp,
                transcode: tc,
                direct_stream: ds,
                direct_play_val: dp,
                transcode_val: tc,
                direct_stream_val: ds,
            }
        })
        .collect();

    let mut client_transcode_data: Vec<ClientTranscodePoint> = client_transcode_map
        .into_iter()
        .filter(|(_, (tot, _))| *tot >= 2)
        .map(|(name, (tot, tc))| {
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let pct = if tot > 0 {
                ((tc as f64 / tot as f64) * 100.0).round() as i32
            } else {
                0
            };
            ClientTranscodePoint {
                name,
                total: tot,
                transcode: tc,
                transcode_percent: pct,
            }
        })
        .collect();
    client_transcode_data.sort_by(|a, b| {
        b.transcode_percent
            .cmp(&a.transcode_percent)
            .then_with(|| a.name.cmp(&b.name))
    });
    client_transcode_data.truncate(8);

    NetworkResult {
        stats: NetworkStats {
            total_sessions,
            direct_play_sessions,
            transcode_percent,
            transcode_sessions,
            direct_stream_sessions,
            total_transcode_duration,
        },
        hourly_data,
        client_transcode_data,
        coupable_table: build_coupable_table(coupable_map),
    }
}

fn record_coupable(coupable_map: &mut HashMap<String, CoupableInfo>, row: &NetworkRow) {
    let norm_res = normalize_resolution(&row.resolution);
    let entry = coupable_map
        .entry(row.title.clone())
        .or_insert_with(|| CoupableInfo {
            title: row.title.clone(),
            resolution: norm_res.clone(),
            count: 0,
            duration_sec: 0,
            reasons: HashMap::new(),
            reason_order: Vec::new(),
            clients: HashMap::new(),
            client_order: Vec::new(),
        });

    entry.count += 1;
    entry.duration_sec += row.duration_watched;
    if !entry.clients.contains_key(&row.client_name) {
        entry.client_order.push(row.client_name.clone());
    }
    *entry.clients.entry(row.client_name.clone()).or_insert(0) += 1;

    let mut reasons: Vec<&'static str> = Vec::new();
    if !row.sub_lang.is_empty() && !row.sub_codec.is_empty() {
        let codec = row.sub_codec.to_ascii_lowercase();
        if matches!(
            codec.as_str(),
            "ass" | "ssa" | "pgs" | "pgssub" | "dvdsub" | "dvbsub"
        ) {
            reasons.push("subtitlesBurnIn");
        } else {
            reasons.push("subtitlesActive");
        }
    }
    let audio_lower = row.audio_codec.to_ascii_lowercase();
    if ["truehd", "dts", "dts-hd", "eac3", "flac"]
        .iter()
        .any(|heavy| audio_lower.contains(heavy))
    {
        reasons.push("audioHDNotSupported");
    }
    if norm_res == "4K" {
        reasons.push("resolution4K");
    }
    if reasons.is_empty() {
        reasons.push("clientCompat");
    }

    for reason in reasons {
        if !entry.reasons.contains_key(reason) {
            entry.reason_order.push(reason);
        }
        *entry.reasons.entry(reason).or_insert(0) += 1;
    }
}

fn build_coupable_table(coupable_map: HashMap<String, CoupableInfo>) -> Vec<CoupableMediaRow> {
    let mut table: Vec<CoupableMediaRow> = coupable_map
        .into_values()
        .map(|c| {
            let mut main_reason = "clientCompat";
            let mut max_reason_count = 0_i64;
            let mut all_reasons = Vec::with_capacity(c.reason_order.len());
            for &r in &c.reason_order {
                let cnt = *c.reasons.get(r).unwrap_or(&0);
                all_reasons.push(format!("{r} (×{cnt})"));
                if cnt > max_reason_count {
                    max_reason_count = cnt;
                    main_reason = r;
                }
            }

            let mut top_client = "?".to_owned();
            let mut max_client_count = 0_i64;
            for cl in &c.client_order {
                let cnt = *c.clients.get(cl).unwrap_or(&0);
                if cnt > max_client_count {
                    max_client_count = cnt;
                    top_client.clone_from(cl);
                }
            }

            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let duration_min = (c.duration_sec as f64 / 60.0).round() as i64;

            CoupableMediaRow {
                title: truncate_title(&c.title, 35),
                full_title: c.title,
                resolution: c.resolution,
                count: c.count,
                duration_min,
                main_reason: main_reason.to_owned(),
                top_client,
                all_reasons,
            }
        })
        .collect();

    table.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.full_title.cmp(&b.full_title))
    });
    table.truncate(10);
    table
}

/// Computes predicted peak sessions for upcoming `(day_of_week, hour)` slots
/// based on 4-week exponential moving averages.
pub async fn get_peak_predictions(db: &Database) -> StatsResult<Vec<PeakPrediction>> {
    const WEIGHTS: [f64; 4] = [0.4, 0.3, 0.2, 0.1];

    let tz = configured_timezone();
    let now = Utc::now().with_timezone(&tz);
    let four_weeks_ago = (now - Duration::days(28)).with_timezone(&Utc);

    let sql = db.bind(
        r#"
        SELECT CAST("startedAt" AS TEXT)
        FROM "PlaybackHistory"
        WHERE "startedAt" >= ? AND "durationWatched" >= 10
        "#,
    );

    let timestamps = fetch_timestamps_since(db, &sql, four_weeks_ago).await?;

    let mut week_grid = [[[0.0_f64; 4]; 24]; 7];
    for ts in timestamps {
        let Ok(utc_dt) = parse_time(&ts) else {
            continue;
        };
        let local_dt = utc_dt.with_timezone(&tz);
        let dow = local_dt.weekday().num_days_from_sunday() as usize;
        let hr = local_dt.hour() as usize;
        let weeks_ago =
            ((now.signed_duration_since(local_dt).num_seconds()) / (3600 * 24 * 7)).clamp(0, 3);
        let week_idx = usize::try_from(weeks_ago).unwrap_or(0);
        if dow < 7 && hr < 24 {
            week_grid[dow][hr][week_idx] += 1.0;
        }
    }

    let mut predictions = Vec::new();

    for (d, day_slots) in week_grid.iter().enumerate() {
        for (h, counts) in day_slots.iter().enumerate() {
            let mut ema = 0.0;
            let mut sum = 0.0;
            for i in 0..4 {
                ema += counts[i] * WEIGHTS[i];
                sum += counts[i];
            }
            let avg = sum / 4.0;
            let variance = counts.iter().map(|c| (c - avg).powi(2)).sum::<f64>() / 4.0;
            let std_dev = variance.sqrt();

            #[allow(clippy::cast_possible_truncation)]
            let confidence = if avg > 0.0 {
                (100.0 - (std_dev / avg) * 50.0).round().clamp(0.0, 100.0) as i32
            } else {
                0
            };

            if ema >= 0.5 {
                predictions.push(PeakPrediction {
                    day_of_week: i32::try_from(d).unwrap_or(0),
                    hour: i32::try_from(h).unwrap_or(0),
                    predicted_sessions: round_decimals(ema, 1),
                    confidence,
                });
            }
        }
    }

    predictions.sort_by(|a, b| {
        b.predicted_sessions
            .total_cmp(&a.predicted_sessions)
            .then_with(|| (a.day_of_week * 24 + a.hour).cmp(&(b.day_of_week * 24 + b.hour)))
    });
    predictions.truncate(24);
    Ok(predictions)
}

struct DeepRow {
    method: String,
    client: String,
    device: String,
    audio: String,
    sub: String,
    duration_watched: i64,
    title: String,
    media_type: String,
    resolution: String,
    genres: String,
    directors: String,
    actors: String,
    studios: String,
    audio_codec: String,
    sub_codec: String,
    parent_title: String,
    parent_type: String,
    grand_title: String,
    grand_type: String,
}

/// Computes comprehensive deep analytics for top media, genres, clients,
/// devices, ecosystems, audio/subtitle codecs, and credits.
pub async fn get_detailed_deep_insights(
    db: &Database,
    filter: &DashboardFilter,
) -> StatsResult<DetailedDeepInsights> {
    let driver = db.driver();
    let tz = configured_timezone();
    let now = Utc::now().with_timezone(&tz);
    let mut cond = analytics_conditions(filter, now)?;
    let excluded = excluded_libraries_clause(driver, "m");
    if !excluded.is_empty() {
        cond.clauses.push(excluded);
    }
    cond.clauses.push(zapping_clause("p"));

    let raw_sql = format!(
        r#"
        SELECT p."playMethod", COALESCE(p."clientName", '?'), COALESCE(p."deviceName", '?'),
               COALESCE(p."audioLanguage", ''), COALESCE(p."subtitleLanguage", ''),
               CAST(p."durationWatched" AS BIGINT),
               COALESCE(m."title", 'Unknown'), COALESCE(m."type", 'Unknown'),
               COALESCE(m."resolution", 'Unknown'), {genres_sql},
               {dir_sql}, {act_sql}, {stu_sql},
               COALESCE(p."audioCodec",''), COALESCE(p."subtitleCodec",''),
               COALESCE(parent."title",''), COALESCE(parent."type",''),
               COALESCE(grandparent."title",''), COALESCE(grandparent."type",'')
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId"
        LEFT JOIN "Media" parent ON parent."id"=COALESCE((SELECT "id" FROM "Media" WHERE "serverId"=m."serverId" AND "id"=m."parentId"),(SELECT "id" FROM "Media" WHERE "serverId"=m."serverId" AND "jellyfinMediaId"=m."parentId"))
        LEFT JOIN "Media" grandparent ON grandparent."id"=COALESCE((SELECT "id" FROM "Media" WHERE "serverId"=parent."serverId" AND "id"=parent."parentId"),(SELECT "id" FROM "Media" WHERE "serverId"=parent."serverId" AND "jellyfinMediaId"=parent."parentId"))
        WHERE {where_sql}
        "#,
        genres_sql = list_text(driver, r#"m."genres""#),
        dir_sql = credits_sql(driver, "directors"),
        act_sql = credits_sql(driver, "actors"),
        stu_sql = credits_sql(driver, "studios"),
        where_sql = cond.clauses.join(" AND "),
    );
    let sql = db.bind(&raw_sql);
    let rows = fetch_deep_rows(db, &sql, &cond.params).await?;

    Ok(aggregate_deep_rows(&rows))
}

#[derive(Default)]
struct DeepAccumulator {
    cat_movie: HashMap<String, CategorizedItem>,
    cat_series: HashMap<String, CategorizedItem>,
    cat_album: HashMap<String, CategorizedItem>,
    cat_book: HashMap<String, CategorizedItem>,
    genres_map: HashMap<String, GenreStatItem>,
    client_map: HashMap<String, i64>,
    method_map: HashMap<String, i64>,
    res_map: HashMap<String, i64>,
    device_map: HashMap<String, i64>,
    application_map: HashMap<String, ApplicationPoint>,
    audio_map: HashMap<String, i64>,
    sub_map: HashMap<String, i64>,
    dir_map: HashMap<String, i64>,
    act_map: HashMap<String, i64>,
    stu_map: HashMap<String, i64>,
}

fn record_deep_row(acc: &mut DeepAccumulator, row: &DeepRow) {
    #[allow(clippy::cast_precision_loss)]
    let dur_h = row.duration_watched as f64 / 3600.0;
    let m_type_lower = row.media_type.to_ascii_lowercase();

    let (target_cat, cat_type) =
        if m_type_lower.contains("series") || m_type_lower.contains("episode") {
            (&mut acc.cat_series, "Series")
        } else if m_type_lower.contains("audio")
            || m_type_lower.contains("track")
            || m_type_lower.contains("album")
        {
            (&mut acc.cat_album, "Music")
        } else if m_type_lower.contains("book") {
            (&mut acc.cat_book, "Book")
        } else {
            (&mut acc.cat_movie, "Movie")
        };

    let mut category_title = row.title.clone();
    if row.media_type == "Episode" {
        if row.parent_type == "Season" && row.grand_type == "Series" {
            category_title.clone_from(&row.grand_title);
        } else if row.parent_type == "Series" {
            category_title.clone_from(&row.parent_title);
        }
    }
    if (row.media_type == "Audio" || row.media_type == "Track") && row.parent_type == "MusicAlbum" {
        category_title.clone_from(&row.parent_title);
    }

    let cat_item = target_cat
        .entry(category_title.clone())
        .or_insert_with(|| CategorizedItem {
            title: category_title.clone(),
            name: category_title,
            item_type: cat_type.to_owned(),
            plays: 0,
            duration: 0.0,
        });
    cat_item.plays += 1;
    cat_item.duration += dur_h;

    *acc.client_map.entry(row.client.clone()).or_insert(0) += 1;
    *acc.device_map.entry(row.device.clone()).or_insert(0) += 1;

    let mut app = application_point(&row.client, &row.device);
    if let Some(existing) = acc.application_map.get_mut(&app.name) {
        existing.value += 1;
    } else {
        app.value = 1;
        acc.application_map.insert(app.name.clone(), app);
    }

    let method_lower = row.method.to_ascii_lowercase();
    let clean_method = if method_lower.contains("transcode") {
        "Transcode"
    } else if method_lower.contains("stream") || method_lower.contains("remux") {
        "DirectStream"
    } else {
        "DirectPlay"
    };
    *acc.method_map.entry(clean_method.to_owned()).or_insert(0) += 1;

    if visual_telemetry(&row.media_type) {
        record_visual_telemetry(acc, row);
    }

    for genre in parse_list(&row.genres) {
        let g_item = acc
            .genres_map
            .entry(genre.clone())
            .or_insert_with(|| GenreStatItem {
                name: genre,
                plays: 0,
                duration: 0.0,
            });
        g_item.plays += 1;
        g_item.duration += dur_h;
    }
    for d in parse_list(&row.directors) {
        *acc.dir_map.entry(d).or_insert(0) += 1;
    }
    for a in parse_list(&row.actors) {
        *acc.act_map.entry(a).or_insert(0) += 1;
    }
    for s in parse_list(&row.studios) {
        *acc.stu_map.entry(s).or_insert(0) += 1;
    }
}

fn record_visual_telemetry(acc: &mut DeepAccumulator, row: &DeepRow) {
    *acc.res_map
        .entry(normalize_resolution(&row.resolution))
        .or_insert(0) += 1;

    let mut audio_lang = normalize_language_tag(&row.audio);
    if !audio_lang.is_empty() {
        if !invalid_telemetry_token(&row.audio_codec) {
            audio_lang.push_str(" (");
            audio_lang.push_str(row.audio_codec.trim());
            audio_lang.push(')');
        }
        *acc.audio_map.entry(audio_lang).or_insert(0) += 1;
    }

    let mut sub_lang = normalize_language_tag(&row.sub);
    if !sub_lang.is_empty() {
        if !invalid_telemetry_token(&row.sub_codec) {
            sub_lang.push_str(" (");
            sub_lang.push_str(row.sub_codec.trim());
            sub_lang.push(')');
        }
        *acc.sub_map.entry(sub_lang).or_insert(0) += 1;
    } else if !invalid_telemetry_token(&row.sub_codec) {
        *acc.sub_map
            .entry(row.sub_codec.trim().to_owned())
            .or_insert(0) += 1;
    } else {
        *acc.sub_map.entry("None".to_owned()).or_insert(0) += 1;
    }
}

fn aggregate_deep_rows(rows: &[DeepRow]) -> DetailedDeepInsights {
    let mut acc = DeepAccumulator::default();
    for row in rows {
        record_deep_row(&mut acc, row);
    }

    let mut categorized = BTreeMap::new();
    categorized.insert("movie".to_owned(), sort_limit_categorized(acc.cat_movie, 5));
    categorized.insert(
        "series".to_owned(),
        sort_limit_categorized(acc.cat_series, 5),
    );
    categorized.insert("album".to_owned(), sort_limit_categorized(acc.cat_album, 5));
    categorized.insert("book".to_owned(), sort_limit_categorized(acc.cat_book, 5));

    let mut top_genres: Vec<GenreStatItem> = acc
        .genres_map
        .into_values()
        .map(|mut g| {
            g.duration = round_decimals(g.duration, 1);
            g
        })
        .collect();
    top_genres.sort_by(|a, b| b.plays.cmp(&a.plays).then_with(|| a.name.cmp(&b.name)));
    top_genres.truncate(10);

    let mut application_chart_data: Vec<ApplicationPoint> =
        acc.application_map.into_values().collect();
    application_chart_data.sort_by(|a, b| b.value.cmp(&a.value).then_with(|| a.name.cmp(&b.name)));
    application_chart_data.truncate(8);

    let mut top_clients: Vec<ClientStatItem> = acc
        .client_map
        .into_iter()
        .map(|(client_name, count)| ClientStatItem { client_name, count })
        .collect();
    top_clients.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.client_name.cmp(&b.client_name))
    });
    top_clients.truncate(8);

    DetailedDeepInsights {
        categorized,
        top_genres,
        top_clients,
        stream_methods_chart_data: to_named_values(&acc.method_map, 4),
        resolution_chart_data: to_named_values(&acc.res_map, 8),
        device_chart_data: to_named_values(&acc.device_map, 8),
        application_chart_data,
        audio_chart_data: to_named_values(&acc.audio_map, 8),
        subtitle_chart_data: to_named_values(&acc.sub_map, 8),
        top_directors: sort_limit_credits(acc.dir_map, 10),
        top_actors: sort_limit_credits(acc.act_map, 10),
        top_studios: sort_limit_credits(acc.stu_map, 10),
    }
}

fn sort_limit_categorized(
    map: HashMap<String, CategorizedItem>,
    limit: usize,
) -> Vec<CategorizedItem> {
    let mut list: Vec<CategorizedItem> = map
        .into_values()
        .map(|mut item| {
            item.duration = round_decimals(item.duration, 1);
            item
        })
        .collect();
    list.sort_by(|a, b| b.plays.cmp(&a.plays).then_with(|| a.title.cmp(&b.title)));
    list.truncate(limit);
    list
}

fn to_named_values(map: &HashMap<String, i64>, limit: usize) -> Vec<DashboardNamedValue> {
    let mut list: Vec<DashboardNamedValue> = map
        .iter()
        .map(|(k, &v)| {
            #[allow(clippy::cast_precision_loss)]
            DashboardNamedValue {
                name: k.clone(),
                value: v as f64,
            }
        })
        .collect();
    list.sort_by(|a, b| {
        b.value
            .total_cmp(&a.value)
            .then_with(|| a.name.cmp(&b.name))
    });
    if limit > 0 {
        list.truncate(limit);
    }
    list
}

fn sort_limit_credits(map: HashMap<String, i64>, limit: usize) -> Vec<CreditStatItem> {
    let mut list: Vec<CreditStatItem> = map
        .into_iter()
        .map(|(name, count)| CreditStatItem { name, count })
        .collect();
    list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    list.truncate(limit);
    list
}

fn truncate_title(title: &str, max_chars: usize) -> String {
    if title.chars().count() > max_chars {
        let mut out: String = title.chars().take(max_chars).collect();
        out.push('…');
        out
    } else {
        title.to_owned()
    }
}

async fn fetch_granular_rows(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> StatsResult<Vec<GranularRow>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(sql), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query granular analysis", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(GranularRow {
                        started_at: r.try_get(0).ok()?,
                        duration_watched: r.try_get(1).ok()?,
                        audio_lang: r.try_get(3).ok()?,
                        sub_lang: r.try_get(4).ok()?,
                        sub_codec: r.try_get(5).ok()?,
                        lib_name: r.try_get(6).ok()?,
                        media_type: r.try_get(9).ok()?,
                    })
                })
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(sql), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query granular analysis", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(GranularRow {
                        started_at: r.try_get(0).ok()?,
                        duration_watched: r.try_get(1).ok()?,
                        audio_lang: r.try_get(3).ok()?,
                        sub_lang: r.try_get(4).ok()?,
                        sub_codec: r.try_get(5).ok()?,
                        lib_name: r.try_get(6).ok()?,
                        media_type: r.try_get(9).ok()?,
                    })
                })
                .collect())
        }
    }
}

async fn fetch_network_rows(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> StatsResult<Vec<NetworkRow>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(sql), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query network analysis", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(NetworkRow {
                        play_method: r.try_get(1).ok()?,
                        client_name: r.try_get(2).ok()?,
                        audio_codec: r.try_get(4).ok()?,
                        sub_lang: r.try_get(5).ok()?,
                        sub_codec: r.try_get(6).ok()?,
                        started_at: r.try_get(7).ok()?,
                        duration_watched: r.try_get(8).ok()?,
                        title: r.try_get(9).ok()?,
                        resolution: r.try_get(11).ok()?,
                    })
                })
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(sql), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query network analysis", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(NetworkRow {
                        play_method: r.try_get(1).ok()?,
                        client_name: r.try_get(2).ok()?,
                        audio_codec: r.try_get(4).ok()?,
                        sub_lang: r.try_get(5).ok()?,
                        sub_codec: r.try_get(6).ok()?,
                        started_at: r.try_get(7).ok()?,
                        duration_watched: r.try_get(8).ok()?,
                        title: r.try_get(9).ok()?,
                        resolution: r.try_get(11).ok()?,
                    })
                })
                .collect())
        }
    }
}

async fn fetch_timestamps_since(
    db: &Database,
    sql: &str,
    since: chrono::DateTime<Utc>,
) -> StatsResult<Vec<String>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = sqlx::query(sql)
                .bind(format_utc(since))
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query peak prediction timestamps", e))?;
            Ok(rows.into_iter().filter_map(|r| r.try_get(0).ok()).collect())
        }
        Database::Postgres(pool) => {
            let rows = sqlx::query(sql)
                .bind(since)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query peak prediction timestamps", e))?;
            Ok(rows.into_iter().filter_map(|r| r.try_get(0).ok()).collect())
        }
    }
}

async fn fetch_deep_rows(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> StatsResult<Vec<DeepRow>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(sql), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query deep insights", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(DeepRow {
                        method: r.try_get(0).ok()?,
                        client: r.try_get(1).ok()?,
                        device: r.try_get(2).ok()?,
                        audio: r.try_get(3).ok()?,
                        sub: r.try_get(4).ok()?,
                        duration_watched: r.try_get(5).ok()?,
                        title: r.try_get(6).ok()?,
                        media_type: r.try_get(7).ok()?,
                        resolution: r.try_get(8).ok()?,
                        genres: r.try_get(9).ok()?,
                        directors: r.try_get(10).ok()?,
                        actors: r.try_get(11).ok()?,
                        studios: r.try_get(12).ok()?,
                        audio_codec: r.try_get(13).ok()?,
                        sub_codec: r.try_get(14).ok()?,
                        parent_title: r.try_get(15).ok()?,
                        parent_type: r.try_get(16).ok()?,
                        grand_title: r.try_get(17).ok()?,
                        grand_type: r.try_get(18).ok()?,
                    })
                })
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(sql), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query deep insights", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(DeepRow {
                        method: r.try_get(0).ok()?,
                        client: r.try_get(1).ok()?,
                        device: r.try_get(2).ok()?,
                        audio: r.try_get(3).ok()?,
                        sub: r.try_get(4).ok()?,
                        duration_watched: r.try_get(5).ok()?,
                        title: r.try_get(6).ok()?,
                        media_type: r.try_get(7).ok()?,
                        resolution: r.try_get(8).ok()?,
                        genres: r.try_get(9).ok()?,
                        directors: r.try_get(10).ok()?,
                        actors: r.try_get(11).ok()?,
                        studios: r.try_get(12).ok()?,
                        audio_codec: r.try_get(13).ok()?,
                        sub_codec: r.try_get(14).ok()?,
                        parent_title: r.try_get(15).ok()?,
                        parent_type: r.try_get(16).ok()?,
                        grand_title: r.try_get(17).ok()?,
                        grand_type: r.try_get(18).ok()?,
                    })
                })
                .collect())
        }
    }
}
