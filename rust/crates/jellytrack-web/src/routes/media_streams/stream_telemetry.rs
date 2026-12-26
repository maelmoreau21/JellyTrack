//! Stream telemetry drill-down handler (`GET /api/streams/telemetry`).
//!
//! Mirrors Go's `internal/api/stream_recovery.go`.

use std::collections::HashMap;

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use jellytrack_db::Database;
use serde_json::{Value, json};

use crate::responses::{json_error, json_response, query_map};
use crate::routes::media_streams::sql_rows::{SqlArg, media_string, query_json_rows};
use crate::state::AppState;

/// `GET /api/streams/telemetry` (admin-protected)
pub async fn streams_telemetry(State(state): State<AppState>, uri: Uri) -> Response {
    let query = query_map(&uri);
    let media_id = query.get("mediaId").map_or("", |s| s.trim());
    let server_id = query.get("serverId").map_or("", |s| s.trim());
    let playback_id = query.get("playbackId").map_or("", |s| s.trim());

    if !media_id.is_empty() {
        return telemetry_for_media(&state.db, media_id, server_id).await;
    }
    if !playback_id.is_empty() {
        return telemetry_for_playback(&state.db, playback_id).await;
    }
    json_error(StatusCode::BAD_REQUEST, "mediaId ou playbackId requis.")
}

async fn telemetry_for_media(db: &Database, media_id: &str, server_id: &str) -> Response {
    let (sql, args) = if server_id.is_empty() {
        (
            r#"SELECT m."id",m."serverId",m."durationMs" FROM "Media" m WHERE m."jellyfinMediaId"=? LIMIT 1"#,
            vec![SqlArg::Text(media_id.to_owned())],
        )
    } else {
        (
            r#"SELECT m."id",m."serverId",m."durationMs" FROM "Media" m LEFT JOIN "Server" s ON s."id"=m."serverId" WHERE m."jellyfinMediaId"=? AND (m."serverId"=? OR s."jellyfinServerId"=?) LIMIT 1"#,
            vec![
                SqlArg::Text(media_id.to_owned()),
                SqlArg::Text(server_id.to_owned()),
                SqlArg::Text(server_id.to_owned()),
            ],
        )
    };

    let Ok(media_rows) = query_json_rows(db, sql, &args).await else {
        return json_error(StatusCode::NOT_FOUND, "Media not found");
    };
    let Some(media) = media_rows.into_iter().next() else {
        return json_error(StatusCode::NOT_FOUND, "Media not found");
    };
    let internal_id = media_string(media.get("id")).to_owned();
    let srv_id = media_string(media.get("serverId")).to_owned();
    let duration_val = media.get("durationMs").cloned().unwrap_or(Value::Null);

    let sess_sql = r#"SELECT p."id",p."userId",p."eventSource",p."sourceEventId",p."durationWatched",p."startedAt",p."endedAt",u."username",u."jellyfinUserId" FROM "PlaybackHistory" p LEFT JOIN "User" u ON u."id"=p."userId" WHERE p."mediaId"=? ORDER BY p."startedAt" DESC"#;
    let Ok(sess_rows) = query_json_rows(db, sess_sql, &[SqlArg::Text(internal_id)]).await else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Erreur de lecture.");
    };

    let pids: Vec<String> = sess_rows
        .iter()
        .map(|r| media_string(r.get("id")).to_owned())
        .collect();
    let mut event_map: HashMap<String, Vec<Value>> = HashMap::new();
    if !pids.is_empty() {
        let marks = vec!["?"; pids.len()].join(",");
        let evt_sql = format!(
            r#"SELECT "id","playbackId","eventType","positionMs","metadata","createdAt" FROM "TelemetryEvent" WHERE "playbackId" IN ({marks}) ORDER BY "positionMs" ASC"#
        );
        let evt_args: Vec<SqlArg> = pids.into_iter().map(SqlArg::Text).collect();
        if let Ok(evt_rows) = query_json_rows(db, &evt_sql, &evt_args).await {
            for e in evt_rows {
                let pid = media_string(e.get("playbackId")).to_owned();
                event_map.entry(pid).or_default().push(json!({
                    "id": media_string(e.get("id")),
                    "playbackId": media_string(e.get("playbackId")),
                    "eventType": media_string(e.get("eventType")),
                    "positionMs": e.get("positionMs").cloned().unwrap_or(json!(0)),
                    "metadata": e.get("metadata").cloned().unwrap_or(Value::Null),
                    "createdAt": media_string(e.get("createdAt")),
                }));
            }
        }
    }

    let sessions: Vec<Value> = sess_rows
        .into_iter()
        .map(|s| {
            let sid = media_string(s.get("id")).to_owned();
            let evts = event_map.remove(&sid).unwrap_or_default();
            json!({
                "id": sid,
                "userId": media_string(s.get("userId")),
                "eventSource": media_string(s.get("eventSource")),
                "sourceEventId": s.get("sourceEventId").cloned().unwrap_or(Value::Null),
                "durationWatched": s.get("durationWatched").cloned().unwrap_or(json!(0)),
                "startedAt": media_string(s.get("startedAt")),
                "endedAt": s.get("endedAt").cloned().unwrap_or(Value::Null),
                "user": {
                    "username": media_string(s.get("username")),
                    "jellyfinUserId": media_string(s.get("jellyfinUserId")),
                },
                "telemetryEvents": evts,
            })
        })
        .collect();

    json_response(
        StatusCode::OK,
        &json!({
            "mediaId": media_id,
            "serverId": srv_id,
            "durationMs": duration_val,
            "sessions": sessions,
        }),
    )
}

async fn telemetry_for_playback(db: &Database, playback_id: &str) -> Response {
    let sql = r#"SELECT "id","eventType","positionMs","metadata","createdAt" FROM "TelemetryEvent" WHERE "playbackId"=? ORDER BY "positionMs" ASC LIMIT 500"#;
    let Ok(rows) = query_json_rows(db, sql, &[SqlArg::Text(playback_id.to_owned())]).await else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Erreur de lecture.");
    };
    let events: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": media_string(r.get("id")),
                "eventType": media_string(r.get("eventType")),
                "positionMs": r.get("positionMs").cloned().unwrap_or(json!(0)),
                "metadata": r.get("metadata").cloned().unwrap_or(Value::Null),
                "createdAt": media_string(r.get("createdAt")),
            })
        })
        .collect();
    json_response(StatusCode::OK, &json!({ "events": events }))
}
