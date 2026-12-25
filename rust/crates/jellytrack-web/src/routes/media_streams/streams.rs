//! Live streams, playback telemetry, Jellyfin remote sessions, and stream command handlers.
//!
//! Mirrors Go's `internal/api/stream_handlers.go`, `internal/api/stream_recovery.go`,
//! and `internal/api/multiserver_sessions.go`.

use std::collections::HashMap;
use std::time::Duration;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::{Principal, resolve_account};
use jellytrack_core::security::validate_safe_server_url;
use jellytrack_db::{Database, bind_query};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row as _;

use crate::audit::record_audit;
use crate::filters::get_server_scope;
use crate::library_access::library_access_clause;
use crate::multiserver::{fetch_remote_sessions, server_connection_info, server_names};
use crate::responses::{json_error, json_response, query_map};
use crate::routes::media_streams::proxy::build_safe_http_client;
use crate::routes::media_streams::sql_rows::{SqlArg, media_string, query_json_rows};
use crate::state::AppState;

const MAX_COMMAND_BODY_BYTES: usize = 8192;
const STREAM_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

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
#[allow(clippy::too_many_lines)]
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

    let Ok(rows) = query_json_rows(&state.db, &base_sql, &args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les flux en direct.",
        );
    };

    let Ok(names) = server_names(&state.db).await else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Cannot read servers");
    };
    let Ok(connections) = server_connection_info(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Cannot read server health",
        );
    };
    let states: HashMap<String, String> =
        connections.into_iter().map(|c| (c.id, c.status)).collect();

    let mut total_bandwidth_mbps = 0.0_f64;
    let mut bandwidth_measured_streams = 0_usize;
    let mut out = Vec::with_capacity(rows.len());

    for row in rows {
        let pos_ticks = row
            .get("positionTicks")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let dur_ms = row.get("durationMs").and_then(Value::as_i64).unwrap_or(0);
        let progress_percent = if pos_ticks > 0 && dur_ms > 0 {
            let run_ticks = dur_ms.saturating_mul(10_000);
            ((pos_ticks.saturating_mul(100)) / run_ticks).min(100)
        } else {
            0
        };

        let bitrate = row.get("bitrate").and_then(Value::as_i64);
        if let Some(br) = bitrate
            && br > 0
        {
            #[allow(clippy::cast_precision_loss)]
            {
                total_bandwidth_mbps += (br as f64) / 1_000_000.0;
            }
            bandwidth_measured_streams += 1;
        }

        let m_type = media_string(row.get("type")).to_owned();
        let jmid = media_string(row.get("jellyfinMediaId")).to_owned();
        let parent_id = media_string(row.get("parentId")).to_owned();
        let artist = media_string(row.get("artist")).to_owned();
        let server_id = media_string(row.get("serverId")).to_owned();

        let poster_item_id =
            if matches!(m_type.as_str(), "Audio" | "Track") && !parent_id.is_empty() {
                parent_id.clone()
            } else {
                jmid.clone()
            };

        let pause_val = row.get("pauseState").and_then(Value::as_str);
        let subtitle =
            profile_media_subtitle(&state, &principal, &server_id, &m_type, &parent_id, &artist)
                .await;

        out.push(json!({
            "id": media_string(row.get("id")),
            "serverId": server_id,
            "serverName": names.get(&server_id).cloned(),
            "serverStatus": states.get(&server_id).cloned(),
            "sessionId": media_string(row.get("sessionId")),
            "itemId": jmid,
            "jellyfinMediaId": jmid,
            "parentItemId": parent_id,
            "playMethod": media_string(row.get("playMethod")),
            "clientName": media_string(row.get("clientName")),
            "deviceName": media_string(row.get("deviceName")),
            "device": media_string(row.get("deviceName")),
            "ipAddress": media_string(row.get("ipAddress")),
            "country": media_string(row.get("country")),
            "city": media_string(row.get("city")),
            "user": media_string(row.get("username")),
            "mediaTitle": media_string(row.get("title")),
            "mediaSubtitle": subtitle,
            "mediaType": m_type,
            "albumArtist": row.get("artist").cloned().unwrap_or(Value::Null),
            "progressPercent": progress_percent,
            "isPaused": pause_val == Some("pause"),
            "pauseStateKnown": pause_val.is_some(),
            "bitrate": row.get("bitrate").cloned().unwrap_or(Value::Null),
            "videoCodec": row.get("videoCodec").cloned().unwrap_or(Value::Null),
            "audioCodec": row.get("audioCodec").cloned().unwrap_or(Value::Null),
            "audioLanguage": row.get("audioLanguage").cloned().unwrap_or(Value::Null),
            "subtitleLanguage": row.get("subtitleLanguage").cloned().unwrap_or(Value::Null),
            "subtitleCodec": row.get("subtitleCodec").cloned().unwrap_or(Value::Null),
            "resolution": row.get("resolution").cloned().unwrap_or(Value::Null),
            "transcodeFps": row.get("transcodeFps").cloned().unwrap_or(Value::Null),
            "playbackRate": row.get("playbackRate").cloned().unwrap_or(Value::Null),
            "playbackId": row.get("playbackId").cloned().unwrap_or(Value::Null),
            "userId": row.get("userId").cloned().unwrap_or(Value::Null),
            "mediaId": row.get("mediaId").cloned().unwrap_or(Value::Null),
            "posterItemId": poster_item_id,
            "startedAt": media_string(row.get("startedAt")),
        }));
    }

    let count = out.len();
    json_response(
        StatusCode::OK,
        &json!({
            "streams": out,
            "count": count,
            "totalBandwidthMbps": total_bandwidth_mbps,
            "bandwidthKnown": count == bandwidth_measured_streams,
            "bandwidthMeasuredStreams": bandwidth_measured_streams,
        }),
    )
}

async fn profile_media_subtitle(
    state: &AppState,
    principal: &Principal,
    server_id: &str,
    kind: &str,
    parent_id: &str,
    artist: &str,
) -> String {
    let access = library_access_clause(state, Some(principal), "m").await;
    let mut parent_title = String::new();
    let mut parent_parent = String::new();
    let mut parent_artist = String::new();

    if !parent_id.is_empty() {
        let sql = format!(
            r#"SELECT m."title",m."parentId",m."artist" FROM "Media" m WHERE m."serverId"=? AND m."jellyfinMediaId"=? AND ({}) LIMIT 1"#,
            access.clause
        );
        let mut args = vec![
            SqlArg::Text(server_id.to_owned()),
            SqlArg::Text(parent_id.to_owned()),
        ];
        args.extend(access.args.iter().cloned().map(SqlArg::Text));
        if let Ok(rows) = query_json_rows(&state.db, &sql, &args).await
            && let Some(row) = rows.first()
        {
            media_string(row.get("title")).clone_into(&mut parent_title);
            media_string(row.get("parentId")).clone_into(&mut parent_parent);
            media_string(row.get("artist")).clone_into(&mut parent_artist);
        }
    }

    if kind == "Episode" {
        let mut grandparent = String::new();
        if !parent_parent.is_empty() {
            let sql = format!(
                r#"SELECT m."title" FROM "Media" m WHERE m."serverId"=? AND m."jellyfinMediaId"=? AND ({}) LIMIT 1"#,
                access.clause
            );
            let mut args = vec![
                SqlArg::Text(server_id.to_owned()),
                SqlArg::Text(parent_parent),
            ];
            args.extend(access.args.iter().cloned().map(SqlArg::Text));
            if let Ok(rows) = query_json_rows(&state.db, &sql, &args).await
                && let Some(row) = rows.first()
            {
                media_string(row.get("title")).clone_into(&mut grandparent);
            }
        }
        if !grandparent.is_empty() && !parent_title.is_empty() {
            return format!("{grandparent} — {parent_title}");
        }
        if !grandparent.is_empty() {
            return grandparent;
        }
        return parent_title;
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StreamCommandBody {
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    server_id: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    header: String,
    #[serde(default)]
    timeout_ms: i64,
}

/// `POST /api/jellyfin/kill-stream` (admin-protected)
pub async fn kill_stream(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    stream_command(&state, &principal, &headers, &body, true).await
}

/// `POST /api/jellyfin/send-message` (admin-protected)
pub async fn send_message(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    stream_command(&state, &principal, &headers, &body, false).await
}

#[allow(clippy::too_many_lines)]
async fn stream_command(
    state: &AppState,
    principal: &Principal,
    headers: &HeaderMap,
    raw_body: &[u8],
    stop: bool,
) -> Response {
    if raw_body.len() > MAX_COMMAND_BODY_BYTES {
        return json_error(StatusCode::BAD_REQUEST, "sessionId requis.");
    }
    let Ok(mut body) = serde_json::from_slice::<StreamCommandBody>(raw_body) else {
        return json_error(StatusCode::BAD_REQUEST, "sessionId requis.");
    };
    if body.session_id.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "sessionId requis.");
    }
    if body.text.is_empty() {
        body.text = body.message;
    }
    if !stop && body.text.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Message requis.");
    }
    if body.timeout_ms == 0 {
        body.timeout_ms = 10_000;
    }
    if !(1_000..=300_000).contains(&body.timeout_ms) {
        return json_error(StatusCode::BAD_REQUEST, "Durée du message invalide.");
    }

    let mut sql = r#"SELECT a."serverId",s."url",s."jellyfinApiKey" FROM "ActiveStream" a JOIN "Server" s ON s."id"=a."serverId" WHERE a."sessionId"=?"#.to_owned();
    let mut args = vec![body.session_id.clone()];
    if !body.server_id.is_empty() {
        sql.push_str(r#" AND a."serverId"=?"#);
        args.push(body.server_id.clone());
    }
    let bound = bind_query(&sql, state.driver());
    let rows: Result<Vec<(String, String, Option<String>)>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query(&bound);
            for arg in &args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await.map(|rs| {
                rs.into_iter()
                    .map(|r| (r.get(0), r.get(1), r.get(2)))
                    .collect()
            })
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query(&bound);
            for arg in &args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await.map(|rs| {
                rs.into_iter()
                    .map(|r| (r.get(0), r.get(1), r.get(2)))
                    .collect()
            })
        }
    };
    let Ok(rows) = rows else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de retrouver la session.",
        );
    };
    if rows.is_empty() {
        return json_error(StatusCode::NOT_FOUND, "Session introuvable.");
    }
    if rows.len() != 1 {
        return json_error(
            StatusCode::CONFLICT,
            "Session ambiguë : précisez le serveur.",
        );
    }

    let (server_id, base_url, api_key) = &rows[0];
    let Some(api_key) = api_key.as_deref().filter(|k| !k.is_empty()) else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "Jellyfin non configuré.");
    };
    let Ok(mut target_url) = validate_safe_server_url(base_url) else {
        return json_error(StatusCode::BAD_REQUEST, "Adresse Jellyfin invalide.");
    };
    {
        let Ok(mut segments) = target_url.path_segments_mut() else {
            return json_error(StatusCode::BAD_REQUEST, "Adresse Jellyfin invalide.");
        };
        segments.pop_if_empty();
        segments.push("Sessions");
        segments.push(&body.session_id);
        if stop {
            segments.push("Playing");
            segments.push("Stop");
        } else {
            segments.push("Message");
        }
    }

    let Ok(client) = build_safe_http_client(&target_url, STREAM_COMMAND_TIMEOUT) else {
        return json_error(StatusCode::BAD_REQUEST, "Commande invalide.");
    };

    let payload = if stop {
        String::new()
    } else {
        json!({
            "Text": body.text,
            "Header": body.header,
            "TimeoutMs": body.timeout_ms,
        })
        .to_string()
    };

    let Ok(resp) = client
        .post(target_url)
        .header(
            "Authorization",
            format!(r#"MediaBrowser Token="{api_key}""#),
        )
        .header("Content-Type", "application/json")
        .body(payload)
        .send()
        .await
    else {
        return json_error(StatusCode::BAD_GATEWAY, "Jellyfin n'a pas répondu.");
    };
    if !resp.status().is_success() {
        return json_error(StatusCode::BAD_GATEWAY, "Jellyfin a refusé la commande.");
    }

    if stop {
        let del_sql = bind_query(
            r#"DELETE FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#,
            state.driver(),
        );
        let del_res = match &state.db {
            Database::Sqlite(pool) => sqlx::query(&del_sql)
                .bind(server_id)
                .bind(&body.session_id)
                .execute(pool)
                .await
                .map(|_| ()),
            Database::Postgres(pool) => sqlx::query(&del_sql)
                .bind(server_id)
                .bind(&body.session_id)
                .execute(pool)
                .await
                .map(|_| ()),
        };
        if del_res.is_err() {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Lecture arrêtée, mais état local non actualisé.",
            );
        }
    }

    let action = if stop {
        "stream.stopped"
    } else {
        "stream.message_sent"
    };
    let details = json!({ "serverId": server_id });
    record_audit(
        state,
        Some(principal),
        headers,
        None,
        action,
        Some(&body.session_id),
        Some(&details),
    )
    .await;

    json_response(StatusCode::OK, &json!({ "ok": true }))
}
