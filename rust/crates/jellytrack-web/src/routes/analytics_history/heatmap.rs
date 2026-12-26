//! Heatmap cell drilldown & summary handler (`GET /api/heatmap-detail`).
//!
//! Mirrors Go's `internal/api/heatmap_handlers.go`.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use chrono::{Datelike, NaiveDate, SecondsFormat, Timelike};
use chrono_tz::Tz;
use jellytrack_auth::AdminPrincipal;
use jellytrack_db::{Database, parse_time};
use jellytrack_stats::filter::{
    SqlParam, bind_postgres_query, bind_sqlite_query, configured_timezone, playback_conditions,
};
use jellytrack_stats::zapping_clause;
use serde::Serialize;
use serde_json::json;
use sqlx::FromRow;
use tokio_stream::StreamExt as _;

use crate::filters::dashboard_filter;
use crate::responses::{excluded_libraries_clause, json_error, json_response, query_map};
use crate::state::AppState;

/// Most sessions listed for one heatmap cell or day.
const MAX_DETAIL_SESSIONS: usize = 100;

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
    let target = if !day_param.is_empty() || !hour_param.is_empty() {
        match (day_param.parse::<usize>(), hour_param.parse::<usize>()) {
            (Ok(day), Ok(hour)) if day <= 6 && hour <= 23 => Some((day, hour)),
            _ => return json_error(StatusCode::BAD_REQUEST, "Invalid day/hour"),
        }
    } else {
        None
    };

    let mut scan = HeatmapScan {
        tz: configured_timezone(),
        whole_day: !date.is_empty(),
        target,
        sessions: Vec::new(),
        counts: [[0; 24]; 7],
    };
    let scanned = scan_heatmap_rows(&state.db, &clauses, &params, &mut scan).await;
    if scanned.is_err() {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger la carte thermique.",
        );
    }

    if scan.whole_day || scan.target.is_some() {
        return json_response(
            StatusCode::OK,
            &json!({ "sessions": scan.sessions, "date": date }),
        );
    }

    let mut heatmap = Vec::new();
    for (d, row) in scan.counts.iter().enumerate() {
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

/// Accumulates either the hourly totals or the sessions of one cell or day.
struct HeatmapScan {
    tz: Tz,
    whole_day: bool,
    target: Option<(usize, usize)>,
    sessions: Vec<HeatmapSessionRow>,
    counts: [[i64; 24]; 7],
}

impl HeatmapScan {
    fn is_full(&self) -> bool {
        self.sessions.len() >= MAX_DETAIL_SESSIONS
    }

    fn push(&mut self, row: RawHeatmapRow) {
        let (started, duration, method, client, user, title, kind) = row;
        let Ok(started) = parse_time(&started) else {
            return;
        };
        let local = started.with_timezone(&self.tz);
        let day = local.weekday().num_days_from_sunday() as usize;
        let hour = local.hour() as usize;
        self.counts[day][hour] += 1;

        if self.whole_day || self.target == Some((day, hour)) {
            self.sessions.push(HeatmapSessionRow {
                username: user.unwrap_or_default(),
                media_title: title.unwrap_or_default(),
                media_type: kind.unwrap_or_default(),
                duration_min: duration / 60,
                play_method: method.unwrap_or_default(),
                client_name: client.unwrap_or_default(),
                started_at: started.to_rfc3339_opts(SecondsFormat::Secs, true),
            });
        }
    }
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

/// Streams the matching playbacks into `scan`, stopping as soon as it is full.
async fn scan_heatmap_rows(
    db: &Database,
    clauses: &[String],
    params: &[SqlParam],
    scan: &mut HeatmapScan,
) -> Result<(), sqlx::Error> {
    let raw_sql = format!(
        r#"SELECT CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), p."playMethod", p."clientName", u."username", m."title", m."type" FROM "PlaybackHistory" p LEFT JOIN "User" u ON u."id"=p."userId" LEFT JOIN "Media" m ON m."id"=p."mediaId" WHERE {} ORDER BY p."startedAt" DESC"#,
        clauses.join(" AND ")
    );
    let sql = db.bind(&raw_sql);

    match db {
        Database::Sqlite(pool) => {
            let mut rows =
                bind_sqlite_query(sqlx::query(sqlx::AssertSqlSafe(&*sql)), params).fetch(pool);
            while !scan.is_full()
                && let Some(row) = rows.next().await
            {
                scan.push(FromRow::from_row(&row?)?);
            }
        }
        Database::Postgres(pool) => {
            let mut rows =
                bind_postgres_query(sqlx::query(sqlx::AssertSqlSafe(&*sql)), params).fetch(pool);
            while !scan.is_full()
                && let Some(row) = rows.next().await
            {
                scan.push(FromRow::from_row(&row?)?);
            }
        }
    }
    Ok(())
}
