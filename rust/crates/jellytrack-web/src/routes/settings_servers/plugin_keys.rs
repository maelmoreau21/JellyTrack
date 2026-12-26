//! Plugin API key lifecycle and server-scoped `jts4.` key issuance routes.
//!
//! Mirrors Go's `internal/api/settings_servers.go` (`recoveredServerPluginKey`,
//! `recoveredPluginKeyInfo`, `recoveredRotatePluginKey`) and `revokePluginApiKey`
//! in `internal/api/admin_handlers.go`.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, PRAGMA};
use axum::http::{HeaderValue, StatusCode};
use axum::response::Response;
use chrono::Utc;
use jellytrack_auth::AdminPrincipal;
use jellytrack_core::security::plugin_online;
use jellytrack_db::{Database, api_time, parse_time};
use jellytrack_plugin::{revoke_global_plugin_key, rotate_global_plugin_key, scoped_key};
use serde::Deserialize;
use serde_json::json;

use crate::audit::record_audit;
use crate::responses::{first_non_empty, json_error, json_response, server_error};
use crate::routes::admin::security::resolve_plugin_timeout;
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

fn stored_time(raw: Option<String>) -> Option<String> {
    raw.filter(|s| !s.is_empty()).map(api_time)
}

/// Reports whether the plugin was seen within its heartbeat timeout.
pub async fn plugin_is_connected(db: &Database, last_seen: Option<&str>) -> bool {
    let Some(seen) = last_seen.and_then(|raw| parse_time(raw.trim()).ok()) else {
        return false;
    };
    plugin_online(seen, Utc::now(), resolve_plugin_timeout(db).await)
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
pub async fn issue_server_plugin_key(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    body: Bytes,
) -> Response {
    if body.len() > MAX_PLUGIN_KEY_BODY_BYTES {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    }
    let Ok(input) = serde_json::from_slice::<ServerPluginKeyInput>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    };

    let id = first_non_empty(&[Some(&input.id), Some(&input.server_id)]);
    let remote_id = input.jellyfin_server_id.trim();
    if id.is_empty() && remote_id.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Serveur requis.");
    }
    let Ok(Some((id, jid, name, server_url))) = find_server(&state.db, &id, remote_id).await else {
        return json_error(StatusCode::NOT_FOUND, "Serveur introuvable.");
    };

    let Ok(mut current) = read_root_key(&state.db).await else {
        return server_error("Impossible de lire la clé plugin.");
    };
    if current.is_empty() || input.regenerate {
        if rotate_global_plugin_key(&state.db).await.is_err() {
            return server_error("Impossible de renouveler la clé.");
        }
        current = read_root_key(&state.db).await.unwrap_or_default();
        if current.is_empty() {
            return server_error("Impossible de lire la clé.");
        }
        record_audit(&state, Some(&principal), "plugin.key.generated", None, None).await;
    }

    let details = json!({ "jellyfinServerId": jid });
    record_audit(
        &state,
        Some(&principal),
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

/// Finds a server by internal ID, or by remote ID when `id` is empty.
async fn find_server(
    db: &Database,
    id: &str,
    remote_id: &str,
) -> Result<Option<(String, String, String, String)>, sqlx::Error> {
    let (column, search) = if id.is_empty() {
        ("jellyfinServerId", remote_id)
    } else {
        ("id", id)
    };
    let sql = db.bind(format!(
        r#"SELECT "id","jellyfinServerId","name","url" FROM "Server" WHERE "{column}"=?"#
    ));
    match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(search)
                .fetch_optional(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(search)
                .fetch_optional(pool)
                .await
        }
    }
}

/// Reads the stored root key, empty when none was issued yet.
async fn read_root_key(db: &Database) -> Result<String, sqlx::Error> {
    let sql = r#"SELECT "pluginApiKey" FROM "GlobalSettings" WHERE "id"='global'"#;
    let key: Option<Option<String>> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await?,
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await?,
    };
    Ok(key.flatten().unwrap_or_default())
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

    let sql = r#"SELECT "pluginApiKey","pluginPreviousApiKey",CAST("pluginPreviousApiKeyExpiresAt" AS TEXT),CAST("pluginKeyCreatedAt" AS TEXT),CAST("pluginKeyExpiresAt" AS TEXT),CAST("pluginLastSeen" AS TEXT),"pluginVersion","pluginServerName" FROM "GlobalSettings" WHERE "id"='global'"#;
    let row_res: Result<Option<KeyInfoRow>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_optional(pool).await,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_optional(pool).await,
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
            "pluginLastSeen": stored_time(seen),
            "pluginVersion": version.filter(|s| !s.is_empty()),
            "pluginServerName": name.filter(|s| !s.is_empty()),
            "isConnected": connected,
            "keyCreatedAt": stored_time(created),
            "keyExpiresAt": stored_time(expires),
            "previousKeyGraceUntil": stored_time(grace),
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
) -> Response {
    let Ok(raw_key) = rotate_global_plugin_key(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de renouveler la clé.",
        );
    };
    state.plugin.key_cache().invalidate_all();

    record_audit(&state, Some(&principal), "plugin.key.rotated", None, None).await;

    let sql = r#"SELECT CAST("pluginKeyCreatedAt" AS TEXT),CAST("pluginKeyExpiresAt" AS TEXT),CAST("pluginPreviousApiKeyExpiresAt" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let meta_res: Result<KeyMetaRow, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_one(pool).await,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_one(pool).await,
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
            "keyCreatedAt": stored_time(created),
            "keyExpiresAt": stored_time(expires),
            "previousKeyGraceUntil": stored_time(grace),
        }),
    )
}

/// `DELETE /api/plugin/api-key` — revokes active and previous plugin API keys immediately.
pub async fn revoke_plugin_api_key(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
) -> Response {
    if revoke_global_plugin_key(&state.db).await.is_err() {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de révoquer la clé plugin.",
        );
    }
    state.plugin.key_cache().invalidate_all();

    record_audit(&state, Some(&principal), "plugin.key.revoked", None, None).await;

    json_response(StatusCode::OK, &json!({ "success": true }))
}
