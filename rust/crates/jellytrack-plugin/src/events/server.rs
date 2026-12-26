//! Finds or registers the media server that sent an event.

use jellytrack_core::identity::{compact_uuid, normalize_id};
use jellytrack_db::Database;
use serde_json::{Map, Value, json};

use super::ingest::internal_error;
use super::{PluginHandler, PluginResponse};
use crate::catalogue::{
    ServerInfo, node_str, sanitize_reported_server_url, server_identity, upsert_server,
};
use crate::error::PluginResult;
use crate::legacy_server_identity::verify_legacy_server;
use crate::payload::{first_str, object_ref};

type StoredServerRow = (String, String, String, String);

const NODE_SERVER_ID: &[&str] = &[
    "serverId",
    "ServerId",
    "jellyfinServerId",
    "JellyfinServerId",
];
const PAYLOAD_SERVER_ID: &[&str] = &[
    "serverId",
    "ServerId",
    "jellyfinServerId",
    "JellyfinServerId",
    "serverUniqueId",
    "ServerUniqueId",
];
const SERVER_URL: &[&str] = &["serverUrl", "ServerUrl", "url", "Url"];
const NODE_SERVER_NAME: &[&str] = &["serverName", "ServerName", "name", "Name"];
const PAYLOAD_SERVER_NAME: &[&str] = &[
    "serverName",
    "ServerName",
    "pluginServerName",
    "PluginServerName",
];

/// Reports whether the event names a value, in its `server` object or at its root.
fn is_named(payload: &Map<String, Value>, node_keys: &[&str], keys: &[&str]) -> bool {
    let node = object_ref(payload, &["server", "Server"]);
    !node_str(node, node_keys).is_empty() || !first_str(payload, keys).is_empty()
}

impl PluginHandler {
    /// Resolves the event's server and returns it with its internal `Server.id`.
    ///
    /// `scope` is the server a `jts4.` key was issued for: such a key can only send
    /// events of that server.
    pub(super) async fn resolve_server(
        &self,
        payload: &Map<String, Value>,
        scope: Option<&str>,
    ) -> Result<(ServerInfo, String), PluginResponse> {
        // Only query the Server table count when the payload omits an explicit serverId.
        if !is_named(payload, NODE_SERVER_ID, PAYLOAD_SERVER_ID)
            && self
                .count_servers()
                .await
                .map_err(|err| internal_error("read servers", err))?
                >= 2
        {
            return Err(PluginResponse::json(
                400,
                json!({ "error": "An explicit serverId is required with multiple servers." }),
            ));
        }

        let mut server = server_identity(payload);
        if let Some(scope) = scope {
            server = self.apply_scope(server, scope).await?;
        }
        let server_db_id = self.store_server(payload, &mut server).await?;
        Ok((server, server_db_id))
    }

    /// Checks that `server` is the one named by `scope` and gives it the identifier
    /// spelling already stored.
    async fn apply_scope(
        &self,
        mut server: ServerInfo,
        scope: &str,
    ) -> Result<ServerInfo, PluginResponse> {
        let target = normalize_id(scope);
        if target != normalize_id(&server.id) {
            let Some(configured) =
                verify_legacy_server(&self.db, &self.identity_cache, scope, &server.id).await
            else {
                return Err(PluginResponse::json(
                    403,
                    json!({
                        "error": "Forbidden — scoped plugin key does not match payload server.",
                        "tokenServerId": scope,
                        "payloadServerId": server.id,
                    }),
                ));
            };
            server = configured;
        }

        scope.clone_into(&mut server.id);
        if compact_uuid(scope).is_some() {
            let mut matches = self
                .list_server_identities()
                .await
                .map_err(|err| internal_error("read server identities", err))?
                .into_iter()
                .filter(|id| normalize_id(id) == target);
            if let Some(stored_spelling) = matches.next() {
                server.id = stored_spelling;
            }
            if matches.next().is_some() {
                return Err(PluginResponse::json(
                    409,
                    json!({ "error": "Ambiguous Jellyfin server identity: multiple configured servers have the same UUID." }),
                ));
            }
        }
        Ok(server)
    }

    /// Registers `server`, or updates its row only when the event changes it.
    async fn store_server(
        &self,
        payload: &Map<String, Value>,
        server: &mut ServerInfo,
    ) -> Result<String, PluginResponse> {
        let stored = self
            .lookup_stored_server(&server.id)
            .await
            .map_err(|err| internal_error("read server", err))?;
        if let Some((stored_id, stored_name, stored_url, stored_api_key)) = stored {
            if !is_named(payload, SERVER_URL, SERVER_URL) {
                server.url.clone_from(&stored_url);
            }
            if !is_named(payload, NODE_SERVER_NAME, PAYLOAD_SERVER_NAME) {
                server.name.clone_from(&stored_name);
            }

            let reported = sanitize_reported_server_url(&server.id, &server.url);
            let url_would_change = (stored_url.is_empty()
                || (stored_url == "http://localhost" && stored_api_key.is_empty()))
                && reported != stored_url;
            if !url_would_change && server.name == stored_name {
                return Ok(stored_id);
            }
        }
        upsert_server(&self.db, server)
            .await
            .map_err(|err| internal_error("upsert server", err))
    }

    async fn count_servers(&self) -> PluginResult<i64> {
        let count: i64 = match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query_scalar(r#"SELECT COUNT(*) FROM "Server""#)
                    .fetch_one(pool)
                    .await?
            }
            Database::Postgres(pool) => {
                sqlx::query_scalar(r#"SELECT COUNT(*) FROM "Server""#)
                    .fetch_one(pool)
                    .await?
            }
        };
        Ok(count)
    }

    async fn list_server_identities(&self) -> PluginResult<Vec<String>> {
        let ids: Vec<String> = match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server""#)
                    .fetch_all(pool)
                    .await?
            }
            Database::Postgres(pool) => {
                sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server""#)
                    .fetch_all(pool)
                    .await?
            }
        };
        Ok(ids)
    }

    async fn lookup_stored_server(
        &self,
        jellyfin_server_id: &str,
    ) -> PluginResult<Option<StoredServerRow>> {
        let row: Option<StoredServerRow> = match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query_as(
                    r#"SELECT "id","name","url",COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "jellyfinServerId"=?"#,
                )
                .bind(jellyfin_server_id)
                .fetch_optional(pool)
                .await?
            }
            Database::Postgres(pool) => {
                sqlx::query_as(
                    r#"SELECT "id","name","url",COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "jellyfinServerId"=$1"#,
                )
                .bind(jellyfin_server_id)
                .fetch_optional(pool)
                .await?
            }
        };
        Ok(row)
    }
}
