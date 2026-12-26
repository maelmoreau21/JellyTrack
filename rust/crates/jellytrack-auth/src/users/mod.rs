//! User directory helpers, duplicate detection, transactional account merging,
//! and unambiguous user deletion.
//!
//! Mirrors Go's `internal/users/users.go` with full SQLite and PostgreSQL parity.

mod merge;

use std::collections::HashMap;

use jellytrack_db::Database;
use serde::{Deserialize, Serialize};

use crate::error::UserError;

pub use merge::merge_users;

/// Individual user entry inside a [`DuplicateGroup`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateUser {
    /// Internal JellyTrack user ID.
    pub id: String,
    /// Owning JellyTrack server ID.
    pub server_id: String,
    /// Owning server display name.
    pub server_name: String,
    /// Jellyfin user ID on that server.
    pub jellyfin_user_id: String,
    /// Display username.
    pub username: String,
    /// Whether the user record is active.
    pub is_active: bool,
}

/// Same-name duplicate user candidates within a single server.
///
/// Independent accounts sharing a username on different servers are never grouped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroup {
    /// Duplicated username.
    pub username: String,
    /// Number of candidate accounts in this group.
    pub count: usize,
    /// Candidate accounts on the same server.
    pub users: Vec<DuplicateUser>,
}

/// Summary of a user record returned by listing and lookup helpers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserSummary {
    /// Internal JellyTrack user ID.
    pub id: String,
    /// Owning JellyTrack server ID.
    pub server_id: String,
    /// Owning server display name.
    pub server_name: String,
    /// External Jellyfin user ID.
    pub jellyfin_user_id: String,
    /// Display username.
    pub username: String,
    /// Whether the user record is active.
    pub is_active: bool,
    /// Optional last activity timestamp (RFC 3339 string).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active: Option<String>,
}

/// Summary returned by [`merge_users`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeResult {
    /// Deleted source user ID.
    pub source_user_id: String,
    /// Surviving target user ID.
    pub target_user_id: String,
    /// Number of `"PlaybackHistory"` rows reassigned.
    pub sessions_moved: u64,
    /// Number of `"ActiveStream"` rows reassigned.
    pub streams_moved: u64,
    /// Number of `"DailyStats"` rows merged or reassigned.
    pub daily_stats_updated: usize,
}

type UserSummaryRow = (String, String, String, String, String, bool, Option<String>);

/// Lists JellyTrack users, optionally filtered by server and active status.
pub async fn list_users(
    db: &Database,
    server_id: Option<&str>,
    active_only: bool,
) -> Result<Vec<UserSummary>, UserError> {
    let mut sql = String::from(
        r#"SELECT u."id", u."serverId", COALESCE(s."name", ''), u."jellyfinUserId", u."username", u."isActive", CAST(u."lastActive" AS TEXT)
 FROM "User" u
 LEFT JOIN "Server" s ON s."id" = u."serverId"
 WHERE 1=1"#,
    );
    if server_id.is_some() {
        sql.push_str(r#" AND u."serverId" = ?"#);
    }
    if active_only {
        sql.push_str(r#" AND u."isActive" = TRUE"#);
    }
    sql.push_str(r#" ORDER BY u."username", u."serverId", u."id""#);
    let bound = db.bind(&sql);

    let rows: Vec<UserSummaryRow> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*bound));
            if let Some(sid) = server_id {
                q = q.bind(sid);
            }
            q.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*bound));
            if let Some(sid) = server_id {
                q = q.bind(sid);
            }
            q.fetch_all(pool).await?
        }
    };

    Ok(rows
        .into_iter()
        .map(
            |(id, server_id, server_name, jellyfin_user_id, username, is_active, last_active)| {
                UserSummary {
                    id,
                    server_id,
                    server_name,
                    jellyfin_user_id,
                    username,
                    is_active,
                    last_active,
                }
            },
        )
        .collect())
}

/// Detects duplicate same-username accounts within the same server.
///
/// Mirrors Go's `users.DetectDuplicates`.
pub async fn detect_duplicates(db: &Database) -> Result<Vec<DuplicateGroup>, UserError> {
    let query = r#"
		SELECT u."id", u."serverId", u."jellyfinUserId", u."username", u."isActive", s."name" AS "serverName"
		FROM "User" u
		JOIN "Server" s ON s."id" = u."serverId"
		WHERE EXISTS (SELECT 1 FROM "User" duplicate WHERE duplicate."serverId"=u."serverId" AND duplicate."username"=u."username" AND duplicate."id"<>u."id")
		ORDER BY u."username", u."serverId", u."createdAt", u."id"
	"#;

    let rows: Vec<(String, String, String, String, bool, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(query).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(query).fetch_all(pool).await?,
    };

    let mut result: Vec<DuplicateGroup> = Vec::new();
    let mut positions: HashMap<(String, String), usize> = HashMap::new();

    for (id, server_id, jellyfin_user_id, username, is_active, server_name) in rows {
        let key = (server_id.clone(), username.clone());
        let pos = if let Some(&existing) = positions.get(&key) {
            existing
        } else {
            let idx = result.len();
            positions.insert(key, idx);
            result.push(DuplicateGroup {
                username: username.clone(),
                count: 0,
                users: Vec::new(),
            });
            idx
        };

        let group = &mut result[pos];
        group.count += 1;
        group.users.push(DuplicateUser {
            id,
            server_id,
            server_name,
            jellyfin_user_id,
            username,
            is_active,
        });
    }

    Ok(result)
}

/// Removes one user account and its cascaded history.
///
/// Accepts either internal `"User"."id"` (exact match takes precedence) or an
/// unambiguous `"User"."jellyfinUserId"`. If the Jellyfin user ID exists on
/// multiple servers, returns [`UserError::Ambiguous`].
///
/// Mirrors Go's `users.DeleteUser`.
pub async fn delete_user(db: &Database, user_id: &str) -> Result<(), UserError> {
    let find_sql = db.bind(r#"SELECT "id" FROM "User" WHERE "id"=? OR "jellyfinUserId"=?"#);
    let rows: Vec<String> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*find_sql))
                .bind(user_id)
                .bind(user_id)
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*find_sql))
                .bind(user_id)
                .bind(user_id)
                .fetch_all(pool)
                .await?
        }
    };

    let target = if rows.iter().any(|id| id == user_id) {
        user_id.to_owned()
    } else {
        match rows.len() {
            0 => return Err(UserError::NotFound),
            1 => rows.into_iter().next().ok_or(UserError::NotFound)?,
            _ => return Err(UserError::Ambiguous),
        }
    };

    let delete_sql = db.bind(r#"DELETE FROM "User" WHERE "id"=?"#);
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(sqlx::AssertSqlSafe(&*delete_sql))
                .bind(&target)
                .execute(pool)
                .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(sqlx::AssertSqlSafe(&*delete_sql))
                .bind(&target)
                .execute(pool)
                .await?;
        }
    }

    Ok(())
}
