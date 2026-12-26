//! Multi-server helpers: server probes, connection states, profile lookup,
//! and concurrent remote Jellyfin session fan-out.
//!
//! Mirrors Go's `internal/api/multiserver.go` and `multiserver_sessions.go`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use jellytrack_auth::{AccountIdentity, Principal, jellyfin_id_forms, resolve_account};
use jellytrack_core::provider::{
    ProviderCredentials, ProviderError, ProviderKind, ProviderServerInfo,
};
use jellytrack_core::security::validate_safe_server_url;
use jellytrack_db::{Database, DbError, api_time};
use jellytrack_jellyfin::{Client as JellyfinClient, ProviderRegistry, Session};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use url::Url;

use crate::responses::first_non_empty;
use crate::state::AppState;

const REMOTE_SESSION_TIMEOUT: Duration = Duration::from_secs(15);
const REMOTE_SESSION_CONCURRENCY: usize = 4;

/// Asks a media server who it is, within `limit`.
pub async fn probe_server(
    kind: ProviderKind,
    address: &str,
    api_key: &str,
    limit: Duration,
) -> Result<ProviderServerInfo, ProviderError> {
    let credentials = ProviderCredentials {
        base_url: address.to_owned(),
        api_key: api_key.to_owned(),
    };
    let provider = ProviderRegistry::open(kind, &credentials)?;
    tokio::time::timeout(limit, provider.system_info())
        .await
        .map_err(|_| ProviderError::Unavailable("server did not answer in time".to_owned()))?
}

/// Builds the address of `segments` below a configured media server, or `None`
/// when that server address is not allowed.
pub(crate) fn server_endpoint(base_url: &str, segments: &[&str]) -> Option<Url> {
    let mut url = validate_safe_server_url(base_url).ok()?;
    url.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .extend(segments);
    Some(url)
}

/// Returns a map of internal `Server.id` -> `Server.name`.
pub async fn server_names(db: &Database) -> Result<HashMap<String, String>, DbError> {
    let sql = r#"SELECT "id", "name" FROM "Server""#;
    let rows: Vec<(String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
    };
    Ok(rows.into_iter().collect())
}

/// Per-server connectivity summary joined from `Server` and `ServerConnectionState`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConnectionInfo {
    /// Internal server ID.
    pub id: String,
    /// Server display name.
    pub name: String,
    /// Whether the server is active.
    pub is_active: bool,
    /// Connection status (`"online"`, `"offline"`, `"unknown"`, etc.).
    pub status: String,
    /// Last measured round-trip latency in milliseconds.
    pub latency_ms: Option<i64>,
    /// Timestamp of last successful connection.
    pub last_connected_at: Option<String>,
    /// Timestamp of last connection attempt.
    pub last_attempt_at: Option<String>,
}

/// Queries per-server connectivity summaries ordered by `(name, id)`.
pub async fn server_connection_info(db: &Database) -> Result<Vec<ServerConnectionInfo>, DbError> {
    type RowTuple = (
        String,
        String,
        bool,
        String,
        Option<i64>,
        Option<String>,
        Option<String>,
    );

    let sql = r#"SELECT s."id", s."name", s."isActive", COALESCE(c."status", 'unknown') AS "status", c."latencyMs", CAST(c."lastConnectedAt" AS TEXT), CAST(c."lastAttemptAt" AS TEXT) FROM "Server" s LEFT JOIN "ServerConnectionState" c ON c."serverId"=s."id" ORDER BY s."name", s."id""#;

    let rows: Vec<RowTuple> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
    };

    Ok(rows
        .into_iter()
        .map(
            |(id, name, is_active, status, latency_ms, last_connected_at, last_attempt_at)| {
                ServerConnectionInfo {
                    id,
                    name,
                    is_active,
                    status,
                    latency_ms,
                    last_connected_at: last_connected_at.map(api_time),
                    last_attempt_at: last_attempt_at.map(api_time),
                }
            },
        )
        .collect())
}

/// Resolves an account by exact internal ID first, then unambiguous Jellyfin ID or username.
///
/// Mirrors Go's `Handler.resolveProfileAccount(r, id)`.
pub async fn resolve_profile_account(
    db: &Database,
    id: &str,
    server_id: Option<&str>,
) -> Result<AccountIdentity, String> {
    let forms = jellyfin_id_forms(id);
    let marks = vec!["?"; forms.len()].join(",");
    let mut where_clause = format!(
        r#"(u."id"=? OR LOWER(u."jellyfinUserId") IN ({marks}) OR LOWER(u."username")=LOWER(?))"#
    );
    let mut args: Vec<String> = Vec::with_capacity(forms.len() + 5);
    args.push(id.to_owned());
    args.extend(forms);
    args.push(id.to_owned());

    if let Some(srv) = server_id.filter(|s| !s.is_empty()) {
        where_clause.push_str(r#" AND (u."serverId"=? OR s."jellyfinServerId"=?)"#);
        args.push(srv.to_owned());
        args.push(srv.to_owned());
    }
    args.push(id.to_owned());

    let raw_sql = format!(
        r#"SELECT u."id", u."serverId", u."jellyfinUserId", u."username", s."name" FROM "User" u JOIN "Server" s ON s."id"=u."serverId" WHERE {where_clause} ORDER BY CASE WHEN u."id"=? THEN 0 ELSE 1 END LIMIT 2"#
    );
    let bound = db.bind(&raw_sql);

    let rows: Vec<(String, String, String, String, String)> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*bound));
            for arg in &args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await.map_err(|e| e.to_string())?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*bound));
            for arg in &args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await.map_err(|e| e.to_string())?
        }
    };

    if rows.is_empty() || (rows.len() > 1 && rows[0].0 != id) {
        return Err("ambiguous or missing account".to_owned());
    }

    let (row_id, row_server_id, row_jf_id, row_username, row_server_name) = rows
        .into_iter()
        .next()
        .ok_or_else(|| "ambiguous or missing account".to_owned())?;

    Ok(AccountIdentity {
        id: row_id,
        server_id: row_server_id,
        server_name: row_server_name,
        jellyfin_user_id: row_jf_id,
        username: row_username,
    })
}

async fn fetch_server_sessions(url: &str, key: &str) -> Option<Vec<Session>> {
    let client = JellyfinClient::new(url, key).ok()?;
    tokio::time::timeout(REMOTE_SESSION_TIMEOUT, client.sessions())
        .await
        .ok()?
        .ok()
}

fn session_json(session: &Session, server_id: &str, server_name: &str) -> Value {
    json!({
        "Id": session.id,
        "UserId": session.user_id,
        "UserName": session.user_name,
        "Client": session.client,
        "DeviceName": session.device_name,
        "NowPlayingItem": session.now_playing_item,
        "PlayState": session.play_state,
        "RemoteEndPoint": session.remote_end_point,
        "serverId": server_id,
        "serverName": server_name,
        "serverStatus": "online",
    })
}

/// Fetches live Jellyfin sessions across all selected active servers with bounded concurrency.
///
/// Mirrors Go's `Handler.remoteSessions(w, r)` returning `(StatusCode, JSON payload)`.
pub async fn fetch_remote_sessions(
    state: &AppState,
    principal: Option<&Principal>,
    scope: &[String],
) -> Result<(StatusCode, Value), (StatusCode, String)> {
    let sql = r#"SELECT "id", "name", "url", COALESCE("jellyfinApiKey", '') FROM "Server" WHERE "isActive"=TRUE"#;
    let mut rows: Vec<(String, String, String, String)> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await.map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Cannot read servers".to_owned(),
            )
        })?,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await.map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Cannot read servers".to_owned(),
            )
        })?,
    };

    let selected: HashSet<&str> = scope.iter().map(String::as_str).collect();
    let own = if let Some(p) = principal
        && !p.is_admin()
    {
        let account = resolve_account(&state.db, p)
            .await
            .map_err(|_| (StatusCode::FORBIDDEN, "Forbidden".to_owned()))?;
        Some(account)
    } else {
        None
    };

    let env_url = std::env::var("JELLYFIN_URL").unwrap_or_default();
    if rows.is_empty() && own.is_none() && scope.is_empty() && !env_url.is_empty() {
        let k1 = std::env::var("JELLYFIN_API_KEY").ok();
        let k2 = std::env::var("JELLYTRACK_JELLYFIN_API_KEY").ok();
        rows.push((
            String::new(),
            "Jellyfin".to_owned(),
            env_url,
            first_non_empty(&[k1.as_deref(), k2.as_deref()]),
        ));
    }

    let semaphore = Arc::new(Semaphore::new(REMOTE_SESSION_CONCURRENCY));
    let mut join_set = JoinSet::new();
    let mut targets = 0_usize;

    for (id, name, url, key) in rows {
        if (!selected.is_empty() && !selected.contains(id.as_str()))
            || own.as_ref().is_some_and(|a| a.server_id != id)
        {
            continue;
        }
        targets += 1;
        let sem = Arc::clone(&semaphore);
        let own_forms = own.as_ref().map(|a| jellyfin_id_forms(&a.jellyfin_user_id));

        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await;
            let sessions = fetch_server_sessions(&url, &key).await.map(|sessions| {
                sessions
                    .into_iter()
                    .filter(|session| {
                        own_forms.as_ref().is_none_or(|forms| {
                            forms
                                .iter()
                                .any(|form| session.user_id.eq_ignore_ascii_case(form))
                        })
                    })
                    .map(|session| session_json(&session, &id, &name))
                    .collect::<Vec<_>>()
            });
            (id, sessions)
        });
    }

    let mut items = Vec::new();
    let mut failed = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok((id, outcome)) = res {
            match outcome {
                Some(mut entries) => items.append(&mut entries),
                None => failed.push(id),
            }
        }
    }

    if targets > 0 && failed.len() == targets {
        return Ok((
            StatusCode::BAD_GATEWAY,
            json!({
                "error": "Jellyfin unavailable",
                "items": items,
                "failedServers": failed,
            }),
        ));
    }

    Ok((
        StatusCode::OK,
        json!({
            "items": items,
            "failedServers": failed,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::server_endpoint;

    #[test]
    fn server_endpoint_keeps_the_base_path_and_escapes_segments() {
        let build = |base: &str| {
            server_endpoint(base, &["Items", "a/b c"]).map(|url| url.as_str().to_owned())
        };
        assert_eq!(
            build("http://127.0.0.1:8096/jellyfin/").as_deref(),
            Some("http://127.0.0.1:8096/jellyfin/Items/a%2Fb%20c")
        );
        assert_eq!(build("http://169.254.169.254"), None);
    }
}
