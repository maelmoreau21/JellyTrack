//! Media detail and metadata route handlers with concurrent hierarchy/metrics loading.
//!
//! Mirrors Go's `mediaDetail` and `mediaMetadata` in `internal/api/media_handlers.go`
//! and `internal/api/media_recovery.go`.

use std::collections::{HashMap, HashSet};

use axum::Extension;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::Principal;
use jellytrack_db::Database;
use serde_json::{Map, Value, json};

use crate::responses::{bounded_int, json_error, json_response, query_map, server_error};
use crate::routes::media_streams::live_metadata::recovered_live_metadata;
use crate::routes::media_streams::media_base::{
    RECOVERED_ITEM_SELECT, media_availability, recovered_media_base, recovered_media_detail_base,
};
use crate::routes::media_streams::media_behavior::recovered_media_behavior;
use crate::routes::media_streams::media_metrics::recovered_detail_metrics;
use crate::routes::media_streams::sql_rows::{
    SqlArg, media_number, media_string, query_json_rows, query_scalar_i64,
};
use crate::state::AppState;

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
        return server_error("Impossible de charger le média.");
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
        return server_error("Impossible de charger le média.");
    };
    let Some(checked) = check_single_media(items, &id) else {
        return json_error(StatusCode::NOT_FOUND, "Média introuvable.");
    };
    let mut item = match checked {
        Ok(i) => i,
        Err(conflict) => return conflict,
    };

    item.insert("metadataAvailable".to_owned(), default_metadata_available());
    if is_header {
        return json_response(StatusCode::OK, &item);
    }

    recovered_live_metadata(&state.db, &mut item).await;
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
pub async fn media_detail(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(raw_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    match build_media_detail(&state, &principal, &headers, &query, &raw_id).await {
        Ok(item) => json_response(StatusCode::OK, &item),
        Err(response) => response,
    }
}

async fn build_media_detail(
    state: &AppState,
    principal: &Principal,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
    raw_id: &str,
) -> Result<Map<String, Value>, Response> {
    let db = &state.db;
    let (base, args) =
        recovered_media_detail_base(state, Some(principal), headers, query, raw_id).await?;
    let mut item = lookup_detail_item(db, &base, &args, raw_id).await?;

    let id = media_string(item.get("id")).to_owned();
    let server_id = media_string(item.get("serverId")).to_owned();
    let jf_media_id = media_string(item.get("jellyfinMediaId")).to_owned();
    let runtime_ms = media_number(item.get("durationMs"));
    let full = query.get("part").map(String::as_str) != Some("overview");
    let Some((activity_prefix, _)) = base.split_once(", per_media AS (") else {
        return Err(server_error("Impossible de charger les statistiques."));
    };
    let activity_base = format!("{activity_prefix} ");

    let (children, hierarchy, metrics) = tokio::try_join!(
        async {
            load_children(db, &base, &args, &server_id, &id, &jf_media_id)
                .await
                .map_err(|_| server_error("Impossible de charger la hiérarchie."))
        },
        async {
            load_hierarchy(db, &base, &args, &server_id, &id, &item)
                .await
                .map_err(|_| server_error("Impossible de charger la hiérarchie."))
        },
        async {
            recovered_detail_metrics(db, &activity_base, &args, &id, runtime_ms, full)
                .await
                .map_err(|_| server_error("Impossible de charger les statistiques."))
        }
    )?;

    for (total, source) in [("totalPlays", "plays"), ("totalDurationMs", "watchTimeMs")] {
        let value = item.get(source).cloned().unwrap_or(json!(0));
        item.insert(total.to_owned(), value);
    }
    item.insert("children".to_owned(), json_rows(children));
    item.insert("hierarchy".to_owned(), json_rows(hierarchy));
    item.extend(metrics);
    item.insert("metadataAvailable".to_owned(), default_metadata_available());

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
        return Ok(item);
    }

    let total_plays = item.get("plays").and_then(Value::as_i64).unwrap_or(0);
    let (history, telemetry, behavior, available) = tokio::try_join!(
        load_detail_history(db, &activity_base, &args, &id, total_plays, query),
        load_detail_telemetry(db, &activity_base, &args, &id, query),
        async {
            recovered_media_behavior(db, &activity_base, &args, &id)
                .await
                .map_err(|_| server_error("Impossible de charger les comportements."))
        },
        async {
            media_availability(state, Some(principal), headers, &item)
                .await
                .map_err(|_| server_error("Cannot read media availability"))
        }
    )?;

    let (sessions, page, pages, limit) = history;
    let sessions = json_rows(sessions);
    item.insert("history".to_owned(), sessions.clone());
    item.insert("recentActivity".to_owned(), sessions);
    item.insert("historyPage".to_owned(), json!(page));
    item.insert("historyPages".to_owned(), json!(pages));
    item.insert("historyLimit".to_owned(), json!(limit));

    let (events, event_total) = telemetry;
    item.insert("telemetry".to_owned(), json_rows(events));
    item.insert("telemetryTotal".to_owned(), json!(event_total));
    item.insert("telemetryLimit".to_owned(), json!(2000));
    item.insert("behavior".to_owned(), behavior);

    if query.get("metadata").map(String::as_str) == Some("true") {
        recovered_live_metadata(db, &mut item).await;
    }
    item.insert("availableServers".to_owned(), Value::Array(available));
    Ok(item)
}

/// Finds the requested item by internal or remote ID, rejecting ambiguous remote IDs.
async fn lookup_detail_item(
    db: &Database,
    base: &str,
    args: &[SqlArg],
    raw_id: &str,
) -> Result<Map<String, Value>, Response> {
    let mut params = args.to_vec();
    params.extend(std::iter::repeat_n(SqlArg::from(raw_id), 3));
    let sql = format!(
        r#"{base}{RECOVERED_ITEM_SELECT}WHERE m."id"=? OR m."jellyfinMediaId"=? ORDER BY CASE WHEN m."id"=? THEN 0 ELSE 1 END LIMIT 2"#
    );
    let items = query_json_rows(db, &sql, &params)
        .await
        .map_err(|_| server_error("Impossible de charger le média."))?;
    check_single_media(items, raw_id)
        .unwrap_or_else(|| Err(json_error(StatusCode::NOT_FOUND, "Média introuvable.")))
}

fn json_rows(rows: Vec<Map<String, Value>>) -> Value {
    Value::Array(rows.into_iter().map(Value::Object).collect())
}

async fn load_children(
    db: &Database,
    base: &str,
    args: &[SqlArg],
    server_id: &str,
    id: &str,
    jf_media_id: &str,
) -> Result<Vec<Map<String, Value>>, sqlx::Error> {
    let mut params = Vec::with_capacity(args.len() + 3);
    params.extend_from_slice(args);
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
        let mut params = Vec::with_capacity(args.len() + 3);
        params.extend_from_slice(args);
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

async fn load_detail_history(
    db: &Database,
    activity_base: &str,
    args: &[SqlArg],
    id: &str,
    total_plays: i64,
    query: &HashMap<String, String>,
) -> Result<(Vec<Map<String, Value>>, i64, i64, i64), Response> {
    let family_where = r#" FROM valid p LEFT JOIN "User" u ON u."id"=p."userId" JOIN catalog c ON c."id"=p."mediaId" WHERE p."mediaId" IN (SELECT "member" FROM family WHERE "root"=?)"#;
    let limit = bounded_int(query.get("historyLimit").map(String::as_str), 25, 1, 100);
    let mut pg = bounded_int(
        query.get("historyPage").map(String::as_str),
        1,
        1,
        1_000_000,
    );
    let pages = ((total_plays + limit - 1) / limit).max(1);
    if pg > pages {
        pg = pages;
    }

    let mut sess_args = Vec::with_capacity(args.len() + 3);
    sess_args.extend_from_slice(args);
    sess_args.push(SqlArg::Text(id.to_owned()));
    sess_args.push(SqlArg::Int(limit));
    sess_args.push(SqlArg::Int((pg - 1) * limit));
    let sess_sql = format!(
        r#"{activity_base}SELECT p.*,u."username",c."title",c."type",c."durationMs" AS "runtimeMs",p."durationWatched"*1000 AS "durationMs"{family_where} ORDER BY p."startedAt" DESC,p."id" DESC LIMIT ? OFFSET ?"#
    );
    let sessions = query_json_rows(db, &sess_sql, &sess_args)
        .await
        .map_err(|_| server_error("Impossible de charger l'historique."))?;
    Ok((sessions, pg, pages, limit))
}

async fn load_detail_telemetry(
    db: &Database,
    activity_base: &str,
    args: &[SqlArg],
    id: &str,
    query: &HashMap<String, String>,
) -> Result<(Vec<Map<String, Value>>, i64), Response> {
    let mut event_where = r#" FROM "TelemetryEvent" e JOIN valid p ON p."id"=e."playbackId" AND p."serverId"=e."serverId" LEFT JOIN "User" u ON u."id"=p."userId" WHERE p."mediaId" IN (SELECT "member" FROM family WHERE "root"=?)"#.to_owned();
    let mut event_args = Vec::with_capacity(args.len() + 3);
    event_args.extend_from_slice(args);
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
    let events_sql = format!(
        r#"{activity_base}SELECT e.*,u."id" AS "userId",u."username"{event_where} ORDER BY e."createdAt",e."id" LIMIT 2000"#
    );

    let (event_total, events) = tokio::try_join!(
        query_scalar_i64(db, &count_sql, &event_args),
        query_json_rows(db, &events_sql, &event_args),
    )
    .map_err(|_| server_error("Impossible de charger la télémétrie."))?;
    Ok((events, event_total))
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
