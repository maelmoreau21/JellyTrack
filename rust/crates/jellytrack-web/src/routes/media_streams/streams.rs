//! Live streams (`GET /api/streams`) and remote Jellyfin sessions (`GET /api/jellyfin/sessions`).
//!
//! Mirrors Go's `internal/api/stream_handlers.go` and `internal/api/multiserver_sessions.go`.

use std::collections::HashMap;

use axum::Extension;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::{Principal, resolve_account};
use serde_json::{Map, Value, json};

use crate::enrichment::{MediaLineage, MediaRef};
use crate::filters::get_server_scope;
use crate::library_access::library_access_clause;
use crate::multiserver::{fetch_remote_sessions, server_connection_info, server_names};
use crate::responses::{json_error, json_response, query_map};
use crate::routes::media_streams::sql_rows::{SqlArg, media_string, query_json_rows};
use crate::state::AppState;

/// `GET /api/jellyfin/sessions` (user-protected)
pub async fn jellyfin_sessions(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let scope = get_server_scope(&headers, &query);
    match fetch_remote_sessions(&state, Some(&principal), &scope).await {
        Ok((status, payload)) => json_response(status, &payload),
        Err((status, msg)) => json_error(status, msg),
    }
}

/// `GET /api/streams` (admin-protected)
pub async fn streams(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let selected_servers = get_server_scope(&headers, &query);

    let mut base_sql = r#"SELECT s."id",s."serverId",s."sessionId",s."playMethod",s."clientName",s."deviceName",s."ipAddress",s."country",s."city",s."bitrate",s."positionTicks",s."startedAt",u."username",m."title",m."type",m."durationMs",m."jellyfinMediaId",m."parentId",m."artist",s."videoCodec",s."audioCodec",s."audioLanguage",s."subtitleLanguage",s."subtitleCodec",s."transcodeFps",s."playbackRate",s."playbackId",s."userId",m."id" AS "mediaId",m."resolution",(SELECT e."eventType" FROM "TelemetryEvent" e WHERE e."playbackId"=s."playbackId" AND e."serverId"=s."serverId" AND e."eventType" IN ('pause','resume') ORDER BY e."createdAt" DESC,e."id" DESC LIMIT 1) AS "pauseState" FROM "ActiveStream" s LEFT JOIN "User" u ON u."id"=s."userId" LEFT JOIN "Media" m ON m."id"=s."mediaId""#.to_owned();
    let mut clauses = Vec::new();
    let mut args: Vec<SqlArg> = Vec::new();

    if !selected_servers.is_empty() {
        let marks = vec!["?"; selected_servers.len()].join(",");
        clauses.push(format!(r#"s."serverId" IN ({marks})"#));
        args.extend(selected_servers.into_iter().map(SqlArg::Text));
    }
    if !principal.is_admin() {
        let Ok(identity) = resolve_account(&state.db, &principal).await else {
            return json_error(StatusCode::FORBIDDEN, "Forbidden");
        };
        clauses.push(r#"s."userId"=? AND s."serverId"=?"#.to_owned());
        args.push(SqlArg::Text(identity.id));
        args.push(SqlArg::Text(identity.server_id));
    }
    if !clauses.is_empty() {
        base_sql.push_str(" WHERE ");
        base_sql.push_str(&clauses.join(" AND "));
    }

    let (rows_res, names_res, connections_res, access) = tokio::join!(
        query_json_rows(&state.db, &base_sql, &args),
        server_names(&state.db),
        server_connection_info(&state.db),
        library_access_clause(&state, Some(&principal), "m"),
    );

    let Ok(rows) = rows_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les flux en direct.",
        );
    };
    let Ok(names) = names_res else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Cannot read servers");
    };
    let Ok(connections) = connections_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Cannot read server health",
        );
    };
    let states: HashMap<String, String> =
        connections.into_iter().map(|c| (c.id, c.status)).collect();

    let lineage = MediaLineage::load(&state.db, &access, rows.iter().map(media_ref)).await;

    let bitrates: Vec<i64> = rows
        .iter()
        .filter_map(|row| row.get("bitrate").and_then(Value::as_i64))
        .filter(|bitrate| *bitrate > 0)
        .collect();
    #[allow(clippy::cast_precision_loss)]
    let total_bandwidth_mbps = bitrates.iter().sum::<i64>() as f64 / 1_000_000.0;
    let streams: Vec<Value> = rows
        .iter()
        .map(|row| {
            let server_id = media_string(row.get("serverId"));
            let subtitle = lineage.subtitle(&media_ref(row), media_string(row.get("artist")));
            stream_json(row, names.get(server_id), states.get(server_id), &subtitle)
        })
        .collect();

    json_response(
        StatusCode::OK,
        &json!({
            "count": streams.len(),
            "bandwidthKnown": streams.len() == bitrates.len(),
            "streams": streams,
            "totalBandwidthMbps": total_bandwidth_mbps,
            "bandwidthMeasuredStreams": bitrates.len(),
        }),
    )
}

fn stream_json(
    row: &Map<String, Value>,
    server_name: Option<&String>,
    server_status: Option<&String>,
    subtitle: &str,
) -> Value {
    let text = |key: &str| media_string(row.get(key));
    let raw = |key: &str| row.get(key).cloned().unwrap_or(Value::Null);
    let number = |key: &str| row.get(key).and_then(Value::as_i64).unwrap_or(0);

    let position = number("positionTicks");
    let duration = number("durationMs").saturating_mul(10_000);
    let progress_percent = if position > 0 && duration > 0 {
        (position.saturating_mul(100) / duration).min(100)
    } else {
        0
    };
    let poster_item_id =
        if matches!(text("type"), "Audio" | "Track") && !text("parentId").is_empty() {
            text("parentId")
        } else {
            text("jellyfinMediaId")
        };
    let pause_state = row.get("pauseState").and_then(Value::as_str);

    json!({
        "id": text("id"),
        "serverId": text("serverId"),
        "serverName": server_name,
        "serverStatus": server_status,
        "sessionId": text("sessionId"),
        "itemId": text("jellyfinMediaId"),
        "jellyfinMediaId": text("jellyfinMediaId"),
        "parentItemId": text("parentId"),
        "playMethod": text("playMethod"),
        "clientName": text("clientName"),
        "deviceName": text("deviceName"),
        "device": text("deviceName"),
        "ipAddress": text("ipAddress"),
        "country": text("country"),
        "city": text("city"),
        "user": text("username"),
        "mediaTitle": text("title"),
        "mediaSubtitle": subtitle,
        "mediaType": text("type"),
        "albumArtist": raw("artist"),
        "progressPercent": progress_percent,
        "isPaused": pause_state == Some("pause"),
        "pauseStateKnown": pause_state.is_some(),
        "bitrate": raw("bitrate"),
        "videoCodec": raw("videoCodec"),
        "audioCodec": raw("audioCodec"),
        "audioLanguage": raw("audioLanguage"),
        "subtitleLanguage": raw("subtitleLanguage"),
        "subtitleCodec": raw("subtitleCodec"),
        "resolution": raw("resolution"),
        "transcodeFps": raw("transcodeFps"),
        "playbackRate": raw("playbackRate"),
        "playbackId": raw("playbackId"),
        "userId": raw("userId"),
        "mediaId": raw("mediaId"),
        "posterItemId": poster_item_id,
        "startedAt": text("startedAt"),
    })
}

fn media_ref(row: &Map<String, Value>) -> MediaRef<'_> {
    MediaRef {
        server_id: media_string(row.get("serverId")),
        kind: media_string(row.get("type")),
        parent_id: media_string(row.get("parentId")),
    }
}
