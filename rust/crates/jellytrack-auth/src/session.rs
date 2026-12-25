//! Session cookie HMAC signing/verification, CSRF token generation, session
//! cleanup/revocation, and stale Jellyfin session revocation.
//!
//! Mirrors Go's `sign`, `verify`, `csrf`, `checkCSRF`, and `internal/auth/session_check.go`.

use std::collections::HashMap;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, SecondsFormat, Utc};
use jellytrack_core::security::{constant_time_eq, encode_hex, hmac_sha256};
use jellytrack_db::{Database, format_utc};
use jellytrack_jellyfin::client::{AuthenticatedUser, Client as JellyfinClient};

use crate::error::AuthError;
use crate::identity::jellyfin_id_forms;
use crate::login_policy::server_api_key_with;
use crate::roles::Principal;

/// HTTP cookie name storing the signed JellyTrack session token.
pub const SESSION_COOKIE_NAME: &str = "jellytrack_session";
/// Standard session duration (24 hours).
pub const NORMAL_SESSION_SECS: i64 = 24 * 3600;
/// Remember-me session duration (30 days).
pub const REMEMBER_ME_SESSION_SECS: i64 = 30 * 24 * 3600;

const STALE_CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// Signs a session ID and expiry timestamp (Unix seconds) using HMAC-SHA256.
///
/// Exact Go wire format: `<id>.<base64url(RFC3339_UTC)>.<base64url(HMAC-SHA256)>`.
pub fn sign_session_cookie(secret: &str, id: &str, expiry_unix: i64) -> Result<String, AuthError> {
    if secret.is_empty() {
        return Err(AuthError::MissingSecret);
    }
    let dt = DateTime::<Utc>::from_timestamp(expiry_unix, 0)
        .ok_or_else(|| AuthError::Crypto("invalid expiry timestamp".to_owned()))?;
    let expiry_rfc3339 = dt.to_rfc3339_opts(SecondsFormat::Secs, true);
    let payload = format!("{id}.{}", URL_SAFE_NO_PAD.encode(expiry_rfc3339.as_bytes()));
    let mac = hmac_sha256(secret.as_bytes(), payload.as_bytes())
        .map_err(|e| AuthError::Crypto(e.to_string()))?;
    Ok(format!("{payload}.{}", URL_SAFE_NO_PAD.encode(mac)))
}

/// Verifies a signed session cookie value against `secret` and current time `now`.
///
/// Returns `Some((session_id, expiry_unix))` if the signature is valid and the
/// token is not expired.
pub fn verify_session_cookie(
    secret: &str,
    value: &str,
    now: DateTime<Utc>,
) -> Option<(String, i64)> {
    if secret.is_empty() {
        return None;
    }
    let mut parts = value.split('.');
    let (Some(id), Some(exp_b64), Some(sig_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let sig = URL_SAFE_NO_PAD.decode(sig_b64).ok()?;
    let payload = format!("{id}.{exp_b64}");
    let expected = hmac_sha256(secret.as_bytes(), payload.as_bytes()).ok()?;
    if !constant_time_eq(&sig, &expected) {
        return None;
    }
    let raw_exp = URL_SAFE_NO_PAD.decode(exp_b64).ok()?;
    let exp_str = std::str::from_utf8(&raw_exp).ok()?;
    let exp_dt = DateTime::parse_from_rfc3339(exp_str)
        .ok()?
        .with_timezone(&Utc);
    if exp_dt <= now {
        return None;
    }
    Some((id.to_owned(), exp_dt.timestamp()))
}

/// Computes the deterministic session-bound CSRF token (`hex(HMAC-SHA256(secret, "csrf:" + id))`).
pub fn csrf_token(secret: &str, session_id: &str) -> Result<String, AuthError> {
    let data = format!("csrf:{session_id}");
    let mac = hmac_sha256(secret.as_bytes(), data.as_bytes())
        .map_err(|e| AuthError::Crypto(e.to_string()))?;
    Ok(encode_hex(&mac))
}

/// Verifies a submitted CSRF token in constant time.
pub fn verify_csrf_token(secret: &str, session_id: &str, given: &str) -> bool {
    let Ok(expected) = csrf_token(secret, session_id) else {
        return false;
    };
    constant_time_eq(given.as_bytes(), expected.as_bytes())
}

/// Deletes expired rows from `"AuthSession"` and returns the number of rows removed.
pub async fn cleanup_expired_sessions(db: &Database) -> Result<u64, AuthError> {
    let now = Utc::now();
    let sql = db.bind(r#"DELETE FROM "AuthSession" WHERE "expiresAt" <= ?"#);
    let affected = match db {
        Database::Sqlite(pool) => sqlx::query(&sql)
            .bind(format_utc(now))
            .execute(pool)
            .await?
            .rows_affected(),
        Database::Postgres(pool) => sqlx::query(&sql)
            .bind(now)
            .execute(pool)
            .await?
            .rows_affected(),
    };
    Ok(affected)
}

/// Revokes all active sessions globally by updating `"GlobalSettings"."authSessionsRevokedAt"`
/// and deleting all rows in `"AuthSession"`.
pub async fn revoke_all_sessions(db: &Database) -> Result<(), AuthError> {
    let now = Utc::now();
    let upsert_sql = db.bind(
        r#"INSERT INTO "GlobalSettings" ("id", "authSessionsRevokedAt") VALUES ('global', ?) ON CONFLICT("id") DO UPDATE SET "authSessionsRevokedAt" = excluded."authSessionsRevokedAt""#,
    );
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(&upsert_sql)
                .bind(format_utc(now))
                .execute(pool)
                .await?;
            sqlx::query(r#"DELETE FROM "AuthSession""#)
                .execute(pool)
                .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(&upsert_sql).bind(now).execute(pool).await?;
            sqlx::query(r#"DELETE FROM "AuthSession""#)
                .execute(pool)
                .await?;
        }
    }
    Ok(())
}

/// Outcome of [`revoke_stale_sessions`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaleRevocationReport {
    /// Total number of stale sessions removed from `"AuthSession"`.
    pub revoked: usize,
    /// Per-server errors encountered while contacting Jellyfin servers (non-fatal for other servers).
    pub errors: Vec<String>,
}

#[derive(Debug)]
struct TrackedSession {
    id: String,
    user_id: String,
    admin: bool,
}

/// Closes sessions of Jellyfin accounts that were removed, disabled, or demoted from
/// administrator status on their Jellyfin server.
///
/// Mirrors Go's `RevokeStaleSessions`: a server that fails to answer or returns an empty
/// account list changes nothing.
pub async fn revoke_stale_sessions(db: &Database) -> Result<StaleRevocationReport, AuthError> {
    revoke_stale_sessions_with(db, |k| std::env::var(k).ok()).await
}

/// Custom-env variant of [`revoke_stale_sessions`] for deterministic testing.
pub async fn revoke_stale_sessions_with<F>(
    db: &Database,
    get: F,
) -> Result<StaleRevocationReport, AuthError>
where
    F: Fn(&str) -> Option<String>,
{
    let select_sql = r#"SELECT "id", "role", COALESCE("identity", '') FROM "AuthSession""#;
    let rows: Vec<(String, String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(select_sql).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(select_sql).fetch_all(pool).await?,
    };

    let mut by_server: HashMap<String, Vec<TrackedSession>> = HashMap::new();
    for (id, role, raw) in rows {
        let Ok(identity) = serde_json::from_str::<Principal>(&raw) else {
            continue;
        };
        if identity.auth_server_id.is_empty()
            || identity.jellyfin_user_id.is_empty()
            || identity.jellyfin_user_id.starts_with("oidc-")
        {
            continue;
        }
        by_server
            .entry(identity.auth_server_id)
            .or_default()
            .push(TrackedSession {
                id,
                user_id: identity.jellyfin_user_id,
                admin: role == "server_admin" || role == "admin",
            });
    }

    let mut report = StaleRevocationReport::default();
    let delete_sql = db.bind(r#"DELETE FROM "AuthSession" WHERE "id"=?"#);

    for (server_id, sessions) in by_server {
        let users = match fetch_server_accounts(db, &server_id, &get).await {
            Ok(users) => users,
            Err(err) => {
                report.errors.push(format!("server {server_id}: {err}"));
                continue;
            }
        };

        let mut accounts: HashMap<String, AuthenticatedUser> = HashMap::with_capacity(users.len());
        for user in users {
            if !user.id.is_empty() {
                let canonical = jellyfin_id_forms(&user.id)[0].clone();
                accounts.insert(canonical, user);
            }
        }
        if accounts.is_empty() {
            continue;
        }

        for session in sessions {
            let canonical = jellyfin_id_forms(&session.user_id)[0].clone();
            let keep = accounts.get(&canonical).is_some_and(|account| {
                !account.policy.is_disabled && (!session.admin || account.policy.is_administrator)
            });
            if keep {
                continue;
            }
            match db {
                Database::Sqlite(pool) => {
                    sqlx::query(&delete_sql)
                        .bind(&session.id)
                        .execute(pool)
                        .await?;
                }
                Database::Postgres(pool) => {
                    sqlx::query(&delete_sql)
                        .bind(&session.id)
                        .execute(pool)
                        .await?;
                }
            }
            report.revoked += 1;
        }
    }

    Ok(report)
}

async fn fetch_server_accounts<F>(
    db: &Database,
    server_id: &str,
    get: &F,
) -> Result<Vec<AuthenticatedUser>, AuthError>
where
    F: Fn(&str) -> Option<String>,
{
    let sql = db.bind(r#"SELECT "url", COALESCE("jellyfinApiKey", '') FROM "Server" WHERE "id"=?"#);
    let row: Option<(String, String)> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(&sql)
                .bind(server_id)
                .fetch_optional(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(&sql)
                .bind(server_id)
                .fetch_optional(pool)
                .await?
        }
    };
    let (server_url, stored_key) = row.ok_or(AuthError::AccountNotFound)?;
    let api_key = server_api_key_with(&server_url, &stored_key, get);
    let client =
        JellyfinClient::new(&server_url, &api_key).map_err(|e| AuthError::Oidc(e.to_string()))?;
    tokio::time::timeout(STALE_CHECK_TIMEOUT, client.authentication_users())
        .await
        .map_err(|_| AuthError::ServerUnreachable)?
        .map_err(|_| AuthError::ServerUnreachable)
}
