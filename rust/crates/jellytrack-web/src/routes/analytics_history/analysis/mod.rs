//! Dashboard, deep stats, granular stats, media analysis, and network stats HTTP handlers.
//!
//! Mirrors Go's `internal/api/analysis_handlers.go` and `catalogue_deep_parity.go`.

mod media_analysis;

use std::collections::HashMap;
use std::hash::BuildHasher;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::AdminPrincipal;
use jellytrack_db::{Database, list_text};
use jellytrack_stats::filter::{
    SqlParam, bind_postgres_query, bind_sqlite_query, playback_conditions,
};
use jellytrack_stats::{
    get_detailed_deep_insights, get_full_dashboard, get_granular_analysis, get_network_analysis,
    zapping_clause,
};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::Row;

use crate::dashboard_cache::dashboard_json_response;
use crate::filters::{dashboard_filter, get_server_scope};
use crate::responses::{
    excluded_libraries_clause, json_error, json_response, parse_string_list, query_map,
};
use crate::state::AppState;

pub use media_analysis::analysis_stats_handler;

/// `GET /api/dashboard` (admin-protected).
pub async fn dashboard_handler(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let filter = match dashboard_filter(&headers, &query, 7) {
        Ok(f) => f,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, msg),
    };

    let cache_key = if principal.is_admin() {
        serde_json::to_string(&filter).unwrap_or_default()
    } else {
        String::new()
    };

    if !cache_key.is_empty()
        && let Some(cached) = state.dashboard_cache.get(&cache_key)
    {
        return dashboard_json_response(cached);
    }

    let Ok((mut clauses, params)) = playback_conditions(&filter) else {
        return json_error(StatusCode::BAD_REQUEST, "Période invalide.");
    };
    clauses.push(zapping_clause("p"));

    let Ok(mut res) = get_full_dashboard(&state.db, &filter).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les statistiques.",
        );
    };
    let Ok(rows) = query_server_activity(&state.db, &clauses, &params).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Cannot compare server activity",
        );
    };
    res.server_activity = rows;

    if !cache_key.is_empty() {
        match serde_json::to_vec(&res) {
            Ok(json) => {
                let bytes = Bytes::from(json);
                state.dashboard_cache.store(cache_key, bytes.clone());
                return dashboard_json_response(bytes);
            }
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Statistiques illisibles.",
                );
            }
        }
    }

    json_response(StatusCode::OK, &res)
}

async fn query_server_activity(
    db: &Database,
    clauses: &[String],
    params: &[SqlParam],
) -> Result<Vec<Value>, sqlx::Error> {
    let raw_sql = format!(
        r#"SELECT p."serverId", s."name", COUNT(*) AS "plays", CAST(COALESCE(SUM(p."durationWatched"), 0) AS DOUBLE PRECISION) / 3600.0 AS "hours" FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" JOIN "Server" s ON s."id"=p."serverId" WHERE {} GROUP BY p."serverId", s."name" ORDER BY s."name", p."serverId""#,
        clauses.join(" AND ")
    );
    let sql = db.bind(&raw_sql);

    let rows: Vec<(String, String, i64, f64)> = match db {
        Database::Sqlite(pool) => {
            let fetched = bind_sqlite_query(sqlx::query(sqlx::AssertSqlSafe(&*sql)), params)
                .fetch_all(pool)
                .await?;
            fetched
                .into_iter()
                .map(|r| Ok((r.try_get(0)?, r.try_get(1)?, r.try_get(2)?, r.try_get(3)?)))
                .collect::<Result<Vec<_>, sqlx::Error>>()?
        }
        Database::Postgres(pool) => {
            let fetched = bind_postgres_query(sqlx::query(sqlx::AssertSqlSafe(&*sql)), params)
                .fetch_all(pool)
                .await?;
            fetched
                .into_iter()
                .map(|r| Ok((r.try_get(0)?, r.try_get(1)?, r.try_get(2)?, r.try_get(3)?)))
                .collect::<Result<Vec<_>, sqlx::Error>>()?
        }
    };

    Ok(rows
        .into_iter()
        .map(|(server_id, name, plays, hours)| {
            json!({
                "serverId": server_id,
                "name": name,
                "plays": plays,
                "hours": hours,
            })
        })
        .collect())
}

/// `GET /api/stats/deep` (admin-protected).
pub async fn deep_stats_handler(
    State(state): State<AppState>,
    _admin: AdminPrincipal,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    if query.get("catalogue").is_some_and(|v| v == "true") {
        return catalogue_deep_stats(&state, &headers, &query).await;
    }

    let filter = match dashboard_filter(&headers, &query, 30) {
        Ok(f) => f,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, msg),
    };

    match get_detailed_deep_insights(&state.db, &filter).await {
        Ok(res) => json_response(StatusCode::OK, &res),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Erreur de lecture."),
    }
}

#[derive(Debug, Serialize)]
struct CatalogueCreditCount {
    name: String,
    count: usize,
}

/// Catalog-level top directors, actors, and studios (`GET /api/stats/deep?catalogue=true`).
pub async fn catalogue_deep_stats<S: BuildHasher>(
    state: &AppState,
    headers: &HeaderMap,
    query: &HashMap<String, String, S>,
) -> Response {
    let driver = state.driver();
    let mut clauses = vec![
        r#"m."type" IN ('Movie','Series')"#.to_owned(),
        excluded_libraries_clause(driver, "m"),
    ];
    let servers = get_server_scope(headers, query);
    if !servers.is_empty() {
        let marks = vec!["?"; servers.len()].join(",");
        clauses.push(format!(r#"m."serverId" IN ({marks})"#));
    }

    let raw_sql = format!(
        r#"SELECT {dir}, {act}, {stu} FROM "Media" m WHERE {where_sql}"#,
        dir = list_text(driver, r#"m."directors""#),
        act = list_text(driver, r#"m."actors""#),
        stu = list_text(driver, r#"m."studios""#),
        where_sql = clauses.join(" AND "),
    );
    let sql = state.db.bind(&raw_sql);

    let rows: Result<Vec<(String, String, String)>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for sid in &servers {
                q = q.bind(sid);
            }
            q.fetch_all(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for sid in &servers {
                q = q.bind(sid);
            }
            q.fetch_all(pool).await
        }
    };

    let Ok(rows) = rows else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les classements du catalogue.",
        );
    };

    let mut dir_counts: HashMap<String, usize> = HashMap::new();
    let mut act_counts: HashMap<String, usize> = HashMap::new();
    let mut stu_counts: HashMap<String, usize> = HashMap::new();

    for (dir_raw, act_raw, stu_raw) in rows {
        for name in parse_string_list(&dir_raw) {
            if !name.trim().is_empty() {
                *dir_counts.entry(name).or_insert(0) += 1;
            }
        }
        for name in parse_string_list(&act_raw) {
            if !name.trim().is_empty() {
                *act_counts.entry(name).or_insert(0) += 1;
            }
        }
        for name in parse_string_list(&stu_raw) {
            if !name.trim().is_empty() {
                *stu_counts.entry(name).or_insert(0) += 1;
            }
        }
    }

    let top = |map: HashMap<String, usize>| -> Vec<CatalogueCreditCount> {
        let mut items: Vec<CatalogueCreditCount> = map
            .into_iter()
            .map(|(name, count)| CatalogueCreditCount { name, count })
            .collect();
        items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
        items.truncate(10);
        items
    };

    json_response(
        StatusCode::OK,
        &json!({
            "topDirectors": top(dir_counts),
            "topActors": top(act_counts),
            "topStudios": top(stu_counts),
        }),
    )
}

/// `GET /api/stats/granular` (admin-protected).
pub async fn granular_stats_handler(
    State(state): State<AppState>,
    _admin: AdminPrincipal,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let filter = match dashboard_filter(&headers, &query, 30) {
        Ok(f) => f,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, msg),
    };

    match get_granular_analysis(&state.db, &filter).await {
        Ok(res) => json_response(StatusCode::OK, &res),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Erreur de lecture."),
    }
}

/// `GET /api/stats/network` (admin-protected).
pub async fn network_stats_handler(
    State(state): State<AppState>,
    _admin: AdminPrincipal,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let filter = match dashboard_filter(&headers, &query, 30) {
        Ok(f) => f,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, msg),
    };

    match get_network_analysis(&state.db, &filter).await {
        Ok(res) => json_response(StatusCode::OK, &res),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Erreur de lecture."),
    }
}
