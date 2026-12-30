//! Jellyfin server list (`GET /api/settings/jellyfin-servers`) and catalog sync trigger
//! (`POST /api/sync`).

use std::str::FromStr as _;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use jellytrack_auth::AdminPrincipal;
use jellytrack_core::provider::ProviderKind;
use jellytrack_db::{Database, api_time};
use jellytrack_jellyfin::{SyncResult, sync_all_servers};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::multiserver::probe_server;
use crate::responses::{json_error, json_response, server_error};
use crate::routes::settings_servers::plugin_keys::{masked_secret, plugin_is_connected};
use crate::state::AppState;

pub use super::servers_write::{
    delete_server_body, delete_server_by_id, save_server, update_server,
};

const MAX_SMALL_BODY_BYTES: usize = 4_096;
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const SYNC_TIMEOUT: Duration = Duration::from_mins(30);
const MAX_CONCURRENT_PROBES: usize = 4;

struct ServerConfig {
    id: String,
    jellyfin_server_id: String,
    name: String,
    url: String,
    api_key: String,
    allow_auth_fallback: bool,
    is_active: bool,
    provider: String,
}

type ServerListRow = (String, String, String, String, String, bool, bool, String);
type PluginStatusRow = (Option<String>, Option<String>, Option<String>);

/// `GET /api/settings/jellyfin-servers` — lists configured servers with live connectivity probes
/// and masked secrets.
pub async fn list_servers(State(state): State<AppState>) -> Response {
    let Ok(configs) = load_server_configs(&state.db).await else {
        return server_error("Impossible de lire les serveurs.");
    };
    let Ok(plugin_row) = load_plugin_status(&state.db).await else {
        return server_error("Impossible de lire le plugin.");
    };
    let (plugin_key, last_seen, plugin_version) = plugin_row.unwrap_or((None, None, None));
    let plugin_key_masked = masked_secret(plugin_key.as_deref().unwrap_or_default());
    let ready = !plugin_key_masked.is_empty();
    let connected = plugin_is_connected(&state.db, last_seen.as_deref()).await;

    let primary_url = std::env::var("JELLYFIN_URL")
        .ok()
        .map_or_default(|s| s.trim().trim_end_matches('/').to_owned());

    let total = configs.len();
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_PROBES));
    let mut join_set = JoinSet::new();
    for (idx, cfg) in configs.into_iter().enumerate() {
        let sem = Arc::clone(&semaphore);
        let is_primary = if primary_url.is_empty() {
            idx == 0
        } else {
            cfg.url.trim_end_matches('/') == primary_url
        };
        let db = state.db.clone();
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await;
            let mut item = json!({
                "id": cfg.id,
                "jellyfinServerId": cfg.jellyfin_server_id,
                "name": cfg.name,
                "url": cfg.url,
                "provider": cfg.provider,
                "isPrimary": is_primary,
                "hasApiKey": !cfg.api_key.is_empty(),
                "apiKeyMasked": masked_secret(&cfg.api_key),
                "isActive": cfg.is_active,
                "allowAuthFallback": cfg.allow_auth_fallback,
                "hasPluginKey": ready,
                "pluginKeyMasked": plugin_key_masked,
            });
            if let Some(fields) = item.as_object_mut() {
                fields.extend(connection_fields(&cfg).await);
                // The health page shows the same state as this one.
                if let Some(online) = match fields["connectionState"].as_str() {
                    Some("online") => Some(true),
                    Some("offline") => Some(false),
                    _ => None,
                } {
                    let _ = db.record_server_connection(&cfg.id, online, None).await;
                }
            }
            (idx, item)
        });
    }

    let mut ordered = vec![Value::Null; total];
    while let Some(res) = join_set.join_next().await {
        if let Ok((idx, val)) = res {
            ordered[idx] = val;
        }
    }

    json_response(
        StatusCode::OK,
        &json!({
            "servers": ordered,
            "isMultiMode": total >= 2,
            "pluginKeyReady": ready,
            "pluginLastSeen": last_seen.filter(|s| !s.is_empty()).map(api_time),
            "pluginVersion": plugin_version.filter(|s| !s.is_empty()),
            "pluginEndpointPath": "/api/plugin/events",
            "pluginConnected": connected,
        }),
    )
}

async fn load_server_configs(db: &Database) -> Result<Vec<ServerConfig>, sqlx::Error> {
    let sql = r#"SELECT "id","jellyfinServerId","name","url",COALESCE("jellyfinApiKey",''),"allowAuthFallback","isActive","provider" FROM "Server" ORDER BY "createdAt","id""#;
    let rows: Vec<ServerListRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await?,
    };
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                jellyfin_server_id,
                name,
                url,
                api_key,
                allow_auth_fallback,
                is_active,
                provider,
            )| ServerConfig {
                id,
                jellyfin_server_id,
                name,
                url,
                api_key,
                allow_auth_fallback,
                is_active,
                provider,
            },
        )
        .collect())
}

async fn load_plugin_status(db: &Database) -> Result<Option<PluginStatusRow>, sqlx::Error> {
    let sql = r#"SELECT "pluginApiKey",CAST("pluginLastSeen" AS TEXT),"pluginVersion" FROM "GlobalSettings" WHERE "id"='global'"#;
    match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_optional(pool).await,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_optional(pool).await,
    }
}

/// Probes a server and describes the outcome for the settings page.
async fn connection_fields(cfg: &ServerConfig) -> Map<String, Value> {
    let fields = |state: &str, message: &str, is_legacy: bool| {
        Map::from_iter([
            ("connectionState".to_owned(), json!(state)),
            ("connectionMessage".to_owned(), json!(message)),
            ("isLegacy".to_owned(), json!(is_legacy)),
        ])
    };
    if cfg.api_key.is_empty() {
        return fields("no_api_key", "Clé API non configurée.", false);
    }
    let probe = match ProviderKind::from_str(&cfg.provider) {
        Ok(kind) => probe_server(kind, &cfg.url, &cfg.api_key, PROBE_TIMEOUT).await,
        Err(err) => Err(err),
    };
    let Ok(info) = probe else {
        return fields("offline", "Jellyfin indisponible.", false);
    };
    let major = info
        .version
        .split('.')
        .next()
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0);
    let mut online = fields("online", "Jellyfin connecté.", major < 12);
    online.insert("version".to_owned(), Value::String(info.version));
    online
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SyncInput {
    #[serde(default)]
    mode: String,
    #[serde(default)]
    recent_only: bool,
}

/// `POST /api/sync` — triggers an admin Jellyfin catalog synchronization (`full` or `recent`).
pub async fn trigger_sync(
    State(state): State<AppState>,
    AdminPrincipal(_principal): AdminPrincipal,
    body: Bytes,
) -> Response {
    let input = if body.len() <= MAX_SMALL_BODY_BYTES {
        serde_json::from_slice::<SyncInput>(&body).unwrap_or_default()
    } else {
        SyncInput::default()
    };
    let recent_only = input.mode == "recent" || input.recent_only;

    let result = tokio::time::timeout(SYNC_TIMEOUT, sync_all_servers(&state.db, recent_only)).await;

    match result {
        Ok(Ok(res)) => json_response(
            StatusCode::OK,
            &json!({
                "status": "success",
                "success": true,
                "message": sync_result_message(&res),
                "warnings": res.warnings,
                "users": res.users,
                "media": res.media,
            }),
        ),
        Ok(Err(err)) => json_error(
            StatusCode::BAD_GATEWAY,
            format!("La synchronisation Jellyfin a échoué: {err}"),
        ),
        Err(_) => json_error(
            StatusCode::BAD_GATEWAY,
            "La synchronisation Jellyfin a échoué: timeout",
        ),
    }
}

fn sync_result_message(result: &SyncResult) -> String {
    let mut message = format!(
        "Synchronisation terminée ({} utilisateurs, {} médias)",
        result.users, result.media
    );
    if !result.warnings.is_empty() {
        message.push_str(". ");
        message.push_str(&result.warnings.join(" "));
    }
    message
}
