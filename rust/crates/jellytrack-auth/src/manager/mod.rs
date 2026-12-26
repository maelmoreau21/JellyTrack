//! Authentication manager, session lifecycle, and Axum router assembly.
//!
//! Mirrors Go's `internal/auth/auth.go` (`Manager`, `New`, `Routes`,
//! `authenticate`, `createSessionIdentity`, `resolveOIDC`).

pub mod accounts_handlers;
pub mod login;
pub mod middleware;
mod oidc_exchange;
pub mod oidc_handlers;
mod router;
pub mod session_handlers;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use axum::http::HeaderMap;
use chrono::Utc;
use jellytrack_core::config::{environment_bool, environment_override_with, load_dotenv};
use jellytrack_db::{Database, format_utc, parse_time};
use jellytrack_jellyfin::client::AuthenticatedUser;
use serde_json::Value;

pub(crate) use router::{
    append_cookie, json_response, peer_info_from_extensions, redirect_response,
};

use crate::error::AuthError;
use crate::login_policy::oidc_account;
use crate::origin::{
    CookieOptions, SameSite, build_set_cookie, cookie_secure_with, extract_cookie, same_origin_with,
};
use crate::password::{
    LoginRateLimiter, first_non_empty, hash_password, random_base64url, secret_value,
    strong_password,
};
use crate::roles::{
    Principal, ResolvedOidcConfig, global_identity_allowed_with, oidc_admin_allowed,
};
use crate::session::{
    NORMAL_SESSION_SECS, REMEMBER_ME_SESSION_SECS, SESSION_COOKIE_NAME, csrf_token,
    sign_session_cookie, verify_csrf_token, verify_session_cookie,
};

pub use middleware::{AdminPrincipal, AuthenticatedPrincipal, require_admin, require_auth};

const DEFAULT_OIDC_TIMEOUT: Duration = Duration::from_secs(15);

/// Single-round-trip SQLite session + global revocation lookup (zero per-request allocation).
const SQLITE_AUTH_SESSION_SQL: &str = r#"SELECT s."username", s."role", CAST(s."expiresAt" AS TEXT), CAST(s."createdAt" AS TEXT), s."identity", (SELECT CAST(g."authSessionsRevokedAt" AS TEXT) FROM "GlobalSettings" g WHERE g."id"='global') FROM "AuthSession" s WHERE s."id"=?"#;

/// Single-round-trip PostgreSQL session + global revocation lookup (zero per-request allocation).
const POSTGRES_AUTH_SESSION_SQL: &str = r#"SELECT s."username", s."role", CAST(s."expiresAt" AS TEXT), CAST(s."createdAt" AS TEXT), s."identity", (SELECT CAST(g."authSessionsRevokedAt" AS TEXT) FROM "GlobalSettings" g WHERE g."id"='global') FROM "AuthSession" s WHERE s."id"=$1"#;

type AuthSessionLookupRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
);

/// Environment lookup callback enabling race-free tests without mutating process env vars.
pub type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Central authentication & session manager shared across Axum routes and middleware.
pub struct AuthManager {
    pub(crate) db: Database,
    pub(crate) env: EnvLookup,
    pub(crate) secret: String,
    pub(crate) username: String,
    pub(crate) password_hash: Option<String>,
    oidc_issuer: String,
    oidc_client_id: String,
    oidc_client_secret: String,
    oidc_user_group: String,
    oidc_admin_group: String,
    oidc_enabled: bool,
    oidc_auto_redirect: bool,
    pub(crate) oidc_timeout: Duration,
    pub(crate) rate_limiter: LoginRateLimiter,
    pub(crate) http_client: reqwest::Client,
}

impl fmt::Debug for AuthManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthManager")
            .field("driver", &self.db.driver())
            .field("username", &self.username)
            .field("has_secret", &(!self.secret.is_empty()))
            .field("has_password_hash", &self.password_hash.is_some())
            .field("oidc_enabled", &self.oidc_enabled)
            .field("oidc_issuer", &self.oidc_issuer)
            .field("oidc_client_id", &self.oidc_client_id)
            .finish_non_exhaustive()
    }
}

impl AuthManager {
    /// Creates an [`AuthManager`] configured from `.env` + current process environment.
    ///
    /// Mirrors Go's `auth.New(db, driver)`.
    pub fn new(db: Database) -> Self {
        load_dotenv();
        Self::with_env(db, Arc::new(|k| std::env::var(k).ok()))
    }

    /// Creates an [`AuthManager`] using a custom environment lookup function.
    ///
    /// Used by deterministic unit/integration tests and embedded setups.
    pub fn with_env(db: Database, env: EnvLookup) -> Self {
        let s1 = env("JELLYTRACK_SECRET");
        let s2 = env("AUTH_SECRET");
        let secret = secret_value(&[s1.as_deref(), s2.as_deref()]);

        let u1 = env("JELLYTRACK_LOCAL_ADMIN_USER");
        let u2 = env("LOCAL_ADMIN_USER");
        let u3 = env("JELLYGATE_LOCAL_ADMIN_USER");
        let username =
            first_non_empty(&[u1.as_deref(), u2.as_deref(), u3.as_deref(), Some("admin")]);

        let p1 = env("JELLYTRACK_LOCAL_ADMIN_PASSWORD");
        let p2 = env("LOCAL_ADMIN_PASSWORD");
        let p3 = env("JELLYGATE_LOCAL_ADMIN_PASSWORD");
        let password = first_non_empty(&[p1.as_deref(), p2.as_deref(), p3.as_deref()]);

        let password_hash = if strong_password(&username, &password)
            && secret.len() >= 32
            && !secret.starts_with("CHANGE_ME")
        {
            hash_password(&password).ok()
        } else {
            None
        };

        let i1 = env("OIDC_ISSUER");
        let i2 = env("OIDC_URL");
        let i3 = env("AUTHENTIK_URL");
        let i4 = env("JELLYTRACK_AUTHENTIK_URL");
        let issuer = first_non_empty(&[i1.as_deref(), i2.as_deref(), i3.as_deref(), i4.as_deref()]);

        let oidc_env_raw = env("OIDC_ENABLED").unwrap_or_default();
        let oidc_env = environment_bool(&oidc_env_raw);

        let cid = env("OIDC_CLIENT_ID");
        let client_id = first_non_empty(&[cid.as_deref(), Some("jellytrack")]);

        let ar1 = env("OIDC_AUTO_REDIRECT");
        let ar2 = env("OIDC_AUTO_LOGIN");
        let auto_redir_raw = first_non_empty(&[ar1.as_deref(), ar2.as_deref()]);
        let auto_redirect = auto_redir_raw.eq_ignore_ascii_case("true") || auto_redir_raw == "1";

        let http_client = reqwest::Client::builder()
            .timeout(DEFAULT_OIDC_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            db,
            oidc_client_secret: env("OIDC_CLIENT_SECRET").unwrap_or_default(),
            oidc_user_group: env("OIDC_USER_GROUP").map_or_default(|v| v.trim().to_owned()),
            oidc_admin_group: env("OIDC_ADMIN_GROUP").map_or_default(|v| v.trim().to_owned()),
            oidc_enabled: oidc_env || !issuer.is_empty(),
            oidc_issuer: issuer,
            oidc_client_id: client_id,
            oidc_auto_redirect: auto_redirect,
            oidc_timeout: DEFAULT_OIDC_TIMEOUT,
            secret,
            username,
            password_hash,
            env,
            rate_limiter: LoginRateLimiter::default(),
            http_client,
        }
    }

    /// Borrows the underlying database pool.
    pub fn db(&self) -> &Database {
        &self.db
    }

    /// Resolves effective OIDC configuration from environment overrides only
    /// (ignoring legacy database `GlobalSettings.ssoSettings`).
    ///
    /// Mirrors Go's `Manager.resolveOIDC`.
    pub fn resolve_oidc(&self) -> ResolvedOidcConfig {
        let mut cfg = ResolvedOidcConfig {
            enabled: self.oidc_enabled,
            issuer: self.oidc_issuer.clone(),
            client_id: self.oidc_client_id.clone(),
            client_secret: self.oidc_client_secret.clone(),
            user_group: self.oidc_user_group.clone(),
            admin_group: self.oidc_admin_group.clone(),
            auto_redirect: self.oidc_auto_redirect,
        };

        let get = |k: &str| (self.env)(k);
        let (enabled_val, enabled_set) = environment_override_with("", &["OIDC_ENABLED"], get);
        if enabled_set {
            cfg.enabled = environment_bool(&enabled_val);
        }
        (cfg.issuer, _) = environment_override_with(
            &cfg.issuer,
            &[
                "OIDC_ISSUER",
                "OIDC_URL",
                "AUTHENTIK_URL",
                "JELLYTRACK_AUTHENTIK_URL",
            ],
            get,
        );
        (cfg.client_id, _) = environment_override_with(&cfg.client_id, &["OIDC_CLIENT_ID"], get);
        (cfg.client_secret, _) =
            environment_override_with(&cfg.client_secret, &["OIDC_CLIENT_SECRET"], get);
        (cfg.user_group, _) = environment_override_with(&cfg.user_group, &["OIDC_USER_GROUP"], get);
        (cfg.admin_group, _) =
            environment_override_with(&cfg.admin_group, &["OIDC_ADMIN_GROUP"], get);
        let (ar_val, ar_set) =
            environment_override_with("", &["OIDC_AUTO_REDIRECT", "OIDC_AUTO_LOGIN"], get);
        if ar_set {
            cfg.auto_redirect = environment_bool(&ar_val);
        }
        cfg
    }

    /// Returns whether local administrator credentials are configured.
    pub fn has_local_admin(&self) -> bool {
        self.password_hash.is_some()
            || (self.env)("JELLYTRACK_LOCAL_ADMIN_PASSWORD").is_some_and(|v| !v.trim().is_empty())
            || (self.env)("LOCAL_ADMIN_PASSWORD").is_some_and(|v| !v.trim().is_empty())
            || (self.env)("JELLYGATE_LOCAL_ADMIN_PASSWORD").is_some_and(|v| !v.trim().is_empty())
    }

    /// Computes the CSRF token bound to `session_id`.
    pub fn csrf_for_session(&self, session_id: &str) -> Result<String, AuthError> {
        csrf_token(&self.secret, session_id)
    }

    /// Verifies `X-CSRF-Token` header and `SameOrigin` for `principal`.
    pub fn check_csrf(
        &self,
        headers: &HeaderMap,
        host: &str,
        remote_addr: &str,
        principal: &Principal,
    ) -> bool {
        let given = headers
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        verify_csrf_token(&self.secret, principal.session_id(), given)
            && same_origin_with(headers, host, remote_addr, |k| (self.env)(k))
    }

    /// Creates a new `"AuthSession"` row, returning `(set_cookie_header, csrf_token, session_id)`.
    pub async fn create_session_identity(
        &self,
        mut principal: Principal,
        remember_me: bool,
        headers: Option<&HeaderMap>,
        remote_addr: &str,
        is_tls: bool,
    ) -> Result<(String, String, String), AuthError> {
        if self.secret.is_empty() {
            return Err(AuthError::MissingSecret);
        }

        principal.identity_version = 2;
        let id = random_base64url(32);

        let remember_thirty: bool = match &self.db {
            Database::Sqlite(pool) => sqlx::query_scalar(
                r#"SELECT "authRememberThirtyDaysEnabled" FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .unwrap_or(false),
            Database::Postgres(pool) => sqlx::query_scalar(
                r#"SELECT "authRememberThirtyDaysEnabled" FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .unwrap_or(false),
        };

        let duration_secs = if remember_me || remember_thirty {
            REMEMBER_ME_SESSION_SECS
        } else {
            NORMAL_SESSION_SECS
        };

        let now = Utc::now();
        let expires = now + chrono::Duration::seconds(duration_secs);
        let identity_json = serde_json::to_string(&principal)?;

        let insert_sql = self.db.bind(
            r#"INSERT INTO "AuthSession" ("id","username","role","expiresAt","createdAt","identity") VALUES (?,?,?,?,?,?)"#,
        );
        match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query(sqlx::AssertSqlSafe(&*insert_sql))
                    .bind(&id)
                    .bind(&principal.username)
                    .bind(&principal.role)
                    .bind(format_utc(expires))
                    .bind(format_utc(now))
                    .bind(&identity_json)
                    .execute(pool)
                    .await?;
            }
            Database::Postgres(pool) => {
                sqlx::query(sqlx::AssertSqlSafe(&*insert_sql))
                    .bind(&id)
                    .bind(&principal.username)
                    .bind(&principal.role)
                    .bind(expires)
                    .bind(now)
                    .bind(&identity_json)
                    .execute(pool)
                    .await?;
            }
        }

        let signed = sign_session_cookie(&self.secret, &id, expires.timestamp())?;
        let secure = cookie_secure_with(headers, remote_addr, is_tls, |k| (self.env)(k));
        let cookie_header = build_set_cookie(
            SESSION_COOKIE_NAME,
            &signed,
            &CookieOptions {
                path: "/",
                expires: Some(expires),
                max_age: Some(duration_secs),
                http_only: true,
                secure,
                same_site: SameSite::Lax,
            },
        );
        let csrf = self.csrf_for_session(&id)?;
        Ok((cookie_header, csrf, id))
    }

    /// Authenticates an incoming request from its `Cookie` headers in a single DB round-trip.
    ///
    /// Mirrors Go's `Manager.authenticate`:
    /// - Verifies HMAC signature and cookie expiration.
    /// - Fetches `"AuthSession"` and `"GlobalSettings"."authSessionsRevokedAt"` together
    ///   (failing closed if `"GlobalSettings"` cannot be queried).
    /// - Rejects and deletes sessions created before `authSessionsRevokedAt`.
    /// - Rejects pre-policy sessions (`identity_version < 2`).
    /// - Downgrades legacy remote `"admin"` to `"server_admin"`, and revokes `"super_admin"`
    ///   if neither `local-admin`, explicit `JELLYTRACK_SUPER_ADMIN_IDENTITIES`, nor active OIDC admin group.
    pub async fn authenticate_headers(&self, headers: &HeaderMap) -> Option<Principal> {
        let cookie_val = extract_cookie(headers, SESSION_COOKIE_NAME)?;
        let now = Utc::now();
        let (id, expiry_unix) = verify_session_cookie(&self.secret, &cookie_val, now)?;

        let row: Option<AuthSessionLookupRow> = match &self.db {
            Database::Sqlite(pool) => sqlx::query_as(SQLITE_AUTH_SESSION_SQL)
                .bind(&id)
                .fetch_optional(pool)
                .await
                .ok()?,
            Database::Postgres(pool) => sqlx::query_as(POSTGRES_AUTH_SESSION_SQL)
                .bind(&id)
                .fetch_optional(pool)
                .await
                .ok()?,
        };

        let (username, role, expires_str, created_str, identity_opt, revoked_opt) = row?;
        let parsed_exp = parse_time(&expires_str).ok()?;
        if parsed_exp <= now || parsed_exp.timestamp() != expiry_unix {
            return None;
        }

        if let Some(revoked_str) = revoked_opt
            && !revoked_str.is_empty()
            && let (Ok(r_time), Ok(c_time)) = (parse_time(&revoked_str), parse_time(&created_str))
            && c_time < r_time
        {
            let _ = self.delete_session(&id).await;
            return None;
        }

        let mut principal = Principal {
            username,
            role,
            ..Principal::default()
        }
        .with_session_id(id);

        if let Some(identity_json) = identity_opt
            && let Ok(stored) = serde_json::from_str::<Principal>(&identity_json)
        {
            principal.jellyfin_user_id = stored.jellyfin_user_id;
            principal.auth_server_id = stored.auth_server_id;
            principal.auth_server_name = stored.auth_server_name;
            principal.auth_server_is_primary = stored.auth_server_is_primary;
            principal.identity_version = stored.identity_version;
            principal.auth_method = stored.auth_method;
            principal.oidc_issuer = stored.oidc_issuer;
            principal.oidc_subject = stored.oidc_subject;
            principal.oidc_admin_group = stored.oidc_admin_group;
        }

        // Pre-policy sessions require a fresh login.
        if principal.identity_version < 2 {
            return None;
        }

        if principal.role == "admin" && !principal.is_local_session() {
            "server_admin".clone_into(&mut principal.role);
        }

        // Only evaluate env-based super_admin revocation checks when needed (avoids ~10 env syscalls
        // per request on regular user and local-admin traffic).
        if principal.role == "super_admin"
            && principal.auth_method != "local-admin"
            && !global_identity_allowed_with(
                &principal.auth_server_id,
                &principal.jellyfin_user_id,
                |k| (self.env)(k),
            )
            && !oidc_admin_allowed(&principal, &self.resolve_oidc())
        {
            "user".clone_into(&mut principal.role);
        }

        Some(principal)
    }

    /// Deletes a single session by ID from `"AuthSession"`.
    pub async fn delete_session(&self, session_id: &str) -> Result<(), AuthError> {
        match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query(r#"DELETE FROM "AuthSession" WHERE "id"=?"#)
                    .bind(session_id)
                    .execute(pool)
                    .await?;
            }
            Database::Postgres(pool) => {
                sqlx::query(r#"DELETE FROM "AuthSession" WHERE "id"=$1"#)
                    .bind(session_id)
                    .execute(pool)
                    .await?;
            }
        }
        Ok(())
    }

    /// Reconciles OIDC claims directly (exposed for tests and callers outside HTTP).
    pub async fn resolve_oidc_account(
        &self,
        claims: &serde_json::Map<String, Value>,
        selected_server: Option<&str>,
    ) -> Result<(AuthenticatedUser, String), AuthError> {
        oidc_account(&self.db, claims, selected_server, |k| (self.env)(k)).await
    }
}
