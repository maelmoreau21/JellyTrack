//! Eligible login servers and the candidate list shared by password login and
//! OIDC reconciliation.
//!
//! Mirrors Go's `internal/auth/server_selection.go`.

use jellytrack_core::provider::ProviderKind;
use jellytrack_db::Database;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::password::first_non_empty;

/// Public server entry offered in `/api/auth/options`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginServerOption {
    /// JellyTrack server ID.
    pub id: String,
    /// Human-readable server name.
    pub name: String,
    /// Media server provider family (omitted on wire for Jellyfin to preserve API parity).
    #[serde(default, skip_serializing_if = "ProviderKind::is_default")]
    pub provider: ProviderKind,
}

/// Media server against which a login can be checked.
#[derive(Debug, Clone)]
pub(crate) struct ServerCandidate {
    /// `"Server"."id"`, empty when the environment server has no matching row.
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) api_key: String,
    pub(crate) provider: ProviderKind,
    pub(crate) is_primary: bool,
    pub(crate) allow_auth_fallback: bool,
}

type ServerRow = (String, String, String, String, String, bool);

/// Loads every active `"Server"` row, oldest first. A provider this version does not
/// know is skipped rather than treated as Jellyfin.
async fn active_servers(db: &Database) -> Vec<ServerCandidate> {
    let query = r#"SELECT "id", "name", "url", COALESCE("jellyfinApiKey", ''), "provider", "allowAuthFallback" FROM "Server" WHERE "isActive"=TRUE ORDER BY "createdAt", "id""#;
    let rows: Result<Vec<ServerRow>, sqlx::Error> = match db {
        Database::Sqlite(pool) => sqlx::query_as(query).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(query).fetch_all(pool).await,
    };
    let rows = rows.unwrap_or_else(|err| {
        warn!(error = %err, "cannot read the login servers");
        Vec::new()
    });

    rows.into_iter()
        .filter_map(|(id, name, url, api_key, provider, allow_auth_fallback)| {
            match provider.parse() {
                Ok(provider) => Some(ServerCandidate {
                    id,
                    name,
                    url: url.trim().trim_end_matches('/').to_owned(),
                    api_key,
                    provider,
                    is_primary: false,
                    allow_auth_fallback,
                }),
                Err(err) => {
                    warn!(server = %id, error = %err, "login server skipped");
                    None
                }
            }
        })
        .collect()
}

fn primary_url<F>(get: &F) -> String
where
    F: Fn(&str) -> Option<String>,
{
    get("JELLYFIN_URL").map_or_default(|v| v.trim().trim_end_matches('/').to_owned())
}

/// Lists the servers to try in order: the environment server (`JELLYFIN_URL`) or else
/// the oldest row is primary, and rows sharing one address are kept once.
pub(crate) async fn server_candidates<F>(
    db: &Database,
    get: &F,
    primary_id: String,
) -> Vec<ServerCandidate>
where
    F: Fn(&str) -> Option<String>,
{
    let mut candidates: Vec<ServerCandidate> = Vec::new();
    let url = primary_url(get);
    if !url.is_empty() {
        let name = get("JELLYFIN_SERVER_NAME");
        let k1 = get("JELLYFIN_API_KEY");
        let k2 = get("JELLYTRACK_JELLYFIN_API_KEY");
        candidates.push(ServerCandidate {
            id: primary_id,
            name: first_non_empty(&[name.as_deref(), Some("Primary Jellyfin")]),
            url,
            api_key: first_non_empty(&[k1.as_deref(), k2.as_deref()]),
            provider: ProviderKind::Jellyfin,
            is_primary: true,
            allow_auth_fallback: false,
        });
    }

    for mut row in active_servers(db).await {
        if row.url.is_empty() {
            continue;
        }
        let known = candidates
            .iter_mut()
            .find(|candidate| candidate.url.eq_ignore_ascii_case(&row.url));
        if let Some(known) = known {
            if known.id.is_empty() {
                known.id = row.id;
                known.provider = row.provider;
            }
            if known.api_key.is_empty() {
                known.api_key = row.api_key;
            }
        } else {
            row.is_primary = candidates.is_empty();
            candidates.push(row);
        }
    }
    candidates
}

/// Lists active servers that are eligible for user login (primary server, or any
/// active server with `allowAuthFallback = TRUE`).
pub async fn login_servers_with<F>(db: &Database, get: F) -> Vec<LoginServerOption>
where
    F: Fn(&str) -> Option<String>,
{
    let primary = primary_url(&get);
    active_servers(db)
        .await
        .into_iter()
        .enumerate()
        .filter(|(index, server)| {
            server.allow_auth_fallback
                || (primary.is_empty() && *index == 0)
                || (!primary.is_empty() && primary.eq_ignore_ascii_case(&server.url))
        })
        .map(|(_, server)| LoginServerOption {
            id: server.id,
            name: server.name,
            provider: server.provider,
        })
        .collect()
}

/// Returns `true` if `server_id` is in the set of servers currently allowed for login.
pub async fn selectable_server_with<F>(db: &Database, server_id: &str, get: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    login_servers_with(db, get)
        .await
        .iter()
        .any(|s| s.id == server_id)
}
