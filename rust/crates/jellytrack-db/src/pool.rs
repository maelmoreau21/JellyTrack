//! Unified [`Database`] handle wrapping SQLite and PostgreSQL connection pools.

use std::borrow::Cow;
use std::path::Path;

use jellytrack_core::config::{Config, DatabaseDriver};
use sqlx::{PgPool, SqlitePool};

use crate::bind::bind_query;
use crate::error::DbResult;
use crate::migrations;
use crate::open;
use crate::server_connection;

/// Active database connection pool for either SQLite or PostgreSQL.
#[derive(Debug, Clone)]
pub enum Database {
    /// Embedded SQLite pool (WAL mode, 4 connections max).
    Sqlite(SqlitePool),
    /// PostgreSQL pool (5 connections max, UTC session timezone).
    Postgres(PgPool),
}

impl Database {
    /// Opens, pings, migrates, and optimizes the database configured in `cfg`.
    pub async fn open(cfg: &Config) -> DbResult<Self> {
        open::open_database(cfg).await
    }

    /// Opens, pings, migrates, and optimizes a file-backed SQLite database.
    pub async fn open_sqlite(path: impl AsRef<Path>) -> DbResult<Self> {
        open::open_sqlite(path.as_ref()).await
    }

    /// Opens, migrates, and optimizes an isolated in-memory SQLite database.
    ///
    /// Uses a single pooled connection so every query shares the same in-memory
    /// database instance.
    pub async fn open_sqlite_memory() -> DbResult<Self> {
        open::open_sqlite_memory().await
    }

    /// Opens, pings, and migrates a PostgreSQL database from a DSN/URL.
    pub async fn open_postgres(url: &str) -> DbResult<Self> {
        open::open_postgres(url).await
    }

    /// Returns the database driver backing this pool.
    pub fn driver(&self) -> DatabaseDriver {
        match self {
            Self::Sqlite(_) => DatabaseDriver::Sqlite,
            Self::Postgres(_) => DatabaseDriver::Postgres,
        }
    }

    /// Returns `true` when backed by PostgreSQL.
    pub fn is_postgres(&self) -> bool {
        matches!(self, Self::Postgres(_))
    }

    /// Borrows the underlying [`SqlitePool`] if this is a SQLite database.
    pub fn as_sqlite(&self) -> Option<&SqlitePool> {
        match self {
            Self::Sqlite(pool) => Some(pool),
            Self::Postgres(_) => None,
        }
    }

    /// Converts positional `?` placeholders for this database's driver.
    pub fn bind<'a>(&self, query: impl Into<Cow<'a, str>>) -> Cow<'a, str> {
        bind_query(query, self.driver())
    }

    /// Verifies database connectivity within the standard 10-second timeout.
    pub async fn ping(&self) -> DbResult<()> {
        open::ping(self).await
    }

    /// Applies any pending embedded schema migrations transactionally.
    pub async fn migrate(&self) -> DbResult<()> {
        migrations::migrate(self).await
    }

    /// Refreshes SQLite query planner statistics (`PRAGMA analysis_limit=1000`
    /// and `PRAGMA optimize=0x10002`). No-op on PostgreSQL.
    pub async fn optimize(&self) -> DbResult<()> {
        open::optimize(self).await
    }

    /// Records the latest connection status and latency for a Jellyfin server.
    pub async fn record_server_connection(
        &self,
        server_id: &str,
        online: bool,
        latency_ms: Option<i64>,
    ) -> DbResult<()> {
        server_connection::record_server_connection(self, server_id, online, latency_ms).await
    }

    /// Gracefully closes all pooled connections.
    pub async fn close(&self) {
        match self {
            Self::Sqlite(pool) => pool.close().await,
            Self::Postgres(pool) => pool.close().await,
        }
    }
}

/// Runs the same block on whichever pool the database holds. SQL goes through
/// [`Database::bind`] and dates through [`crate::Timestamp`]: a query is written once.
#[macro_export]
macro_rules! on_pool {
    ($db:expr, $pool:ident => $body:expr) => {
        match $db {
            $crate::Database::Sqlite($pool) => $body,
            $crate::Database::Postgres($pool) => $body,
        }
    };
}
