//! Network play-method analysis, transcode culprit scoring, and 4-week EMA
//! peak concurrency predictions.

use std::collections::HashMap;

use chrono::{Datelike, Duration, Timelike, Utc};
use jellytrack_db::media::excluded_libraries_clause;
use jellytrack_db::{Database, format_utc, parse_time};
use sqlx::Row;

use crate::dashboard::normalize_resolution;
use crate::error::{StatsError, StatsResult};
use crate::filter::{
    DashboardFilter, SqlParam, analytics_conditions, bind_postgres_query, bind_sqlite_query,
    configured_timezone,
};
use crate::parity::round_decimals;

use super::truncate_title;
use super::types::{
    ClientTranscodePoint, CoupableMediaRow, NetworkHourly, NetworkResult, NetworkStats,
    PeakPrediction,
};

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
        SELECT COALESCE(p."playMethod", 'DirectPlay'), COALESCE(p."clientName", '?'),
               COALESCE(p."audioCodec", ''), COALESCE(p."subtitleLanguage", ''), COALESCE(p."subtitleCodec", ''),
               CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT),
               COALESCE(m."title", 'Unknown'), COALESCE(m."resolution", 'Unknown')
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

        let is_transcode = method_lower.contains("transcode");
        if let Some(ct) = client_transcode_map.get_mut(&row.client_name) {
            ct.0 += 1;
            if is_transcode {
                ct.1 += 1;
            }
        } else {
            client_transcode_map.insert(row.client_name.clone(), (1, i64::from(is_transcode)));
        }

        if is_transcode {
            transcode_sessions += 1;
            total_transcode_duration += row.duration_watched;
            if hr < 24 {
                hourly_method[hr].1 += 1;
            }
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
        client_transcode_data: rank_client_transcodes(client_transcode_map),
        coupable_table: build_coupable_table(coupable_map),
    }
}

/// Top 8 clients by transcode share, ignoring clients seen only once.
fn rank_client_transcodes(
    client_transcode_map: HashMap<String, (i64, i64)>,
) -> Vec<ClientTranscodePoint> {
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
    client_transcode_data
}

fn record_coupable(coupable_map: &mut HashMap<String, CoupableInfo>, row: &NetworkRow) {
    let norm_res = normalize_resolution(&row.resolution);
    let entry = if let Some(existing) = coupable_map.get_mut(&row.title) {
        existing
    } else {
        coupable_map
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
            })
    };

    entry.count += 1;
    entry.duration_sec += row.duration_watched;
    if let Some(cnt) = entry.clients.get_mut(&row.client_name) {
        *cnt += 1;
    } else {
        entry.client_order.push(row.client_name.clone());
        entry.clients.insert(row.client_name.clone(), 1);
    }

    let mut reasons: Vec<&'static str> = Vec::with_capacity(3);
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
        if let Some(cnt) = entry.reasons.get_mut(reason) {
            *cnt += 1;
        } else {
            entry.reason_order.push(reason);
            entry.reasons.insert(reason, 1);
        }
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

async fn fetch_network_rows(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> StatsResult<Vec<NetworkRow>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query network analysis", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(NetworkRow {
                        play_method: r.try_get(0).ok()?,
                        client_name: r.try_get(1).ok()?,
                        audio_codec: r.try_get(2).ok()?,
                        sub_lang: r.try_get(3).ok()?,
                        sub_codec: r.try_get(4).ok()?,
                        started_at: r.try_get(5).ok()?,
                        duration_watched: r.try_get(6).ok()?,
                        title: r.try_get(7).ok()?,
                        resolution: r.try_get(8).ok()?,
                    })
                })
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query network analysis", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(NetworkRow {
                        play_method: r.try_get(0).ok()?,
                        client_name: r.try_get(1).ok()?,
                        audio_codec: r.try_get(2).ok()?,
                        sub_lang: r.try_get(3).ok()?,
                        sub_codec: r.try_get(4).ok()?,
                        started_at: r.try_get(5).ok()?,
                        duration_watched: r.try_get(6).ok()?,
                        title: r.try_get(7).ok()?,
                        resolution: r.try_get(8).ok()?,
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
            let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(format_utc(since))
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query peak prediction timestamps", e))?;
            Ok(rows.into_iter().filter_map(|r| r.try_get(0).ok()).collect())
        }
        Database::Postgres(pool) => {
            let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(since)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query peak prediction timestamps", e))?;
            Ok(rows.into_iter().filter_map(|r| r.try_get(0).ok()).collect())
        }
    }
}
