//! Heatmap cell drilldown & summary handler (`GET /api/heatmap-detail`).
//!
//! Mirrors Go's `internal/api/heatmap_handlers.go`.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use chrono::{Datelike, NaiveDate, SecondsFormat, Timelike};
use jellytrack_auth::AdminPrincipal;
use jellytrack_db::{Database, parse_time};
use jellytrack_stats::filter::{
    SqlParam, bind_postgres_query, bind_sqlite_query, configured_timezone, playback_conditions,
};
use jellytrack_stats::zapping_clause;
use serde::Serialize;
use serde_json::json;
use sqlx::Row;

use crate::filters::dashboard_filter;
use crate::responses::{excluded_libraries_clause, json_error, json_response, query_map};
use crate::state::AppState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HeatmapSessionRow {
    username: String,
    media_title: String,
    media_type: String,
    duration_min: i64,
    play_method: String,
    client_name: String,
    started_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HeatmapCellSummary {
    day_of_week: usize,
    hour: usize,
    count: i64,
}

/// `GET /api/heatmap-detail` (admin-protected).
pub async fn heatmap_detail_handler(
    State(state): State<AppState>,
    _admin: AdminPrincipal,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let mut filter = match dashboard_filter(&headers, &query, 30) {
        Ok(f) => f,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, msg),
    };

    let date = query.get("date").cloned().unwrap_or_default();
    if !date.is_empty() {
        if NaiveDate::parse_from_str(&date, "%Y-%m-%d").is_err() {
            return json_error(StatusCode::BAD_REQUEST, "Date invalide.");
        }
        "custom".clone_into(&mut filter.time_range);
        filter.from.clone_from(&date);
        filter.to.clone_from(&date);
    }

    let Ok((mut clauses, params)) = playback_conditions(&filter) else {
        return json_error(StatusCode::BAD_REQUEST, "Période invalide.");
    };
    clauses.push(zapping_clause("p"));
    clauses.push(excluded_libraries_clause(state.driver(), "m"));

    let day_param = query.get("day").map_or("", String::as_str);
    let hour_param = query.get("hour").map_or("", String::as_str);
    let (target_day, target_hour) = if !day_param.is_empty() || !hour_param.is_empty() {
        let parsed_day = day_param.parse::<i32>();
        let parsed_hour = hour_param.parse::<i32>();
        match (parsed_day, parsed_hour) {
            (Ok(d), Ok(h)) if (0..=6).contains(&d) && (0..=23).contains(&h) => (Some(d), Some(h)),
            _ => return json_error(StatusCode::BAD_REQUEST, "Invalid day/hour"),
        }
    } else {
        (None, None)
    };

    let Ok(rows) = fetch_heatmap_rows(&state.db, &clauses, &params).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger la carte thermique.",
        );
    };

    let tz = configured_timezone();
    let mut sessions = Vec::new();
    let mut counts = [[0_i64; 24]; 7];

    for (started, duration, method, client, user, title, kind) in rows {
        let Ok(parsed_utc) = parse_time(&started) else {
            continue;
        };
        let local = parsed_utc.with_timezone(&tz);
        let dow = local.weekday().num_days_from_sunday() as usize;
        let hr = local.hour() as usize;
        if dow < 7 && hr < 24 {
            counts[dow][hr] += 1;
        }

        let dow_i32 = i32::try_from(dow).unwrap_or(-1);
        let hr_i32 = i32::try_from(hr).unwrap_or(-1);
        if !date.is_empty() || (target_day == Some(dow_i32) && target_hour == Some(hr_i32)) {
            sessions.push(HeatmapSessionRow {
                username: user.unwrap_or_default(),
                media_title: title.unwrap_or_default(),
                media_type: kind.unwrap_or_default(),
                duration_min: duration / 60,
                play_method: method.unwrap_or_default(),
                client_name: client.unwrap_or_default(),
                started_at: parsed_utc.to_rfc3339_opts(SecondsFormat::Secs, true),
            });
            if sessions.len() >= 100 {
                break;
            }
        }
    }

    if !date.is_empty() || target_day.is_some() {
        return json_response(
            StatusCode::OK,
            &json!({ "sessions": sessions, "date": date }),
        );
    }

    let mut heatmap = Vec::new();
    for (d, row) in counts.iter().enumerate() {
        for (h, &count) in row.iter().enumerate() {
            if count > 0 {
                heatmap.push(HeatmapCellSummary {
                    day_of_week: d,
                    hour: h,
                    count,
                });
            }
        }
    }

    json_response(StatusCode::OK, &json!({ "heatmap": heatmap }))
}

type RawHeatmapRow = (
    String,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

async fn fetch_heatmap_rows(
    db: &Database,
    clauses: &[String],
    params: &[SqlParam],
) -> Result<Vec<RawHeatmapRow>, sqlx::Error> {
    let raw_sql = format!(
        r#"SELECT CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), p."playMethod", p."clientName", u."username", m."title", m."type" FROM "PlaybackHistory" p LEFT JOIN "User" u ON u."id"=p."userId" LEFT JOIN "Media" m ON m."id"=p."mediaId" WHERE {} ORDER BY p."startedAt" DESC"#,
        clauses.join(" AND ")
    );
    let sql = db.bind(&raw_sql);

    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(&sql), params)
                .fetch_all(pool)
                .await?;
            rows.into_iter()
                .map(|r| {
                    Ok((
                        r.try_get(0)?,
                        r.try_get(1)?,
                        r.try_get(2)?,
                        r.try_get(3)?,
                        r.try_get(4)?,
                        r.try_get(5)?,
                        r.try_get(6)?,
                    ))
                })
                .collect()
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(&sql), params)
                .fetch_all(pool)
                .await?;
            rows.into_iter()
                .map(|r| {
                    Ok((
                        r.try_get(0)?,
                        r.try_get(1)?,
                        r.try_get(2)?,
                        r.try_get(3)?,
                        r.try_get(4)?,
                        r.try_get(5)?,
                        r.try_get(6)?,
                    ))
                })
                .collect()
        }
    }
}
