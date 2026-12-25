//! Playback history listing (`GET /api/history`), export (`GET /api/logs/export`),
//! chart drilldown filters, telemetry enrichment, and anomaly alerts.
//!
//! Mirrors Go's `internal/api/history_handlers.go`, `history_recovery.go`,
//! `history_chart_filters.go`, and `history_export.go`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::net::IpAddr;

use axum::extract::State;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use jellytrack_auth::{AdminPrincipal, AuthenticatedPrincipal, Principal, resolve_account};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, format_utc, parse_time};
use jellytrack_jellyfin::media::library_name_sql;
use jellytrack_stats::{completion_filter_clause, zapping_clause};
use serde_json::{Map, Value, json};
use sqlx::Row;

use crate::filters::get_server_scope;
use crate::library_access::{SqlFilterClause, library_access_clause_fresh};
use crate::multiserver::server_names;
use crate::responses::{
    bounded_int, excluded_libraries_clause, first_non_empty, json_error, json_response, page,
    query_map,
};
use crate::state::AppState;

/// Typed positional SQL argument for portable SQLite / PostgreSQL history queries.
#[derive(Debug, Clone)]
enum HistParam {
    Text(String),
    Int(i64),
    Timestamp(DateTime<Utc>),
}

/// `GET /api/history` (user-protected).
pub async fn history_handler(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    serve_history(&state, &principal, &headers, &uri, false).await
}

/// `GET /api/logs/export` (admin-protected).
pub async fn history_export_handler(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    serve_history(&state, &principal, &headers, &uri, true).await
}

struct HistoryQueryParts {
    clauses: Vec<String>,
    params: Vec<HistParam>,
    limit: i64,
    offset: i64,
    days: i64,
    needs_user_join_for_count: bool,
    order_clause: String,
    access: SqlFilterClause,
}

async fn serve_history(
    state: &AppState,
    principal: &Principal,
    headers: &HeaderMap,
    uri: &Uri,
    export: bool,
) -> Response {
    let query = query_map(uri);
    let parts = match build_history_query(state, principal, headers, &query, export).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    let where_sql = parts.clauses.join(" AND ");
    let base = format!(
        r#" FROM "PlaybackHistory" p LEFT JOIN "User" u ON u."id"=p."userId" JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {where_sql}"#
    );
    let count_base = if parts.needs_user_join_for_count {
        base.clone()
    } else {
        format!(
            r#" FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {where_sql}"#
        )
    };

    let count_sql = state.db.bind(&format!("SELECT COUNT(*){count_base}"));
    let Ok(total) = query_hist_count(&state.db, &count_sql, &parts.params).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger l’historique.",
        );
    };

    let mut page_params = parts.params.clone();
    let page_clause = if export {
        String::new()
    } else {
        page_params.push(HistParam::Int(parts.limit));
        page_params.push(HistParam::Int(parts.offset));
        " LIMIT ? OFFSET ?".to_owned()
    };

    let select_sql = state.db.bind(&format!(
        r#"SELECT p."id",CAST(p."startedAt" AS TEXT),CAST(p."endedAt" AS TEXT),CAST(p."durationWatched" AS BIGINT),COALESCE(p."playMethod",''),u."username",m."title",m."type",m."libraryName",m."id",COALESCE(u."id",''),m."jellyfinMediaId",p."serverId",p."clientName",p."deviceName",p."ipAddress",p."country",p."city",p."audioCodec",p."audioLanguage",p."subtitleCodec",p."subtitleLanguage",CAST(p."bitrate" AS BIGINT),p."pauseCount",p."audioChanges",p."subtitleChanges",p."seekCount",p."rewatchCount",p."speedChangeCount",p."eventSource",m."resolution",COALESCE(m."durationMs",0),m."parentId",m."artist",EXISTS(SELECT 1 FROM "ActiveStream" a WHERE a."serverId"=p."serverId" AND a."userId"=p."userId" AND a."mediaId"=p."mediaId" AND (a."playbackId"=p."id" OR (a."playbackId" IS NULL AND p."endedAt" IS NULL))){base} ORDER BY {order}{page_clause}"#,
        order = parts.order_clause,
    ));

    let Ok(mut out) = fetch_history_page(&state.db, &select_sql, &page_params).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger l’historique.",
        );
    };

    let Ok(names) = server_names(&state.db).await else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Cannot read servers");
    };
    for row in &mut out {
        let sid = map_str(row, "serverId");
        let sname = names.get(&sid).cloned().unwrap_or_default();
        row.insert("serverName".to_owned(), Value::String(sname));
    }

    mark_profile_reconnections(&mut out);
    if enrich_history(&state.db, &parts.access, &mut out)
        .await
        .is_err()
    {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger la chronologie.",
        );
    }

    if export {
        return write_history_export(&state.db, &query, &out).await;
    }

    let mut response = Map::new();
    response.insert(
        "items".to_owned(),
        Value::Array(out.iter().cloned().map(Value::Object).collect()),
    );
    response.insert("total".to_owned(), Value::Number(total.into()));
    response.insert("limit".to_owned(), Value::Number(parts.limit.into()));
    response.insert("offset".to_owned(), Value::Number(parts.offset.into()));
    response.insert("periodDays".to_owned(), Value::Number(parts.days.into()));

    if principal.is_admin() {
        match history_alerts(&state.db, &mut out).await {
            Ok((alerts, ips)) => {
                response.insert(
                    "items".to_owned(),
                    Value::Array(out.into_iter().map(Value::Object).collect()),
                );
                response.insert("newCountryAlerts".to_owned(), Value::Number(alerts.into()));
                response.insert("topHotIps".to_owned(), Value::Array(ips));
            }
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de charger les alertes.",
                );
            }
        }
    }

    json_response(StatusCode::OK, &Value::Object(response))
}

#[allow(clippy::too_many_lines)]
async fn build_history_query(
    state: &AppState,
    principal: &Principal,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    export: bool,
) -> Result<HistoryQueryParts, Response> {
    let driver = state.driver();
    let (limit, offset) = page(query);
    let days = bounded_int(query.get("days").map(String::as_str), 30, 1, 3650);

    let (exclusion_clause, excl_args) =
        history_excluded_libraries(&state.db).await.map_err(|_| {
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de charger l’historique.",
            )
        })?;
    let mut clauses = vec![exclusion_clause];
    let mut params: Vec<HistParam> = excl_args.into_iter().map(HistParam::Text).collect();

    let access = library_access_clause_fresh(state, Some(principal), "m").await;
    clauses.push(access.clause.clone());
    params.extend(access.args.iter().cloned().map(HistParam::Text));

    if query.get("hideZapped").map(String::as_str) != Some("false") {
        clauses.push(zapping_clause("p"));
    }

    let days_param = query.get("days").map(String::as_str);
    if days_param != Some("all") && (!export || query.contains_key("days")) {
        clauses.push(r#"p."startedAt" >= ?"#.to_owned());
        params.push(HistParam::Timestamp(Utc::now() - Duration::days(days)));
    }

    for (key, op, end_inclusive) in [("dateFrom", ">=", false), ("dateTo", "<", true)] {
        if let Some(raw) = query.get(key).filter(|s| !s.is_empty()) {
            let mut date = NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .map_err(|_| json_error(StatusCode::BAD_REQUEST, "Date invalide."))?;
            if end_inclusive {
                date = date
                    .succ_opt()
                    .ok_or_else(|| json_error(StatusCode::BAD_REQUEST, "Date invalide."))?;
            }
            let dt = date
                .and_hms_opt(0, 0, 0)
                .ok_or_else(|| json_error(StatusCode::BAD_REQUEST, "Date invalide."))?
                .and_utc();
            clauses.push(format!(r#"p."startedAt" {op} ?"#));
            params.push(HistParam::Timestamp(dt));
        }
    }

    if !principal.is_admin() {
        let identity = resolve_account(&state.db, principal).await.map_err(|_| {
            json_error(
                StatusCode::FORBIDDEN,
                "Identité utilisateur ambiguë ou introuvable. Reconnectez-vous.",
            )
        })?;
        clauses.push(r#"p."userId" = ? AND p."serverId" = ?"#.to_owned());
        params.push(HistParam::Text(identity.id));
        params.push(HistParam::Text(identity.server_id));
    }

    let user_filter = first_non_empty(&[
        query.get("userId").map(String::as_str),
        query.get("user").map(String::as_str),
    ]);
    if !user_filter.is_empty() {
        let mut matches = Vec::new();
        for id in user_filter
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            matches.push(r#"(u."id"=? OR u."jellyfinUserId"=?)"#.to_owned());
            params.push(HistParam::Text(id.to_owned()));
            params.push(HistParam::Text(id.to_owned()));
        }
        if !matches.is_empty() {
            clauses.push(format!("({})", matches.join(" OR ")));
        }
    }

    let search_text = first_non_empty(&[
        query.get("q").map(String::as_str),
        query.get("query").map(String::as_str),
    ]);
    if !search_text.is_empty() {
        clauses.push(
            r#"(LOWER(m."title") LIKE LOWER(?) OR LOWER(u."username") LIKE LOWER(?) OR LOWER(p."ipAddress") LIKE LOWER(?) OR LOWER(p."clientName") LIKE LOWER(?))"#.to_owned(),
        );
        let pattern = format!("%{search_text}%");
        for _ in 0..4 {
            params.push(HistParam::Text(pattern.clone()));
        }
    }

    append_media_and_playback_filters(driver, headers, query, &mut clauses, &mut params)?;

    let sort_key = query.get("sort").map_or("", String::as_str);
    let mut order_clause = match sort_key {
        "date_asc" => r#"p."startedAt" ASC,p."id" ASC"#.to_owned(),
        "duration_desc" => r#"p."durationWatched" DESC,p."id" DESC"#.to_owned(),
        "duration_asc" => r#"p."durationWatched" ASC,p."id" ASC"#.to_owned(),
        _ => r#"p."startedAt" DESC,p."id" DESC"#.to_owned(),
    };
    if driver != DatabaseDriver::Postgres && matches!(sort_key, "duration_desc" | "duration_asc") {
        order_clause = order_clause.replace(r#"p."durationWatched""#, r#"(p."durationWatched"+0)"#);
    }

    Ok(HistoryQueryParts {
        clauses,
        params,
        limit,
        offset,
        days,
        needs_user_join_for_count: !user_filter.is_empty() || !search_text.is_empty(),
        order_clause,
        access,
    })
}

fn append_media_type_filter(
    query: &HashMap<String, String>,
    clauses: &mut Vec<String>,
    params: &mut Vec<HistParam>,
) {
    let Some(kind) = query.get("type").filter(|s| !s.is_empty()) else {
        return;
    };
    if kind.contains(',') {
        let parts: Vec<&str> = kind
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !parts.is_empty() {
            let marks = vec!["?"; parts.len()].join(",");
            clauses.push(format!(r#"m."type" IN ({marks})"#));
            for p in parts {
                params.push(HistParam::Text(p.to_owned()));
            }
        }
        return;
    }
    match kind.to_ascii_lowercase().as_str() {
        "series" | "tvshows" => {
            clauses.push(r#"m."type" IN ('Series','Season','Episode')"#.to_owned());
        }
        "audio" | "music" => {
            clauses.push(r#"m."type" IN ('Audio','Track','MusicAlbum')"#.to_owned());
        }
        "book" | "books" => {
            clauses.push(r#"m."type" IN ('Book','AudioBook')"#.to_owned());
        }
        "movies" => clauses.push(r#"m."type"='Movie'"#.to_owned()),
        _ => {
            clauses.push(r#"m."type"=?"#.to_owned());
            params.push(HistParam::Text(kind.clone()));
        }
    }
}

fn append_media_and_playback_filters(
    driver: DatabaseDriver,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    clauses: &mut Vec<String>,
    params: &mut Vec<HistParam>,
) -> Result<(), Response> {
    append_media_type_filter(query, clauses, params);

    if let Some(method) = query.get("playMethod").filter(|s| !s.is_empty()) {
        clauses.push(r#"p."playMethod"=?"#.to_owned());
        params.push(HistParam::Text(method.clone()));
    }
    if let Some(client) = query.get("client").filter(|s| !s.is_empty()) {
        clauses.push(r#"LOWER(p."clientName") LIKE LOWER(?)"#.to_owned());
        params.push(HistParam::Text(format!("%{client}%")));
    }
    if let Some(device) = query.get("device").filter(|s| !s.is_empty()) {
        clauses.push(r#"p."deviceName"=?"#.to_owned());
        params.push(HistParam::Text(device.clone()));
    }
    if let Some(library) = query.get("library").filter(|s| !s.is_empty()) {
        clauses.push(format!("{}=?", library_name_sql("m", driver)));
        params.push(HistParam::Text(library.clone()));
    }
    if let Some(category) = query.get("libraryCategory").filter(|s| !s.is_empty()) {
        let (marks, cat_args) = history_library_category(category);
        clauses.push(format!(
            r#"LOWER(REPLACE(REPLACE(REPLACE(COALESCE(NULLIF(m."collectionType",''),NULLIF(m."libraryName",''),m."type"),' ',''),'_',''),'-','')) IN ({marks})"#
        ));
        params.extend(cat_args.into_iter().map(HistParam::Text));
    }

    for (key, col) in [("excludeTypes", "type"), ("excludeLibs", "libraryName")] {
        if let Some(raw) = query.get(key).filter(|s| !s.is_empty()) {
            let parts: Vec<&str> = raw
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if !parts.is_empty() {
                let marks = vec!["?"; parts.len()].join(",");
                clauses.push(format!(
                    r#"(m."{col}" IS NULL OR m."{col}" NOT IN ({marks}))"#
                ));
                for p in parts {
                    params.push(HistParam::Text(p.to_owned()));
                }
            }
        }
    }

    if let Some(completion) = query.get("completion").filter(|s| !s.is_empty()) {
        let hide_zapped = query.get("hideZapped").map(String::as_str) != Some("false");
        let clause = completion_filter_clause("p", "m", completion, "", hide_zapped)
            .map_err(|_| json_error(StatusCode::BAD_REQUEST, "Complétion invalide."))?;
        clauses.push(clause);
    }

    if let Some(resolution) = query.get("resolution").filter(|s| !s.is_empty()) {
        clauses.push(r#"LOWER(m."resolution") LIKE LOWER(?)"#.to_owned());
        params.push(HistParam::Text(format!("%{resolution}%")));
    }

    for (key, codec_col, lang_col) in [
        ("audio", "audioCodec", "audioLanguage"),
        ("subtitle", "subtitleCodec", "subtitleLanguage"),
    ] {
        if let Some(raw) = query.get(key) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let (clause, vals) = history_track_filter(key, codec_col, lang_col, trimmed);
                clauses.push(clause);
                params.extend(vals.into_iter().map(HistParam::Text));
            }
        }
    }

    if let Some(raw_hour) = query.get("hour").filter(|s| !s.is_empty()) {
        let hour = raw_hour
            .parse::<i64>()
            .ok()
            .filter(|h| (0..=23).contains(h))
            .ok_or_else(|| json_error(StatusCode::BAD_REQUEST, "Heure invalide."))?;
        if driver == DatabaseDriver::Postgres {
            clauses.push(r#"EXTRACT(HOUR FROM p."startedAt") = ?"#.to_owned());
        } else {
            clauses.push(r#"CAST(strftime('%H',p."startedAt") AS INTEGER) = ?"#.to_owned());
        }
        params.push(HistParam::Int(hour));
    }

    let servers = get_server_scope(headers, query);
    if !servers.is_empty() {
        let marks = vec!["?"; servers.len()].join(",");
        clauses.push(format!(r#"p."serverId" IN ({marks})"#));
        for sid in servers {
            params.push(HistParam::Text(sid));
        }
    }

    Ok(())
}

/// Expands a chart library category (`movies`, `tvshows`, `music`, `books`) into
/// placeholder marks and alias arguments.
pub fn history_library_category(value: &str) -> (String, Vec<String>) {
    let lower = value.to_ascii_lowercase();
    let aliases: Vec<String> = match lower.as_str() {
        "movies" => ["movies", "movie", "films", "film"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        "tvshows" => ["tvshows", "tv", "series", "season", "episode", "shows"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        "music" => ["music", "audio", "track", "musicalbum", "albums"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        "books" => ["books", "book", "audiobook"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        _ => vec![lower],
    };
    let marks = vec!["?"; aliases.len()].join(",");
    (marks, aliases)
}

/// Builds the SQL predicate for audio/subtitle chart drilldown or free-text track filters.
pub fn history_track_filter(
    kind: &str,
    codec_column: &str,
    language_column: &str,
    value: &str,
) -> (String, Vec<String>) {
    let codec = format!(r#"LOWER(TRIM(COALESCE(p."{codec_column}",'')))"#);
    let language = format!(r#"LOWER(TRIM(COALESCE(p."{language_column}",'')))"#);
    let unknown =
        "('','none','off','disabled','unknown','unk','und','undefined','null','n/a','na','-')";
    let visual = r#"m."type" NOT IN ('Audio','Track','MusicAlbum','Book','AudioBook')"#;

    if kind == "subtitle" {
        match value.to_ascii_uppercase().as_str() {
            "NONE" | "OFF" => {
                return (
                    format!("({visual} AND {language} IN {unknown} AND {codec} IN {unknown})"),
                    Vec::new(),
                );
            }
            "UNKNOWN" => {
                return (
                    format!("({visual} AND {language} IN {unknown} AND {codec} NOT IN {unknown})"),
                    Vec::new(),
                );
            }
            _ => {}
        }
    }

    let (label, selected_codec) = if let Some(start) = value.find(" (")
        && start > 0
        && value.ends_with(')')
    {
        (&value[..start], value[start + 2..value.len() - 1].trim())
    } else {
        (value, "")
    };

    if label.len() != 2 || label.to_ascii_uppercase() != label {
        let pattern = format!("%{value}%");
        return (
            format!("({codec} LIKE LOWER(?) OR {language} LIKE LOWER(?))"),
            vec![pattern.clone(), pattern],
        );
    }

    let extra: &[&str] = match label {
        "FR" => &["fre", "fra", "french"],
        "EN" => &["eng", "english"],
        "ES" => &["spa", "spanish"],
        "PT" => &["por", "portuguese"],
        "DE" => &["deu", "ger", "german"],
        "IT" => &["ita", "italian"],
        "NL" => &["nld", "dutch"],
        "ZH" => &["zho", "chi", "chinese"],
        "JA" => &["jpn", "japanese"],
        "KO" => &["kor", "korean"],
        "RU" => &["rus", "russian"],
        "PL" => &["pol", "polish"],
        _ => &[],
    };

    let mut variants = vec![label.to_ascii_lowercase()];
    variants.extend(extra.iter().map(|s| (*s).to_owned()));

    let mut parts = Vec::with_capacity(variants.len());
    let mut args = Vec::with_capacity(variants.len() * 5 + 1);
    for alias in variants {
        parts.push(format!(
            "({language}=? OR {language} LIKE ? OR {language} LIKE ? OR {language} LIKE ? OR {language} LIKE ?)"
        ));
        args.push(alias.clone());
        args.push(format!("{alias}-%"));
        args.push(format!("{alias}_%"));
        args.push(format!("{alias} %"));
        args.push(format!("{alias}/%"));
    }

    let mut clause = format!("({})", parts.join(" OR "));
    if !selected_codec.is_empty() {
        let _ = write!(clause, " AND {codec}=LOWER(?)");
        args.push(selected_codec.to_owned());
    }
    if kind == "subtitle" || !selected_codec.is_empty() {
        let _ = write!(clause, " AND {visual}");
    }
    (format!("({clause})"), args)
}

async fn history_excluded_libraries(db: &Database) -> Result<(String, Vec<String>), sqlx::Error> {
    if db.is_postgres() {
        return Ok((excluded_libraries_clause(db.driver(), "m"), Vec::new()));
    }
    let Some(pool) = db.as_sqlite() else {
        return Ok(("1=1".to_owned(), Vec::new()));
    };
    let rows: Vec<String> = sqlx::query_scalar(
        r#"SELECT CAST(value AS TEXT) FROM json_each(COALESCE((SELECT "excludedLibraries" FROM "GlobalSettings" WHERE "id"='global'),'[]')) WHERE value IS NOT NULL"#,
    )
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        return Ok(("1=1".to_owned(), Vec::new()));
    }
    let marks = vec!["?"; rows.len()].join(",");
    Ok((
        format!(r#"(m."libraryName" IS NULL OR m."libraryName" NOT IN ({marks}))"#),
        rows,
    ))
}

/// Marks `isReconnection = true` on items where another session for the same
/// `(userId, serverId, mediaId)` ended within 30 seconds of `startedAt`.
pub fn mark_profile_reconnections(items: &mut [Map<String, Value>]) {
    let mut ends: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    let key_of = |item: &Map<String, Value>| {
        format!(
            "{}::{}::{}",
            map_str(item, "userId"),
            map_str(item, "serverId"),
            map_str(item, "mediaId")
        )
    };

    for item in items.iter_mut() {
        item.insert("isReconnection".to_owned(), Value::Bool(false));
        if let Some(ended) = item.get("endedAt").and_then(Value::as_str)
            && let Ok(dt) = parse_time(ended)
        {
            let ms = dt.timestamp_millis();
            if ms > 0 {
                ends.entry(key_of(item))
                    .or_default()
                    .push((map_str(item, "id"), ms));
            }
        }
    }

    for list in ends.values_mut() {
        list.sort_by_key(|(_, ms)| *ms);
    }

    for item in items.iter_mut() {
        let Some(started) = item.get("startedAt").and_then(Value::as_str) else {
            continue;
        };
        let Ok(dt) = parse_time(started) else {
            continue;
        };
        let at = dt.timestamp_millis();
        if at <= 0 {
            continue;
        }
        let item_id = map_str(item, "id");
        let Some(candidates) = ends.get(&key_of(item)) else {
            continue;
        };
        let start = candidates.partition_point(|(_, ms)| *ms < at - 30_000);
        for (cand_id, cand_ms) in &candidates[start..] {
            if *cand_ms > at + 30_000 {
                break;
            }
            if *cand_id != item_id {
                item.insert("isReconnection".to_owned(), Value::Bool(true));
                break;
            }
        }
    }
}

/// Enriches history items (in batches of 500) with up to 200 latest telemetry
/// events per playback, resolved `audioBitrateKbps`, `versionName`, and `mediaSubtitle`.
pub async fn enrich_history(
    db: &Database,
    access: &SqlFilterClause,
    items: &mut [Map<String, Value>],
) -> Result<(), sqlx::Error> {
    if items.is_empty() {
        return Ok(());
    }
    for chunk in items.chunks_mut(500) {
        enrich_history_batch(db, access, chunk).await?;
    }
    Ok(())
}

async fn enrich_history_batch(
    db: &Database,
    access: &SqlFilterClause,
    items: &mut [Map<String, Value>],
) -> Result<(), sqlx::Error> {
    let mut queries = Vec::with_capacity(items.len());
    let mut ids = Vec::with_capacity(items.len());
    let mut idx_by_id: HashMap<String, usize> = HashMap::with_capacity(items.len());

    for (idx, item) in items.iter_mut().enumerate() {
        queries.push(
            r#"SELECT * FROM (SELECT t."playbackId",t."eventType",t."positionMs",CAST(t."createdAt" AS TEXT) AS "createdAt",t."metadata" FROM "TelemetryEvent" t JOIN "PlaybackHistory" p ON p."id"=t."playbackId" AND p."serverId"=t."serverId" WHERE t."playbackId"=? ORDER BY t."createdAt" DESC,t."id" DESC LIMIT 200) event_page"#,
        );
        let id = map_str(item, "id");
        ids.push(id.clone());
        idx_by_id.insert(id, idx);
        item.insert("telemetryEvents".to_owned(), Value::Array(Vec::new()));
        item.insert("audioBitrateKbps".to_owned(), Value::Null);
    }

    let raw_sql = format!(
        r#"{} ORDER BY "createdAt" DESC"#,
        queries.join(" UNION ALL ")
    );
    let sql = db.bind(&raw_sql);
    let rows: Vec<(String, String, i64, String, Option<String>)> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&sql);
            for id in &ids {
                q = q.bind(id);
            }
            q.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&sql);
            for id in &ids {
                q = q.bind(id);
            }
            q.fetch_all(pool).await?
        }
    };

    for (id, kind, pos, created, raw_meta) in rows {
        let Some(&idx) = idx_by_id.get(&id) else {
            continue;
        };
        let meta_val = raw_meta
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .unwrap_or(Value::Null);

        let item = &mut items[idx];
        if let Some(arr) = item
            .get_mut("telemetryEvents")
            .and_then(Value::as_array_mut)
        {
            arr.push(json!({
                "eventType": kind,
                "positionMs": pos,
                "createdAt": created,
                "metadata": meta_val,
            }));
        }

        if let Some(meta_obj) = meta_val.as_object() {
            if item.get("audioBitrateKbps").is_none_or(Value::is_null)
                && let Some(rate) = recorded_history_audio_bitrate(meta_obj)
            {
                item.insert("audioBitrateKbps".to_owned(), json!(rate));
            }
            if item.get("versionName").is_none_or(Value::is_null) {
                for key in ["versionName", "edition", "mediaSourceName"] {
                    if let Some(name) = meta_obj.get(key).and_then(Value::as_str)
                        && !name.trim().is_empty()
                    {
                        item.insert("versionName".to_owned(), Value::String(name.to_owned()));
                        break;
                    }
                }
            }
        }
    }

    for item in items.iter_mut() {
        let server_id = map_str(item, "serverId");
        let kind = map_str(item, "type");
        let parent_id = map_str(item, "parentId");
        let artist = map_str(item, "artist");
        let subtitle =
            profile_media_subtitle(db, access, &server_id, &kind, &parent_id, &artist).await;
        item.insert("mediaSubtitle".to_owned(), Value::String(subtitle));

        if item.get("audioBitrateKbps").is_none_or(Value::is_null)
            && let Some(rate) = item.get("bitrate").and_then(Value::as_f64)
            && rate > 0.0
            && matches!(
                kind.as_str(),
                "Audio" | "Track" | "MusicTrack" | "MusicAlbum" | "AudioBook"
            )
        {
            item.insert("audioBitrateKbps".to_owned(), json!(rate));
        }
    }

    Ok(())
}

/// Extracts an explicit positive audio bitrate (in kbps) from a telemetry
/// event's JSON metadata, ignoring unqualified video/combined `bitrate` fields.
pub fn recorded_history_audio_bitrate(metadata: &Map<String, Value>) -> Option<f64> {
    let positive = |val: Option<&Value>| -> Option<f64> {
        let rate = val?.as_f64()?;
        (rate > 0.0 && rate.is_finite()).then_some(rate)
    };
    if let Some(rate) = positive(metadata.get("audioBitrateKbps")) {
        return Some(rate);
    }
    if let Some(mut rate) = positive(metadata.get("audioBitrate")) {
        if rate >= 10_000.0 {
            rate /= 1000.0;
        }
        return Some(rate);
    }
    if let Some(stream) = metadata.get("audioStream").and_then(Value::as_object) {
        for key in ["BitRate", "bitRate", "bitrate"] {
            if let Some(rate) = positive(stream.get(key)) {
                return Some(rate / 1000.0);
            }
        }
    }
    None
}

/// Resolves the display subtitle (series/season or artist/album) for a playback item.
pub async fn profile_media_subtitle(
    db: &Database,
    access: &SqlFilterClause,
    server_id: &str,
    kind: &str,
    parent_id: &str,
    artist: &str,
) -> String {
    let (mut parent_title, mut parent_parent, mut parent_artist) =
        (String::new(), String::new(), String::new());

    if !parent_id.is_empty() {
        let raw_sql = format!(
            r#"SELECT COALESCE(m."title",''), COALESCE(m."parentId",''), COALESCE(m."artist",'') FROM "Media" m WHERE m."serverId"=? AND m."jellyfinMediaId"=? AND ({}) LIMIT 1"#,
            access.clause
        );
        let sql = db.bind(&raw_sql);
        let row: Option<(String, String, String)> = match db {
            Database::Sqlite(pool) => {
                let mut q = sqlx::query_as(&sql).bind(server_id).bind(parent_id);
                for arg in &access.args {
                    q = q.bind(arg);
                }
                q.fetch_optional(pool).await.ok().flatten()
            }
            Database::Postgres(pool) => {
                let mut q = sqlx::query_as(&sql).bind(server_id).bind(parent_id);
                for arg in &access.args {
                    q = q.bind(arg);
                }
                q.fetch_optional(pool).await.ok().flatten()
            }
        };
        if let Some((pt, pp, pa)) = row {
            parent_title = pt;
            parent_parent = pp;
            parent_artist = pa;
        }
    }

    if kind == "Episode" {
        let mut grandparent = String::new();
        if !parent_parent.is_empty() {
            let raw_sql = format!(
                r#"SELECT COALESCE(m."title",'') FROM "Media" m WHERE m."serverId"=? AND m."jellyfinMediaId"=? AND ({}) LIMIT 1"#,
                access.clause
            );
            let sql = db.bind(&raw_sql);
            let gp: Option<String> = match db {
                Database::Sqlite(pool) => {
                    let mut q = sqlx::query_scalar(&sql)
                        .bind(server_id)
                        .bind(&parent_parent);
                    for arg in &access.args {
                        q = q.bind(arg);
                    }
                    q.fetch_optional(pool).await.ok().flatten()
                }
                Database::Postgres(pool) => {
                    let mut q = sqlx::query_scalar(&sql)
                        .bind(server_id)
                        .bind(&parent_parent);
                    for arg in &access.args {
                        q = q.bind(arg);
                    }
                    q.fetch_optional(pool).await.ok().flatten()
                }
            };
            if let Some(title) = gp {
                grandparent = title;
            }
        }
        return match (grandparent.is_empty(), parent_title.is_empty()) {
            (false, false) => format!("{grandparent} — {parent_title}"),
            (false, true) => grandparent,
            (true, _) => parent_title,
        };
    }

    if matches!(kind, "Audio" | "Track") {
        let resolved_artist = if artist.is_empty() {
            parent_artist.as_str()
        } else {
            artist
        };
        let mut parts = Vec::new();
        if !resolved_artist.is_empty() {
            parts.push(resolved_artist);
        }
        if !parent_title.is_empty() {
            parts.push(parent_title.as_str());
        }
        return parts.join(" — ");
    }

    parent_title
}

async fn fetch_first_countries(
    db: &Database,
    users: &[String],
) -> Result<HashMap<String, DateTime<Utc>>, sqlx::Error> {
    let mut first_countries = HashMap::new();
    if users.is_empty() {
        return Ok(first_countries);
    }
    let marks = vec!["?"; users.len()].join(",");
    let sql = db.bind(&format!(
        r#"SELECT "userId", "country", CAST(MIN("startedAt") AS TEXT) FROM "PlaybackHistory" WHERE "userId" IN ({marks}) AND "country" IS NOT NULL AND "country"<>'Unknown' GROUP BY "userId","country""#
    ));
    let rows: Vec<(String, String, String)> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&sql);
            for u in users {
                q = q.bind(u);
            }
            q.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&sql);
            for u in users {
                q = q.bind(u);
            }
            q.fetch_all(pool).await?
        }
    };
    for (user, country, first_str) in rows {
        if let Ok(dt) = parse_time(&first_str) {
            first_countries.insert(format!("{user}:{country}"), dt);
        }
    }
    Ok(first_countries)
}

async fn fetch_hot_ips(
    db: &Database,
    ips: &[String],
    window: i64,
    threshold: i64,
) -> Result<HashMap<String, i64>, sqlx::Error> {
    let mut hot_ips = HashMap::new();
    if ips.is_empty() {
        return Ok(hot_ips);
    }
    let marks = vec!["?"; ips.len()].join(",");
    let since = Utc::now() - Duration::minutes(window);
    let date_cmp = if db.is_postgres() {
        r#""startedAt">=?"#
    } else {
        r#"datetime("startedAt")>=datetime(?)"#
    };
    let sql = db.bind(&format!(
        r#"SELECT "ipAddress", COUNT(*) FROM "PlaybackHistory" WHERE "ipAddress" IN ({marks}) AND {date_cmp} GROUP BY "ipAddress""#
    ));
    let rows: Vec<(String, i64)> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&sql);
            for ip in ips {
                q = q.bind(ip);
            }
            q.bind(format_utc(since)).fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&sql);
            for ip in ips {
                q = q.bind(ip);
            }
            q.bind(since).fetch_all(pool).await?
        }
    };
    for (ip, cnt) in rows {
        if cnt >= threshold {
            hot_ips.insert(ip, cnt);
        }
    }
    Ok(hot_ips)
}

async fn history_alerts(
    db: &Database,
    items: &mut [Map<String, Value>],
) -> Result<(i64, Vec<Value>), sqlx::Error> {
    let (threshold, window, grace) = load_alert_thresholds(db).await;

    let mut users = Vec::new();
    let mut ips = Vec::new();
    let mut seen_users = HashSet::new();
    let mut seen_ips = HashSet::new();

    for item in items.iter() {
        let user = map_str(item, "userId");
        if !user.is_empty() && seen_users.insert(user.clone()) {
            users.push(user);
        }
        let ip = map_str(item, "ipAddress");
        if is_public_alert_ip(&ip) && seen_ips.insert(ip.clone()) {
            ips.push(ip);
        }
    }

    let first_countries = fetch_first_countries(db, &users).await?;
    let hot_ips = fetch_hot_ips(db, &ips, window, threshold).await?;

    let mut new_country_count = 0_i64;
    let grace_dur = Duration::minutes(grace);
    for item in items.iter_mut() {
        let mut flags: Vec<Value> = Vec::new();
        let user = map_str(item, "userId");
        let country = map_str(item, "country");
        let started_str = map_str(item, "startedAt");
        if let (Some(&first_seen), Ok(started)) = (
            first_countries.get(&format!("{user}:{country}")),
            parse_time(&started_str),
        ) && (started - first_seen).abs() <= grace_dur
        {
            flags.push(Value::String("new_country".to_owned()));
            new_country_count += 1;
        }
        let ip = map_str(item, "ipAddress");
        if hot_ips.get(&ip).copied().unwrap_or(0) >= threshold {
            flags.push(Value::String("ip_burst".to_owned()));
        }
        item.insert("anomalyFlags".to_owned(), Value::Array(flags));
    }

    let mut top: Vec<(String, i64)> = hot_ips.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top.truncate(3);
    let top_values = top
        .into_iter()
        .map(|(ip, attempts)| json!({ "ipAddress": ip, "attempts": attempts }))
        .collect();

    Ok((new_country_count, top_values))
}

async fn load_alert_thresholds(db: &Database) -> (i64, i64, i64) {
    let (mut threshold, mut window, mut grace) = (50_i64, 1440_i64, 5_i64);
    let sql =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<String> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_scalar(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let Some(raw_str) = raw else {
        return (threshold, window, grace);
    };
    let Ok(Value::Object(stored)) = serde_json::from_str::<Value>(&raw_str) else {
        return (threshold, window, grace);
    };
    let source = stored
        .get("smartSecurityThresholds")
        .and_then(Value::as_object)
        .unwrap_or(&stored);
    for (key, value) in source {
        let Some(n) = value.as_f64() else {
            continue;
        };
        if n < 1.0 {
            continue;
        }
        #[allow(clippy::cast_possible_truncation)]
        let int_val = n as i64;
        match key.as_str() {
            "ipAttemptThreshold" => threshold = int_val,
            "ipWindowMinutes" => window = int_val,
            "newCountryGraceMinutes" => grace = int_val,
            _ => {}
        }
    }
    (threshold, window, grace)
}

fn is_public_alert_ip(raw: &str) -> bool {
    let Ok(parsed) = raw.parse::<IpAddr>() else {
        return false;
    };
    let normalized = match parsed {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        IpAddr::V4(v4) => IpAddr::V4(v4),
    };
    match normalized {
        IpAddr::V4(v4) => {
            !v4.is_private() && !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified()
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            let unique_local = (first & 0xfe00) == 0xfc00;
            let link_local = (first & 0xffc0) == 0xfe80;
            !unique_local && !v6.is_loopback() && !link_local && !v6.is_unspecified()
        }
    }
}

type ActiveStreamAudioRow = (String, String, String, Option<i64>, String);

fn resolve_export_audio(
    item: &Map<String, Value>,
    live: Option<&(Option<i64>, String)>,
) -> (Value, Value) {
    let mut rate = item.get("audioBitrateKbps").cloned().unwrap_or(Value::Null);
    let kind = map_str(item, "type");
    if rate.is_null()
        && matches!(
            kind.as_str(),
            "Audio" | "Track" | "MusicTrack" | "MusicAlbum" | "AudioBook"
        )
        && let Some((Some(n), _)) = live
        && *n > 0
    {
        #[allow(clippy::cast_precision_loss)]
        let mut val = *n as f64;
        if val >= 10_000.0 {
            val /= 1000.0;
        }
        rate = json!(val);
    }

    let mut codec = map_str(item, "audioCodec");
    if codec.is_empty()
        && let Some((_, live_codec)) = live
    {
        codec.clone_from(live_codec);
    }
    let codec_val = if codec.is_empty() {
        Value::Null
    } else {
        Value::String(codec)
    };
    (rate, codec_val)
}

fn build_export_row(
    item: &Map<String, Value>,
    active: &HashMap<String, (Option<i64>, String)>,
) -> Map<String, Value> {
    let key = format!(
        "{}\0{}\0{}",
        map_str(item, "serverId"),
        map_str(item, "userId"),
        map_str(item, "mediaId")
    );
    let (rate, codec_val) = resolve_export_audio(item, active.get(&key));
    let get_or_null = |k: &str| item.get(k).cloned().unwrap_or(Value::Null);
    let fallback_str = |k: &str, def: &str| {
        Value::String(first_non_empty(&[
            item.get(k).and_then(Value::as_str),
            Some(def),
        ]))
    };

    let mut row = Map::new();
    row.insert("id".to_owned(), get_or_null("id"));
    row.insert("startedAt".to_owned(), get_or_null("startedAt"));
    row.insert("user".to_owned(), fallback_str("username", "Unknown"));
    row.insert("mediaTitle".to_owned(), fallback_str("title", "Unknown"));
    row.insert("mediaType".to_owned(), fallback_str("type", "Unknown"));
    row.insert(
        "clientName".to_owned(),
        Value::String(map_str(item, "clientName")),
    );
    row.insert(
        "deviceName".to_owned(),
        Value::String(map_str(item, "deviceName")),
    );
    row.insert(
        "ipAddress".to_owned(),
        Value::String(map_str(item, "ipAddress")),
    );
    row.insert(
        "country".to_owned(),
        Value::String(map_str(item, "country")),
    );
    row.insert(
        "playMethod".to_owned(),
        fallback_str("playMethod", "DirectPlay"),
    );
    row.insert(
        "eventSource".to_owned(),
        fallback_str("eventSource", "playback"),
    );
    row.insert(
        "durationWatchedSeconds".to_owned(),
        get_or_null("durationWatched"),
    );
    row.insert(
        "resolution".to_owned(),
        Value::String(map_str(item, "resolution")),
    );
    row.insert("audioBitrateKbps".to_owned(), rate);
    row.insert("audioCodec".to_owned(), codec_val);
    row.insert("audioLanguage".to_owned(), get_or_null("audioLanguage"));
    row.insert("subtitleCodec".to_owned(), get_or_null("subtitleCodec"));
    row
}

async fn write_history_export(
    db: &Database,
    query: &HashMap<String, String>,
    items: &[Map<String, Value>],
) -> Response {
    let active_sql = r#"SELECT "serverId", "userId", "mediaId", CAST("bitrate" AS BIGINT), COALESCE("audioCodec",'') FROM "ActiveStream" ORDER BY "lastPingAt" ASC"#;
    let active_rows: Result<Vec<ActiveStreamAudioRow>, sqlx::Error> = match db {
        Database::Sqlite(pool) => sqlx::query_as(active_sql).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(active_sql).fetch_all(pool).await,
    };
    let Ok(active_rows) = active_rows else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible d’exporter l’historique.",
        );
    };

    let mut active: HashMap<String, (Option<i64>, String)> = HashMap::new();
    for (server, user, media, rate, codec) in active_rows {
        active.insert(format!("{server}\0{user}\0{media}"), (rate, codec));
    }

    let exported: Vec<Map<String, Value>> = items
        .iter()
        .map(|item| build_export_row(item, &active))
        .collect();

    if query.get("format").map(String::as_str) == Some("json") {
        let mut resp = json_response(
            StatusCode::OK,
            &Value::Array(exported.into_iter().map(Value::Object).collect()),
        );
        resp.headers_mut().insert(
            CONTENT_DISPOSITION,
            HeaderValue::from_static(r#"attachment; filename="jellytrack_logs_export.json""#),
        );
        return resp;
    }

    let csv_body = render_history_csv(&exported);
    let mut resp = (StatusCode::OK, csv_body).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    resp.headers_mut().insert(
        CONTENT_DISPOSITION,
        HeaderValue::from_static(r#"attachment; filename="jellytrack_logs_export.csv""#),
    );
    resp
}

fn render_history_csv(exported: &[Map<String, Value>]) -> String {
    const HEADERS: [&str; 17] = [
        "Id",
        "Date",
        "User",
        "Media Title",
        "Media Type",
        "Client",
        "Device",
        "IP Address",
        "Country",
        "Play Method",
        "Event Source",
        "Duration (s)",
        "Resolution",
        "Audio Bitrate (kbps)",
        "Audio Codec",
        "Audio Language",
        "Subtitle Codec",
    ];
    const KEYS: [&str; 17] = [
        "id",
        "startedAt",
        "user",
        "mediaTitle",
        "mediaType",
        "clientName",
        "deviceName",
        "ipAddress",
        "country",
        "playMethod",
        "eventSource",
        "durationWatchedSeconds",
        "resolution",
        "audioBitrateKbps",
        "audioCodec",
        "audioLanguage",
        "subtitleCodec",
    ];

    let mut out = String::new();
    push_csv_row(&mut out, HEADERS.iter().copied());

    for item in exported {
        let fields: Vec<String> = KEYS
            .iter()
            .map(|key| {
                let Some(val) = item.get(*key).filter(|v| !v.is_null()) else {
                    return String::new();
                };
                let raw = match val {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => format_csv_number(n),
                    other => other.to_string(),
                };
                let trimmed = raw.trim_start_matches([' ', '\t', '\r', '\n']);
                if trimmed.starts_with(['=', '+', '@', '-']) {
                    format!("'{raw}")
                } else {
                    raw
                }
            })
            .collect();
        push_csv_row(&mut out, fields.iter().map(String::as_str));
    }
    out
}

fn format_csv_number(num: &serde_json::Number) -> String {
    if let Some(i) = num.as_i64() {
        return i.to_string();
    }
    if let Some(f) = num.as_f64()
        && f.fract() == 0.0
    {
        #[allow(clippy::cast_possible_truncation)]
        return (f as i64).to_string();
    }
    num.to_string()
}

fn push_csv_row<'a>(out: &mut String, fields: impl IntoIterator<Item = &'a str>) {
    for (idx, field) in fields.into_iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        if field.contains([',', '"', '\n', '\r']) {
            out.push('"');
            for ch in field.chars() {
                if ch == '"' {
                    out.push('"');
                }
                out.push(ch);
            }
            out.push('"');
        } else {
            out.push_str(field);
        }
    }
    out.push('\n');
}

fn map_str(map: &Map<String, Value>, key: &str) -> String {
    map.get(key)
        .and_then(Value::as_str)
        .map_or_default(str::to_owned)
}

async fn query_hist_count(
    db: &Database,
    sql: &str,
    params: &[HistParam],
) -> Result<i64, sqlx::Error> {
    match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_scalar(sql);
            for p in params {
                q = match p {
                    HistParam::Text(s) => q.bind(s),
                    HistParam::Int(i) => q.bind(*i),
                    HistParam::Timestamp(dt) => q.bind(format_utc(*dt)),
                };
            }
            q.fetch_one(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_scalar(sql);
            for p in params {
                q = match p {
                    HistParam::Text(s) => q.bind(s),
                    HistParam::Int(i) => q.bind(*i),
                    HistParam::Timestamp(dt) => q.bind(*dt),
                };
            }
            q.fetch_one(pool).await
        }
    }
}

async fn fetch_history_page(
    db: &Database,
    sql: &str,
    params: &[HistParam],
) -> Result<Vec<Map<String, Value>>, sqlx::Error> {
    match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query(sql);
            for p in params {
                q = match p {
                    HistParam::Text(s) => q.bind(s),
                    HistParam::Int(i) => q.bind(*i),
                    HistParam::Timestamp(dt) => q.bind(format_utc(*dt)),
                };
            }
            let rows = q.fetch_all(pool).await?;
            rows.iter().map(scan_history_row_sqlite).collect()
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query(sql);
            for p in params {
                q = match p {
                    HistParam::Text(s) => q.bind(s),
                    HistParam::Int(i) => q.bind(*i),
                    HistParam::Timestamp(dt) => q.bind(*dt),
                };
            }
            let rows = q.fetch_all(pool).await?;
            rows.iter().map(scan_history_row_postgres).collect()
        }
    }
}

struct RawHistoryItem {
    id: String,
    started: String,
    ended: Option<String>,
    duration: i64,
    method: String,
    user: Option<String>,
    title: String,
    kind: String,
    library: Option<String>,
    mid: String,
    uid: String,
    jid: Option<String>,
    sid: String,
    client: Option<String>,
    device: Option<String>,
    ip: Option<String>,
    country: Option<String>,
    city: Option<String>,
    acodec: Option<String>,
    alang: Option<String>,
    scodec: Option<String>,
    slang: Option<String>,
    bitrate: Option<i64>,
    pauses: i32,
    audio_changes: i32,
    subtitle_changes: i32,
    seeks: i32,
    rewatches: i32,
    speed_changes: i32,
    source: String,
    resolution: Option<String>,
    media_duration: i64,
    parent: Option<String>,
    artist: Option<String>,
    active: bool,
}

fn raw_history_to_map(item: RawHistoryItem) -> Map<String, Value> {
    let bitrate_val = match item.bitrate {
        Some(b) if b > 0 => {
            #[allow(clippy::cast_precision_loss)]
            let mut v = b as f64;
            if v >= 10_000.0 {
                v /= 1000.0;
            }
            json!(v)
        }
        _ => Value::Null,
    };

    let opt_str = |v: Option<String>| v.map_or(Value::Null, Value::String);

    let mut map = Map::new();
    map.insert("id".to_owned(), Value::String(item.id));
    map.insert("mediaId".to_owned(), Value::String(item.mid));
    map.insert("userId".to_owned(), Value::String(item.uid));
    map.insert("serverId".to_owned(), Value::String(item.sid));
    map.insert("jellyfinMediaId".to_owned(), opt_str(item.jid));
    map.insert("startedAt".to_owned(), Value::String(item.started));
    map.insert("endedAt".to_owned(), opt_str(item.ended));
    map.insert(
        "durationMs".to_owned(),
        Value::Number((item.duration * 1000).into()),
    );
    map.insert(
        "durationWatched".to_owned(),
        Value::Number(item.duration.into()),
    );
    map.insert(
        "mediaDurationMs".to_owned(),
        Value::Number(item.media_duration.into()),
    );
    map.insert("playMethod".to_owned(), Value::String(item.method));
    map.insert("username".to_owned(), opt_str(item.user));
    map.insert("title".to_owned(), Value::String(item.title));
    map.insert("type".to_owned(), Value::String(item.kind));
    map.insert("library".to_owned(), opt_str(item.library));
    map.insert("clientName".to_owned(), opt_str(item.client));
    map.insert("deviceName".to_owned(), opt_str(item.device));
    map.insert("ipAddress".to_owned(), opt_str(item.ip));
    map.insert("country".to_owned(), opt_str(item.country));
    map.insert("city".to_owned(), opt_str(item.city));
    map.insert("audioCodec".to_owned(), opt_str(item.acodec));
    map.insert("audioLanguage".to_owned(), opt_str(item.alang));
    map.insert("subtitleCodec".to_owned(), opt_str(item.scodec));
    map.insert("subtitleLanguage".to_owned(), opt_str(item.slang));
    map.insert("bitrate".to_owned(), bitrate_val);
    map.insert("pauseCount".to_owned(), Value::Number(item.pauses.into()));
    map.insert(
        "audioChanges".to_owned(),
        Value::Number(item.audio_changes.into()),
    );
    map.insert(
        "subtitleChanges".to_owned(),
        Value::Number(item.subtitle_changes.into()),
    );
    map.insert("seekCount".to_owned(), Value::Number(item.seeks.into()));
    map.insert(
        "rewatchCount".to_owned(),
        Value::Number(item.rewatches.into()),
    );
    map.insert(
        "speedChangeCount".to_owned(),
        Value::Number(item.speed_changes.into()),
    );
    map.insert("eventSource".to_owned(), Value::String(item.source));
    map.insert("resolution".to_owned(), opt_str(item.resolution));
    map.insert("parentId".to_owned(), opt_str(item.parent));
    map.insert("artist".to_owned(), opt_str(item.artist));
    map.insert("isActuallyActive".to_owned(), Value::Bool(item.active));
    map
}

fn scan_history_row_sqlite(r: &sqlx::sqlite::SqliteRow) -> Result<Map<String, Value>, sqlx::Error> {
    Ok(raw_history_to_map(RawHistoryItem {
        id: r.try_get(0)?,
        started: r.try_get(1)?,
        ended: r.try_get(2)?,
        duration: r.try_get(3)?,
        method: r.try_get(4)?,
        user: r.try_get(5)?,
        title: r.try_get(6)?,
        kind: r.try_get(7)?,
        library: r.try_get(8)?,
        mid: r.try_get(9)?,
        uid: r.try_get(10)?,
        jid: r.try_get(11)?,
        sid: r.try_get(12)?,
        client: r.try_get(13)?,
        device: r.try_get(14)?,
        ip: r.try_get(15)?,
        country: r.try_get(16)?,
        city: r.try_get(17)?,
        acodec: r.try_get(18)?,
        alang: r.try_get(19)?,
        scodec: r.try_get(20)?,
        slang: r.try_get(21)?,
        bitrate: r.try_get(22)?,
        pauses: r.try_get(23)?,
        audio_changes: r.try_get(24)?,
        subtitle_changes: r.try_get(25)?,
        seeks: r.try_get(26)?,
        rewatches: r.try_get(27)?,
        speed_changes: r.try_get(28)?,
        source: r.try_get(29)?,
        resolution: r.try_get(30)?,
        media_duration: r.try_get(31)?,
        parent: r.try_get(32)?,
        artist: r.try_get(33)?,
        active: r.try_get(34)?,
    }))
}

fn scan_history_row_postgres(r: &sqlx::postgres::PgRow) -> Result<Map<String, Value>, sqlx::Error> {
    Ok(raw_history_to_map(RawHistoryItem {
        id: r.try_get(0)?,
        started: r.try_get(1)?,
        ended: r.try_get(2)?,
        duration: r.try_get(3)?,
        method: r.try_get(4)?,
        user: r.try_get(5)?,
        title: r.try_get(6)?,
        kind: r.try_get(7)?,
        library: r.try_get(8)?,
        mid: r.try_get(9)?,
        uid: r.try_get(10)?,
        jid: r.try_get(11)?,
        sid: r.try_get(12)?,
        client: r.try_get(13)?,
        device: r.try_get(14)?,
        ip: r.try_get(15)?,
        country: r.try_get(16)?,
        city: r.try_get(17)?,
        acodec: r.try_get(18)?,
        alang: r.try_get(19)?,
        scodec: r.try_get(20)?,
        slang: r.try_get(21)?,
        bitrate: r.try_get(22)?,
        pauses: r.try_get(23)?,
        audio_changes: r.try_get(24)?,
        subtitle_changes: r.try_get(25)?,
        seeks: r.try_get(26)?,
        rewatches: r.try_get(27)?,
        speed_changes: r.try_get(28)?,
        source: r.try_get(29)?,
        resolution: r.try_get(30)?,
        media_duration: r.try_get(31)?,
        parent: r.try_get(32)?,
        artist: r.try_get(33)?,
        active: r.try_get(34)?,
    }))
}
