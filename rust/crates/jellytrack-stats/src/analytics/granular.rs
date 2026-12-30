//! Granular daily, hourly, completion, language, and heatmap analytics.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{Datelike, Days, NaiveDate, Timelike, Utc};
use jellytrack_db::media::{excluded_libraries_clause, library_name_sql};
use jellytrack_db::{Database, parse_time};
use sqlx::Row;

use crate::dashboard::DashboardNamedValue;
use crate::error::{StatsError, StatsResult};
use crate::filter::{
    DashboardFilter, SqlParam, analytics_conditions, bind_postgres_query, bind_sqlite_query,
    configured_timezone,
};
use crate::parity::{
    CompletionEntry, bump, get_cumulative_completion, invalid_telemetry_token,
    normalize_language_tag, round_decimals, visual_telemetry,
};
use crate::stats::HeatmapCell;

use super::types::{GranularAbandoned, GranularDropOff, GranularHourly, GranularResult};
use super::{to_named_values, truncate_title};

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
    daily_map: HashMap<NaiveDate, DailyAccumulator>,
    daily_keys: Vec<NaiveDate>,
    hourly_plays: [i64; 24],
    hourly_dur: [f64; 24],
    collection_set: HashSet<String>,
    audio_map: HashMap<String, i64>,
    subtitle_map: HashMap<String, i64>,
    heatmap_matrix: [[(i64, i64); 24]; 7],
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
        SELECT CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT),
               COALESCE(p."audioLanguage", ''), COALESCE(p."subtitleLanguage", ''), COALESCE(p."subtitleCodec", ''),
               {lib_sql}, COALESCE(m."type",'Unknown')
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId"
        WHERE {where_sql}
        ORDER BY p."startedAt" ASC
        "#,
        lib_sql = library_name_sql("m", driver),
    );
    let sql = db.bind(&raw_sql);

    let (rows, completions) = tokio::try_join!(
        fetch_granular_rows(db, &sql, &cond.params),
        get_cumulative_completion(db, filter),
    )?;

    let acc = accumulate_granular_rows(rows, tz, cond.start, cond.days);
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

fn prepopulate_days(
    start: Option<chrono::DateTime<chrono_tz::Tz>>,
    days: i32,
) -> (HashMap<NaiveDate, DailyAccumulator>, Vec<NaiveDate>) {
    let mut daily_map: HashMap<NaiveDate, DailyAccumulator> = HashMap::new();
    let mut daily_keys: Vec<NaiveDate> = Vec::new();
    if let Some(since) = start
        && days > 0
        && days <= 366
    {
        let cap = usize::try_from(days).unwrap_or(0);
        daily_map.reserve(cap);
        daily_keys.reserve(cap);
        for d in 0..u64::try_from(days).unwrap_or(0) {
            // Calendar days: one local midnight a year may not exist.
            if let Some(day_key) = since.date_naive().checked_add_days(Days::new(d)) {
                daily_map.insert(day_key, DailyAccumulator::default());
                daily_keys.push(day_key);
            }
        }
    }
    (daily_map, daily_keys)
}

fn accumulate_granular_rows(
    rows: Vec<GranularRow>,
    tz: chrono_tz::Tz,
    start: Option<chrono::DateTime<chrono_tz::Tz>>,
    days: i32,
) -> GranularAccumulator {
    let (mut daily_map, mut daily_keys) = prepopulate_days(start, days);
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
        if !collection_set.contains(&row.lib_name) {
            collection_set.insert(row.lib_name.clone());
        }

        let day_key = local_dt.date_naive();
        let hr = local_dt.hour() as usize;
        let dow = local_dt.weekday().num_days_from_sunday() as usize;
        #[allow(clippy::cast_precision_loss)]
        let dur_hours = row.duration_watched as f64 / 3600.0;

        let entry = daily_map.entry(day_key).or_insert_with(|| {
            daily_keys.push(day_key);
            DailyAccumulator::default()
        });
        entry.total_plays += 1;
        entry.total_duration += dur_hours;
        if let Some(plays) = entry.lib_plays.get_mut(&row.lib_name) {
            *plays += 1;
        } else {
            entry.lib_plays.insert(row.lib_name.clone(), 1);
        }
        if let Some(dur) = entry.lib_duration.get_mut(&row.lib_name) {
            *dur += dur_hours;
        } else {
            entry.lib_duration.insert(row.lib_name, dur_hours);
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
            bump(&mut audio_map, &audio_lang);
        }
        if visual_telemetry(&row.media_type) {
            let sub_lang = normalize_language_tag(&row.sub_lang);
            let label = if !sub_lang.is_empty() {
                sub_lang.as_str()
            } else if invalid_telemetry_token(&row.sub_codec) {
                "OFF"
            } else {
                "UNKNOWN"
            };
            bump(&mut subtitle_map, label);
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

fn summarize_granular_completions(
    completions: &[CompletionEntry],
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
        if let Some(lib_acc) = lib_completion_map.get_mut(&entry.library) {
            lib_acc.0 += entry.percent;
            lib_acc.1 += 1;
        } else {
            lib_completion_map.insert(entry.library.clone(), (entry.percent, 1));
        }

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
    daily_keys: &[NaiveDate],
    daily_map: &HashMap<NaiveDate, DailyAccumulator>,
) -> Vec<serde_json::Map<String, serde_json::Value>> {
    let mut out = Vec::with_capacity(daily_keys.len());
    for key in daily_keys {
        if let Some(acc) = daily_map.get(key) {
            let mut obj = serde_json::Map::new();
            obj.insert(
                "time".to_owned(),
                serde_json::Value::String(key.format("%Y-%m-%d").to_string()),
            );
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

async fn fetch_granular_rows(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> StatsResult<Vec<GranularRow>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query granular analysis", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(GranularRow {
                        started_at: r.try_get(0).ok()?,
                        duration_watched: r.try_get(1).ok()?,
                        audio_lang: r.try_get(2).ok()?,
                        sub_lang: r.try_get(3).ok()?,
                        sub_codec: r.try_get(4).ok()?,
                        lib_name: r.try_get(5).ok()?,
                        media_type: r.try_get(6).ok()?,
                    })
                })
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query granular analysis", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(GranularRow {
                        started_at: r.try_get(0).ok()?,
                        duration_watched: r.try_get(1).ok()?,
                        audio_lang: r.try_get(2).ok()?,
                        sub_lang: r.try_get(3).ok()?,
                        sub_codec: r.try_get(4).ok()?,
                        lib_name: r.try_get(5).ok()?,
                        media_type: r.try_get(6).ok()?,
                    })
                })
                .collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone as _;

    use super::*;

    #[test]
    fn the_day_the_clocks_change_at_midnight_is_listed() {
        // Chile skips from 23:59 on 5 September 2026 to 01:00 on the 6th.
        let start = chrono_tz::America::Santiago
            .with_ymd_and_hms(2026, 9, 5, 0, 0, 0)
            .single();
        let (_, days) = prepopulate_days(start, 3);
        let days: Vec<String> = days.iter().map(ToString::to_string).collect();
        assert_eq!(days, ["2026-09-05", "2026-09-06", "2026-09-07"]);
    }
}
