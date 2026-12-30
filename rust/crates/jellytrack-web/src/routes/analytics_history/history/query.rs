//! History filter parsing, SQL WHERE clause construction, and chart drilldown helpers.

use std::collections::HashMap;
use std::fmt::Write as _;

use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::{NaiveDate, Utc};
use jellytrack_auth::{Principal, resolve_account};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::Database;
use jellytrack_db::media::library_name_sql;
use jellytrack_stats::{
    SqlParam, completion_filter_clause, configured_timezone, load_completion_rules,
    local_hour_expr, local_midnight, period_start, zapping_clause,
};

use crate::filters::get_server_scope;
use crate::library_access::{SqlFilterClause, library_access_clause_fresh};
use crate::responses::{bounded_int, excluded_libraries_clause, first_non_empty, json_error, page};
use crate::state::AppState;

pub(super) struct HistoryQueryParts {
    pub(super) clauses: Vec<String>,
    pub(super) params: Vec<SqlParam>,
    pub(super) limit: i64,
    pub(super) offset: i64,
    pub(super) days: i64,
    pub(super) needs_user_join_for_count: bool,
    pub(super) order_clause: String,
    pub(super) access: SqlFilterClause,
}

pub(super) async fn build_history_query(
    state: &AppState,
    principal: &Principal,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    export: bool,
) -> Result<HistoryQueryParts, Response> {
    let driver = state.driver();
    let (limit, offset) = page(query);
    let days = bounded_int(query.get("days").map(String::as_str), 30, 1, 3650);

    let (excl_res, access) = tokio::join!(
        history_excluded_libraries(&state.db),
        library_access_clause_fresh(state, Some(principal), "m"),
    );
    let (exclusion_clause, excl_args) = excl_res.map_err(|_| {
        json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger l’historique.",
        )
    })?;
    let mut clauses = vec![exclusion_clause, access.clause.clone()];
    let mut params: Vec<SqlParam> = excl_args.into_iter().map(SqlParam::Text).collect();
    params.extend(access.args.iter().cloned().map(SqlParam::Text));

    if query.get("hideZapped").map(String::as_str) != Some("false") {
        clauses.push(zapping_clause("p"));
    }

    append_period_filters(query, export, days, &mut clauses, &mut params)?;

    if !principal.is_admin() {
        let identity = resolve_account(&state.db, principal).await.map_err(|_| {
            json_error(
                StatusCode::FORBIDDEN,
                "Identité utilisateur ambiguë ou introuvable. Reconnectez-vous.",
            )
        })?;
        clauses.push(r#"p."userId" = ? AND p."serverId" = ?"#.to_owned());
        params.push(SqlParam::Text(identity.id));
        params.push(SqlParam::Text(identity.server_id));
    }

    let needs_user_join_for_count = append_text_filters(query, &mut clauses, &mut params);
    append_media_and_playback_filters(driver, headers, query, &mut clauses, &mut params)?;
    if let Some(completion) = query.get("completion").filter(|s| !s.is_empty()) {
        let rules = load_completion_rules(&state.db).await.map_err(|_| {
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de charger l’historique.",
            )
        })?;
        let hide_zapped = query.get("hideZapped").map(String::as_str) != Some("false");
        let clause = completion_filter_clause("p", "m", completion, &rules, hide_zapped)
            .map_err(|_| json_error(StatusCode::BAD_REQUEST, "Complétion invalide."))?;
        clauses.push(clause);
    }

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
        needs_user_join_for_count,
        order_clause,
        access,
    })
}

/// Appends the window of the last `days`, the same as on the dashboard, and the explicit date bounds.
fn append_period_filters(
    query: &HashMap<String, String>,
    export: bool,
    days: i64,
    clauses: &mut Vec<String>,
    params: &mut Vec<SqlParam>,
) -> Result<(), Response> {
    let days_param = query.get("days").map(String::as_str);
    if days_param != Some("all") && (!export || query.contains_key("days")) {
        clauses.push(r#"p."startedAt" >= ?"#.to_owned());
        let now = Utc::now().with_timezone(&configured_timezone());
        let start = i32::try_from(days)
            .ok()
            .and_then(|days| period_start(days, now))
            .ok_or_else(|| json_error(StatusCode::BAD_REQUEST, "Période invalide."))?;
        params.push(SqlParam::Timestamp(start.to_utc()));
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
            let dt = local_midnight(configured_timezone(), date)
                .map_err(|_| json_error(StatusCode::BAD_REQUEST, "Date invalide."))?;
            clauses.push(format!(r#"p."startedAt" {op} ?"#));
            params.push(SqlParam::Timestamp(dt.to_utc()));
        }
    }
    Ok(())
}

/// Appends the user and free-text filters; returns `true` when they read `"User"`.
fn append_text_filters(
    query: &HashMap<String, String>,
    clauses: &mut Vec<String>,
    params: &mut Vec<SqlParam>,
) -> bool {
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
            params.push(SqlParam::Text(id.to_owned()));
            params.push(SqlParam::Text(id.to_owned()));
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
            params.push(SqlParam::Text(pattern.clone()));
        }
    }
    !user_filter.is_empty() || !search_text.is_empty()
}

fn append_media_type_filter(
    query: &HashMap<String, String>,
    clauses: &mut Vec<String>,
    params: &mut Vec<SqlParam>,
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
                params.push(SqlParam::Text(p.to_owned()));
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
            params.push(SqlParam::Text(kind.clone()));
        }
    }
}

fn append_media_and_playback_filters(
    driver: DatabaseDriver,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    clauses: &mut Vec<String>,
    params: &mut Vec<SqlParam>,
) -> Result<(), Response> {
    append_media_type_filter(query, clauses, params);

    if let Some(method) = query.get("playMethod").filter(|s| !s.is_empty()) {
        clauses.push(r#"p."playMethod"=?"#.to_owned());
        params.push(SqlParam::Text(method.clone()));
    }
    if let Some(client) = query.get("client").filter(|s| !s.is_empty()) {
        clauses.push(r#"LOWER(p."clientName") LIKE LOWER(?)"#.to_owned());
        params.push(SqlParam::Text(format!("%{client}%")));
    }
    if let Some(device) = query.get("device").filter(|s| !s.is_empty()) {
        clauses.push(r#"p."deviceName"=?"#.to_owned());
        params.push(SqlParam::Text(device.clone()));
    }
    if let Some(library) = query.get("library").filter(|s| !s.is_empty()) {
        clauses.push(format!("{}=?", library_name_sql("m", driver)));
        params.push(SqlParam::Text(library.clone()));
    }
    if let Some(category) = query.get("libraryCategory").filter(|s| !s.is_empty()) {
        let (marks, cat_args) = history_library_category(category);
        clauses.push(format!(
            r#"LOWER(REPLACE(REPLACE(REPLACE(COALESCE(NULLIF(m."collectionType",''),NULLIF(m."libraryName",''),m."type"),' ',''),'_',''),'-','')) IN ({marks})"#
        ));
        params.extend(cat_args.into_iter().map(SqlParam::Text));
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
                    params.push(SqlParam::Text(p.to_owned()));
                }
            }
        }
    }

    if let Some(resolution) = query.get("resolution").filter(|s| !s.is_empty()) {
        clauses.push(r#"LOWER(m."resolution") LIKE LOWER(?)"#.to_owned());
        params.push(SqlParam::Text(format!("%{resolution}%")));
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
                params.extend(vals.into_iter().map(SqlParam::Text));
            }
        }
    }

    if let Some(raw_hour) = query.get("hour").filter(|s| !s.is_empty()) {
        let hour = raw_hour
            .parse::<i64>()
            .ok()
            .filter(|h| (0..=23).contains(h))
            .ok_or_else(|| json_error(StatusCode::BAD_REQUEST, "Heure invalide."))?;
        let now = Utc::now().with_timezone(&configured_timezone());
        let local_hour = local_hour_expr(driver, r#"p."startedAt""#, now);
        clauses.push(format!("{local_hour} = ?"));
        params.push(SqlParam::Int(hour));
    }

    let servers = get_server_scope(headers, query);
    if !servers.is_empty() {
        let marks = vec!["?"; servers.len()].join(",");
        clauses.push(format!(r#"p."serverId" IN ({marks})"#));
        for sid in servers {
            params.push(SqlParam::Text(sid));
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
