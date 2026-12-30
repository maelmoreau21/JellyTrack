//! Typed errors for authentication, session management, OIDC, and user operations.

use thiserror::Error;

/// Errors returned by authentication, session, account linking, and OIDC operations.
#[derive(Debug, Error)]
pub enum AuthError {
    /// Error propagated from `jellytrack-db`.
    #[error("database error: {0}")]
    Db(#[from] jellytrack_db::DbError),

    /// Direct SQLx error.
    #[error("sql error: {0}")]
    Sqlx(#[from] sqlx::Error),

    /// JSON serialization or deserialization failure.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// Outbound HTTP request error (OIDC discovery, token exchange, UserInfo, JWKS).
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    /// Password hashing or verification failure.
    #[error("bcrypt error: {0}")]
    Bcrypt(#[from] bcrypt::BcryptError),

    /// Cryptographic or HMAC error.
    #[error("crypto error: {0}")]
    Crypto(String),

    /// Session signing secret is missing or invalid (< 32 chars or placeholder).
    #[error("session secret must be at least 32 characters")]
    MissingSecret,

    /// Invalid configuration (for example `JELLYTRACK_URL` or OIDC issuer).
    #[error("invalid auth configuration: {0}")]
    InvalidConfiguration(String),

    /// Authentication credentials were rejected.
    #[error("invalid credentials")]
    InvalidCredentials,

    /// Local admin password does not satisfy complexity policy.
    #[error("local admin password is too weak")]
    WeakLocalAdminPassword,

    /// Classic Jellyfin username/password login is disabled (`JELLYFIN_AUTH_ENABLED=false`).
    #[error("classic Jellyfin login is disabled")]
    JellyfinAuthDisabled,

    /// Password login was denied by provider policy (for example LDAP account under `LDAP_SSO_ONLY=true`).
    #[error("password login forbidden: {0}")]
    PasswordLoginForbidden(String),

    /// SSO login was refused because `LDAP_SSO_ONLY=true` reserves SSO for LDAP accounts.
    #[error(
        "LDAP_SSO_ONLY=true reserves SSO for LDAP accounts: native Jellyfin accounts use their password, or set LDAP_SSO_ONLY=false"
    )]
    SsoProviderRefused,

    /// One or more Jellyfin servers could not be reached to enumerate accounts.
    #[error("a Jellyfin server did not return its accounts")]
    ServerUnreachable,

    /// A Jellyfin server refused or failed a request.
    #[error(transparent)]
    Jellyfin(#[from] jellytrack_jellyfin::JellyfinError),

    /// Requested server is not allowed for authentication.
    #[error("authentication via this server is not allowed")]
    ServerNotAllowed,

    /// Too many failed login attempts for this client IP/prefix.
    #[error("rate limited; retry after {retry_after_secs}s")]
    RateLimited {
        /// Seconds until the rate limit window resets.
        retry_after_secs: u64,
    },

    /// Valid authenticated session is required.
    #[error("session required")]
    Unauthorized,

    /// Authenticated principal lacks required permissions.
    #[error("forbidden: {0}")]
    Forbidden(String),

    /// CSRF token is missing or invalid.
    #[error("invalid csrf token")]
    InvalidCsrf,

    /// Request `Origin`/`Referer` failed same-origin checks.
    #[error("origin rejected")]
    InvalidOrigin,

    /// No unique active account matched the session principal.
    #[error("account not found or ambiguous")]
    AccountNotFound,

    /// Sensitive action requires a session created within the last 10 minutes.
    #[error("recent authentication required")]
    SessionNotRecent,

    /// Account link proof is invalid, expired, revoked, or targets the current account.
    #[error("invalid link proof: {0}")]
    InvalidLinkProof(String),

    /// Account link operation encountered a conflict (already linked elsewhere, limit reached, or race).
    #[error("link conflict: {0}")]
    LinkConflict(String),

    /// Target linked account was not found in the current person's associations.
    #[error("linked account not found")]
    LinkNotFound,

    /// Ambiguous Jellyfin identity across accounts.
    #[error("ambiguous identity: {0}")]
    AmbiguousIdentity(String),

    /// OIDC protocol, token verification, or claim validation error.
    #[error("oidc error: {0}")]
    Oidc(String),
}

/// Errors returned by user directory, duplicate detection, merge, and deletion operations.
#[derive(Debug, Error)]
pub enum UserError {
    /// No user matched the requested ID.
    #[error("user not found")]
    NotFound,

    /// A Jellyfin user ID matched accounts on multiple servers.
    #[error("this Jellyfin user exists on several servers")]
    Ambiguous,

    /// Attempted to merge a user into itself.
    #[error("cannot merge user into itself")]
    SelfMerge,

    /// Attempted to merge users belonging to different Jellyfin servers.
    #[error("cannot merge accounts from different servers")]
    CrossServerMerge,

    /// Source user could not be found during merge.
    #[error("source user not found: {0}")]
    SourceNotFound(String),

    /// Target user could not be found during merge.
    #[error("target user not found: {0}")]
    TargetNotFound(String),

    /// Direct SQLx error.
    #[error("sql error: {0}")]
    Sqlx(#[from] sqlx::Error),

    /// Error propagated from `jellytrack-db`.
    #[error("database error: {0}")]
    Db(#[from] jellytrack_db::DbError),
}
