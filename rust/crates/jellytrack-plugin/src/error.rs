//! Error types for the `jellytrack-plugin` crate.

use thiserror::Error;

/// Unified error type for plugin ingestion, settings, key management, and notifications.
#[derive(Debug, Error)]
pub enum PluginError {
    /// Error propagated from `jellytrack-db`.
    #[error("database error: {0}")]
    Database(#[from] jellytrack_db::DbError),

    /// Direct `sqlx` query or transaction error.
    #[error("sql error: {0}")]
    Sqlx(#[from] sqlx::Error),

    /// JSON serialization or deserialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// Security or URL validation error from `jellytrack-core`.
    #[error("security error: {0}")]
    Security(#[from] jellytrack_core::SecurityError),

    /// Cryptographic key derivation or signing failure.
    #[error("crypto error: {0}")]
    Crypto(String),

    /// Validation error on settings or input arguments.
    #[error("validation error: {0}")]
    Validation(String),

    /// Malformed incoming plugin payload.
    #[error("invalid payload: {0}")]
    InvalidPayload(String),

    /// Outbound HTTP client error (webhook or Jellyfin probe).
    #[error("http error: {0}")]
    Http(String),
}

/// Convenience result alias for `jellytrack-plugin`.
pub type PluginResult<T> = Result<T, PluginError>;
