//! Consistent PostgreSQL-to-SQLite snapshot importer (`import-postgres`).
//!
//! Copies one `REPEATABLE READ READ ONLY` PostgreSQL snapshot into a newly
//! created SQLite database using bounded server-side cursor batches (never
//! loading full tables into memory), verifies every table count, checkpoints
//! the WAL, and atomically publishes the file without overwriting an existing
//! target.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sqlx::{Executor as _, Postgres, Sqlite, SqlitePool, Transaction};

use crate::error::{DbError, DbResult};
use crate::migrations::migrate_sqlite;
use crate::open::{create_private_dir, open_postgres_pool, open_sqlite_pool};

/// Ordered list of tables imported from PostgreSQL into SQLite (respecting
/// foreign-key dependencies).
pub const IMPORT_TABLES: &[&str] = &[
    "Server",
    "ServerConnectionState",
    "User",
    "PersonAccount",
    "Media",
    "PlaybackHistory",
    "TelemetryEvent",
    "ActiveStream",
    "GlobalSettings",
    "AdminAuditLog",
    "SystemHealthState",
    "SystemHealthEvent",
    "DailyStats",
];

const CURSOR_BATCH_SIZE: usize = 500;

/// Verified row counts for a single imported table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportCount {
    /// Row count observed in the PostgreSQL snapshot.
    pub source: i64,
    /// Row count verified in the target SQLite table.
    pub target: i64,
}

/// Decoded scalar value ready to bind into a SQLite `INSERT` statement.
#[derive(Debug, Clone, PartialEq)]
pub enum SqliteCellValue {
    /// SQL `NULL`.
    Null,
    /// 64-bit signed integer (also used for SQLite booleans `0`/`1`).
    Integer(i64),
    /// Finite IEEE-754 floating-point number.
    Real(f64),
    /// UTF-8 text (including JSON-encoded arrays/objects).
    Text(String),
}

struct TempSqliteGuard {
    path: PathBuf,
    published: bool,
}

impl TempSqliteGuard {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            published: false,
        }
    }

    fn mark_published(&mut self) {
        self.published = true;
    }
}

impl Drop for TempSqliteGuard {
    fn drop(&mut self) {
        if !self.published {
            let _ = std::fs::remove_file(&self.path);
            let _ = std::fs::remove_file(append_suffix(&self.path, "-wal"));
            let _ = std::fs::remove_file(append_suffix(&self.path, "-shm"));
        }
    }
}

/// Copies one consistent PostgreSQL snapshot into a newly created SQLite file,
/// verifies every table count, and atomically publishes `target_path`.
///
/// Refuses to overwrite an existing `target_path` without connecting to
/// PostgreSQL.
pub async fn import_postgres(
    source_url: &str,
    target_path: &Path,
) -> DbResult<BTreeMap<String, ImportCount>> {
    if source_url.trim().is_empty() {
        return Err(DbError::Import(
            "source PostgreSQL URL is required".to_owned(),
        ));
    }
    if target_path.as_os_str().is_empty() {
        return Err(DbError::Import("target SQLite path is required".to_owned()));
    }

    match std::fs::metadata(target_path) {
        Ok(_) => {
            return Err(DbError::Import(
                "target already exists; choose a new SQLite file path".to_owned(),
            ));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(DbError::io("inspect target path", err)),
    }

    let parent_dir = target_path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    create_private_dir(parent_dir).map_err(|err| DbError::io("create target directory", err))?;

    let source = open_postgres_pool(source_url, 2, 1).await?;
    let result = run_import(&source, parent_dir, target_path).await;
    source.close().await;
    result
}

async fn run_import(
    source: &sqlx::PgPool,
    parent_dir: &Path,
    target_path: &Path,
) -> DbResult<BTreeMap<String, ImportCount>> {
    sqlx::query("SELECT 1")
        .execute(source)
        .await
        .map_err(|err| DbError::operation("connect to source PostgreSQL", err))?;

    let mut source_tx = source
        .begin()
        .await
        .map_err(|err| DbError::operation("start consistent source snapshot", err))?;
    source_tx
        .execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .await
        .map_err(|err| DbError::operation("configure repeatable-read snapshot", err))?;

    let mut expected = BTreeMap::new();
    for &table in IMPORT_TABLES {
        let count_sql = format!("SELECT count(*) FROM {}", quote_identifier(table));
        let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(&*count_sql))
            .fetch_one(&mut *source_tx)
            .await
            .map_err(|err| DbError::operation(format!("count source table {table}"), err))?;
        expected.insert(table, count);
    }

    let temp_file = tempfile::Builder::new()
        .prefix(".jellytrack-import-")
        .suffix(".db")
        .tempfile_in(parent_dir)
        .map_err(|err| DbError::io("create temporary SQLite file", err))?;
    let temp_path = temp_file
        .into_temp_path()
        .keep()
        .map_err(|err| DbError::io("persist temporary SQLite file", err.error))?;
    let mut temp_guard = TempSqliteGuard::new(temp_path.clone());

    let target = open_sqlite_pool(&temp_path, 1).await?;
    let import_outcome = copy_all_tables(&mut source_tx, &target, &expected).await;

    let counts = match import_outcome {
        Ok(counts) => counts,
        Err(err) => {
            target.close().await;
            return Err(err);
        }
    };

    source_tx
        .commit()
        .await
        .map_err(|err| DbError::operation("finish source snapshot", err))?;

    if let Err(err) = sqlx::raw_sql("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&target)
        .await
    {
        target.close().await;
        return Err(DbError::operation(
            "checkpoint imported SQLite database",
            err,
        ));
    }

    target.close().await;

    std::fs::hard_link(&temp_path, target_path)
        .map_err(|err| DbError::io("publish imported SQLite database", err))?;
    temp_guard.mark_published();
    std::fs::remove_file(&temp_path)
        .map_err(|err| DbError::io("remove temporary SQLite link", err))?;

    Ok(counts)
}

async fn copy_all_tables(
    source_tx: &mut Transaction<'_, Postgres>,
    target: &SqlitePool,
    expected: &BTreeMap<&'static str, i64>,
) -> DbResult<BTreeMap<String, ImportCount>> {
    sqlx::query("SELECT 1")
        .execute(target)
        .await
        .map_err(|err| DbError::operation("initialize temporary SQLite database", err))?;
    migrate_sqlite(target).await?;

    let mut counts = BTreeMap::new();
    for &table in IMPORT_TABLES {
        let inserted = copy_table(source_tx, target, table).await?;
        let count_sql = format!("SELECT count(*) FROM {}", quote_identifier(table));
        let target_count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(&*count_sql))
            .fetch_one(target)
            .await
            .map_err(|err| DbError::operation(format!("verify target table {table}"), err))?;
        let source_count = expected.get(table).copied().unwrap_or(0);
        counts.insert(
            table.to_owned(),
            ImportCount {
                source: source_count,
                target: target_count,
            },
        );
        if inserted != source_count || target_count != source_count {
            return Err(DbError::Import(format!(
                "row count mismatch in {table}: source={source_count} imported={inserted} target={target_count}"
            )));
        }
    }

    Ok(counts)
}

async fn copy_table(
    source_tx: &mut Transaction<'_, Postgres>,
    target: &SqlitePool,
    table: &str,
) -> DbResult<i64> {
    // A source that predates the latest migrations lacks their columns; SQLite then
    // applies the column default, or refuses the row when there is none.
    let source_columns = postgres_columns(source_tx, table).await?;
    let mut columns = sqlite_columns(target, table).await?;
    columns.retain(|column| source_columns.contains(column));
    let placeholders = vec!["?"; columns.len()].join(",");
    let quoted_columns: Vec<String> = columns.iter().map(|col| quote_identifier(col)).collect();
    let insert_sql = format!(
        "INSERT INTO {} ({}) VALUES ({placeholders})",
        quote_identifier(table),
        quoted_columns.join(","),
    );

    let declare_sql = format!(
        "DECLARE jellytrack_import_cur NO SCROLL CURSOR FOR SELECT row_to_json(t)::text FROM {} AS t",
        quote_identifier(table)
    );
    source_tx
        .execute(sqlx::AssertSqlSafe(declare_sql))
        .await
        .map_err(|err| DbError::operation(format!("open cursor for source table {table}"), err))?;

    let fetch_sql = format!("FETCH {CURSOR_BATCH_SIZE} FROM jellytrack_import_cur");
    let mut target_tx = target
        .begin()
        .await
        .map_err(|err| DbError::operation(format!("start target import for {table}"), err))?;

    let mut copied: i64 = 0;
    loop {
        let batch: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(&*fetch_sql))
            .persistent(false)
            .fetch_all(&mut **source_tx)
            .await
            .map_err(|err| DbError::operation(format!("read row from {table}"), err))?;

        if batch.is_empty() {
            break;
        }

        for encoded in batch {
            let values = decode_source_row(encoded.as_bytes(), table, &columns)?;
            bind_and_execute(&mut target_tx, &insert_sql, values)
                .await
                .map_err(|err| DbError::operation(format!("write row to {table}"), err))?;
            copied += 1;
        }
    }

    source_tx
        .execute("CLOSE jellytrack_import_cur")
        .await
        .map_err(|err| DbError::operation(format!("close cursor for source table {table}"), err))?;

    target_tx
        .commit()
        .await
        .map_err(|err| DbError::operation(format!("commit target table {table}"), err))?;

    Ok(copied)
}

async fn bind_and_execute(
    tx: &mut Transaction<'_, Sqlite>,
    insert_sql: &str,
    values: Vec<SqliteCellValue>,
) -> Result<(), sqlx::Error> {
    let mut query = sqlx::query(sqlx::AssertSqlSafe(insert_sql));
    for value in values {
        query = match value {
            SqliteCellValue::Null => query.bind(Option::<String>::None),
            SqliteCellValue::Integer(int) => query.bind(int),
            SqliteCellValue::Real(float) => query.bind(float),
            SqliteCellValue::Text(text) => query.bind(text),
        };
    }
    query.execute(&mut **tx).await?;
    Ok(())
}

async fn postgres_columns(
    tx: &mut Transaction<'_, Postgres>,
    table: &str,
) -> DbResult<Vec<String>> {
    sqlx::query_scalar(
        "SELECT attname::text FROM pg_attribute WHERE attrelid = to_regclass($1) AND attnum > 0 AND NOT attisdropped",
    )
    .bind(quote_identifier(table))
    .fetch_all(&mut **tx)
    .await
    .map_err(|err| DbError::operation(format!("read source columns for {table}"), err))
}

async fn sqlite_columns(pool: &SqlitePool, table: &str) -> DbResult<Vec<String>> {
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info(?) ORDER BY cid")
            .bind(table)
            .fetch_all(pool)
            .await
            .map_err(|err| DbError::operation(format!("read target columns for {table}"), err))?;
    if columns.is_empty() {
        return Err(DbError::Import(format!(
            "target table {table} has no columns"
        )));
    }
    Ok(columns)
}

/// Decodes a PostgreSQL `row_to_json(t)::text` JSON object into SQLite column
/// values matching the target table's column order.
pub fn decode_source_row(
    encoded: &[u8],
    table: &str,
    columns: &[String],
) -> DbResult<Vec<SqliteCellValue>> {
    let parsed: Value = serde_json::from_slice(encoded)?;
    let Value::Object(record) = parsed else {
        return Err(DbError::Import(format!(
            "source row for {table} is not a JSON object"
        )));
    };

    let mut values = Vec::with_capacity(columns.len());
    for column in columns {
        let Some(raw) = record.get(column) else {
            return Err(DbError::Import(format!("source row lacks column {column}")));
        };

        if raw.is_null() {
            values.push(SqliteCellValue::Null);
            continue;
        }

        if is_json_storage_column(table, column) {
            let serialized = serde_json::to_string(raw)?;
            values.push(SqliteCellValue::Text(serialized));
            continue;
        }

        let cell = decode_scalar(raw, column)?;
        values.push(cell);
    }

    Ok(values)
}

fn decode_scalar(value: &Value, column: &str) -> DbResult<SqliteCellValue> {
    match value {
        Value::Null => Ok(SqliteCellValue::Null),
        Value::Bool(flag) => Ok(SqliteCellValue::Integer(i64::from(*flag))),
        Value::Number(number) => {
            if let Some(int_val) = number.as_i64() {
                return Ok(SqliteCellValue::Integer(int_val));
            }
            if let Some(float_val) = number.as_f64()
                && float_val.is_finite()
            {
                return Ok(SqliteCellValue::Real(float_val));
            }
            Err(DbError::Import(format!(
                "column {column}: invalid numeric value {number:?}"
            )))
        }
        Value::String(text) => Ok(SqliteCellValue::Text(text.clone())),
        Value::Array(_) | Value::Object(_) => {
            Ok(SqliteCellValue::Text(serde_json::to_string(value)?))
        }
    }
}

fn is_json_storage_column(table: &str, column: &str) -> bool {
    matches!(
        (table, column),
        ("Media", "genres" | "directors" | "actors" | "studios")
            | (
                "GlobalSettings",
                "excludedLibraries"
                    | "pluginTelemetrySettings"
                    | "resolutionThresholds"
                    | "ssoSettings"
            )
            | ("AdminAuditLog" | "SystemHealthEvent", "details")
            | ("SystemHealthState", "monitor" | "sync" | "backup")
    )
}

/// Safely double-quotes a SQL identifier, escaping embedded `"` as `""`.
pub fn quote_identifier(identifier: &str) -> String {
    format!(r#""{}""#, identifier.replace('"', r#""""#))
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_source_row_keeps_types_and_precision() {
        let columns: Vec<String> = [
            "id",
            "allowAuthFallback",
            "genres",
            "createdAt",
            "size",
            "optional",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        let payload = br#"{"id":"server-1","allowAuthFallback":true,"genres":["Drama","Sci-Fi"],"createdAt":"2026-10-07T10:00:00Z","size":9223372036854775807,"optional":null}"#;
        let decoded = decode_source_row(payload, "Media", &columns).unwrap();

        assert_eq!(
            decoded,
            vec![
                SqliteCellValue::Text("server-1".to_owned()),
                SqliteCellValue::Integer(1),
                SqliteCellValue::Text(r#"["Drama","Sci-Fi"]"#.to_owned()),
                SqliteCellValue::Text("2026-10-07T10:00:00Z".to_owned()),
                SqliteCellValue::Integer(i64::MAX),
                SqliteCellValue::Null,
            ]
        );
    }

    #[tokio::test]
    async fn import_postgres_refuses_existing_target_without_connecting() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("existing.db");
        std::fs::write(&target, b"keep").unwrap();

        let err = import_postgres("postgresql://invalid", &target)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("already exists"));
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
    }

    #[test]
    fn quote_identifier_escapes_double_quotes() {
        assert_eq!(quote_identifier("Media"), r#""Media""#);
        assert_eq!(quote_identifier(r#"bad"name"#), r#""bad""name""#);
    }
}
