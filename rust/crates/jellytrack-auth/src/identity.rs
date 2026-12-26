//! Account identity normalization, deterministic user IDs, and session-to-user resolution.
//!
//! Mirrors Go's `internal/auth/identity.go`, `stableUserID`, and `upsertUser`.

use chrono::{DateTime, Utc};
pub use jellytrack_core::identity::{jellyfin_id_forms, same_jellyfin_id};
use jellytrack_core::security::encode_hex;
use jellytrack_db::{Database, format_utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::AuthError;
use crate::roles::Principal;

/// Resolved JellyTrack `"User"` account bound to a specific active `"Server"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountIdentity {
    /// Internal JellyTrack `"User"."id"`.
    pub id: String,
    /// Owning `"Server"."id"`.
    pub server_id: String,
    /// External Jellyfin user ID stored in `"User"."jellyfinUserId"`.
    pub jellyfin_user_id: String,
    /// Username stored in `"User"."username"`.
    pub username: String,
    /// Owning `"Server"."name"`.
    pub server_name: String,
}

/// Compares names ignoring case for every alphabet, like Go's `strings.EqualFold`.
pub(crate) fn eq_fold(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

impl AccountIdentity {
    /// Returns `true` if `alias` identifies this account (`"me"`, `"@me"`, internal ID,
    /// case-insensitive username, or matching Jellyfin user ID form).
    pub fn matches(&self, alias: &str) -> bool {
        if alias == "me" || alias == "@me" || alias == self.id || eq_fold(alias, &self.username) {
            return true;
        }
        let left_forms = jellyfin_id_forms(alias);
        let right_forms = jellyfin_id_forms(&self.jellyfin_user_id);
        left_forms
            .iter()
            .any(|l| right_forms.iter().any(|r| l == r))
    }
}

/// Computes the deterministic JellyTrack user primary key (`"usr_" + 32 hex chars`)
/// matching Go's `stableUserID(serverID, userID)`.
pub fn stable_user_id(server_id: &str, user_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(server_id.as_bytes());
    hasher.update(b":");
    hasher.update(user_id.as_bytes());
    let digest = hasher.finalize();
    format!("usr_{}", encode_hex(&digest[..16]))
}

/// Binds a session principal to exactly one active JellyTrack account and server.
///
/// Legacy sessions (with `identity_version == 0` and no `auth_server_id`) may fall back
/// to a display name only when a single compatible real account exists.
/// Mirrors Go's `ResolveAccount`.
pub async fn resolve_account(
    db: &Database,
    principal: &Principal,
) -> Result<AccountIdentity, AuthError> {
    if principal.identity_version > 0 && principal.auth_server_id.is_empty() {
        return Err(AuthError::AccountNotFound);
    }

    let mut where_clause: String;
    let mut args: Vec<String> = Vec::new();

    if !principal.auth_server_id.is_empty() {
        if principal.jellyfin_user_id.is_empty() {
            return Err(AuthError::AccountNotFound);
        }
        where_clause = r#"u."serverId"=?"#.to_owned();
        args.push(principal.auth_server_id.clone());
    } else if principal.jellyfin_user_id.starts_with("oidc-") {
        return Err(AuthError::AccountNotFound);
    } else {
        where_clause =
            r#"LOWER(u."username")=LOWER(?) AND u."jellyfinUserId" NOT LIKE 'oidc-%'"#.to_owned();
        args.push(principal.username.clone());
    }

    if !principal.jellyfin_user_id.is_empty() {
        let forms = jellyfin_id_forms(&principal.jellyfin_user_id);
        if forms.len() == 2 {
            where_clause.push_str(r#" AND (LOWER(u."jellyfinUserId") IN (?,?)"#);
            args.push(forms[0].clone());
            args.push(forms[1].clone());
        } else {
            where_clause.push_str(r#" AND (u."jellyfinUserId"=?"#);
            args.push(forms[0].clone());
        }
        if principal.auth_server_id.is_empty() {
            where_clause.push_str(r#" OR u."id"=?"#);
            args.push(principal.jellyfin_user_id.clone());
        }
        where_clause.push(')');
    }

    let raw_sql = format!(
        r#"SELECT u."id", u."serverId", u."jellyfinUserId", u."username", COALESCE(s."name", '') FROM "User" u LEFT JOIN "Server" s ON s."id"=u."serverId" WHERE ({where_clause}) AND u."isActive"=TRUE AND s."isActive"=TRUE LIMIT 2"#
    );
    let sql = db.bind(&raw_sql);

    let rows: Vec<(String, String, String, String, String)> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for arg in &args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for arg in &args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
    };

    if rows.len() != 1 {
        return Err(AuthError::AccountNotFound);
    }

    let (id, server_id, jellyfin_user_id, username, server_name) =
        rows.into_iter().next().ok_or(AuthError::AccountNotFound)?;
    Ok(AccountIdentity {
        id,
        server_id,
        jellyfin_user_id,
        username,
        server_name,
    })
}

/// Inserts or updates a Jellyfin user record while preserving canonical UUID identity
/// if the user already exists under a dashed/compact alias on the same server.
///
/// Mirrors Go's `Manager.upsertUser`.
pub async fn upsert_user(
    db: &Database,
    id: &str,
    server_id: &str,
    jf_user_id: &str,
    username: &str,
    last_active: DateTime<Utc>,
) -> Result<(), AuthError> {
    let mut target_id = id.to_owned();
    let mut target_jf_id = jf_user_id.to_owned();

    let forms = jellyfin_id_forms(jf_user_id);
    if forms.len() == 2 {
        let lookup_sql = db.bind(
            r#"SELECT "id", "jellyfinUserId" FROM "User" WHERE "serverId"=? AND LOWER("jellyfinUserId") IN (?,?) LIMIT 2"#,
        );
        let matches: Vec<(String, String)> = match db {
            Database::Sqlite(pool) => {
                sqlx::query_as(sqlx::AssertSqlSafe(&*lookup_sql))
                    .bind(server_id)
                    .bind(&forms[0])
                    .bind(&forms[1])
                    .fetch_all(pool)
                    .await?
            }
            Database::Postgres(pool) => {
                sqlx::query_as(sqlx::AssertSqlSafe(&*lookup_sql))
                    .bind(server_id)
                    .bind(&forms[0])
                    .bind(&forms[1])
                    .fetch_all(pool)
                    .await?
            }
        };
        if matches.len() > 1 {
            return Err(AuthError::AmbiguousIdentity(
                "ambiguous Jellyfin user identity".to_owned(),
            ));
        }
        if let Some((existing_id, existing_jf_id)) = matches.into_iter().next() {
            target_id = existing_id;
            target_jf_id = existing_jf_id;
        }
    }

    let upsert_sql = db.bind(
        r#"INSERT INTO "User" ("id", "serverId", "jellyfinUserId", "username", "lastActive", "isActive", "updatedAt")
VALUES (?, ?, ?, ?, ?, TRUE, CURRENT_TIMESTAMP)
ON CONFLICT("jellyfinUserId", "serverId") DO UPDATE SET
  "username" = excluded."username",
  "lastActive" = COALESCE(excluded."lastActive", "User"."lastActive"),
  "isActive" = TRUE,
  "updatedAt" = CURRENT_TIMESTAMP"#,
    );

    match db {
        Database::Sqlite(pool) => {
            sqlx::query(sqlx::AssertSqlSafe(&*upsert_sql))
                .bind(&target_id)
                .bind(server_id)
                .bind(&target_jf_id)
                .bind(username)
                .bind(format_utc(last_active))
                .execute(pool)
                .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(sqlx::AssertSqlSafe(&*upsert_sql))
                .bind(&target_id)
                .bind(server_id)
                .bind(&target_jf_id)
                .bind(username)
                .bind(last_active)
                .execute(pool)
                .await?;
        }
    }

    Ok(())
}
