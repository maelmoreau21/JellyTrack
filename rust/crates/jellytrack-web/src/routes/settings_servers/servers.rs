//! Jellyfin server configuration CRUD and catalog sync trigger routes.
//!
//! Mirrors Go's `internal/api/settings_servers.go` (`recoveredServers`) and
//! `internal/api/server_handlers.go` (`saveServer`, `updateServer`, `deleteServer`, `sync`).

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::{AdminPrincipal, request_host, same_origin};
use jellytrack_core::security::{generate_hex_token, validate_safe_server_url};
use jellytrack_db::Database;
use jellytrack_jellyfin::{Client as JellyfinClient, SyncResult, sync_all_servers};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::audit::record_audit;
use crate::multiserver::verify_configured_server;
use crate::responses::{first_non_empty, json_error, json_response};
use crate::routes::settings_servers::plugin_keys::{masked_secret, plugin_is_connected};
use crate::state::AppState;

const MAX_SERVER_BODY_BYTES: usize = 16_384;
const MAX_SMALL_BODY_BYTES: usize = 4_096;
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const SAVE_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const SYNC_TIMEOUT: Duration = Duration::from_mins(30);
const MAX_CONCURRENT_PROBES: usize = 4;

struct ServerConfigRow {
    id: String,
    jellyfin_server_id: String,
    name: String,
    url: String,
    api_key: String,
    allow_auth_fallback: bool,
    is_active: bool,
}

type ServerListRow = (String, String, String, String, String, bool, bool);
type PluginStatusRow = (Option<String>, Option<String>, Option<String>);
type ExistingServerRow = (String, String, String, String, bool, bool);

/// `GET /api/settings/jellyfin-servers` — lists configured servers with live connectivity probes
/// and masked secrets.
#[allow(clippy::too_many_lines)]
pub async fn list_servers(State(state): State<AppState>) -> Response {
    let sql = r#"SELECT "id","jellyfinServerId","name","url",COALESCE("jellyfinApiKey",''),"allowAuthFallback","isActive" FROM "Server" ORDER BY "createdAt","id""#;

    let rows: Result<Vec<ServerListRow>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await,
    };
    let Ok(rows) = rows else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lire les serveurs.",
        );
    };

    let configs: Vec<ServerConfigRow> = rows
        .into_iter()
        .map(
            |(id, jellyfin_server_id, name, url, api_key, allow_auth_fallback, is_active)| {
                ServerConfigRow {
                    id,
                    jellyfin_server_id,
                    name,
                    url,
                    api_key,
                    allow_auth_fallback,
                    is_active,
                }
            },
        )
        .collect();

    let plugin_row: Result<Option<PluginStatusRow>, sqlx::Error> = match &state.db {
            Database::Sqlite(pool) => sqlx::query_as(
                r#"SELECT "pluginApiKey","pluginLastSeen","pluginVersion" FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_optional(pool)
            .await,
            Database::Postgres(pool) => sqlx::query_as(
                r#"SELECT "pluginApiKey","pluginLastSeen"::text,"pluginVersion" FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_optional(pool)
            .await,
        };
    let Ok(plugin_row) = plugin_row else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lire le plugin.",
        );
    };
    let (plugin_key, last_seen, plugin_version) = plugin_row.unwrap_or((None, None, None));
    let key_str = plugin_key.as_deref().unwrap_or_default();
    let ready = !key_str.is_empty();
    let connected = plugin_is_connected(&state.db, last_seen.as_deref()).await;

    let primary_url = std::env::var("JELLYFIN_URL")
        .ok()
        .map_or_default(|s| s.trim().trim_end_matches('/').to_owned());

    let total = configs.len();
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_PROBES));
    let mut join_set = JoinSet::new();
    let plugin_key_masked = masked_secret(key_str).to_owned();

    for (idx, cfg) in configs.into_iter().enumerate() {
        let sem = Arc::clone(&semaphore);
        let primary_url_clone = primary_url.clone();
        let plugin_masked = plugin_key_masked.clone();

        join_set.spawn(async move {
            let is_primary = if primary_url_clone.is_empty() {
                idx == 0
            } else {
                cfg.url.trim_end_matches('/') == primary_url_clone
            };

            let mut item = Map::new();
            item.insert("id".to_owned(), Value::String(cfg.id));
            item.insert(
                "jellyfinServerId".to_owned(),
                Value::String(cfg.jellyfin_server_id),
            );
            item.insert("name".to_owned(), Value::String(cfg.name));
            item.insert("url".to_owned(), Value::String(cfg.url.clone()));
            item.insert("isPrimary".to_owned(), Value::Bool(is_primary));
            item.insert("hasApiKey".to_owned(), Value::Bool(!cfg.api_key.is_empty()));
            item.insert(
                "apiKeyMasked".to_owned(),
                Value::String(masked_secret(&cfg.api_key).to_owned()),
            );
            item.insert("isActive".to_owned(), Value::Bool(cfg.is_active));
            item.insert(
                "allowAuthFallback".to_owned(),
                Value::Bool(cfg.allow_auth_fallback),
            );
            item.insert("hasPluginKey".to_owned(), Value::Bool(ready));
            item.insert("pluginKeyMasked".to_owned(), Value::String(plugin_masked));
            item.insert(
                "connectionState".to_owned(),
                Value::String("no_api_key".to_owned()),
            );
            item.insert(
                "connectionMessage".to_owned(),
                Value::String("Clé API non configurée.".to_owned()),
            );
            item.insert("isLegacy".to_owned(), Value::Bool(false));

            if cfg.api_key.is_empty() {
                return (idx, Value::Object(item));
            }

            let Ok(_permit) = sem.acquire_owned().await else {
                return (idx, Value::Object(item));
            };

            item.insert(
                "connectionState".to_owned(),
                Value::String("offline".to_owned()),
            );
            item.insert(
                "connectionMessage".to_owned(),
                Value::String("Jellyfin indisponible.".to_owned()),
            );

            if validate_safe_server_url(&cfg.url).is_err() {
                return (idx, Value::Object(item));
            }
            let Ok(client) = JellyfinClient::new(&cfg.url, &cfg.api_key) else {
                return (idx, Value::Object(item));
            };
            let Ok(Ok(info)) = tokio::time::timeout(PROBE_TIMEOUT, client.system_info()).await
            else {
                return (idx, Value::Object(item));
            };

            item.insert(
                "connectionState".to_owned(),
                Value::String("online".to_owned()),
            );
            item.insert(
                "connectionMessage".to_owned(),
                Value::String("Jellyfin connecté.".to_owned()),
            );
            let major = info
                .version
                .split('.')
                .next()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            item.insert("version".to_owned(), Value::String(info.version));
            item.insert("isLegacy".to_owned(), Value::Bool(major < 12));

            (idx, Value::Object(item))
        });
    }

    let mut ordered = vec![Value::Null; total];
    while let Some(res) = join_set.join_next().await {
        if let Ok((idx, val)) = res
            && idx < ordered.len()
        {
            ordered[idx] = val;
        }
    }

    json_response(
        StatusCode::OK,
        &json!({
            "servers": ordered,
            "isMultiMode": total >= 2,
            "pluginKeyReady": ready,
            "pluginLastSeen": last_seen.filter(|s| !s.is_empty()),
            "pluginVersion": plugin_version.filter(|s| !s.is_empty()),
            "pluginEndpointPath": "/api/plugin/events",
            "pluginConnected": connected,
        }),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveServerInput {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    jellyfin_api_key: String,
    allow_auth_fallback: Option<bool>,
    is_active: Option<bool>,
}

/// `POST /api/settings/jellyfin-servers` — creates a new server (verifying connectivity)
/// or updates an existing server (verifying identity on URL change).
#[allow(clippy::too_many_lines)]
pub async fn save_server(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_SERVER_BODY_BYTES {
        return json_error(StatusCode::BAD_REQUEST, "URL requise.");
    }
    let Ok(mut input) = serde_json::from_slice::<SaveServerInput>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "URL requise.");
    };
    let url_clean = input.url.trim().trim_end_matches('/').to_owned();
    if url_clean.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "URL requise.");
    }

    if validate_safe_server_url(&url_clean).is_err() {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Jellyfin URL cannot target cloud metadata services.",
        );
    }

    let raw_api_key = first_non_empty(&[Some(&input.api_key), Some(&input.jellyfin_api_key)]);
    let name = {
        let trimmed = input.name.trim();
        if trimmed.is_empty() {
            "Jellyfin".to_owned()
        } else {
            trimmed.to_owned()
        }
    };
    let is_active = input.is_active.unwrap_or(true);
    let allow_fallback = input.allow_auth_fallback.unwrap_or(true);

    let (server_action, detected_server_id) = if input.id.is_empty() {
        if raw_api_key.is_empty() {
            return json_error(StatusCode::BAD_REQUEST, "Clé API requise.");
        }
        let Ok(client) = JellyfinClient::new(&url_clean, &raw_api_key) else {
            return json_error(StatusCode::BAD_REQUEST, "Connexion Jellyfin invalide.");
        };
        let Ok(Ok(info)) = tokio::time::timeout(SAVE_PROBE_TIMEOUT, client.system_info()).await
        else {
            return json_error(
                StatusCode::BAD_GATEWAY,
                "Impossible de vérifier la connexion Jellyfin.",
            );
        };
        if info.id.trim().is_empty() {
            return json_error(
                StatusCode::BAD_GATEWAY,
                "Impossible de vérifier la connexion Jellyfin.",
            );
        }
        let detected = info.id;
        input.id = generate_hex_token(16);

        let sql = state.db.bind(
            r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url","jellyfinApiKey","allowAuthFallback","isActive") VALUES (?,?,?,?,?,?,?) ON CONFLICT("jellyfinServerId") DO NOTHING"#,
        );
        let rows_affected = match &state.db {
            Database::Sqlite(pool) => sqlx::query(&sql)
                .bind(&input.id)
                .bind(&detected)
                .bind(&name)
                .bind(&url_clean)
                .bind(&raw_api_key)
                .bind(allow_fallback)
                .bind(is_active)
                .execute(pool)
                .await
                .map(|r| r.rows_affected()),
            Database::Postgres(pool) => sqlx::query(&sql)
                .bind(&input.id)
                .bind(&detected)
                .bind(&name)
                .bind(&url_clean)
                .bind(&raw_api_key)
                .bind(allow_fallback)
                .bind(is_active)
                .execute(pool)
                .await
                .map(|r| r.rows_affected()),
        };

        match rows_affected {
            Ok(0) => {
                state.clear_library_access_cache();
                return json_error(StatusCode::CONFLICT, "Server already configured");
            }
            Ok(_) => ("server.created", detected),
            Err(_) => {
                state.clear_library_access_cache();
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Échec de création du serveur.",
                );
            }
        }
    } else {
        let lookup_sql = state.db.bind(
            r#"SELECT "jellyfinServerId","url",COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "id"=?"#,
        );
        let existing: Result<Option<(String, String, String)>, sqlx::Error> = match &state.db {
            Database::Sqlite(pool) => {
                sqlx::query_as(&lookup_sql)
                    .bind(&input.id)
                    .fetch_optional(pool)
                    .await
            }
            Database::Postgres(pool) => {
                sqlx::query_as(&lookup_sql)
                    .bind(&input.id)
                    .fetch_optional(pool)
                    .await
            }
        };
        let Ok(Some((detected, old_url, old_key))) = existing else {
            state.clear_library_access_cache();
            return json_error(StatusCode::NOT_FOUND, "Serveur introuvable.");
        };

        if url_clean != old_url.trim_end_matches('/') {
            let verify_key = first_non_empty(&[Some(&raw_api_key), Some(&old_key)]);
            if verify_configured_server(&url_clean, &verify_key, &detected)
                .await
                .is_err()
            {
                state.clear_library_access_cache();
                return json_error(
                    StatusCode::CONFLICT,
                    "URL belongs to another server or cannot be verified",
                );
            }
        }

        let saved_key = (!raw_api_key.is_empty()).then_some(raw_api_key.as_str());
        let update_sql = state.db.bind(
            r#"UPDATE "Server" SET "name"=?, "url"=?, "jellyfinApiKey"=COALESCE(?,"jellyfinApiKey"), "allowAuthFallback"=?, "isActive"=? WHERE "id"=?"#,
        );
        let res: Result<(), sqlx::Error> = match &state.db {
            Database::Sqlite(pool) => sqlx::query(&update_sql)
                .bind(&name)
                .bind(&url_clean)
                .bind(saved_key)
                .bind(allow_fallback)
                .bind(is_active)
                .bind(&input.id)
                .execute(pool)
                .await
                .map(|_| ()),
            Database::Postgres(pool) => sqlx::query(&update_sql)
                .bind(&name)
                .bind(&url_clean)
                .bind(saved_key)
                .bind(allow_fallback)
                .bind(is_active)
                .bind(&input.id)
                .execute(pool)
                .await
                .map(|_| ()),
        };
        if res.is_err() {
            state.clear_library_access_cache();
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Échec de mise à jour du serveur.",
            );
        }
        ("server.updated", detected)
    };

    state.clear_library_access_cache();

    let details = json!({
        "id": input.id,
        "url": url_clean,
        "isActive": is_active,
        "allowAuthFallback": allow_fallback,
        "apiKeyChanged": !raw_api_key.is_empty(),
    });
    record_audit(
        &state,
        Some(&principal),
        &headers,
        None,
        server_action,
        Some(&name),
        Some(&details),
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({
            "id": input.id,
            "ok": true,
            "server": {
                "id": input.id,
                "jellyfinServerId": detected_server_id,
                "name": name,
                "url": url_clean,
                "allowAuthFallback": allow_fallback,
                "isActive": is_active,
            },
        }),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateServerInput {
    #[serde(default)]
    id: String,
    name: Option<String>,
    url: Option<String>,
    api_key: Option<String>,
    jellyfin_api_key: Option<String>,
    allow_auth_fallback: Option<bool>,
    is_active: Option<bool>,
}

/// `PATCH /api/settings/jellyfin-servers` — partially updates an existing Jellyfin server,
/// refusing URL redirects to a different Jellyfin instance.
#[allow(clippy::too_many_lines)]
pub async fn update_server(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_SERVER_BODY_BYTES {
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    }
    let Ok(input) = serde_json::from_slice::<UpdateServerInput>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    };
    let id = input.id.trim().to_owned();
    if id.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    }

    let select_sql = state.db.bind(
        r#"SELECT "jellyfinServerId","name","url",COALESCE("jellyfinApiKey",''),"allowAuthFallback","isActive" FROM "Server" WHERE "id"=?"#,
    );
    let existing: Result<Option<ExistingServerRow>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            sqlx::query_as(&select_sql)
                .bind(&id)
                .fetch_optional(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_as(&select_sql)
                .bind(&id)
                .fetch_optional(pool)
                .await
        }
    };
    let Ok(Some((expected_jf_id, cur_name, cur_url, cur_key, cur_fallback, cur_active))) = existing
    else {
        state.clear_library_access_cache();
        return json_error(StatusCode::NOT_FOUND, "Serveur introuvable.");
    };

    let next_name = input
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or(cur_name, ToOwned::to_owned);

    let next_url = if let Some(ref raw_url) = input.url {
        let cleaned = raw_url.trim().trim_end_matches('/').to_owned();
        if cleaned.is_empty() {
            state.clear_library_access_cache();
            return json_error(StatusCode::BAD_REQUEST, "URL requise.");
        }
        if validate_safe_server_url(&cleaned).is_err() {
            state.clear_library_access_cache();
            return json_error(
                StatusCode::BAD_REQUEST,
                "Jellyfin URL cannot target cloud metadata services.",
            );
        }
        cleaned
    } else {
        cur_url.clone()
    };

    let effective_key = input
        .api_key
        .as_deref()
        .or(input.jellyfin_api_key.as_deref());
    let next_key = effective_key
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| cur_key.clone(), ToOwned::to_owned);
    let next_fallback = input.allow_auth_fallback.unwrap_or(cur_fallback);
    let next_active = input.is_active.unwrap_or(cur_active);

    if next_url != cur_url.trim_end_matches('/')
        && verify_configured_server(&next_url, &next_key, &expected_jf_id)
            .await
            .is_err()
    {
        state.clear_library_access_cache();
        return json_error(
            StatusCode::CONFLICT,
            "URL belongs to another server or cannot be verified",
        );
    }

    let update_sql = state.db.bind(
        r#"UPDATE "Server" SET "name"=?, "url"=?, "jellyfinApiKey"=?, "allowAuthFallback"=?, "isActive"=? WHERE "id"=?"#,
    );
    let res: Result<(), sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => sqlx::query(&update_sql)
            .bind(&next_name)
            .bind(&next_url)
            .bind(&next_key)
            .bind(next_fallback)
            .bind(next_active)
            .bind(&id)
            .execute(pool)
            .await
            .map(|_| ()),
        Database::Postgres(pool) => sqlx::query(&update_sql)
            .bind(&next_name)
            .bind(&next_url)
            .bind(&next_key)
            .bind(next_fallback)
            .bind(next_active)
            .bind(&id)
            .execute(pool)
            .await
            .map(|_| ()),
    };

    state.clear_library_access_cache();

    if res.is_err() {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de mettre à jour le serveur.",
        );
    }

    let details = json!({
        "id": id,
        "url": next_url,
        "isActive": next_active,
        "allowAuthFallback": next_fallback,
        "apiKeyChanged": next_key != cur_key,
    });
    record_audit(
        &state,
        Some(&principal),
        &headers,
        None,
        "server.updated",
        Some(&next_name),
        Some(&details),
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "server": {
                "id": id,
                "name": next_name,
                "url": next_url,
                "allowAuthFallback": next_fallback,
                "isActive": next_active,
            },
        }),
    )
}

#[derive(Deserialize)]
struct DeleteServerBody {
    #[serde(default)]
    id: String,
}

/// `DELETE /api/settings/jellyfin-servers` — deletes a server by JSON body `{"id": "..."}`.
pub async fn delete_server_body(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let id = if body.len() <= MAX_SMALL_BODY_BYTES {
        serde_json::from_slice::<DeleteServerBody>(&body)
            .ok()
            .map_or_default(|b| b.id.trim().to_owned())
    } else {
        String::new()
    };
    delete_server_inner(&state, &principal, &headers, &id).await
}

/// `DELETE /api/settings/jellyfin-servers/{id}` — deletes a server by path ID.
pub async fn delete_server_by_id(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    delete_server_inner(&state, &principal, &headers, id.trim()).await
}

async fn delete_server_inner(
    state: &AppState,
    principal: &jellytrack_auth::Principal,
    headers: &HeaderMap,
    id: &str,
) -> Response {
    if id.is_empty() {
        state.clear_library_access_cache();
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    }

    let sql = state.db.bind(r#"DELETE FROM "Server" WHERE "id"=?"#);
    let res: Result<(), sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => sqlx::query(&sql).bind(id).execute(pool).await.map(|_| ()),
        Database::Postgres(pool) => sqlx::query(&sql).bind(id).execute(pool).await.map(|_| ()),
    };
    state.clear_library_access_cache();

    if res.is_err() {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de supprimer le serveur.",
        );
    }

    record_audit(
        state,
        Some(principal),
        headers,
        None,
        "server.deleted",
        Some(id),
        None,
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({ "ok": true, "server": { "id": id } }),
    )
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
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let input = if body.len() <= MAX_SMALL_BODY_BYTES {
        serde_json::from_slice::<SyncInput>(&body).unwrap_or_default()
    } else {
        SyncInput::default()
    };
    let recent_only = input.mode == "recent" || input.recent_only;

    let host = request_host(&headers, &uri);
    if !same_origin(&headers, &host, "") {
        state.clear_library_access_cache();
        return json_error(StatusCode::FORBIDDEN, "Origine refusée.");
    }

    let result = tokio::time::timeout(SYNC_TIMEOUT, sync_all_servers(&state.db, recent_only)).await;
    state.clear_library_access_cache();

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
