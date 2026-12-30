//! Embedded SQL migrations and SQL statement splitter.
//!
//! Embeds the canonical migration scripts directly from the repository root
//! (`migrations/sqlite` and `migrations/postgres`) and records applied versions
//! in the same `"schema_migrations"` table as every earlier version, so existing
//! databases open and upgrade seamlessly.

use std::collections::HashSet;

use include_dir::{Dir, include_dir};
use jellytrack_core::config::DatabaseDriver;
use sqlx::{PgPool, SqlitePool};

use crate::bind::bind_query;
use crate::error::{DbError, DbResult};
use crate::pool::Database;

static SQLITE_MIGRATIONS: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../../migrations/sqlite");
static POSTGRES_MIGRATIONS: Dir<'_> =
    include_dir!("$CARGO_MANIFEST_DIR/../../../migrations/postgres");

const CREATE_SQLITE_SCHEMA_MIGRATIONS: &str = concat!(
    r#"CREATE TABLE IF NOT EXISTS "schema_migrations" ("#,
    r#""version" INTEGER PRIMARY KEY, "#,
    r#""applied_at" TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP)"#
);

const CREATE_POSTGRES_SCHEMA_MIGRATIONS: &str = concat!(
    r#"CREATE TABLE IF NOT EXISTS "schema_migrations" ("#,
    r#""version" BIGINT PRIMARY KEY, "#,
    r#""applied_at" TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP)"#
);

struct EmbeddedMigration<'a> {
    version: i64,
    name: &'a str,
    source: &'a str,
}

/// Applies all unapplied embedded migrations for the database's driver.
pub async fn migrate(db: &Database) -> DbResult<()> {
    match db {
        Database::Sqlite(pool) => migrate_sqlite(pool).await,
        Database::Postgres(pool) => migrate_postgres(pool).await,
    }
}

/// Applies all unapplied embedded SQLite migrations transactionally.
///
/// Loads all applied versions in a single `SELECT "version" FROM "schema_migrations"`
/// query to minimize cold-start overhead on already-migrated databases.
pub async fn migrate_sqlite(pool: &SqlitePool) -> DbResult<()> {
    sqlx::raw_sql(CREATE_SQLITE_SCHEMA_MIGRATIONS)
        .execute(pool)
        .await
        .map_err(|err| DbError::operation("prepare migration history", err))?;

    let applied_versions: HashSet<i64> =
        sqlx::query_scalar(r#"SELECT "version" FROM "schema_migrations""#)
            .fetch_all(pool)
            .await
            .map_err(|err| DbError::operation("read applied migrations", err))?
            .into_iter()
            .collect();

    let migrations = load_embedded_migrations(DatabaseDriver::Sqlite)?;
    for migration in migrations {
        if applied_versions.contains(&migration.version) {
            continue;
        }

        let mut tx = pool.begin().await.map_err(|err| {
            DbError::operation(format!("start migration {}", migration.name), err)
        })?;

        for statement in split_sql_statements(migration.source) {
            let bound = bind_query(&statement, DatabaseDriver::Sqlite);
            sqlx::raw_sql(sqlx::AssertSqlSafe(&*bound))
                .execute(&mut *tx)
                .await
                .map_err(|err| DbError::MigrationSql {
                    name: migration.name.to_owned(),
                    statement,
                    source: err,
                })?;
        }

        sqlx::query(r#"INSERT INTO "schema_migrations" ("version") VALUES (?)"#)
            .bind(migration.version)
            .execute(&mut *tx)
            .await
            .map_err(|err| {
                DbError::operation(format!("record migration {}", migration.name), err)
            })?;

        tx.commit().await.map_err(|err| {
            DbError::operation(format!("commit migration {}", migration.name), err)
        })?;
    }

    Ok(())
}

/// Applies all unapplied embedded PostgreSQL migrations transactionally.
///
/// Loads all applied versions in a single `SELECT "version" FROM "schema_migrations"`
/// query to minimize cold-start overhead on already-migrated databases.
pub async fn migrate_postgres(pool: &PgPool) -> DbResult<()> {
    sqlx::raw_sql(CREATE_POSTGRES_SCHEMA_MIGRATIONS)
        .execute(pool)
        .await
        .map_err(|err| DbError::operation("prepare migration history", err))?;

    let applied_versions: HashSet<i64> =
        sqlx::query_scalar(r#"SELECT "version" FROM "schema_migrations""#)
            .fetch_all(pool)
            .await
            .map_err(|err| DbError::operation("read applied migrations", err))?
            .into_iter()
            .collect();

    let migrations = load_embedded_migrations(DatabaseDriver::Postgres)?;
    for migration in migrations {
        if applied_versions.contains(&migration.version) {
            continue;
        }

        let mut tx = pool.begin().await.map_err(|err| {
            DbError::operation(format!("start migration {}", migration.name), err)
        })?;

        for statement in split_sql_statements(migration.source) {
            let bound = bind_query(&statement, DatabaseDriver::Postgres);
            sqlx::raw_sql(sqlx::AssertSqlSafe(&*bound))
                .execute(&mut *tx)
                .await
                .map_err(|err| DbError::MigrationSql {
                    name: migration.name.to_owned(),
                    statement,
                    source: err,
                })?;
        }

        let insert_query = bind_query(
            r#"INSERT INTO "schema_migrations" ("version") VALUES (?)"#,
            DatabaseDriver::Postgres,
        );
        sqlx::query(sqlx::AssertSqlSafe(&*insert_query))
            .bind(migration.version)
            .execute(&mut *tx)
            .await
            .map_err(|err| {
                DbError::operation(format!("record migration {}", migration.name), err)
            })?;

        tx.commit().await.map_err(|err| {
            DbError::operation(format!("commit migration {}", migration.name), err)
        })?;
    }

    Ok(())
}

/// Returns the sorted version numbers embedded for the given driver.
pub fn embedded_migration_versions(driver: DatabaseDriver) -> DbResult<Vec<i64>> {
    Ok(load_embedded_migrations(driver)?
        .into_iter()
        .map(|migration| migration.version)
        .collect())
}

fn load_embedded_migrations(driver: DatabaseDriver) -> DbResult<Vec<EmbeddedMigration<'static>>> {
    let dir = match driver {
        DatabaseDriver::Sqlite => &SQLITE_MIGRATIONS,
        DatabaseDriver::Postgres => &POSTGRES_MIGRATIONS,
    };

    let mut files: Vec<_> = dir
        .files()
        .filter(|file| {
            file.path()
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("sql"))
        })
        .collect();

    files.sort_by(|left, right| {
        let left_name = left
            .path()
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        let right_name = right
            .path()
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        left_name.cmp(right_name)
    });

    let mut migrations = Vec::with_capacity(files.len());
    for file in files {
        let name = file
            .path()
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| DbError::Migration {
                name: file.path().display().to_string(),
                message: "migration filename is not valid UTF-8".to_owned(),
            })?;

        let version_text = name.split('_').next().unwrap_or(name);
        let version = version_text
            .parse::<i64>()
            .map_err(|err| DbError::Migration {
                name: name.to_owned(),
                message: format!("invalid migration version prefix {version_text:?}: {err}"),
            })?;

        let source = file.contents_utf8().ok_or_else(|| DbError::Migration {
            name: name.to_owned(),
            message: "migration file is not valid UTF-8".to_owned(),
        })?;

        migrations.push(EmbeddedMigration {
            version,
            name,
            source,
        });
    }

    Ok(migrations)
}

/// Splits a SQL migration script into individual executable statements while
/// respecting `--` line comments, `/* ... */` block comments, and single/double
/// quoted literals (including `''` and `""` escapes).
pub fn split_sql_statements(source: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut start = 0usize;
    let mut quote: Option<char> = None;
    let mut line_comment = false;
    let mut block_comment = false;
    let mut chars = source.char_indices().peekable();

    while let Some((idx, ch)) = chars.next() {
        if line_comment {
            if ch == '\n' {
                line_comment = false;
            }
            continue;
        }

        if block_comment {
            if ch == '*' && matches!(chars.peek(), Some(&(_, '/'))) {
                let _ = chars.next();
                block_comment = false;
            }
            continue;
        }

        if let Some(active_quote) = quote {
            if ch == active_quote {
                if matches!(chars.peek(), Some(&(_, next)) if next == active_quote) {
                    let _ = chars.next();
                } else {
                    quote = None;
                }
            }
            continue;
        }

        if ch == '-' && matches!(chars.peek(), Some(&(_, '-'))) {
            let _ = chars.next();
            line_comment = true;
            continue;
        }

        if ch == '/' && matches!(chars.peek(), Some(&(_, '*'))) {
            let _ = chars.next();
            block_comment = true;
            continue;
        }

        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            continue;
        }

        if ch == ';' {
            let statement = source[start..idx].trim();
            if !statement.is_empty() {
                statements.push(statement.to_owned());
            }
            start = idx + 1;
        }
    }

    let trailing = source[start..].trim();
    if !trailing.is_empty() {
        statements.push(trailing.to_owned());
    }

    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_sql_statements_ignores_comments_and_literals() {
        let statements = split_sql_statements("-- comment;\nSELECT ';'; /* ; */ SELECT 2;");
        assert_eq!(
            statements,
            vec!["-- comment;\nSELECT ';'", "/* ; */ SELECT 2"]
        );
    }

    #[test]
    fn split_sql_statements_handles_escaped_quotes_and_trailing_statement() {
        let sql = r#"INSERT INTO "a;b" VALUES ('x'';y'); SELECT "c"";d" FROM t"#;
        let statements = split_sql_statements(sql);
        assert_eq!(
            statements,
            vec![
                r#"INSERT INTO "a;b" VALUES ('x'';y')"#,
                r#"SELECT "c"";d" FROM t"#,
            ]
        );
    }

    #[test]
    fn embedded_migrations_match_between_sqlite_and_postgres() {
        let sqlite_versions = embedded_migration_versions(DatabaseDriver::Sqlite).unwrap();
        let postgres_versions = embedded_migration_versions(DatabaseDriver::Postgres).unwrap();
        assert_eq!(
            sqlite_versions,
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]
        );
        assert_eq!(postgres_versions, sqlite_versions);
    }
}
