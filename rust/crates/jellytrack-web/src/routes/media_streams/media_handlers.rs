//! Media listing, detail, live metadata enrichment, server options, and global search handlers.
//!
//! Mirrors Go's `internal/api/media_handlers.go` and the list/detail/metadata parts of
//! `internal/api/media_recovery.go`.

use std::collections::HashSet;
use std::time::Duration;

use axum::Extension;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::Principal;
use jellytrack_core::security::validate_safe_server_url;
use jellytrack_db::{Database, bind_query, contains_fold, contains_pattern, list_text};
use serde_json::{Map, Value, json};

use crate::filters::get_server_scope;
use crate::library_access::library_access_clause;
use crate::responses::{
    bounded_int, excluded_libraries_clause, first_non_empty, json_error, json_response, page,
    query_map,
};
use crate::routes::media_streams::media_base::{
    RECOVERED_ITEM_SELECT, RECOVERED_QUALITY_RANK, media_availability, recovered_media_base,
    recovered_media_detail_base, recovered_media_filters,
};
use crate::routes::media_streams::media_metrics::{
    recovered_detail_metrics, recovered_media_behavior,
};
use crate::routes::media_streams::proxy::{build_safe_http_client, read_bounded_bytes};
use crate::routes::media_streams::sql_rows::{
    SqlArg, media_number, media_string, query_json_rows, query_scalar_i64,
};
use crate::state::AppState;

const LIVE_METADATA_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_LIVE_METADATA_BYTES: usize = 2 << 20;

/// `GET /api/media/server-options`
pub async fn media_server_options(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let sql = r#"SELECT "id","name","isActive" FROM "Server" WHERE "isActive"=TRUE OR NOT EXISTS(SELECT 1 FROM "Server" WHERE "isActive"=TRUE) ORDER BY "name","id""#;
    let Ok(options) = query_json_rows(&state.db, sql, &[]).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les serveurs.",
        );
    };
    json_response(
        StatusCode::OK,
        &json!({
            "servers": options,
            "selectedServers": get_server_scope(&headers, &query),
        }),
    )
}

/// `GET /api/media`
pub async fn media_list(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let (base, mut args) =
        match recovered_media_base(&state, Some(&principal), &headers, &query).await {
            Ok(res) => res,
            Err(err_resp) => return err_resp,
        };

    let (where_clause, filters) = recovered_media_filters(state.driver(), &query);
    let base_arg_len = args.len();
    args.extend(filters.clone());

    let count_sql = format!("{base}SELECT COUNT(*) FROM catalog m WHERE {where_clause}");
    let Ok(total) = query_scalar_i64(&state.db, &count_sql, &args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les médias.",
        );
    };

    let (limit, mut offset) = page(&query);
    if let Some(p) = query.get("page").filter(|s| !s.is_empty()) {
        offset = (bounded_int(Some(p.as_str()), 1, 1, 1_000_000) - 1) * limit;
    }
    if total > 0 && offset >= total {
        offset = ((total - 1) / limit) * limit;
    }
    if total == 0 {
        offset = 0;
    }

    let sort_by = first_non_empty(&[
        query.get("sortBy").map(String::as_str),
        query.get("sort").map(String::as_str),
    ]);
    let order = sort_order_sql(&sort_by);

    let mut item_base = base.clone();
    let mut item_args = args.clone();
    let resolution_unset = query.get("resolution").is_none_or(String::is_empty);
    if resolution_unset
        && matches!(
            sort_by.as_str(),
            "added" | "new" | "recentlyAdded" | "title" | ""
        )
    {
        item_base = base.replacen(
            r#"SELECT "id","id" FROM catalog UNION"#,
            &format!(
                r#"SELECT "id","id" FROM catalog WHERE "id" IN (SELECT m."id" FROM catalog m WHERE {where_clause} ORDER BY {order} LIMIT ? OFFSET ?) UNION"#
            ),
            1,
        );
        item_base = item_base.replacen(
            r#" GROUP BY p."mediaId"), agg AS"#,
            r#" AND p."mediaId" IN (SELECT "member" FROM family) GROUP BY p."mediaId"), agg AS"#,
            1,
        );

        let catalog_arg_count = if principal.is_admin() {
            base_arg_len
        } else {
            base_arg_len.saturating_sub(2)
        };
        let base_args = &args[..base_arg_len];
        item_args = Vec::with_capacity(args.len() + filters.len() + 4);
        item_args.extend_from_slice(&base_args[..catalog_arg_count]);
        item_args.extend(filters.clone());
        item_args.push(SqlArg::Int(limit));
        item_args.push(SqlArg::Int(offset));
        item_args.extend_from_slice(&base_args[catalog_arg_count..]);
        item_args.extend(filters);
    }

    item_args.push(SqlArg::Int(limit));
    item_args.push(SqlArg::Int(offset));
    let list_sql = format!(
        "{item_base}{RECOVERED_ITEM_SELECT}WHERE {where_clause} ORDER BY {order} LIMIT ? OFFSET ?"
    );
    let Ok(items) = query_json_rows(&state.db, &list_sql, &item_args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les médias.",
        );
    };

    let badges = read_show_library_badges(&state.db).await;
    json_response(
        StatusCode::OK,
        &json!({
            "items": items,
            "total": total,
            "limit": limit,
            "offset": offset,
            "showLibraryMediaBadges": badges,
        }),
    )
}

fn sort_order_sql(sort_by: &str) -> String {
    match sort_by {
        "plays" | "popular" => r#"COALESCE(a."plays",0) DESC,m."title" ASC,m."id" ASC"#.to_owned(),
        "watchTime" | "time" | "watchtime" | "duration" => {
            r#"COALESCE(a."watchTimeMs",0) DESC,m."title" ASC,m."id" ASC"#.to_owned()
        }
        "quality" => {
            r#"CASE WHEN COALESCE(a."plays",0)>0 THEN 1.0*a."directPlays"/a."plays" ELSE 0 END DESC,m."title" ASC,m."id" ASC"#
                .to_owned()
        }
        "runtime" => r#"m."durationMs" DESC,m."title" ASC"#.to_owned(),
        "resolution" => format!(r#"{RECOVERED_QUALITY_RANK} DESC,m."title" ASC,m."id" ASC"#),
        "recent" => r#"a."lastPlayed" DESC,m."title" ASC"#.to_owned(),
        "added" | "new" | "recentlyAdded" => {
            r#"m."dateAdded" DESC,m."createdAt" DESC,m."id" DESC"#.to_owned()
        }
        _ => r#"m."title" ASC,m."id" ASC"#.to_owned(),
    }
}

async fn read_show_library_badges(db: &Database) -> bool {
    let sql = r#"SELECT "resolutionThresholds" FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<Option<String>> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
    };
    raw.flatten()
        .and_then(|s| serde_json::from_str::<Map<String, Value>>(&s).ok())
        .and_then(|cfg| cfg.get("showLibraryMediaBadges").and_then(Value::as_bool))
        .unwrap_or(true)
}

/// `GET /api/media-metadata/{id}`
pub async fn media_metadata(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let (base, mut args) =
        match recovered_media_base(&state, Some(&principal), &headers, &query).await {
            Ok(res) => res,
            Err(err_resp) => return err_resp,
        };

    let Some((catalog, _)) = base.split_once("), edges(") else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger le média.",
        );
    };
    let catalog_base = format!("{catalog}) ").replacen(r#"m."isAvailable"=1"#, "1=1", 1);
    if !principal.is_admin() && args.len() >= 2 {
        args.truncate(args.len() - 2);
    }

    let is_header = query.get("part").map(String::as_str) == Some("header");
    let selection = if is_header {
        r#"SELECT m.*,m."resolution" AS "displayResolution""#
    } else {
        r#"SELECT m."id",m."serverId",m."jellyfinMediaId",m."type""#
    };

    args.push(SqlArg::Text(id.clone()));
    args.push(SqlArg::Text(id.clone()));
    args.push(SqlArg::Text(id.clone()));
    let sql = format!(
        r#"{catalog_base}{selection} FROM catalog m WHERE m."id"=? OR m."jellyfinMediaId"=? ORDER BY CASE WHEN m."id"=? THEN 0 ELSE 1 END LIMIT 2"#
    );

    let Ok(items) = query_json_rows(&state.db, &sql, &args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger le média.",
        );
    };
    let Some(mut item) = check_single_media(items, &id) else {
        return json_error(StatusCode::NOT_FOUND, "Média introuvable.");
    };
    if let Err(conflict) = item {
        return conflict;
    }
    let Ok(ref mut item) = item else {
        return json_error(StatusCode::NOT_FOUND, "Média introuvable.");
    };

    item.insert("metadataAvailable".to_owned(), default_metadata_available());
    if is_header {
        return json_response(StatusCode::OK, item);
    }

    recovered_live_metadata(&state.db, item).await;
    let mut patch = Map::new();
    for field in [
        "id",
        "metadataAvailable",
        "metadataSource",
        "overview",
        "year",
        "hasLogo",
        "hasBackdrop",
        "episodeCode",
        "people",
        "versions",
        "markers",
    ] {
        if let Some(value) = item.get(field) {
            patch.insert(field.to_owned(), value.clone());
        }
    }
    json_response(StatusCode::OK, &patch)
}

/// `GET /api/media/{id}`
#[allow(clippy::too_many_lines)]
pub async fn media_detail(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(raw_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let (base, args) = match recovered_media_detail_base(
        &state,
        Some(&principal),
        &headers,
        &query,
        &raw_id,
    )
    .await
    {
        Ok(res) => res,
        Err(err_resp) => return err_resp,
    };

    let mut lookup_args = args.clone();
    lookup_args.push(SqlArg::Text(raw_id.clone()));
    lookup_args.push(SqlArg::Text(raw_id.clone()));
    lookup_args.push(SqlArg::Text(raw_id.clone()));
    let lookup_sql = format!(
        r#"{base}{RECOVERED_ITEM_SELECT}WHERE m."id"=? OR m."jellyfinMediaId"=? ORDER BY CASE WHEN m."id"=? THEN 0 ELSE 1 END LIMIT 2"#
    );
    let Ok(items) = query_json_rows(&state.db, &lookup_sql, &lookup_args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger le média.",
        );
    };

    let Some(checked) = check_single_media(items, &raw_id) else {
        return json_error(StatusCode::NOT_FOUND, "Média introuvable.");
    };
    let mut item = match checked {
        Ok(i) => i,
        Err(conflict) => return conflict,
    };

    let id = media_string(item.get("id")).to_owned();
    let server_id = media_string(item.get("serverId")).to_owned();
    let jf_media_id = media_string(item.get("jellyfinMediaId")).to_owned();
    item.insert(
        "totalPlays".to_owned(),
        item.get("plays").cloned().unwrap_or(json!(0)),
    );
    item.insert(
        "totalDurationMs".to_owned(),
        item.get("watchTimeMs").cloned().unwrap_or(json!(0)),
    );

    let Ok(children) = load_children(&state.db, &base, &args, &server_id, &id, &jf_media_id).await
    else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger la hiérarchie.",
        );
    };
    item.insert(
        "children".to_owned(),
        Value::Array(children.into_iter().map(Value::Object).collect()),
    );

    let Ok(hierarchy) = load_hierarchy(&state.db, &base, &args, &server_id, &id, &item).await
    else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger la hiérarchie.",
        );
    };
    item.insert(
        "hierarchy".to_owned(),
        Value::Array(hierarchy.into_iter().map(Value::Object).collect()),
    );

    let Some((activity_prefix, _)) = base.split_once(", per_media AS (") else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les statistiques.",
        );
    };
    let activity_base = format!("{activity_prefix} ");
    let full = query.get("part").map(String::as_str) != Some("overview");
    let runtime_ms = media_number(item.get("durationMs"));

    let Ok(metrics) =
        recovered_detail_metrics(&state.db, &activity_base, &args, &id, runtime_ms, full).await
    else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les statistiques.",
        );
    };
    for (key, value) in metrics {
        item.insert(key, value);
    }

    if !full {
        for key in [
            "viewers",
            "audioDistribution",
            "subtitleDistribution",
            "completion",
            "counterTimeline",
        ] {
            item.remove(key);
        }
        item.insert("metadataAvailable".to_owned(), default_metadata_available());
        return json_response(StatusCode::OK, &item);
    }

    if let Err(err_resp) = attach_detail_history_and_telemetry(
        &state.db,
        &activity_base,
        &args,
        &id,
        &query,
        &mut item,
    )
    .await
    {
        return err_resp;
    }

    let Ok(behavior) = recovered_media_behavior(&state.db, &activity_base, &args, &id).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les comportements.",
        );
    };
    item.insert("behavior".to_owned(), behavior);
    item.insert("metadataAvailable".to_owned(), default_metadata_available());

    if query.get("metadata").map(String::as_str) == Some("true") {
        recovered_live_metadata(&state.db, &mut item).await;
    }

    let Ok(available) = media_availability(&state, Some(&principal), &headers, &item).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Cannot read media availability",
        );
    };
    item.insert("availableServers".to_owned(), Value::Array(available));

    json_response(StatusCode::OK, &item)
}

async fn load_children(
    db: &Database,
    base: &str,
    args: &[SqlArg],
    server_id: &str,
    id: &str,
    jf_media_id: &str,
) -> Result<Vec<Map<String, Value>>, sqlx::Error> {
    let mut params = args.to_vec();
    params.push(SqlArg::Text(server_id.to_owned()));
    params.push(SqlArg::Text(id.to_owned()));
    params.push(SqlArg::Text(jf_media_id.to_owned()));
    let sql = format!(
        r#"{base}{RECOVERED_ITEM_SELECT}WHERE m."serverId"=? AND (m."parentId"=? OR m."parentId"=?) ORDER BY m."type",m."title",m."id""#
    );
    query_json_rows(db, &sql, &params).await
}

async fn load_hierarchy(
    db: &Database,
    base: &str,
    args: &[SqlArg],
    server_id: &str,
    id: &str,
    item: &Map<String, Value>,
) -> Result<Vec<Map<String, Value>>, sqlx::Error> {
    let mut hierarchy = Vec::new();
    let mut parent = media_string(item.get("parentId")).to_owned();
    let mut seen: HashSet<String> = HashSet::from([id.to_owned()]);

    while !parent.is_empty() && !seen.contains(&parent) && hierarchy.len() < 12 {
        seen.insert(parent.clone());
        let mut params = args.to_vec();
        params.push(SqlArg::Text(server_id.to_owned()));
        params.push(SqlArg::Text(parent.clone()));
        params.push(SqlArg::Text(parent.clone()));
        let sql = format!(
            r#"{base}{RECOVERED_ITEM_SELECT}WHERE m."serverId"=? AND (m."id"=? OR m."jellyfinMediaId"=?) LIMIT 1"#
        );
        let parents = query_json_rows(db, &sql, &params).await?;
        let Some(found) = parents.into_iter().next() else {
            break;
        };
        media_string(found.get("parentId")).clone_into(&mut parent);
        hierarchy.insert(0, found);
    }
    Ok(hierarchy)
}

async fn attach_detail_history_and_telemetry(
    db: &Database,
    activity_base: &str,
    args: &[SqlArg],
    id: &str,
    query: &std::collections::HashMap<String, String>,
    item: &mut Map<String, Value>,
) -> Result<(), Response> {
    let family_where = r#" FROM valid p LEFT JOIN "User" u ON u."id"=p."userId" JOIN catalog c ON c."id"=p."mediaId" WHERE p."mediaId" IN (SELECT "member" FROM family WHERE "root"=?)"#;
    let limit = bounded_int(query.get("historyLimit").map(String::as_str), 25, 1, 100);
    let mut pg = bounded_int(
        query.get("historyPage").map(String::as_str),
        1,
        1,
        1_000_000,
    );
    let total = item.get("plays").and_then(Value::as_i64).unwrap_or(0);
    let pages = ((total + limit - 1) / limit).max(1);
    if pg > pages {
        pg = pages;
    }

    let mut sess_args = args.to_vec();
    sess_args.push(SqlArg::Text(id.to_owned()));
    sess_args.push(SqlArg::Int(limit));
    sess_args.push(SqlArg::Int((pg - 1) * limit));
    let sess_sql = format!(
        r#"{activity_base}SELECT p.*,u."username",c."title",c."type",c."durationMs" AS "runtimeMs",p."durationWatched"*1000 AS "durationMs"{family_where} ORDER BY p."startedAt" DESC,p."id" DESC LIMIT ? OFFSET ?"#
    );
    let sessions = query_json_rows(db, &sess_sql, &sess_args)
        .await
        .map_err(|_| {
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de charger l'historique.",
            )
        })?;
    let sessions_val = Value::Array(sessions.into_iter().map(Value::Object).collect());
    item.insert("history".to_owned(), sessions_val.clone());
    item.insert("recentActivity".to_owned(), sessions_val);
    item.insert("historyPage".to_owned(), json!(pg));
    item.insert("historyPages".to_owned(), json!(pages));
    item.insert("historyLimit".to_owned(), json!(limit));

    let mut event_where = r#" FROM "TelemetryEvent" e JOIN valid p ON p."id"=e."playbackId" AND p."serverId"=e."serverId" LEFT JOIN "User" u ON u."id"=p."userId" WHERE p."mediaId" IN (SELECT "member" FROM family WHERE "root"=?)"#.to_owned();
    let mut event_args = args.to_vec();
    event_args.push(SqlArg::Text(id.to_owned()));
    if let Some(session) = query.get("session").filter(|s| !s.is_empty()) {
        event_where.push_str(r#" AND p."id"=?"#);
        event_args.push(SqlArg::Text(session.clone()));
    }
    if let Some(user) = query.get("user").filter(|s| !s.is_empty()) {
        event_where.push_str(r#" AND p."userId"=?"#);
        event_args.push(SqlArg::Text(user.clone()));
    }

    let count_sql = format!(r#"{activity_base}SELECT COUNT(*) AS "count"{event_where}"#);
    let event_total = query_scalar_i64(db, &count_sql, &event_args)
        .await
        .map_err(|_| {
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de charger la télémétrie.",
            )
        })?;
    let events_sql = format!(
        r#"{activity_base}SELECT e.*,u."id" AS "userId",u."username"{event_where} ORDER BY e."createdAt",e."id" LIMIT 2000"#
    );
    let events = query_json_rows(db, &events_sql, &event_args)
        .await
        .map_err(|_| {
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de charger la télémétrie.",
            )
        })?;

    item.insert(
        "telemetry".to_owned(),
        Value::Array(events.into_iter().map(Value::Object).collect()),
    );
    item.insert("telemetryTotal".to_owned(), json!(event_total));
    item.insert("telemetryLimit".to_owned(), json!(2000));
    Ok(())
}

/// `GET /api/search`
pub async fn search(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let q = query.get("q").map_or("", |s| s.trim());
    if q.len() < 2 {
        return json_response(StatusCode::OK, &json!({ "media": [], "users": [] }));
    }

    let driver = state.driver();
    let pattern = contains_pattern(q);
    let excluded = excluded_libraries_clause(driver, "m");
    let access = library_access_clause(&state, Some(&principal), "m").await;
    let title_like = contains_fold(driver, r#"m."title""#);
    let dir_like = contains_fold(driver, &list_text(driver, r#"m."directors""#));
    let actor_like = contains_fold(driver, &list_text(driver, r#"m."actors""#));

    let media_sql = format!(
        r#"SELECT m."id",m."jellyfinMediaId",m."title",m."type",m."libraryName",m."parentId",m."artist" FROM "Media" m WHERE m."isAvailable"=1 AND ({title_like} OR {dir_like} OR {actor_like}) AND {excluded} AND ({}) ORDER BY m."title" ASC LIMIT 10"#,
        access.clause
    );
    let mut media_args = vec![
        SqlArg::Text(pattern.clone()),
        SqlArg::Text(pattern.clone()),
        SqlArg::Text(pattern.clone()),
    ];
    media_args.extend(access.args.into_iter().map(SqlArg::Text));

    let Ok(media_rows) = query_json_rows(&state.db, &media_sql, &media_args).await else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Recherche impossible.");
    };
    let media_list: Vec<Value> = media_rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.get("id").cloned().unwrap_or(Value::Null),
                "jellyfinMediaId": row.get("jellyfinMediaId").cloned().unwrap_or(Value::Null),
                "title": row.get("title").cloned().unwrap_or(Value::Null),
                "type": row.get("type").cloned().unwrap_or(Value::Null),
                "library": row.get("libraryName").cloned().unwrap_or(Value::Null),
                "parentId": row.get("parentId").cloned().unwrap_or(Value::Null),
                "subtitle": media_string(row.get("artist")),
            })
        })
        .collect();

    let mut user_list = Vec::new();
    if principal.is_admin() {
        let user_sql = format!(
            r#"SELECT "id","jellyfinUserId","username" FROM "User" WHERE {} ORDER BY "username" ASC LIMIT 5"#,
            contains_fold(driver, r#""username""#)
        );
        if let Ok(rows) = query_json_rows(&state.db, &user_sql, &[SqlArg::Text(pattern)]).await {
            user_list = rows
                .into_iter()
                .map(|row| {
                    json!({
                        "id": row.get("id").cloned().unwrap_or(Value::Null),
                        "jellyfinUserId": row.get("jellyfinUserId").cloned().unwrap_or(Value::Null),
                        "username": row.get("username").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect();
        }
    }

    json_response(
        StatusCode::OK,
        &json!({ "media": media_list, "users": user_list }),
    )
}

fn check_single_media(
    mut items: Vec<Map<String, Value>>,
    requested_id: &str,
) -> Option<Result<Map<String, Value>, Response>> {
    if items.is_empty() {
        return None;
    }
    if items.len() > 1 && media_string(items[0].get("id")) != requested_id {
        return Some(Err(json_error(
            StatusCode::CONFLICT,
            "Plusieurs serveurs contiennent cet identifiant. Sélectionnez un serveur.",
        )));
    }
    Some(Ok(items.remove(0)))
}

fn default_metadata_available() -> Value {
    json!({
        "peoplePortraits": false,
        "peopleRoles": false,
        "versions": false,
        "backdrop": false,
        "logo": false,
    })
}

/// Fetches optional live presentation metadata from the item's configured Jellyfin server
/// with a 3-second timeout and 2 MiB cap, never leaking server file paths or keys.
async fn recovered_live_metadata(db: &Database, item: &mut Map<String, Value>) {
    let server_id = media_string(item.get("serverId"));
    let jf_id = media_string(item.get("jellyfinMediaId"));
    if server_id.is_empty() || jf_id.is_empty() {
        return;
    }

    let sql = bind_query(
        r#"SELECT "url",COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "id"=?"#,
        db.driver(),
    );
    let server_row: Option<(String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(&sql)
            .bind(server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(&sql)
            .bind(server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let Some((server_url, api_key)) = server_row else {
        return;
    };
    if api_key.is_empty() {
        return;
    }
    let Ok(safe_url) = validate_safe_server_url(&server_url) else {
        return;
    };
    let mut endpoint = safe_url.clone();
    {
        let Ok(mut segments) = endpoint.path_segments_mut() else {
            return;
        };
        segments.pop_if_empty();
        segments.push("Items");
        segments.push(jf_id);
    }
    endpoint.set_query(Some("Fields=Overview,ProductionYear,IndexNumber,ParentIndexNumber,People,ImageTags,MediaSources,IntroStartPositionMs,IntroStartPositionTicks,IntroEndPositionMs,IntroEndPositionTicks,CreditsPositionMs,CreditsPositionTicks"));

    let Ok(client) = build_safe_http_client(&endpoint, LIVE_METADATA_TIMEOUT) else {
        return;
    };
    let Ok(resp) = client
        .get(endpoint)
        .header("X-MediaBrowser-Token", &api_key)
        .send()
        .await
    else {
        return;
    };
    if resp.status() != reqwest::StatusCode::OK {
        return;
    }
    let Ok(bytes) = read_bounded_bytes(resp, MAX_LIVE_METADATA_BYTES).await else {
        return;
    };
    let Ok(raw) = serde_json::from_slice::<Map<String, Value>>(&bytes) else {
        return;
    };

    apply_live_metadata_fields(item, &raw);
}

#[allow(clippy::too_many_lines)]
fn apply_live_metadata_fields(item: &mut Map<String, Value>, raw: &Map<String, Value>) {
    item.insert(
        "overview".to_owned(),
        Value::String(media_string(raw.get("Overview")).to_owned()),
    );
    if let Some(year) = raw.get("ProductionYear") {
        item.insert("year".to_owned(), year.clone());
    }
    if let Some(tags) = raw.get("ImageTags").and_then(Value::as_object) {
        item.insert(
            "hasLogo".to_owned(),
            Value::Bool(!media_string(tags.get("Logo")).is_empty()),
        );
    }
    if let Some(backdrops) = raw.get("BackdropImageTags").and_then(Value::as_array) {
        item.insert("hasBackdrop".to_owned(), Value::Bool(!backdrops.is_empty()));
    }
    if media_string(item.get("type")) == "Episode" {
        let ep = raw.get("IndexNumber").and_then(Value::as_i64).unwrap_or(0);
        let season = raw
            .get("ParentIndexNumber")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if ep > 0 {
            let code = if season > 0 {
                format!("S{season:02}E{ep:02}")
            } else {
                format!("E{ep:02}")
            };
            item.insert("episodeCode".to_owned(), Value::String(code));
        }
    }

    let mut people = Vec::new();
    if let Some(arr) = raw.get("People").and_then(Value::as_array) {
        for entry in arr {
            let Some(p) = entry.as_object() else {
                continue;
            };
            let name = media_string(p.get("Name"));
            if name.is_empty() {
                continue;
            }
            people.push(json!({
                "id": media_string(p.get("Id")),
                "name": name,
                "role": media_string(p.get("Role")),
                "type": media_string(p.get("Type")),
                "hasImage": !media_string(p.get("PrimaryImageTag")).is_empty(),
            }));
            if people.len() >= 24 {
                break;
            }
        }
    }
    item.insert("people".to_owned(), Value::Array(people));

    let mut versions = Vec::new();
    if let Some(arr) = raw.get("MediaSources").and_then(Value::as_array) {
        for entry in arr {
            let Some(src) = entry.as_object() else {
                continue;
            };
            let mut version = Map::new();
            version.insert(
                "id".to_owned(),
                Value::String(media_string(src.get("Id")).to_owned()),
            );
            version.insert(
                "name".to_owned(),
                Value::String(media_string(src.get("Name")).to_owned()),
            );
            version.insert(
                "container".to_owned(),
                Value::String(media_string(src.get("Container")).to_owned()),
            );
            version.insert(
                "size".to_owned(),
                src.get("Size").cloned().unwrap_or(Value::Null),
            );
            if let Some(streams) = src.get("MediaStreams").and_then(Value::as_array) {
                for stream_val in streams {
                    let Some(st) = stream_val.as_object() else {
                        continue;
                    };
                    if media_string(st.get("Type")) == "Audio" && !version.contains_key("audio") {
                        version.insert(
                            "audio".to_owned(),
                            Value::String(media_string(st.get("Codec")).to_owned()),
                        );
                    }
                    if media_string(st.get("Type")) == "Video" && !version.contains_key("video") {
                        version.insert(
                            "video".to_owned(),
                            Value::String(media_string(st.get("Codec")).to_owned()),
                        );
                    }
                }
            }
            versions.push(Value::Object(version));
            if versions.len() >= 50 {
                break;
            }
        }
    }
    item.insert("versions".to_owned(), Value::Array(versions));

    let mut markers = Vec::new();
    for (key, ms_key, ticks_key) in [
        (
            "markerIntroStart",
            "IntroStartPositionMs",
            "IntroStartPositionTicks",
        ),
        (
            "markerIntroEnd",
            "IntroEndPositionMs",
            "IntroEndPositionTicks",
        ),
        (
            "markerCreditsStart",
            "CreditsPositionMs",
            "CreditsPositionTicks",
        ),
    ] {
        let mut val = media_number(raw.get(ms_key));
        if val <= 0.0 {
            val = media_number(raw.get(ticks_key)) / 10_000.0;
        }
        if val > 0.0 {
            markers.push(json!({ "key": key, "positionMs": val }));
        }
    }
    item.insert("markers".to_owned(), Value::Array(markers));
    item.insert(
        "metadataAvailable".to_owned(),
        json!({
            "peoplePortraits": true,
            "peopleRoles": true,
            "versions": true,
            "backdrop": true,
            "logo": true,
        }),
    );
    item.insert(
        "metadataSource".to_owned(),
        Value::String("jellyfin".to_owned()),
    );
}
