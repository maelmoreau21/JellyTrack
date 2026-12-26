//! Admin remote stream control commands (`POST /api/jellyfin/kill-stream`, `send-message`).
//!
//! Mirrors Go's `killStream` and `sendMessage` in `internal/api/stream_handlers.go`.

use std::time::Duration;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use jellytrack_auth::Principal;
use jellytrack_db::Database;
use jellytrack_jellyfin::http::upstream_client;
use serde::Deserialize;
use serde_json::json;

use crate::audit::record_audit;
use crate::multiserver::server_endpoint;
use crate::responses::{json_error, json_response};
use crate::state::AppState;

const MAX_COMMAND_BODY_BYTES: usize = 8192;
const STREAM_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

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
    body: Bytes,
) -> Response {
    stream_command(&state, &principal, &body, true).await
}

/// `POST /api/jellyfin/send-message` (admin-protected)
pub async fn send_message(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    body: Bytes,
) -> Response {
    stream_command(&state, &principal, &body, false).await
}

async fn stream_command(
    state: &AppState,
    principal: &Principal,
    raw_body: &[u8],
    stop: bool,
) -> Response {
    let outcome = match parse_command(raw_body, stop) {
        Ok(command) => run_command(state, principal, &command, stop).await,
        Err(refusal) => Err(refusal),
    };
    match outcome {
        Ok(()) => json_response(StatusCode::OK, &json!({ "ok": true })),
        Err((status, message)) => json_error(status, message),
    }
}

type Refusal = (StatusCode, &'static str);

fn parse_command(raw_body: &[u8], stop: bool) -> Result<StreamCommandBody, Refusal> {
    const SESSION_REQUIRED: Refusal = (StatusCode::BAD_REQUEST, "sessionId requis.");
    if raw_body.len() > MAX_COMMAND_BODY_BYTES {
        return Err(SESSION_REQUIRED);
    }
    let mut body: StreamCommandBody =
        serde_json::from_slice(raw_body).map_err(|_| SESSION_REQUIRED)?;
    if body.session_id.trim().is_empty() {
        return Err(SESSION_REQUIRED);
    }
    if body.text.is_empty() {
        body.text = std::mem::take(&mut body.message);
    }
    if !stop && body.text.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "Message requis."));
    }
    if body.timeout_ms == 0 {
        body.timeout_ms = 10_000;
    }
    if !(1_000..=300_000).contains(&body.timeout_ms) {
        return Err((StatusCode::BAD_REQUEST, "Durée du message invalide."));
    }
    Ok(body)
}

async fn run_command(
    state: &AppState,
    principal: &Principal,
    command: &StreamCommandBody,
    stop: bool,
) -> Result<(), Refusal> {
    let sessions = find_session_servers(&state.db, &command.session_id, &command.server_id)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de retrouver la session.",
            )
        })?;
    let (server_id, base_url, api_key) = match sessions.as_slice() {
        [session] => session,
        [] => return Err((StatusCode::NOT_FOUND, "Session introuvable.")),
        _ => {
            return Err((
                StatusCode::CONFLICT,
                "Session ambiguë : précisez le serveur.",
            ));
        }
    };
    if api_key.is_empty() {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "Jellyfin non configuré."));
    }

    send_command(base_url, api_key, command, stop).await?;
    if stop {
        forget_session(&state.db, server_id, &command.session_id)
            .await
            .map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Lecture arrêtée, mais état local non actualisé.",
                )
            })?;
    }

    let action = if stop {
        "stream.stopped"
    } else {
        "stream.message_sent"
    };
    record_audit(
        state,
        Some(principal),
        action,
        Some(&command.session_id),
        Some(&json!({ "serverId": server_id })),
    )
    .await;
    Ok(())
}

/// Finds the servers that play `session_id`, as `(server id, address, API key)`.
async fn find_session_servers(
    db: &Database,
    session_id: &str,
    server_id: &str,
) -> Result<Vec<(String, String, String)>, sqlx::Error> {
    let sql = db.bind(
        r#"SELECT a."serverId",s."url",COALESCE(s."jellyfinApiKey",'') FROM "ActiveStream" a JOIN "Server" s ON s."id"=a."serverId" WHERE a."sessionId"=? AND a."serverId"=COALESCE(NULLIF(?,''),a."serverId")"#,
    );
    match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(session_id)
                .bind(server_id)
                .fetch_all(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(session_id)
                .bind(server_id)
                .fetch_all(pool)
                .await
        }
    }
}

async fn send_command(
    base_url: &str,
    api_key: &str,
    command: &StreamCommandBody,
    stop: bool,
) -> Result<(), Refusal> {
    let session = command.session_id.as_str();
    let (target, payload) = if stop {
        let target = server_endpoint(base_url, &["Sessions", session, "Playing", "Stop"]);
        (target, String::new())
    } else {
        let message = json!({
            "Text": command.text,
            "Header": command.header,
            "TimeoutMs": command.timeout_ms,
        });
        let target = server_endpoint(base_url, &["Sessions", session, "Message"]);
        (target, message.to_string())
    };
    let target = target.ok_or((StatusCode::BAD_REQUEST, "Adresse Jellyfin invalide."))?;

    let response = upstream_client(&target)
        .map_err(|_| (StatusCode::BAD_REQUEST, "Commande invalide."))?
        .post(target)
        .timeout(STREAM_COMMAND_TIMEOUT)
        .header(
            "Authorization",
            format!(r#"MediaBrowser Token="{api_key}""#),
        )
        .header("Content-Type", "application/json")
        .body(payload)
        .send()
        .await
        .map_err(|_| (StatusCode::BAD_GATEWAY, "Jellyfin n'a pas répondu."))?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err((StatusCode::BAD_GATEWAY, "Jellyfin a refusé la commande."))
    }
}

async fn forget_session(
    db: &Database,
    server_id: &str,
    session_id: &str,
) -> Result<(), sqlx::Error> {
    let sql = db.bind(r#"DELETE FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#);
    match db {
        Database::Sqlite(pool) => sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(server_id)
            .bind(session_id)
            .execute(pool)
            .await
            .map(|_| ()),
        Database::Postgres(pool) => sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(server_id)
            .bind(session_id)
            .execute(pool)
            .await
            .map(|_| ()),
    }
}
