//! Dashboard, deep stats, granular stats, media analysis, and network stats HTTP handlers.
//!
//! Mirrors Go's `internal/api/analysis_handlers.go` and `catalogue_deep_parity.go`.

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use chrono::{Duration, Utc};
use jellytrack_auth::AdminPrincipal;
use jellytrack_db::{Database, format_utc, list_text, parse_time};
use jellytrack_stats::filter::{
    DashboardFilter, SqlParam, bind_postgres_query, bind_sqlite_query, playback_conditions,
};
use jellytrack_stats::{
    get_detailed_deep_insights, get_full_dashboard, get_granular_analysis, get_network_analysis,
    round_decimals, zapping_clause,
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

    let Ok(mut res) = get_full_dashboard(&state.db, &filter).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les statistiques.",
        );
    };

    let (mut clauses, params) = match playback_conditions(&filter) {
        Ok(v) => v,
        Err(err) => return json_error(StatusCode::BAD_REQUEST, err.to_string()),
    };
    clauses.push(zapping_clause("p"));

    match query_server_activity(&state.db, &clauses, &params).await {
        Ok(rows) => res.server_activity = rows,
        Err(_) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Cannot compare server activity",
            );
        }
    }

    if !cache_key.is_empty() {
        match serde_json::to_vec(&res) {
            Ok(bytes) => {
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
            let fetched = bind_sqlite_query(sqlx::query(&sql), params)
                .fetch_all(pool)
                .await?;
            fetched
                .into_iter()
                .map(|r| Ok((r.try_get(0)?, r.try_get(1)?, r.try_get(2)?, r.try_get(3)?)))
                .collect::<Result<Vec<_>, sqlx::Error>>()?
        }
        Database::Postgres(pool) => {
            let fetched = bind_postgres_query(sqlx::query(&sql), params)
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
            let mut q = sqlx::query_as(&sql);
            for sid in &servers {
                q = q.bind(sid);
            }
            q.fetch_all(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&sql);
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

#[derive(Debug, Serialize)]
struct LibItem {
    name: String,
    count: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BingeSeriesItem {
    series_title: String,
    total_binge_sessions: usize,
    avg_episodes_per_session: f64,
    max_episodes_in_single_run: usize,
    total_hours_bunged: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GenreBreakdown {
    name: String,
    total_hours: f64,
    percentage: i32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AcquisitionSuggestion {
    category: &'static str,
    title: String,
    reason: String,
    score_percent: i32,
    badge: String,
}

struct MediaCatalogSummary {
    total_media: usize,
    unique_genres: usize,
    avg_minutes: i64,
    res_4k: usize,
    res_1440p: usize,
    res_1080p: usize,
    res_720p: usize,
    res_sd: usize,
    top_libraries: Vec<LibItem>,
}

/// `GET /api/stats/analysis` (admin-protected).
pub async fn analysis_stats_handler(
    State(state): State<AppState>,
    _admin: AdminPrincipal,
) -> Response {
    let Ok(catalog) = query_media_catalog_summary(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Erreur lors de l'analyse des médias.",
        );
    };

    let since_30 = Utc::now() - Duration::days(30);
    let binge = query_binge_summary(&state.db, since_30).await;
    let (top_genres, suggestions) = query_taste_summary(&state.db, since_30).await;

    let deep = get_detailed_deep_insights(
        &state.db,
        &DashboardFilter {
            days: 30,
            ..Default::default()
        },
    )
    .await
    .ok();

    let (top_directors, top_actors, top_studios) = deep.map_or_else(
        || (Vec::new(), Vec::new(), Vec::new()),
        |d| (d.top_directors, d.top_actors, d.top_studios),
    );

    json_response(
        StatusCode::OK,
        &json!({
            "content": {
                "totalMedia": catalog.total_media,
                "uniqueGenres": catalog.unique_genres,
                "avgDurationMinutes": catalog.avg_minutes,
            },
            "resolutions": {
                "res4K": catalog.res_4k,
                "res1440p": catalog.res_1440p,
                "res1080p": catalog.res_1080p,
                "res720p": catalog.res_720p,
                "resSD": catalog.res_sd,
            },
            "topLibraries": catalog.top_libraries,
            "binge": binge,
            "smartInsights": {
                "acquisitionSuggestions": suggestions,
                "topGenres": top_genres,
            },
            "deep": {
                "topDirectors": top_directors,
                "topActors": top_actors,
                "topStudios": top_studios,
            },
        }),
    )
}

async fn query_media_catalog_summary(db: &Database) -> Result<MediaCatalogSummary, sqlx::Error> {
    let driver = db.driver();
    let excluded = excluded_libraries_clause(driver, "m");
    let raw_sql = format!(
        r#"SELECT m."id", COALESCE(m."type",''), COALESCE(m."resolution",''), COALESCE(m."durationMs",0), COALESCE(m."libraryName",'Uncategorized'), {} FROM "Media" m WHERE {excluded}"#,
        list_text(driver, r#"m."genres""#),
    );
    let sql = db.bind(&raw_sql);

    let rows: Vec<(String, String, String, i64, String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(&sql).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(&sql).fetch_all(pool).await?,
    };

    let mut total_media = 0_usize;
    let mut unique_genres: HashSet<String> = HashSet::new();
    let mut duration_sum = 0_i64;
    let mut duration_count = 0_i64;
    let (mut res_4k, mut res_1440p, mut res_1080p, mut res_720p, mut res_sd) = (0, 0, 0, 0, 0);
    let mut library_counts: HashMap<String, usize> = HashMap::new();

    for (_id, m_type, res, dur, lib, genres_raw) in rows {
        if matches!(m_type.as_str(), "Movie" | "Series" | "MusicAlbum") {
            total_media += 1;
        }
        for genre in parse_string_list(&genres_raw) {
            if !genre.is_empty() {
                unique_genres.insert(genre);
            }
        }
        if dur > 0 {
            duration_sum += dur;
            duration_count += 1;
        }
        if !lib.is_empty() {
            *library_counts.entry(lib).or_insert(0) += 1;
        }
        if matches!(m_type.as_str(), "Movie" | "Series" | "Episode") {
            let r_low = res.to_ascii_lowercase();
            if r_low.contains("4k") || r_low.contains("2160") || r_low.contains("uhd") {
                res_4k += 1;
            } else if r_low.contains("1440") || r_low.contains("2k") || r_low.contains("qhd") {
                res_1440p += 1;
            } else if r_low.contains("1080") || r_low.contains("fhd") {
                res_1080p += 1;
            } else if r_low.contains("720") || r_low.contains("hd") {
                res_720p += 1;
            } else if !r_low.is_empty() && r_low != "unknown" {
                res_sd += 1;
            }
        }
    }

    let avg_minutes = if duration_count > 0 {
        (duration_sum / duration_count) / 60_000
    } else {
        0
    };

    let mut top_libraries: Vec<LibItem> = library_counts
        .into_iter()
        .map(|(name, count)| LibItem { name, count })
        .collect();
    top_libraries.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    top_libraries.truncate(8);

    Ok(MediaCatalogSummary {
        total_media,
        unique_genres: unique_genres.len(),
        avg_minutes,
        res_4k,
        res_1440p,
        res_1080p,
        res_720p,
        res_sd,
        top_libraries,
    })
}

async fn query_binge_summary(db: &Database, since_30: chrono::DateTime<Utc>) -> Value {
    let sql = db.bind(
        r#"SELECT COALESCE(p."userId",''), CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), m."title", COALESCE(m."parentId",'') FROM "PlaybackHistory" p JOIN "Media" m ON m."id" = p."mediaId" WHERE p."startedAt" >= ? AND m."type" = 'Episode' AND p."durationWatched" >= 60 ORDER BY p."userId", p."startedAt" ASC"#,
    );

    let rows: Vec<(String, String, i64, String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(&sql)
            .bind(format_utc(since_30))
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(&sql)
            .bind(since_30)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
    };

    let runs = detect_binge_runs(rows);
    summarize_binge_runs(runs)
}

fn detect_binge_runs(
    rows: Vec<(String, String, i64, String, String)>,
) -> Vec<(String, usize, i64)> {
    let mut runs: Vec<(String, usize, i64)> = Vec::new();
    let mut cur_user = String::new();
    let mut cur_parent = String::new();
    let mut cur_title = String::new();
    let mut run_count = 0_usize;
    let mut run_dur = 0_i64;
    let mut last_end = 0_i64;

    for (u_id, started, dur, title, parent_id) in rows {
        let start_ms = parse_time(&started).map_or(0, |t| t.timestamp_millis());
        let end_ms = start_ms + dur * 1000;
        let series_key = if parent_id.is_empty() {
            title.clone()
        } else {
            parent_id
        };

        if u_id == cur_user && series_key == cur_parent && (start_ms - last_end) <= 45 * 60 * 1000 {
            run_count += 1;
            run_dur += dur;
            last_end = end_ms;
        } else {
            if run_count >= 3 {
                runs.push((cur_title.clone(), run_count, run_dur));
            }
            cur_user = u_id;
            cur_parent = series_key;
            cur_title = title;
            run_count = 1;
            run_dur = dur;
            last_end = end_ms;
        }
    }
    if run_count >= 3 {
        runs.push((cur_title, run_count, run_dur));
    }
    runs
}

fn summarize_binge_runs(runs: Vec<(String, usize, i64)>) -> Value {
    let total_sessions = runs.len();
    let mut total_ep = 0_usize;
    let mut max_ep = 0_usize;
    let mut series_map: HashMap<String, (usize, f64, usize, usize)> = HashMap::new();

    for (title, episodes, dur_sec) in runs {
        total_ep += episodes;
        max_ep = max_ep.max(episodes);
        let entry = series_map.entry(title).or_insert((0, 0.0, 0, 0));
        entry.0 += 1;
        #[allow(clippy::cast_precision_loss)]
        {
            entry.1 += dur_sec as f64 / 3600.0;
        }
        entry.2 = entry.2.max(episodes);
        entry.3 += episodes;
    }

    #[allow(clippy::cast_precision_loss)]
    let avg_ep_per_session = if total_sessions > 0 {
        round_decimals(total_ep as f64 / total_sessions as f64, 1)
    } else {
        0.0
    };

    let mut all_binged: Vec<BingeSeriesItem> = series_map
        .into_iter()
        .map(|(series_title, (sessions, hours, max_run, sum_ep))| {
            #[allow(clippy::cast_precision_loss)]
            let avg = if sessions > 0 {
                round_decimals(sum_ep as f64 / sessions as f64, 1)
            } else {
                0.0
            };
            BingeSeriesItem {
                series_title,
                total_binge_sessions: sessions,
                avg_episodes_per_session: avg,
                max_episodes_in_single_run: max_run,
                total_hours_bunged: round_decimals(hours, 1),
            }
        })
        .collect();
    all_binged.sort_by(|a, b| {
        b.total_binge_sessions
            .cmp(&a.total_binge_sessions)
            .then_with(|| a.series_title.cmp(&b.series_title))
    });
    all_binged.truncate(6);

    json!({
        "totalBingeSessionsMonth": total_sessions,
        "avgEpisodesPerSession": avg_ep_per_session,
        "maxEpisodesInSingleRun": max_ep,
        "allBingedSeries": all_binged,
    })
}

async fn query_taste_summary(
    db: &Database,
    since_30: chrono::DateTime<Utc>,
) -> (Vec<GenreBreakdown>, Vec<AcquisitionSuggestion>) {
    let raw_sql = format!(
        r#"SELECT {}, CAST(COALESCE(p."durationWatched",0) AS BIGINT) FROM "PlaybackHistory" p JOIN "Media" m ON m."id" = p."mediaId" WHERE p."startedAt" >= ? AND p."durationWatched" >= 60"#,
        list_text(db.driver(), r#"m."genres""#),
    );
    let sql = db.bind(&raw_sql);

    let rows: Vec<(String, i64)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(&sql)
            .bind(format_utc(since_30))
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(&sql)
            .bind(since_30)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
    };

    let mut genre_hours: HashMap<String, f64> = HashMap::new();
    let mut total_hours = 0.0_f64;
    for (genres_raw, dur) in rows {
        #[allow(clippy::cast_precision_loss)]
        let hrs = dur as f64 / 3600.0;
        total_hours += hrs;
        for g in parse_string_list(&genres_raw) {
            if !g.is_empty() {
                *genre_hours.entry(g).or_insert(0.0) += hrs;
            }
        }
    }

    let mut top_genres: Vec<GenreBreakdown> = genre_hours
        .into_iter()
        .map(|(name, hrs)| {
            #[allow(clippy::cast_possible_truncation)]
            let pct = if total_hours > 0.0 {
                ((hrs / total_hours) * 100.0).round() as i32
            } else {
                0
            };
            GenreBreakdown {
                name,
                total_hours: round_decimals(hrs, 1),
                percentage: pct,
            }
        })
        .collect();
    top_genres.sort_by(|a, b| {
        b.total_hours
            .total_cmp(&a.total_hours)
            .then_with(|| a.name.cmp(&b.name))
    });
    top_genres.truncate(6);

    let suggestions = top_genres
        .iter()
        .take(2)
        .enumerate()
        .map(|(idx, genre)| AcquisitionSuggestion {
            category: "Genre",
            title: genre.name.clone(),
            reason: format!(
                "{:.1}h visionnées, soit {}% du temps total.",
                genre.total_hours, genre.percentage
            ),
            score_percent: genre.percentage,
            badge: format!("N° {}", idx + 1),
        })
        .collect();

    (top_genres, suggestions)
}
