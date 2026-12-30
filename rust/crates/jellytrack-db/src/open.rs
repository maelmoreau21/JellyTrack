//! Database opening, connection pool tuning, SQLite PRAGMAs, PostgreSQL TLS
//! policy checks, and SQLite planner optimization.

use std::borrow::Cow;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use jellytrack_core::config::{Config, DatabaseDriver};
use jellytrack_core::pqtls;
use sqlx::postgres::{PgConnectOptions, PgConnection, PgPoolOptions, PgSslMode};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Connection as _, Executor as _, PgPool, SqlitePool};
use url::Url;

use crate::error::{DbError, DbResult};
use crate::migrations;
use crate::pool::Database;
use crate::postgres_tls;

/// Maximum SQLite pool connections.
pub const SQLITE_MAX_CONNECTIONS: u32 = 4;
/// SQLite `busy_timeout` in milliseconds.
pub const SQLITE_BUSY_TIMEOUT_MS: u64 = 5_000;
/// SQLite `mmap_size` in bytes (1 GiB): reads go through the OS page cache.
pub const SQLITE_MMAP_SIZE_BYTES: &str = "1073741824";
/// SQLite `cache_size` PRAGMA: 8 MiB per connection. Reads already come from the
/// memory-mapped file, so a larger private cache only costs RAM.
pub const SQLITE_CACHE_SIZE_PRAGMA: &str = "-8000";
/// SQLite `temp_store` PRAGMA (`MEMORY` avoids disk spill for CTEs/GROUP BY).
pub const SQLITE_TEMP_STORE_PRAGMA: &str = "MEMORY";
/// Prepared statement cache capacity per SQLite connection.
pub const SQLITE_STATEMENT_CACHE_CAPACITY: usize = 256;

/// Maximum PostgreSQL pool connections.
pub const POSTGRES_MAX_CONNECTIONS: u32 = 5;
/// PostgreSQL connections kept open while idle.
pub const POSTGRES_MIN_CONNECTIONS: u32 = 2;
/// Maximum PostgreSQL connection lifetime.
pub const POSTGRES_MAX_LIFETIME: Duration = Duration::from_mins(5);

/// Idle time after which a pooled PostgreSQL connection is checked before use.
const POSTGRES_IDLE_CHECK: Duration = Duration::from_secs(1);

/// Connectivity check timeout.
pub const PING_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a query waits for a free connection. The pools are small: on a slow
/// machine a queue of statistics takes longer than [`PING_TIMEOUT`].
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(30);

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

/// Creates a missing directory for a database, closed to other system users: it
/// holds the servers' API keys.
pub(crate) fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o750);
    builder.create(path)
}

/// Opens a SQLite connection pool without running migrations or `optimize()`.
pub(crate) async fn open_sqlite_pool(path: &Path, max_connections: u32) -> DbResult<SqlitePool> {
    if path != Path::new(":memory:")
        && let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        create_private_dir(parent).map_err(|err| DbError::io("create database directory", err))?;
    }

    let options = sqlite_connect_options(path);
    SqlitePoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(ACQUIRE_TIMEOUT)
        // A local file needs no liveness check, and recycling a connection would
        // throw away its page and prepared-statement caches.
        .test_before_acquire(false)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(options)
        .await
        .map_err(|err| DbError::operation("open sqlite database", err))
}

/// Builds PostgreSQL connect options and warns when `sslmode` permits plaintext.
///
/// `sqlx` always asks for a UTC session. SQLite stores UTC text, so dates and hours
/// are then identical on both databases whatever the server time zone.
pub fn postgres_connect_options(dsn: &str) -> DbResult<PgConnectOptions> {
    let dsn = forward_search_path(dsn);
    let mut options = PgConnectOptions::from_str(&dsn)
        .map_err(|err| DbError::operation("parse PostgreSQL connection URL", err))?
        // PgBouncer refuses connections that set a parameter it does not track.
        .extra_float_digits(None);

    // As in libpq, giving a root certificate asks for its verification: `sqlx` would
    // ignore the certificate and accept any server.
    if matches!(options.get_ssl_mode(), PgSslMode::Require)
        && (dsn_parameter(&dsn, "sslrootcert").is_some()
            || std::env::var_os("PGSSLROOTCERT").is_some())
    {
        options = options.ssl_mode(PgSslMode::VerifyCa);
    }

    if postgres_dsn_allows_plaintext(&dsn) {
        tracing::warn!(
            "PostgreSQL connection may be unencrypted; use sslmode=verify-full for a remote database"
        );
    }
    Ok(options)
}

/// Turns `?search_path=x` into a session option. `sqlx` ignores that parameter, and
/// JellyTrack would then create an empty database in the default schema.
fn forward_search_path(dsn: &str) -> Cow<'_, str> {
    let Ok(mut url) = Url::parse(dsn) else {
        return Cow::Borrowed(dsn);
    };
    if dsn_parameter(dsn, "search_path").is_none() {
        return Cow::Borrowed(dsn);
    }
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, value)| match &*key {
            "search_path" => ("options[search_path]".to_owned(), value.into_owned()),
            _ => (key.into_owned(), value.into_owned()),
        })
        .collect();
    url.query_pairs_mut().clear().extend_pairs(pairs);
    Cow::Owned(url.into())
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
    let pool = PgPoolOptions::new()
        .max_connections(max_connections)
        .min_connections(min_connections)
        .max_lifetime(POSTGRES_MAX_LIFETIME)
        .acquire_timeout(ACQUIRE_TIMEOUT)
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
        .connect_with(options.clone());
    match tokio::time::timeout(PING_TIMEOUT, pool).await {
        Ok(Ok(pool)) => Ok(pool),
        Ok(Err(sqlx::Error::PoolTimedOut)) | Err(_) => Err(refusal_reason(&options).await),
        Ok(Err(err)) => Err(err),
    }
    .map_err(|err| DbError::operation("open PostgreSQL database", err))
}

/// The pool retries while the server starts, then only reports a timeout. One direct
/// attempt tells the operator why: connection refused, database starting up...
async fn refusal_reason(options: &PgConnectOptions) -> sqlx::Error {
    match tokio::time::timeout(PING_TIMEOUT, PgConnection::connect_with(options)).await {
        Ok(Err(reason)) => reason,
        Ok(Ok(_)) | Err(_) => sqlx::Error::PoolTimedOut,
    }
}

/// Returns `true` when a PostgreSQL DSN permits an unencrypted connection
/// (`sslmode=disable`, `allow`, `prefer`, or omitted — since libpq defaults to
/// `prefer`).
pub fn postgres_dsn_allows_plaintext(dsn: &str) -> bool {
    let mode = dsn_parameter(dsn, "sslmode");
    !matches!(
        mode.as_deref().map(str::to_ascii_lowercase).as_deref(),
        Some("require" | "verify-ca" | "verify-full")
    )
}

fn dsn_parameter(dsn: &str, name: &str) -> Option<String> {
    if let Ok(parsed) = Url::parse(dsn) {
        return parsed
            .query_pairs()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.into_owned());
    }

    // libpq keyword/value DSN strings (e.g. "host=localhost sslmode=require").
    dsn.split_whitespace()
        .filter_map(|token| token.split_once('='))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim_matches('\'').to_owned())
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

    #[test]
    fn a_root_certificate_is_verified_even_with_sslmode_require() {
        let base = "postgres://user@db.example/jellytrack?sslmode=require";
        let options = postgres_connect_options(base).unwrap();
        assert!(matches!(options.get_ssl_mode(), PgSslMode::Require));
        let options = postgres_connect_options(&format!("{base}&sslrootcert=/ca.pem")).unwrap();
        assert!(matches!(options.get_ssl_mode(), PgSslMode::VerifyCa));
    }

    #[test]
    fn search_path_becomes_a_session_option_and_keeps_the_rest() {
        let options = postgres_connect_options(
            "postgres://us%40er:p%2Fw@localhost/db?sslmode=disable&search_path=track",
        )
        .unwrap();
        assert_eq!(options.get_username(), "us@er");
        assert_eq!(options.get_options(), Some("-c search_path=track"));
        assert!(matches!(options.get_ssl_mode(), PgSslMode::Disable));
    }

    /// PgBouncer closes connections whose startup packet holds any other parameter.
    #[tokio::test]
    async fn startup_only_sends_parameters_pgbouncer_accepts() {
        use tokio::io::AsyncReadExt as _;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let length = stream.read_u32().await.unwrap();
            let mut packet = vec![0; length as usize - 4];
            stream.read_exact(&mut packet).await.unwrap();
            // Protocol version, then `name\0value\0` pairs and a final `\0`.
            String::from_utf8(packet[4..].to_vec()).unwrap()
        });
        let dsn = format!("postgres://user@127.0.0.1:{port}/db?sslmode=disable");
        let options = postgres_connect_options(&dsn).unwrap();
        assert!(PgConnection::connect_with(&options).await.is_err());

        let packet = server.await.unwrap();
        let mut names: Vec<&str> = packet
            .trim_end_matches('\0')
            .split('\0')
            .step_by(2)
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "DateStyle",
                "TimeZone",
                "client_encoding",
                "database",
                "user"
            ]
        );
    }

    #[tokio::test]
    async fn an_unreachable_server_is_reported_with_its_reason() {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let dsn = format!("postgres://user@127.0.0.1:{port}/db?sslmode=disable");
        let options = postgres_connect_options(&dsn).unwrap();
        let reason = refusal_reason(&options).await;
        assert!(matches!(reason, sqlx::Error::Io(_)), "{reason}");
    }

    #[cfg(unix)]
    #[test]
    fn a_new_database_directory_is_closed_to_other_users() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("a/b");
        create_private_dir(&directory).unwrap();
        let mode = std::fs::metadata(&directory).unwrap().permissions().mode();
        assert_eq!(mode & 0o007, 0);
    }
}
