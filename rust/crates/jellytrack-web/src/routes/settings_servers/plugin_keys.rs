//! Plugin API key lifecycle and server-scoped `jts4.` key issuance routes.
//!
//! Mirrors Go's `internal/api/settings_servers.go` (`recoveredServerPluginKey`,
//! `recoveredPluginKeyInfo`, `recoveredRotatePluginKey`) and `revokePluginApiKey`
//! in `internal/api/admin_handlers.go`.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, PRAGMA};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use chrono::Utc;
use jellytrack_auth::AdminPrincipal;
use jellytrack_core::security::{plugin_online, plugin_timeout_from_env_or_interval};
use jellytrack_db::{Database, parse_time};
use jellytrack_plugin::{revoke_global_plugin_key, rotate_global_plugin_key, scoped_key};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::audit::record_audit;
use crate::responses::{first_non_empty, json_error, json_response};
use crate::state::AppState;

const MAX_PLUGIN_KEY_BODY_BYTES: usize = 4_096;

/// Masks any non-empty secret string matching Go's `maskedConfigurationSecret`.
pub fn masked_secret(value: &str) -> &'static str {
    if value.is_empty() {
        ""
    } else {
        "••••••••"
    }
}

/// Evaluates whether the Jellyfin plugin is online using `PLUGIN_HEARTBEAT_TIMEOUT_SEC`
/// or `2.5x` the latest reported `heartbeatIntervalSeconds` from `SystemHealthEvent`.
pub async fn plugin_is_connected(db: &Database, last_seen: Option<&str>) -> bool {
    let Some(seen_raw) = last_seen.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Ok(seen_dt) = parse_time(seen_raw) else {
        return false;
    };
    let env_override = std::env::var("PLUGIN_HEARTBEAT_TIMEOUT_SEC").ok();
    let reported_interval = if env_override
        .as_deref()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .is_some_and(|v| v > 0)
    {
        None
    } else {
        latest_heartbeat_interval_secs(db).await
    };
    let timeout = plugin_timeout_from_env_or_interval(env_override.as_deref(), reported_interval);
    plugin_online(seen_dt, Utc::now(), timeout)
}

async fn latest_heartbeat_interval_secs(db: &Database) -> Option<u64> {
    let details_raw: Option<String> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(
            r#"SELECT "details" FROM "SystemHealthEvent" WHERE "source"='monitor' AND "kind"='monitor_ping' ORDER BY "createdAt" DESC LIMIT 1"#,
        )
        .fetch_optional(pool)
        .await
        .ok()
        .flatten(),
        Database::Postgres(pool) => sqlx::query_scalar(
            r#"SELECT "details"::text FROM "SystemHealthEvent" WHERE "source"='monitor' AND "kind"='monitor_ping' ORDER BY "createdAt" DESC LIMIT 1"#,
        )
        .fetch_optional(pool)
        .await
        .ok()
        .flatten(),
    };
    let details: Value = serde_json::from_str(details_raw.as_deref()?).ok()?;
    details
        .get("heartbeatIntervalSeconds")
        .and_then(Value::as_u64)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerPluginKeyInput {
    #[serde(default)]
    id: String,
    #[serde(default)]
    server_id: String,
    #[serde(default)]
    jellyfin_server_id: String,
    #[serde(default)]
    regenerate: bool,
}

/// `POST /api/settings/jellyfin-servers/plugin-key` — issues a deterministic server-scoped
/// `jts4.` token without rotating the stored root key unless missing or `regenerate: true`.
#[allow(clippy::too_many_lines)]
pub async fn issue_server_plugin_key(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_PLUGIN_KEY_BODY_BYTES {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    }
    let Ok(input) = serde_json::from_slice::<ServerPluginKeyInput>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    };

    let mut id = first_non_empty(&[Some(&input.id), Some(&input.server_id)]);
    let jf_search = input.jellyfin_server_id.trim();
    if id.is_empty() && jf_search.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Serveur requis.");
    }

    let (query, search) = if id.is_empty() {
        (
            state.db.bind(
                r#"SELECT "id","jellyfinServerId","name","url" FROM "Server" WHERE "jellyfinServerId"=?"#,
            ),
            jf_search.to_owned(),
        )
    } else {
        (
            state
                .db
                .bind(r#"SELECT "id","jellyfinServerId","name","url" FROM "Server" WHERE "id"=?"#),
            id.clone(),
        )
    };

    let row: Result<Option<(String, String, String, String)>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            sqlx::query_as(&query)
                .bind(&search)
                .fetch_optional(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_as(&query)
                .bind(&search)
                .fetch_optional(pool)
                .await
        }
    };
    let Ok(Some((found_id, jid, name, server_url))) = row else {
        return json_error(StatusCode::NOT_FOUND, "Serveur introuvable.");
    };
    id = found_id;

    let current_res: Result<Option<Option<String>>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(r#"SELECT "pluginApiKey" FROM "GlobalSettings" WHERE "id"='global'"#)
                .fetch_optional(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(r#"SELECT "pluginApiKey" FROM "GlobalSettings" WHERE "id"='global'"#)
                .fetch_optional(pool)
                .await
        }
    };
    let Ok(current_opt) = current_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lire la clé plugin.",
        );
    };
    let mut current = current_opt.flatten().unwrap_or_default();

    if current.is_empty() || input.regenerate {
        if rotate_global_plugin_key(&state.db).await.is_err() {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de renouveler la clé.",
            );
        }
        let reloaded: Result<Option<String>, sqlx::Error> = match &state.db {
            Database::Sqlite(pool) => {
                sqlx::query_scalar(
                    r#"SELECT "pluginApiKey" FROM "GlobalSettings" WHERE "id"='global'"#,
                )
                .fetch_one(pool)
                .await
            }
            Database::Postgres(pool) => {
                sqlx::query_scalar(
                    r#"SELECT "pluginApiKey" FROM "GlobalSettings" WHERE "id"='global'"#,
                )
                .fetch_one(pool)
                .await
            }
        };
        match reloaded {
            Ok(Some(hash)) if !hash.is_empty() => current = hash,
            _ => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire la clé.",
                );
            }
        }
        record_audit(
            &state,
            Some(&principal),
            &headers,
            None,
            "plugin.key.generated",
            None,
            None,
        )
        .await;
    }

    let details = json!({ "jellyfinServerId": jid });
    record_audit(
        &state,
        Some(&principal),
        &headers,
        None,
        "plugin.key.scoped_issued",
        Some(&name),
        Some(&details),
    )
    .await;

    let Ok(token) = scoped_key(&current, &jid) else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de générer la clé.",
        );
    };

    let mut resp = json_response(
        StatusCode::OK,
        &json!({
            "pluginApiKey": token,
            "pluginEndpointPath": "/api/plugin/events",
            "server": {
                "id": id,
                "jellyfinServerId": jid,
                "name": name,
                "url": server_url,
            },
        }),
    );
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut()
        .insert(PRAGMA, HeaderValue::from_static("no-cache"));
    resp
}

/// `GET /api/plugin/api-key` — returns plugin API key status & rotation metadata without
/// ever exposing the stored hash.
pub async fn get_plugin_api_key(State(state): State<AppState>) -> Response {
    type KeyInfoRow = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );

    let row_res: Result<Option<KeyInfoRow>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(
            r#"SELECT "pluginApiKey","pluginPreviousApiKey","pluginPreviousApiKeyExpiresAt","pluginKeyCreatedAt","pluginKeyExpiresAt","pluginLastSeen","pluginVersion","pluginServerName" FROM "GlobalSettings" WHERE "id"='global'"#,
        )
        .fetch_optional(pool)
        .await,
        Database::Postgres(pool) => sqlx::query_as(
            r#"SELECT "pluginApiKey","pluginPreviousApiKey","pluginPreviousApiKeyExpiresAt"::text,"pluginKeyCreatedAt"::text,"pluginKeyExpiresAt"::text,"pluginLastSeen"::text,"pluginVersion","pluginServerName" FROM "GlobalSettings" WHERE "id"='global'"#,
        )
        .fetch_optional(pool)
        .await,
    };

    let Ok(row_opt) = row_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lire le plugin.",
        );
    };
    let (key, previous, grace, created, expires, seen, version, name) =
        row_opt.unwrap_or((None, None, None, None, None, None, None, None));

    let has_key = key.as_deref().is_some_and(|s| !s.is_empty());
    let connected = plugin_is_connected(&state.db, seen.as_deref()).await;
    let old_active = previous.as_deref().is_some_and(|s| !s.is_empty())
        && grace
            .as_deref()
            .and_then(|raw| parse_time(raw).ok())
            .is_some_and(|dt| dt > Utc::now());

    let expires_in_days: Option<i64> = expires
        .as_deref()
        .and_then(|raw| parse_time(raw).ok())
        .map(|dt| (dt - Utc::now()).num_hours() / 24);

    json_response(
        StatusCode::OK,
        &json!({
            "hasApiKey": has_key,
            "hasKey": has_key,
            "pluginLastSeen": seen.filter(|s| !s.is_empty()),
            "pluginVersion": version.filter(|s| !s.is_empty()),
            "pluginServerName": name.filter(|s| !s.is_empty()),
            "isConnected": connected,
            "keyCreatedAt": created.filter(|s| !s.is_empty()),
            "keyExpiresAt": expires.filter(|s| !s.is_empty()),
            "previousKeyGraceUntil": grace.filter(|s| !s.is_empty()),
            "previousKeyActive": old_active,
            "expiresInDays": expires_in_days,
            "autoRotated": false,
        }),
    )
}

type KeyMetaRow = (Option<String>, Option<String>, Option<String>);

/// `POST /api/plugin/api-key` — rotates the global plugin API key and returns the new raw key once.
pub async fn rotate_plugin_api_key(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    headers: HeaderMap,
) -> Response {
    let Ok(raw_key) = rotate_global_plugin_key(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de renouveler la clé.",
        );
    };
    state.plugin.key_cache().invalidate_all();

    record_audit(
        &state,
        Some(&principal),
        &headers,
        None,
        "plugin.key.rotated",
        None,
        None,
    )
    .await;

    let meta_res: Result<KeyMetaRow, sqlx::Error> = match &state.db {
            Database::Sqlite(pool) => sqlx::query_as(
                r#"SELECT "pluginKeyCreatedAt","pluginKeyExpiresAt","pluginPreviousApiKeyExpiresAt" FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_one(pool)
            .await,
            Database::Postgres(pool) => sqlx::query_as(
                r#"SELECT "pluginKeyCreatedAt"::text,"pluginKeyExpiresAt"::text,"pluginPreviousApiKeyExpiresAt"::text FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_one(pool)
            .await,
        };
    let Ok((created, expires, grace)) = meta_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lire les métadonnées.",
        );
    };

    json_response(
        StatusCode::OK,
        &json!({
            "success": true,
            "apiKey": raw_key,
            "pluginApiKey": raw_key,
            "hasApiKey": true,
            "keyCreatedAt": created.filter(|s| !s.is_empty()),
            "keyExpiresAt": expires.filter(|s| !s.is_empty()),
            "previousKeyGraceUntil": grace.filter(|s| !s.is_empty()),
        }),
    )
}

/// `DELETE /api/plugin/api-key` — revokes active and previous plugin API keys immediately.
pub async fn revoke_plugin_api_key(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    headers: HeaderMap,
) -> Response {
    if revoke_global_plugin_key(&state.db).await.is_err() {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de révoquer la clé plugin.",
        );
    }
    state.plugin.key_cache().invalidate_all();

    record_audit(
        &state,
        Some(&principal),
        &headers,
        None,
        "plugin.key.revoked",
        None,
        None,
    )
    .await;

    json_response(StatusCode::OK, &json!({ "success": true }))
}
