//! Typed error definitions for `jellytrack-stats`.

use jellytrack_db::DbError;
use thiserror::Error;

/// Errors returned by statistics, analytics, history, and cleanup operations.
#[derive(Debug, Error)]
pub enum StatsError {
    /// Invalid or malformed time range filter (e.g. unknown preset).
    #[error("invalid time range: {0}")]
    InvalidTimeRange(String),

    /// Invalid custom start date (`YYYY-MM-DD`).
    #[error("invalid start date")]
    InvalidStartDate,

    /// Invalid custom end date (`YYYY-MM-DD`) or end date before start date.
    #[error("invalid end date")]
    InvalidEndDate,

    /// Invalid SQL table alias supplied to a clause builder.
    #[error("invalid SQL alias: {0}")]
    InvalidSqlAlias(String),

    /// Invalid completion bucket name.
    #[error("invalid completion bucket: {0}")]
    InvalidCompletionBucket(String),

    /// Invalid JSON payload (for example completion rules JSON).
    #[error("invalid JSON: {0}")]
    InvalidJson(#[from] serde_json::Error),

    /// Underlying `jellytrack-db` error.
    #[error(transparent)]
    Db(#[from] DbError),

    /// Underlying SQLx query or transaction error.
    #[error("database query failed ({context}): {source}")]
    Sql {
        /// Human-readable operation description.
        context: &'static str,
        /// Underlying SQLx error.
        #[source]
        source: sqlx::Error,
    },
}

impl StatsError {
    /// Wraps a raw [`sqlx::Error`] with a short context description.
    pub fn sql(context: &'static str, source: sqlx::Error) -> Self {
        Self::Sql { context, source }
    }
}

/// Convenience result alias for `jellytrack-stats`.
pub type StatsResult<T> = Result<T, StatsError>;
