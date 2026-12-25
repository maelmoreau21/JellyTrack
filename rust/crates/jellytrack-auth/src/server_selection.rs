//! Eligible login server listing and server selection checks.
//!
//! Mirrors Go's `internal/auth/server_selection.go`.

use jellytrack_db::Database;
use serde::{Deserialize, Serialize};

/// Public server entry offered in `/api/auth/options`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginServerOption {
    /// JellyTrack server ID.
    pub id: String,
    /// Human-readable server name.
    pub name: String,
}

/// Lists active servers that are eligible for user login (primary server, or any
/// active server with `allowAuthFallback = TRUE`).
pub async fn login_servers(db: &Database) -> Vec<LoginServerOption> {
    login_servers_with(db, |k| std::env::var(k).ok()).await
}

/// Custom-env variant of [`login_servers`] for deterministic testing.
pub async fn login_servers_with<F>(db: &Database, get: F) -> Vec<LoginServerOption>
where
    F: Fn(&str) -> Option<String>,
{
    let query = r#"SELECT "id", "name", "url", "allowAuthFallback" FROM "Server" WHERE "isActive"=TRUE ORDER BY "createdAt", "id""#;
    let rows: Result<Vec<(String, String, String, bool)>, sqlx::Error> = match db {
        Database::Sqlite(pool) => sqlx::query_as(query).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(query).fetch_all(pool).await,
    };
    let Ok(rows) = rows else {
        return Vec::new();
    };

    let primary = get("JELLYFIN_URL").map_or_default(|v| v.trim().trim_end_matches('/').to_owned());

    let mut result = Vec::new();
    for (index, (id, name, address, fallback)) in rows.into_iter().enumerate() {
        let is_first = primary.is_empty() && index == 0;
        let matches_primary =
            !primary.is_empty() && primary.eq_ignore_ascii_case(address.trim_end_matches('/'));
        if fallback || is_first || matches_primary {
            result.push(LoginServerOption { id, name });
        }
    }
    result
}

/// Returns `true` if `server_id` is in the set of servers currently allowed for login.
pub async fn selectable_server(db: &Database, server_id: &str) -> bool {
    selectable_server_with(db, server_id, |k| std::env::var(k).ok()).await
}

/// Custom-env variant of [`selectable_server`] for deterministic testing.
pub async fn selectable_server_with<F>(db: &Database, server_id: &str, get: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    login_servers_with(db, get)
        .await
        .iter()
        .any(|s| s.id == server_id)
}
