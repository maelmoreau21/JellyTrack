//! Server write handlers (`POST`, `PATCH`, `DELETE /api/settings/jellyfin-servers`).
//!
//! Mirrors Go's `internal/api/server_handlers.go` (`saveServer`, `updateServer`, `deleteServer`)
//! while validating optional `provider` hints via `jellytrack_core::provider::ProviderKind`.

use std::str::FromStr;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use jellytrack_auth::{AdminPrincipal, Principal};
use jellytrack_core::provider::{ProviderError, ProviderKind};
use jellytrack_core::security::{generate_hex_token, validate_safe_server_url};
use jellytrack_db::Database;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::audit::record_audit;
use crate::multiserver::probe_server;
use crate::responses::{first_non_empty, json_error, json_response, server_error};
use crate::state::AppState;

const MAX_SERVER_BODY_BYTES: usize = 16_384;
const MAX_SMALL_BODY_BYTES: usize = 4_096;
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

type StoredServerRow = (String, String, String, Option<String>, bool, bool, String);

/// Validates an optional `provider` field, defaulting to [`ProviderKind::Jellyfin`].
///
/// Unknown provider names yield `400 Bad Request`; planned providers (`emby`, `plex`)
/// yield `501 Not Implemented` until their adapters are enabled.
pub(crate) fn resolve_requested_provider(
    raw: Option<&str>,
) -> Result<ProviderKind, (StatusCode, String)> {
    let Some(text) = raw else {
        return Ok(ProviderKind::Jellyfin);
    };
    let kind =
        ProviderKind::from_str(text).map_err(|err| (StatusCode::BAD_REQUEST, err.to_string()))?;
    if kind != ProviderKind::Jellyfin {
        return Err((
            StatusCode::NOT_IMPLEMENTED,
            ProviderError::UnsupportedProvider(kind).to_string(),
        ));
    }
    Ok(kind)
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
    #[serde(default)]
    provider: Option<String>,
}

/// A configured server as stored, or as it is about to be.
struct ServerRecord {
    id: String,
    remote_id: String,
    name: String,
    url: String,
    api_key: Option<String>,
    allow_auth_fallback: bool,
    is_active: bool,
    provider: ProviderKind,
}

async fn load_server(db: &Database, id: &str) -> Result<Option<ServerRecord>, sqlx::Error> {
    let sql = db.bind(
        r#"SELECT "jellyfinServerId","name","url","jellyfinApiKey","allowAuthFallback","isActive","provider" FROM "Server" WHERE "id"=?"#,
    );
    let row: Option<StoredServerRow> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(id)
                .fetch_optional(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(id)
                .fetch_optional(pool)
                .await?
        }
    };
    row.map(
        |(remote_id, name, url, api_key, allow_auth_fallback, is_active, provider)| {
            Ok(ServerRecord {
                id: id.to_owned(),
                remote_id,
                name,
                url,
                api_key,
                allow_auth_fallback,
                is_active,
                provider: ProviderKind::from_str(&provider)
                    .map_err(|err| sqlx::Error::Decode(Box::new(err)))?,
            })
        },
    )
    .transpose()
}

/// Inserts a new server; returns `false` when that remote server is already configured.
async fn insert_server(db: &Database, server: &ServerRecord) -> Result<bool, sqlx::Error> {
    let sql = db.bind(
        r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url","jellyfinApiKey","allowAuthFallback","isActive","provider") VALUES (?,?,?,?,?,?,?,?) ON CONFLICT("jellyfinServerId") DO NOTHING"#,
    );
    let inserted = match db {
        Database::Sqlite(pool) => sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(&server.id)
            .bind(&server.remote_id)
            .bind(&server.name)
            .bind(&server.url)
            .bind(&server.api_key)
            .bind(server.allow_auth_fallback)
            .bind(server.is_active)
            .bind(server.provider.as_str())
            .execute(pool)
            .await?
            .rows_affected(),
        Database::Postgres(pool) => sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(&server.id)
            .bind(&server.remote_id)
            .bind(&server.name)
            .bind(&server.url)
            .bind(&server.api_key)
            .bind(server.allow_auth_fallback)
            .bind(server.is_active)
            .bind(server.provider.as_str())
            .execute(pool)
            .await?
            .rows_affected(),
    };
    Ok(inserted > 0)
}

async fn store_server(db: &Database, server: &ServerRecord) -> Result<(), sqlx::Error> {
    let sql = db.bind(
        r#"UPDATE "Server" SET "name"=?, "url"=?, "jellyfinApiKey"=?, "allowAuthFallback"=?, "isActive"=? WHERE "id"=?"#,
    );
    match db {
        Database::Sqlite(pool) => sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(&server.name)
            .bind(&server.url)
            .bind(&server.api_key)
            .bind(server.allow_auth_fallback)
            .bind(server.is_active)
            .bind(&server.id)
            .execute(pool)
            .await
            .map(|_| ()),
        Database::Postgres(pool) => sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(&server.name)
            .bind(&server.url)
            .bind(&server.api_key)
            .bind(server.allow_auth_fallback)
            .bind(server.is_active)
            .bind(&server.id)
            .execute(pool)
            .await
            .map(|_| ()),
    }
}

/// Trims a submitted server address and rejects the ones JellyTrack must never call.
fn clean_server_url(raw: &str) -> Result<String, Response> {
    let url = raw.trim().trim_end_matches('/');
    if url.is_empty() {
        return Err(json_error(StatusCode::BAD_REQUEST, "URL requise."));
    }
    if validate_safe_server_url(url).is_err() {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "Jellyfin URL cannot target cloud metadata services.",
        ));
    }
    Ok(url.to_owned())
}

/// Refuses a new address unless the same remote server answers there.
async fn verify_moved_server(previous_url: &str, server: &ServerRecord) -> Result<(), Response> {
    if server.url == previous_url.trim_end_matches('/') {
        return Ok(());
    }
    let key = server.api_key.as_deref().unwrap_or_default();
    match probe_server(server.provider, &server.url, key, PROBE_TIMEOUT).await {
        Ok(info) if info.id == server.remote_id => Ok(()),
        _ => Err(json_error(
            StatusCode::CONFLICT,
            "URL belongs to another server or cannot be verified",
        )),
    }
}

async fn audit_server_change(
    state: &AppState,
    principal: &Principal,
    action: &str,
    server: &ServerRecord,
    api_key_changed: bool,
) {
    let details = json!({
        "id": server.id,
        "url": server.url,
        "isActive": server.is_active,
        "allowAuthFallback": server.allow_auth_fallback,
        "apiKeyChanged": api_key_changed,
    });
    record_audit(
        state,
        Some(principal),
        action,
        Some(&server.name),
        Some(&details),
    )
    .await;
}

fn server_json(server: &ServerRecord) -> Value {
    json!({
        "id": server.id,
        "jellyfinServerId": server.remote_id,
        "name": server.name,
        "url": server.url,
        "provider": server.provider.as_str(),
        "allowAuthFallback": server.allow_auth_fallback,
        "isActive": server.is_active,
    })
}

/// `POST /api/settings/jellyfin-servers` — creates a new server (verifying connectivity)
/// or updates an existing server (verifying identity on URL change).
pub async fn save_server(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    body: Bytes,
) -> Response {
    if body.len() > MAX_SERVER_BODY_BYTES {
        return json_error(StatusCode::BAD_REQUEST, "URL requise.");
    }
    let Ok(input) = serde_json::from_slice::<SaveServerInput>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "URL requise.");
    };
    let provider = match resolve_requested_provider(input.provider.as_deref()) {
        Ok(provider) => provider,
        Err((status, msg)) => return json_error(status, msg),
    };
    let url = match clean_server_url(&input.url) {
        Ok(url) => url,
        Err(response) => return response,
    };
    let api_key = first_non_empty(&[Some(&input.api_key), Some(&input.jellyfin_api_key)]);
    let api_key = (!api_key.is_empty()).then_some(api_key);
    let api_key_changed = api_key.is_some();
    let server = ServerRecord {
        id: input.id,
        remote_id: String::new(),
        name: first_non_empty(&[Some(&input.name), Some("Jellyfin")]),
        url,
        api_key,
        allow_auth_fallback: input.allow_auth_fallback.unwrap_or(true),
        is_active: input.is_active.unwrap_or(true),
        provider,
    };

    let (action, saved) = if server.id.is_empty() {
        ("server.created", create_server(&state.db, server).await)
    } else {
        ("server.updated", replace_server(&state.db, server).await)
    };
    let server = match saved {
        Ok(server) => server,
        Err(response) => return response,
    };

    audit_server_change(&state, &principal, action, &server, api_key_changed).await;
    json_response(
        StatusCode::OK,
        &json!({ "id": server.id, "ok": true, "server": server_json(&server) }),
    )
}

async fn create_server(db: &Database, mut server: ServerRecord) -> Result<ServerRecord, Response> {
    let Some(api_key) = server.api_key.as_deref() else {
        return Err(json_error(StatusCode::BAD_REQUEST, "Clé API requise."));
    };
    server.remote_id = probe_server(server.provider, &server.url, api_key, PROBE_TIMEOUT)
        .await
        .map_err(|err| match err {
            ProviderError::InvalidConfig(_) => {
                json_error(StatusCode::BAD_REQUEST, "Connexion Jellyfin invalide.")
            }
            _ => unverified_server(),
        })?
        .id;
    if server.remote_id.trim().is_empty() {
        return Err(unverified_server());
    }

    server.id = generate_hex_token(16);
    match insert_server(db, &server).await {
        Ok(true) => Ok(server),
        Ok(false) => Err(json_error(
            StatusCode::CONFLICT,
            "Server already configured",
        )),
        Err(_) => Err(server_error("Échec de création du serveur.")),
    }
}

fn unverified_server() -> Response {
    json_error(
        StatusCode::BAD_GATEWAY,
        "Impossible de vérifier la connexion Jellyfin.",
    )
}

/// Overwrites an existing server, keeping its identity, provider and unsubmitted API key.
async fn replace_server(db: &Database, server: ServerRecord) -> Result<ServerRecord, Response> {
    let Ok(Some(stored)) = load_server(db, &server.id).await else {
        return Err(json_error(StatusCode::NOT_FOUND, "Serveur introuvable."));
    };
    let server = ServerRecord {
        remote_id: stored.remote_id,
        provider: stored.provider,
        api_key: server.api_key.or(stored.api_key),
        ..server
    };
    verify_moved_server(&stored.url, &server).await?;
    store_server(db, &server)
        .await
        .map_err(|_| server_error("Échec de mise à jour du serveur."))?;
    Ok(server)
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
    #[serde(default)]
    provider: Option<String>,
}

/// `PATCH /api/settings/jellyfin-servers` — partially updates an existing Jellyfin server,
/// refusing URL redirects to a different Jellyfin instance.
pub async fn update_server(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    body: Bytes,
) -> Response {
    if body.len() > MAX_SERVER_BODY_BYTES {
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    }
    let Ok(input) = serde_json::from_slice::<UpdateServerInput>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    };
    if let Err((status, msg)) = resolve_requested_provider(input.provider.as_deref()) {
        return json_error(status, msg);
    }
    let id = input.id.trim();
    if id.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    }

    let Ok(Some(mut server)) = load_server(&state.db, id).await else {
        return json_error(StatusCode::NOT_FOUND, "Serveur introuvable.");
    };
    let submitted = |value: &Option<String>| {
        let text = value.as_deref()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    let previous_url = server.url.clone();
    if let Some(raw_url) = &input.url {
        server.url = match clean_server_url(raw_url) {
            Ok(url) => url,
            Err(response) => return response,
        };
    }
    let api_key = submitted(&input.api_key).or_else(|| submitted(&input.jellyfin_api_key));
    let api_key_changed = api_key.is_some() && api_key != server.api_key;
    server.api_key = api_key.or(server.api_key);
    server.name = submitted(&input.name).unwrap_or(server.name);
    server.allow_auth_fallback = input
        .allow_auth_fallback
        .unwrap_or(server.allow_auth_fallback);
    server.is_active = input.is_active.unwrap_or(server.is_active);

    if let Err(response) = verify_moved_server(&previous_url, &server).await {
        return response;
    }
    if store_server(&state.db, &server).await.is_err() {
        return server_error("Impossible de mettre à jour le serveur.");
    }

    audit_server_change(
        &state,
        &principal,
        "server.updated",
        &server,
        api_key_changed,
    )
    .await;
    json_response(
        StatusCode::OK,
        &json!({ "ok": true, "server": server_json(&server) }),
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
    body: Bytes,
) -> Response {
    let id = if body.len() <= MAX_SMALL_BODY_BYTES {
        serde_json::from_slice::<DeleteServerBody>(&body)
            .ok()
            .map_or_default(|b| b.id.trim().to_owned())
    } else {
        String::new()
    };
    delete_server_inner(&state, &principal, &id).await
}

/// `DELETE /api/settings/jellyfin-servers/{id}` — deletes a server by path ID.
pub async fn delete_server_by_id(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    Path(id): Path<String>,
) -> Response {
    delete_server_inner(&state, &principal, id.trim()).await
}

async fn delete_server_inner(state: &AppState, principal: &Principal, id: &str) -> Response {
    if id.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    }

    let sql = state.db.bind(r#"DELETE FROM "Server" WHERE "id"=?"#);
    let res: Result<(), sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(id)
            .execute(pool)
            .await
            .map(|_| ()),
        Database::Postgres(pool) => sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(id)
            .execute(pool)
            .await
            .map(|_| ()),
    };

    if res.is_err() {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de supprimer le serveur.",
        );
    }

    record_audit(state, Some(principal), "server.deleted", Some(id), None).await;

    json_response(
        StatusCode::OK,
        &json!({ "ok": true, "server": { "id": id } }),
    )
}
