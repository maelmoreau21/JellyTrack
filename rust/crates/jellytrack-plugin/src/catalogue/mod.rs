//! Server, user, media, and library snapshot ingestion from Jellyfin plugin events.

pub mod filters;
pub mod upsert;

use std::str::FromStr;

use jellytrack_core::provider::{ProviderError, ProviderKind};
use jellytrack_core::security::validate_safe_server_url;
use jellytrack_db::Database;
use serde_json::{Map, Value, json};
use tracing::warn;
use url::Url;
use uuid::Uuid;

use crate::error::PluginResult;
use crate::payload::{array_value, first_str, first_string, object_ref};

pub use filters::{
    ignored_library_response, infer_library, is_library_excluded, media_resolution,
    normalize_library_identity, normalize_library_key, normalize_resolution, people_names,
};
pub use upsert::{upsert_media, upsert_user};

/// Resolved media server identity from a plugin event payload or database row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    /// Remote server identifier (UUID or legacy alias such as `"master"`).
    pub id: String,
    /// Human-readable server name.
    pub name: String,
    /// Base URL without trailing slashes.
    pub url: String,
}

/// Resolves server identity from `payload` with environment fallbacks.
pub fn server_identity(payload: &Map<String, Value>) -> ServerInfo {
    server_identity_with_env(payload, |key| std::env::var(key).ok())
}

/// Deterministic environment-reader variant of [`server_identity`].
pub fn server_identity_with_env<F>(payload: &Map<String, Value>, get_env: F) -> ServerInfo
where
    F: Fn(&str) -> Option<String>,
{
    let node = object_ref(payload, &["server", "Server"]);

    let mut server_id = node_str(
        node,
        &[
            "serverId",
            "ServerId",
            "jellyfinServerId",
            "JellyfinServerId",
        ],
    )
    .to_owned();
    if server_id.is_empty() {
        server_id = first_string(
            payload,
            &[
                "serverId",
                "ServerId",
                "jellyfinServerId",
                "JellyfinServerId",
                "serverUniqueId",
                "ServerUniqueId",
            ],
        );
    }

    let mut server_url = node_str(node, &["serverUrl", "ServerUrl", "url", "Url"]).to_owned();
    if server_url.is_empty() {
        server_url = first_string(payload, &["serverUrl", "ServerUrl", "url", "Url"]);
    }
    if server_id.is_empty() {
        server_id = trimmed_env(&get_env, "JELLYFIN_SERVER_ID");
    }
    if server_url.is_empty() {
        server_url = trimmed_env(&get_env, "JELLYFIN_URL");
    }
    if server_url.is_empty() {
        "http://localhost".clone_into(&mut server_url);
    }

    let parsed = Url::parse(&server_url).ok();
    if server_id.is_empty() {
        if let Some(host) = parsed.as_ref().and_then(|_| written_host(&server_url)) {
            server_id = format!("srv:{}", sanitize_host(host));
        } else {
            "master".clone_into(&mut server_id);
        }
    }

    let mut name = node_str(node, &["serverName", "ServerName", "name", "Name"]).to_owned();
    if name.is_empty() {
        name = first_string(
            payload,
            &[
                "serverName",
                "ServerName",
                "pluginServerName",
                "PluginServerName",
                "server",
                "Server",
            ],
        );
    }
    if name.is_empty()
        && let Some(host) = parsed.as_ref().and_then(Url::host_str)
    {
        host.trim_matches(['[', ']']).clone_into(&mut name);
    }
    if name.is_empty() {
        name = trimmed_env(&get_env, "JELLYFIN_SERVER_NAME");
    }
    if name.is_empty() {
        "Master Jellyfin".clone_into(&mut name);
    }

    ServerInfo {
        id: server_id,
        name,
        url: server_url.trim_end_matches('/').to_owned(),
    }
}

/// Refuses events from a media server that JellyTrack cannot serve yet; stored as
/// Jellyfin, they would be synchronized and authenticated with the wrong protocol.
/// Jellyfin's plugin does not name its provider, so an absent name means Jellyfin.
pub fn ensure_supported_provider(payload: &Map<String, Value>) -> Result<(), ProviderError> {
    let node = object_ref(payload, &["server", "Server"]);
    for name in [
        node_str(node, &["provider", "Provider"]),
        first_str(payload, &["provider", "Provider"]),
    ] {
        let kind = ProviderKind::from_str(name)?;
        if kind != ProviderKind::Jellyfin {
            return Err(ProviderError::UnsupportedProvider(kind));
        }
    }
    Ok(())
}

/// Reads the first non-empty string among `keys` in an optional nested object.
pub(crate) fn node_str<'a>(node: Option<&'a Map<String, Value>>, keys: &[&str]) -> &'a str {
    node.map_or("", |m| first_str(m, keys))
}

fn sanitize_host(host_port: &str) -> String {
    host_port
        .chars()
        .map(|ch| match ch.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '.' | '_' | '-') => c,
            _ => '_',
        })
        .collect()
}

fn trimmed_env<F>(get_env: &F, key: &str) -> String
where
    F: Fn(&str) -> Option<String>,
{
    get_env(key).map_or_default(|s| s.trim().to_owned())
}

/// Returns the host and port exactly as written in `url`. [`Url`] drops a default port,
/// but the stored aliases keep it: without it, the server would be registered twice.
fn written_host(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then_some(host)
}

/// Validates and sanitizes a plugin-reported server URL (returns `""` if unsafe).
pub fn sanitize_reported_server_url(server_id: &str, raw_url: &str) -> String {
    let trimmed = raw_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if let Err(err) = validate_safe_server_url(trimmed) {
        warn!(
            server_id,
            error = %err,
            "ignored unsafe server URL reported by the plugin"
        );
        return String::new();
    }
    trimmed.to_owned()
}

/// Inserts or updates a Jellyfin server row without ever redirecting a configured
/// server URL or reactivating an administrator-disabled server.
pub async fn upsert_server(db: &Database, server: &ServerInfo) -> PluginResult<String> {
    let id = Uuid::new_v4().to_string();
    let reported = sanitize_reported_server_url(&server.id, &server.url);

    let db_id: String = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(
                r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url","isActive") VALUES (?,?,?,?,?)
                   ON CONFLICT("jellyfinServerId") DO UPDATE SET "name"=excluded."name","updatedAt"=CURRENT_TIMESTAMP,
                   "url"=CASE WHEN "Server"."url"='' OR ("Server"."url"='http://localhost' AND COALESCE("Server"."jellyfinApiKey",'')='') THEN excluded."url" ELSE "Server"."url" END
                   RETURNING "id""#,
            )
            .bind(&id)
            .bind(&server.id)
            .bind(&server.name)
            .bind(&reported)
            .bind(true)
            .fetch_one(pool)
            .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(
                r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url","isActive") VALUES ($1,$2,$3,$4,$5)
                   ON CONFLICT("jellyfinServerId") DO UPDATE SET "name"=excluded."name","updatedAt"=CURRENT_TIMESTAMP,
                   "url"=CASE WHEN "Server"."url"='' OR ("Server"."url"='http://localhost' AND COALESCE("Server"."jellyfinApiKey",'')='') THEN excluded."url" ELSE "Server"."url" END
                   RETURNING "id""#,
            )
            .bind(&id)
            .bind(&server.id)
            .bind(&server.name)
            .bind(&reported)
            .bind(true)
            .fetch_one(pool)
            .await?
        }
    };

    Ok(db_id)
}

/// Processes a `LibraryChanged` event batch, skipping excluded libraries.
pub async fn handle_library_changed(
    db: &Database,
    payload: &Map<String, Value>,
    server_id: &str,
    excluded: &[String],
) -> PluginResult<(u16, Value)> {
    let items = array_value(payload, &["items", "Items"]);
    let mut synced = 0usize;

    for raw in items {
        let Some(item) = raw.as_object() else {
            continue;
        };
        let media_key = first_str(item, &["jellyfinMediaId", "JellyfinMediaId", "id", "Id"]);
        if media_key.is_empty() {
            continue;
        }
        let mut title = first_string(item, &["title", "Title", "name", "Name"]);
        if title.is_empty() {
            "Unknown".clone_into(&mut title);
        }
        let mut media_type = first_string(item, &["type", "Type"]);
        if media_type.is_empty() {
            "Unknown".clone_into(&mut media_type);
        }
        let mut collection = first_string(item, &["collectionType", "CollectionType"]);
        if collection.is_empty() {
            collection = infer_library(&media_type);
        }
        let library = first_str(item, &["libraryName", "LibraryName"]);
        if is_library_excluded(
            db,
            excluded,
            server_id,
            media_key,
            library,
            &collection,
            &media_type,
        )
        .await
        {
            continue;
        }
        upsert_media(
            db,
            server_id,
            item,
            media_key,
            &title,
            &media_type,
            &collection,
        )
        .await?;
        synced += 1;
    }

    Ok((
        200,
        json!({
            "success": true,
            "message": format!("{synced} items synced."),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_identity_reads_the_nested_server() {
        let default_payload = json!({
            "server": {
                "serverId": "srv-1",
                "serverName": "Home",
                "serverUrl": "https://jf.local/"
            }
        });
        let info = server_identity_with_env(default_payload.as_object().unwrap(), |_| None);
        assert_eq!(info.id, "srv-1");
        assert_eq!(info.name, "Home");
        assert_eq!(info.url, "https://jf.local");
    }

    #[test]
    fn a_server_without_identifier_keeps_its_address_alias() {
        for (url, alias) in [
            ("http://Jellyfin:8096/", "srv:jellyfin_8096"),
            (
                "https://jf.example.com:443/jellyfin",
                "srv:jf.example.com_443",
            ),
            ("https://jf.example.com", "srv:jf.example.com"),
            ("not a url", "master"),
        ] {
            let payload = json!({ "serverUrl": url });
            let info = server_identity_with_env(payload.as_object().unwrap(), |_| None);
            assert_eq!(info.id, alias, "{url}");
        }
    }

    #[test]
    fn only_jellyfin_events_are_supported() {
        let check = |payload: Value| ensure_supported_provider(payload.as_object().unwrap());
        assert_eq!(check(json!({ "serverId": "srv-1" })), Ok(()));
        assert_eq!(
            check(json!({ "server": { "provider": "Jellyfin" } })),
            Ok(())
        );
        assert_eq!(
            check(json!({ "server": { "provider": "emby" } })),
            Err(ProviderError::UnsupportedProvider(ProviderKind::Emby))
        );
        assert_eq!(
            check(json!({ "provider": "plex" })),
            Err(ProviderError::UnsupportedProvider(ProviderKind::Plex))
        );
        assert_eq!(
            check(json!({ "provider": "kodi" })),
            Err(ProviderError::UnknownProvider("kodi".to_owned()))
        );
    }
}
