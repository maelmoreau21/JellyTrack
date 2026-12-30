//! Reusable disposable test databases for SQLite and optional PostgreSQL.
//!
//! They let every crate write fast isolated SQLite tests and opt-in PostgreSQL ones.

use std::ops::Deref;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::PgPool;
use tempfile::TempDir;
use url::Url;

use crate::error::{DbError, DbResult};
use crate::import_postgres::quote_identifier;
use crate::open::open_postgres_pool;
use crate::pool::Database;

/// Default environment variable for optional local PostgreSQL contract tests.
pub const TEST_POSTGRES_URL_ENV: &str = "JELLYTRACK_TEST_POSTGRES_URL";

/// Schemas created by this process: tests starting at the same instant need distinct names.
static SCHEMAS: AtomicU32 = AtomicU32::new(0);

#[derive(Debug)]
struct PgSchemaCleanup {
    admin_pool: PgPool,
    schema: String,
}

/// Owned test database handle that keeps any temporary SQLite directory alive
/// and supports explicit schema cleanup for isolated PostgreSQL schemas.
#[derive(Debug)]
pub struct TestDatabase {
    db: Database,
    _temp_dir: Option<TempDir>,
    pg_cleanup: Option<PgSchemaCleanup>,
}

impl TestDatabase {
    /// Opens a migrated, optimized in-memory SQLite test database.
    pub async fn sqlite_memory() -> DbResult<Self> {
        let db = Database::open_sqlite_memory().await?;
        Ok(Self {
            db,
            _temp_dir: None,
            pg_cleanup: None,
        })
    }

    /// Opens a migrated, optimized temp-file SQLite test database (exercising
    /// full WAL mode and filesystem persistence).
    pub async fn sqlite_temp() -> DbResult<Self> {
        let temp_dir =
            TempDir::new().map_err(|err| DbError::io("create temporary test directory", err))?;
        let db_path = temp_dir.path().join("jellytrack.db");
        let db = Database::open_sqlite(&db_path).await?;
        Ok(Self {
            db,
            _temp_dir: Some(temp_dir),
            pg_cleanup: None,
        })
    }

    /// Opens an isolated PostgreSQL schema if `env_var` is set and points to a
    /// local PostgreSQL instance (`127.0.0.1` or `localhost`).
    ///
    /// Returns `Ok(None)` when `env_var` is unset or empty so callers can skip
    /// PostgreSQL contract tests cleanly.
    pub async fn postgres_from_env(env_var: &str) -> DbResult<Option<Self>> {
        let raw = std::env::var(env_var).unwrap_or_default();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }

        let mut parsed = Url::parse(trimmed)
            .map_err(|err| DbError::InvalidUrl(format!("invalid test database URL: {err}")))?;
        let is_local = matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"));
        if !is_local {
            return Err(DbError::InvalidUrl(
                "PostgreSQL fixtures require an explicit local test instance (127.0.0.1 or localhost)"
                    .to_owned(),
            ));
        }

        let admin_pool = open_postgres_pool(trimmed, 2, 1).await?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let schema = format!(
            "jellytrack_test_{nanos}_{}_{}",
            std::process::id(),
            SCHEMAS.fetch_add(1, Ordering::Relaxed)
        );
        let create_sql = format!("CREATE SCHEMA {}", quote_identifier(&schema));
        if let Err(err) = sqlx::raw_sql(sqlx::AssertSqlSafe(&*create_sql))
            .execute(&admin_pool)
            .await
        {
            admin_pool.close().await;
            return Err(DbError::operation("create isolated test schema", err));
        }

        {
            let mut pairs = parsed.query_pairs_mut();
            pairs.append_pair("options", &format!("-csearch_path={schema}"));
        }

        let db = match Database::open_postgres(parsed.as_str()).await {
            Ok(db) => db,
            Err(err) => {
                let drop_sql = format!(
                    "DROP SCHEMA IF EXISTS {} CASCADE",
                    quote_identifier(&schema)
                );
                let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(&*drop_sql))
                    .execute(&admin_pool)
                    .await;
                admin_pool.close().await;
                return Err(err);
            }
        };

        Ok(Some(Self {
            db,
            _temp_dir: None,
            pg_cleanup: Some(PgSchemaCleanup { admin_pool, schema }),
        }))
    }

    /// Borrows the underlying [`Database`].
    pub fn db(&self) -> &Database {
        &self.db
    }

    /// Closes the database pool and drops any temporary PostgreSQL test schema.
    pub async fn close(self) -> DbResult<()> {
        self.db.close().await;
        if let Some(cleanup) = self.pg_cleanup {
            let drop_sql = format!(
                "DROP SCHEMA IF EXISTS {} CASCADE",
                quote_identifier(&cleanup.schema)
            );
            let drop_res = sqlx::raw_sql(sqlx::AssertSqlSafe(&*drop_sql))
                .execute(&cleanup.admin_pool)
                .await;
            cleanup.admin_pool.close().await;
            drop_res.map_err(|err| DbError::operation("drop isolated test schema", err))?;
        }
        Ok(())
    }
}

impl Deref for TestDatabase {
    type Target = Database;

    fn deref(&self) -> &Self::Target {
        &self.db
    }
}
