//! Error types for `jellytrack-jellyfin`.

use thiserror::Error;

/// Result alias for `jellytrack-jellyfin` operations.
pub type JellyfinResult<T> = Result<T, JellyfinError>;

/// Errors produced by Jellyfin HTTP calls, authentication, or catalog synchronization.
#[derive(Debug, Error)]
pub enum JellyfinError {
    /// Missing or invalid Jellyfin client configuration (URL, API key, credentials).
    #[error("{0}")]
    InvalidConfig(String),
    /// Jellyfin rejected the provided username/password (HTTP 401/403).
    #[error("invalid Jellyfin credentials")]
    InvalidCredentials,
    /// Jellyfin returned a non-2xx HTTP status code.
    #[error("Jellyfin returned HTTP {status} for {path}")]
    HttpStatus {
        /// HTTP status code returned by Jellyfin.
        status: u16,
        /// Request path.
        path: String,
    },
    /// Jellyfin response body exceeded the configured safety limit.
    #[error("Jellyfin response exceeds {max_bytes} bytes")]
    ResponseTooLarge {
        /// Maximum permitted payload size in bytes.
        max_bytes: usize,
    },
    /// Failed to parse JSON returned by Jellyfin.
    #[error("invalid Jellyfin JSON for {path}: {source}")]
    InvalidJson {
        /// Request path.
        path: String,
        /// Underlying JSON decoding error.
        #[source]
        source: serde_json::Error,
    },
    /// Transport-level HTTP error.
    #[error("Jellyfin request failed: {0}")]
    Request(#[from] reqwest::Error),
    /// SSRF or upstream TLS policy violation.
    #[error(transparent)]
    Security(#[from] jellytrack_core::SecurityError),
    /// Database layer error.
    #[error(transparent)]
    Database(#[from] jellytrack_db::DbError),
    /// Direct SQLx error.
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    /// Synchronization or identity safety error.
    #[error("{0}")]
    Sync(String),
    /// Pagination guard triggered (incomplete page or enumeration cap reached).
    #[error("{0}")]
    Pagination(String),
}
