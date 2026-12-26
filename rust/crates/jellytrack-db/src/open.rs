//! Database opening, connection pool tuning, SQLite PRAGMAs, PostgreSQL TLS
//! policy checks, and SQLite planner optimization.

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use jellytrack_core::config::{Config, DatabaseDriver};
use jellytrack_core::pqtls;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Connection as _, Executor as _, PgPool, SqlitePool};
use url::Url;

use crate::error::{DbError, DbResult};
use crate::migrations;
use crate::pool::Database;
use crate::postgres_tls;

/// Maximum SQLite pool connections (matches Go `SetMaxOpenConns(4)`).
pub const SQLITE_MAX_CONNECTIONS: u32 = 4;
/// SQLite `busy_timeout` in milliseconds (matches Go `busy_timeout(5000)`).
pub const SQLITE_BUSY_TIMEOUT_MS: u64 = 5_000;
/// SQLite `mmap_size` in bytes (1 GiB, matches Go `mmap_size(1073741824)`).
pub const SQLITE_MMAP_SIZE_BYTES: &str = "1073741824";
/// SQLite `cache_size` PRAGMA: 8 MiB per connection. Reads already come from the
/// memory-mapped file, so a larger private cache only costs RAM.
pub const SQLITE_CACHE_SIZE_PRAGMA: &str = "-8000";
/// SQLite `temp_store` PRAGMA (`MEMORY` avoids disk spill for CTEs/GROUP BY).
pub const SQLITE_TEMP_STORE_PRAGMA: &str = "MEMORY";
/// Prepared statement cache capacity per SQLite connection.
pub const SQLITE_STATEMENT_CACHE_CAPACITY: usize = 256;

/// Maximum PostgreSQL pool connections (matches Go `SetMaxOpenConns(5)`).
pub const POSTGRES_MAX_CONNECTIONS: u32 = 5;
/// Minimum/idle PostgreSQL pool connections (matches Go `SetMaxIdleConns(2)`).
pub const POSTGRES_MIN_CONNECTIONS: u32 = 2;
/// Maximum PostgreSQL connection lifetime (matches Go `5 * time.Minute`).
pub const POSTGRES_MAX_LIFETIME: Duration = Duration::from_mins(5);

/// Idle time after which a pooled PostgreSQL connection is checked before use.
const POSTGRES_IDLE_CHECK: Duration = Duration::from_secs(1);

/// Connectivity check timeout (matches Go `10 * time.Second`).
pub const PING_TIMEOUT: Duration = Duration::from_secs(10);

/// Opens, pings, migrates, and optimizes the database configured in `cfg`.
pub async fn open_database(cfg: &Config) -> DbResult<Database> {
    match cfg.database_driver {
        DatabaseDriver::Sqlite => open_sqlite(Path::new(&cfg.database_path)).await,
        DatabaseDriver::Postgres => open_postgres(&cfg.database_url).await,
    }
}

/// Opens, pings, migrates, and optimizes a file-backed SQLite database.
pub async fn open_sqlite(path: &Path) -> DbResult<Database> {
    if path.as_os_str().is_empty() {
        return Err(DbError::Config("SQLite database path is empty".to_owned()));
    }
    let pool = open_sqlite_pool(path, SQLITE_MAX_CONNECTIONS).await?;
    let db = Database::Sqlite(pool);
    initialize_database(&db).await?;
    Ok(db)
}

/// Opens, migrates, and optimizes an isolated in-memory SQLite database.
pub async fn open_sqlite_memory() -> DbResult<Database> {
    let options = SqliteConnectOptions::new()
        .in_memory(true)
        .busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .pragma("cache_size", SQLITE_CACHE_SIZE_PRAGMA)
        .pragma("temp_store", SQLITE_TEMP_STORE_PRAGMA)
        .statement_cache_capacity(SQLITE_STATEMENT_CACHE_CAPACITY);

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .map_err(|err| DbError::operation("open in-memory sqlite database", err))?;

    let db = Database::Sqlite(pool);
    initialize_database(&db).await?;
    Ok(db)
}

/// Opens, pings, and migrates a PostgreSQL database from `dsn`.
pub async fn open_postgres(dsn: &str) -> DbResult<Database> {
    if dsn.trim().is_empty() {
        return Err(DbError::Config(
            "PostgreSQL database URL is empty".to_owned(),
        ));
    }
    let pool = open_postgres_pool(dsn, POSTGRES_MAX_CONNECTIONS, POSTGRES_MIN_CONNECTIONS).await?;
    let db = Database::Postgres(pool);
    initialize_database(&db).await?;
    Ok(db)
}

async fn initialize_database(db: &Database) -> DbResult<()> {
    if let Err(err) = ping(db).await {
        db.close().await;
        return Err(err);
    }
    if let Err(err) = migrations::migrate(db).await {
        db.close().await;
        return Err(err);
    }
    if let Err(err) = optimize(db).await {
        db.close().await;
        return Err(err);
    }
    Ok(())
}

/// Builds SQLite connect options with JellyTrack's tuned PRAGMAs:
/// `create_if_missing(true)`, `journal_mode=WAL`, `busy_timeout=5000ms`,
/// `synchronous=NORMAL`, `foreign_keys=ON`, `mmap_size=1073741824`,
/// `cache_size=-8000` (8 MiB), `temp_store=MEMORY`, and
/// `statement_cache_capacity(256)`.
pub fn sqlite_connect_options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .pragma("mmap_size", SQLITE_MMAP_SIZE_BYTES)
        .pragma("cache_size", SQLITE_CACHE_SIZE_PRAGMA)
        .pragma("temp_store", SQLITE_TEMP_STORE_PRAGMA)
        .statement_cache_capacity(SQLITE_STATEMENT_CACHE_CAPACITY)
}

/// Opens a SQLite connection pool without running migrations or `optimize()`.
pub(crate) async fn open_sqlite_pool(path: &Path, max_connections: u32) -> DbResult<SqlitePool> {
    if path != Path::new(":memory:")
        && let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|err| DbError::io("create database directory", err))?;
    }

    let options = sqlite_connect_options(path);
    SqlitePoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(PING_TIMEOUT)
        // A local file needs no liveness check, and recycling a connection would
        // throw away its page and prepared-statement caches.
        .test_before_acquire(false)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(options)
        .await
        .map_err(|err| DbError::operation("open sqlite database", err))
}

/// Builds PostgreSQL connect options with `timezone=UTC` and warns when `sslmode`
/// permits plaintext, matching Go's `internal/database/postgres_tls.go`.
pub fn postgres_connect_options(dsn: &str) -> DbResult<PgConnectOptions> {
    let options = PgConnectOptions::from_str(dsn)
        .map_err(|err| DbError::operation("parse PostgreSQL connection URL", err))?;

    if postgres_dsn_allows_plaintext(dsn) {
        tracing::warn!(
            "PostgreSQL connection may be unencrypted; use sslmode=verify-full for a remote database"
        );
    }

    // SQLite stores UTC text. Reading and casting timestamps in UTC on
    // PostgreSQL gives identical dates and hours regardless of server timezone.
    Ok(options.options([("timezone", "UTC")]))
}

/// Opens a PostgreSQL connection pool without running migrations.
pub(crate) async fn open_postgres_pool(
    dsn: &str,
    max_connections: u32,
    min_connections: u32,
) -> DbResult<PgPool> {
    let options = postgres_connect_options(dsn)?;
    if pqtls::strict() && !postgres_dsn_allows_plaintext(dsn) {
        postgres_tls::require_post_quantum(&options).await?;
    }
    PgPoolOptions::new()
        .max_connections(max_connections)
        .min_connections(min_connections)
        .max_lifetime(POSTGRES_MAX_LIFETIME)
        .acquire_timeout(PING_TIMEOUT)
        // Checking every checkout costs one round trip per query; only connections
        // that sat idle can have been closed by the server or the network.
        .test_before_acquire(false)
        .before_acquire(|connection, meta| {
            Box::pin(async move {
                if meta.idle_for > POSTGRES_IDLE_CHECK {
                    connection.ping().await?;
                }
                Ok(true)
            })
        })
        .connect_with(options)
        .await
        .map_err(|err| DbError::operation("open PostgreSQL database", err))
}

/// Returns `true` when a PostgreSQL DSN permits an unencrypted connection
/// (`sslmode=disable`, `allow`, `prefer`, or omitted — since libpq defaults to
/// `prefer`).
pub fn postgres_dsn_allows_plaintext(dsn: &str) -> bool {
    let mode = extract_sslmode(dsn);
    !matches!(
        mode.as_deref().map(str::to_ascii_lowercase).as_deref(),
        Some("require" | "verify-ca" | "verify-full")
    )
}

fn extract_sslmode(dsn: &str) -> Option<String> {
    if let Ok(parsed) = Url::parse(dsn) {
        for (key, value) in parsed.query_pairs() {
            if key.eq_ignore_ascii_case("sslmode") {
                return Some(value.into_owned());
            }
        }
        return None;
    }

    // Fallback for libpq keyword/value DSN strings (e.g. "host=localhost sslmode=require").
    for token in dsn.split_whitespace() {
        if let Some((key, value)) = token.split_once('=')
            && key.eq_ignore_ascii_case("sslmode")
        {
            return Some(value.trim_matches('\'').to_owned());
        }
    }
    None
}

/// Verifies connectivity to the database with a 10-second timeout.
pub async fn ping(db: &Database) -> DbResult<()> {
    let driver = db.driver();
    let ping_fut = async {
        match db {
            Database::Sqlite(pool) => sqlx::query("SELECT 1").execute(pool).await.map(|_| ()),
            Database::Postgres(pool) => sqlx::query("SELECT 1").execute(pool).await.map(|_| ()),
        }
    };

    tokio::time::timeout(PING_TIMEOUT, ping_fut)
        .await
        .map_err(|_| DbError::ConnectTimeout { driver })?
        .map_err(|err| DbError::operation(format!("connect to {driver} database"), err))
}

/// Refreshes SQLite's planner statistics where missing or stale using a single
/// connection (`PRAGMA analysis_limit=1000` followed by `PRAGMA optimize=0x10002`).
///
/// PostgreSQL's autovacuum already maintains statistics, so this is a no-op for
/// PostgreSQL.
pub async fn optimize(db: &Database) -> DbResult<()> {
    let Database::Sqlite(pool) = db else {
        return Ok(());
    };

    let mut conn = pool
        .acquire()
        .await
        .map_err(|err| DbError::operation("optimize database", err))?;

    conn.execute("PRAGMA analysis_limit=1000")
        .await
        .map_err(|err| DbError::operation("optimize database", err))?;
    conn.execute("PRAGMA optimize=0x10002")
        .await
        .map_err(|err| DbError::operation("optimize database", err))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_sslmode_plaintext_detection_matches_libpq() {
        assert!(postgres_dsn_allows_plaintext(
            "postgres://user:pass@localhost/db"
        ));
        assert!(postgres_dsn_allows_plaintext(
            "postgres://user:pass@localhost/db?sslmode=disable"
        ));
        assert!(postgres_dsn_allows_plaintext(
            "postgres://user:pass@localhost/db?sslmode=allow"
        ));
        assert!(postgres_dsn_allows_plaintext(
            "postgres://user:pass@localhost/db?sslmode=prefer"
        ));
        assert!(!postgres_dsn_allows_plaintext(
            "postgres://user:pass@localhost/db?sslmode=require"
        ));
        assert!(!postgres_dsn_allows_plaintext(
            "postgres://user:pass@localhost/db?sslmode=verify-ca"
        ));
        assert!(!postgres_dsn_allows_plaintext(
            "postgres://user:pass@localhost/db?sslmode=verify-full"
        ));
        assert!(!postgres_dsn_allows_plaintext(
            "host=127.0.0.1 dbname=jellytrack sslmode=verify-full"
        ));
    }

    #[test]
    fn postgres_connect_options_parses_valid_dsn_and_rejects_invalid() {
        assert!(
            postgres_connect_options(
                "postgres://user:pass@127.0.0.1:5432/jellytrack?sslmode=disable"
            )
            .is_ok()
        );
        assert!(postgres_connect_options("not-a-valid-dsn://::://").is_err());
    }
}
