//! Error types for the `jellytrack-db` crate.

use jellytrack_core::config::DatabaseDriver;

/// Convenience result alias for database operations.
pub type DbResult<T> = Result<T, DbError>;

/// Structured errors returned by database connection, migration, and helper APIs.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// Invalid or incomplete database configuration.
    #[error("database configuration error: {0}")]
    Config(String),

    /// Filesystem I/O error (e.g. creating SQLite parent directory or temp files).
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    /// Underlying `sqlx` database error with contextual message.
    #[error("{context}: {source}")]
    Operation {
        context: String,
        #[source]
        source: sqlx::Error,
    },

    /// Direct `sqlx` error.
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),

    /// Database connection or ping timed out.
    #[error("timed out connecting to {driver} database")]
    ConnectTimeout { driver: DatabaseDriver },

    /// Migration metadata or parsing failure.
    #[error("migration {name}: {message}")]
    Migration { name: String, message: String },

    /// SQL execution failure while applying a migration statement.
    #[error("apply migration {name} (statement {statement:?}): {source}")]
    MigrationSql {
        name: String,
        statement: String,
        #[source]
        source: sqlx::Error,
    },

    /// Timestamp text could not be parsed by any supported database layout.
    #[error("invalid timestamp {0:?}")]
    InvalidTimestamp(String),

    /// Malformed or disallowed database URL.
    #[error("invalid database URL: {0}")]
    InvalidUrl(String),

    /// PostgreSQL-to-SQLite snapshot import failure.
    #[error("postgres import error: {0}")]
    Import(String),

    /// JSON serialization or deserialization failure.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl DbError {
    /// Wraps an I/O error with an operation description.
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    /// Wraps a `sqlx::Error` with an operation description.
    pub fn operation(context: impl Into<String>, source: sqlx::Error) -> Self {
        Self::Operation {
            context: context.into(),
            source,
        }
    }
}
