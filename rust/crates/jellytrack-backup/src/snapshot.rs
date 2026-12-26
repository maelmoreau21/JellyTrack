//! Full-table snapshot export and atomic restoration (`snapshotFormat = 1`).
//!
//! Exports every persisted column of the 8 snapshot tables (excluding ephemeral
//! `AuthSession` and `AccountLinkProof` tables) and restores them atomically
//! inside a single transaction while validating column names and preserving
//! 64-bit integer precision.

use std::collections::HashSet;

use chrono::{DateTime, NaiveDate, Utc};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::import_postgres::quote_identifier;
use jellytrack_db::{Database, bind_query, parse_time};
use serde::Deserialize as _;
use serde_json::{Map, Value};
use sqlx::{Column as _, Executor, Postgres, Row as _, Sqlite, Transaction};

use crate::error::{BackupError, BackupResult};
use crate::settings::{
    json_to_bool, json_to_i64, json_to_string_list, restore_global_settings_postgres,
    restore_global_settings_sqlite, sqlite_cell_to_json,
};

/// Ordered `(json_key, table_name)` pairs for full database snapshots.
pub const SNAPSHOT_TABLES: &[(&str, &str)] = &[
    ("servers", "Server"),
    ("users", "User"),
    ("media", "Media"),
    ("playbackHistory", "PlaybackHistory"),
    ("telemetryEvents", "TelemetryEvent"),
    ("dailyStats", "DailyStats"),
    ("adminAuditLogs", "AdminAuditLog"),
    ("personAccounts", "PersonAccount"),
];

/// Reverse-foreign-key order for clearing tables before a full restore.
pub(crate) const CLEAR_TABLES_ORDER: &[&str] = &[
    "AccountLinkProof",
    "AuthSession",
    "PersonAccount",
    "ActiveStream",
    "TelemetryEvent",
    "PlaybackHistory",
    "DailyStats",
    "Media",
    "User",
    "Server",
    "AdminAuditLog",
    "SystemHealthEvent",
    "SystemHealthState",
];

/// Decodes JSON bytes and ensures no trailing non-whitespace tokens follow the
/// root value (exact parity with Go `decodeBackupJSON`).
pub(crate) fn decode_backup_json(data: &[u8]) -> BackupResult<Value> {
    let mut deserializer = serde_json::Deserializer::from_slice(data);
    let value = Value::deserialize(&mut deserializer)?;
    deserializer.end().map_err(|_| {
        BackupError::InvalidFormat("backup JSON must contain exactly one value".to_owned())
    })?;
    Ok(value)
}

pub(crate) async fn export_snapshot_rows_sqlite<'e, E>(
    executor: E,
    table: &str,
) -> BackupResult<Vec<Map<String, Value>>>
where
    E: Executor<'e, Database = Sqlite>,
{
    let sql = format!("SELECT * FROM {}", quote_identifier(table));
    let rows = sqlx::query(sqlx::AssertSqlSafe(&*sql))
        .fetch_all(executor)
        .await
        .map_err(|err| BackupError::sqlx(format!("export {table}"), err))?;

    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        let mut obj = Map::with_capacity(row.len());
        for (idx, column) in row.columns().iter().enumerate() {
            let cell = sqlite_cell_to_json(&row, idx)?;
            obj.insert(column.name().to_owned(), cell);
        }
        result.push(obj);
    }

    Ok(result)
}

pub(crate) async fn export_snapshot_rows_postgres<'e, E>(
    executor: E,
    table: &str,
) -> BackupResult<Vec<Map<String, Value>>>
where
    E: Executor<'e, Database = Postgres>,
{
    let sql = format!(
        "SELECT row_to_json(t)::text FROM {} t",
        quote_identifier(table)
    );
    let raw_rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
        .fetch_all(executor)
        .await
        .map_err(|err| BackupError::sqlx(format!("export {table}"), err))?;

    let mut result = Vec::with_capacity(raw_rows.len());
    for raw in raw_rows {
        let parsed: Value = serde_json::from_str(&raw)?;
        let Value::Object(map) = parsed else {
            return Err(BackupError::InvalidFormat(format!(
                "exported row from {table} is not a JSON object"
            )));
        };
        result.push(map);
    }

    Ok(result)
}

/// Restores a `snapshotFormat = 1` payload atomically into `db`.
pub(crate) async fn restore_snapshot(
    db: &Database,
    data: &Map<String, Value>,
    settings_doc: &Map<String, Value>,
) -> BackupResult<()> {
    let settings = settings_doc
        .get("settings")
        .and_then(Value::as_object)
        .ok_or_else(|| BackupError::InvalidFormat("backup settings missing".to_owned()))?;

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin snapshot restore", err))?;

            for &table in CLEAR_TABLES_ORDER {
                let clear_sql = format!("DELETE FROM {}", quote_identifier(table));
                sqlx::query(sqlx::AssertSqlSafe(&*clear_sql))
                    .execute(&mut *tx)
                    .await
                    .map_err(|err| BackupError::sqlx(format!("clear table {table}"), err))?;
            }

            for &(key, table) in SNAPSHOT_TABLES {
                restore_snapshot_table_sqlite(&mut tx, table, data.get(key)).await?;
            }

            normalize_started_at(&mut tx).await?;
            restore_global_settings_sqlite(&mut tx, settings).await?;

            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("commit snapshot restore", err))?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin snapshot restore", err))?;

            for &table in CLEAR_TABLES_ORDER {
                let clear_sql = format!("DELETE FROM {}", quote_identifier(table));
                sqlx::query(sqlx::AssertSqlSafe(&*clear_sql))
                    .execute(&mut *tx)
                    .await
                    .map_err(|err| BackupError::sqlx(format!("clear table {table}"), err))?;
            }

            for &(key, table) in SNAPSHOT_TABLES {
                restore_snapshot_table_postgres(&mut tx, table, data.get(key)).await?;
            }

            restore_global_settings_postgres(&mut tx, settings).await?;

            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("commit snapshot restore", err))?;
        }
    }

    Ok(())
}

/// Applies SQLite migration 012 to restored rows: an older backup still carries the
/// `CURRENT_TIMESTAMP` form, which date filters compare wrongly as text.
pub(crate) async fn normalize_started_at(tx: &mut Transaction<'_, Sqlite>) -> BackupResult<()> {
    sqlx::query(
        r#"UPDATE "PlaybackHistory" SET "startedAt" = replace("startedAt", ' ', 'T') || 'Z' WHERE "startedAt" GLOB '????-??-?? ??:??:??'"#,
    )
    .execute(&mut **tx)
    .await
    .map_err(|err| BackupError::sqlx("normalize playback timestamps", err))?;
    Ok(())
}

async fn restore_snapshot_table_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    table: &str,
    raw: Option<&Value>,
) -> BackupResult<()> {
    let Some(Value::Array(source_rows)) = raw else {
        return Err(BackupError::InvalidFormat(format!(
            "backup table {table} is missing or invalid"
        )));
    };

    let pragma = format!("PRAGMA table_info({})", quote_identifier(table));
    let col_rows = sqlx::query(sqlx::AssertSqlSafe(&*pragma))
        .fetch_all(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx(format!("inspect columns for {table}"), err))?;

    let mut column_order = Vec::with_capacity(col_rows.len());
    let mut known = HashSet::with_capacity(col_rows.len());
    for col_row in col_rows {
        let name: String = col_row
            .try_get("name")
            .map_err(|err| BackupError::sqlx(format!("read column name for {table}"), err))?;
        known.insert(name.clone());
        column_order.push(name);
    }

    for item in source_rows {
        let Value::Object(row) = item else {
            return Err(BackupError::InvalidFormat(format!(
                "invalid {table} backup row"
            )));
        };
        if row.is_empty() {
            return Err(BackupError::InvalidFormat(format!(
                "invalid {table} backup row"
            )));
        }
        for key in row.keys() {
            if !known.contains(key) {
                return Err(BackupError::InvalidFormat(format!(
                    "unknown {table} column {key}"
                )));
            }
        }

        let mut cols = Vec::with_capacity(row.len());
        let mut values = Vec::with_capacity(row.len());
        for col_name in &column_order {
            if let Some(val) = row.get(col_name) {
                cols.push(quote_identifier(col_name));
                values.push(val);
            }
        }

        let marks = vec!["?"; cols.len()].join(",");
        let insert_sql = format!(
            "INSERT INTO {} ({}) VALUES ({marks})",
            quote_identifier(table),
            cols.join(","),
        );

        let mut query = sqlx::query(sqlx::AssertSqlSafe(&*insert_sql));
        for (col_name, val) in cols.iter().zip(values) {
            query = bind_sqlite_snapshot_value(query, val, col_name)?;
        }

        query
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("restore {table}"), err))?;
    }

    Ok(())
}

fn bind_sqlite_snapshot_value<'q>(
    query: sqlx::query::Query<'q, Sqlite, sqlx::sqlite::SqliteArguments>,
    value: &Value,
    column: &str,
) -> BackupResult<sqlx::query::Query<'q, Sqlite, sqlx::sqlite::SqliteArguments>> {
    match value {
        Value::Null => Ok(query.bind(Option::<String>::None)),
        Value::Bool(flag) => Ok(query.bind(i64::from(*flag))),
        Value::Number(num) => {
            if let Some(int_val) = num.as_i64() {
                Ok(query.bind(int_val))
            } else if let Some(float_val) = num.as_f64()
                && float_val.is_finite()
            {
                Ok(query.bind(float_val))
            } else {
                Err(BackupError::InvalidFormat(format!(
                    "invalid numeric value for {column}"
                )))
            }
        }
        Value::String(text) => Ok(query.bind(text.clone())),
        Value::Array(_) | Value::Object(_) => Ok(query.bind(serde_json::to_string(value)?)),
    }
}

struct PgColumnInfo {
    name: String,
    type_name: String,
}

async fn restore_snapshot_table_postgres(
    tx: &mut Transaction<'_, Postgres>,
    table: &str,
    raw: Option<&Value>,
) -> BackupResult<()> {
    let Some(Value::Array(source_rows)) = raw else {
        return Err(BackupError::InvalidFormat(format!(
            "backup table {table} is missing or invalid"
        )));
    };

    let regclass_ident = quote_identifier(table);
    let col_rows = sqlx::query(
        r"SELECT a.attname AS name, format_type(a.atttypid, a.atttypmod) AS type_name
          FROM pg_attribute a
          WHERE a.attrelid = to_regclass($1)
            AND a.attnum > 0
            AND NOT a.attisdropped
          ORDER BY a.attnum",
    )
    .bind(&regclass_ident)
    .fetch_all(&mut **tx)
    .await
    .map_err(|err| BackupError::sqlx(format!("inspect columns for {table}"), err))?;

    let mut columns_meta = Vec::with_capacity(col_rows.len());
    let mut known = HashSet::with_capacity(col_rows.len());
    for col_row in col_rows {
        let name: String = col_row
            .try_get("name")
            .map_err(|err| BackupError::sqlx(format!("read column name for {table}"), err))?;
        let type_name: String = col_row
            .try_get("type_name")
            .map_err(|err| BackupError::sqlx(format!("read column type for {table}"), err))?;
        known.insert(name.clone());
        columns_meta.push(PgColumnInfo { name, type_name });
    }

    for item in source_rows {
        let Value::Object(row) = item else {
            return Err(BackupError::InvalidFormat(format!(
                "invalid {table} backup row"
            )));
        };
        if row.is_empty() {
            return Err(BackupError::InvalidFormat(format!(
                "invalid {table} backup row"
            )));
        }
        for key in row.keys() {
            if !known.contains(key) {
                return Err(BackupError::InvalidFormat(format!(
                    "unknown {table} column {key}"
                )));
            }
        }

        let mut cols = Vec::with_capacity(row.len());
        let mut placeholders = Vec::with_capacity(row.len());
        let mut selected = Vec::with_capacity(row.len());
        for col in &columns_meta {
            if let Some(val) = row.get(&col.name) {
                cols.push(quote_identifier(&col.name));
                if col.type_name.eq_ignore_ascii_case("jsonb") {
                    placeholders.push("?::jsonb");
                } else {
                    placeholders.push("?");
                }
                selected.push((col, val));
            }
        }

        let raw_sql = format!(
            "INSERT INTO {} ({}) VALUES ({})",
            quote_identifier(table),
            cols.join(","),
            placeholders.join(","),
        );
        let bound_sql = bind_query(&raw_sql, DatabaseDriver::Postgres);
        let mut query = sqlx::query(sqlx::AssertSqlSafe(&*bound_sql));
        for (col, val) in selected {
            query = bind_postgres_snapshot_value(query, val, col)?;
        }

        query
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("restore {table}"), err))?;
    }

    Ok(())
}

fn bind_postgres_snapshot_value<'q>(
    query: sqlx::query::Query<'q, Postgres, sqlx::postgres::PgArguments>,
    value: &Value,
    col: &PgColumnInfo,
) -> BackupResult<sqlx::query::Query<'q, Postgres, sqlx::postgres::PgArguments>> {
    let ty = col.type_name.to_ascii_lowercase();
    match ty.as_str() {
        "boolean" => Ok(query.bind(
            (!value.is_null())
                .then(|| json_to_bool(value, &col.name))
                .transpose()?,
        )),
        "text[]" | "character varying[]" => Ok(query.bind(
            (!value.is_null())
                .then(|| json_to_string_list(value))
                .transpose()?,
        )),
        "jsonb" => Ok(query.bind(encode_optional_json(value)?)),
        "integer" => Ok(query.bind(parse_optional_i32(value, &col.name)?)),
        "bigint" => Ok(query.bind(
            (!value.is_null())
                .then(|| json_to_i64(value, &col.name))
                .transpose()?,
        )),
        "double precision" | "real" => Ok(query.bind(parse_optional_f64(value, &col.name)?)),
        "date" => Ok(query.bind(parse_optional_date(value, &col.name)?)),
        other if other.starts_with("timestamp") => {
            Ok(query.bind(parse_optional_timestamp(value, &col.name)?))
        }
        _ => Ok(query.bind(encode_optional_text(value)?)),
    }
}

fn encode_optional_json(value: &Value) -> BackupResult<Option<String>> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text.clone())),
        other => Ok(Some(serde_json::to_string(other)?)),
    }
}

fn encode_optional_text(value: &Value) -> BackupResult<Option<String>> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        Value::Array(_) | Value::Object(_) => Ok(Some(serde_json::to_string(value)?)),
        other => Ok(Some(other.to_string())),
    }
}

fn parse_optional_i32(value: &Value, column: &str) -> BackupResult<Option<i32>> {
    if value.is_null() {
        return Ok(None);
    }
    let parsed = json_to_i64(value, column)?;
    let narrowed = i32::try_from(parsed).map_err(|_| {
        BackupError::InvalidFormat(format!("column {column} value {parsed} out of INT4 range"))
    })?;
    Ok(Some(narrowed))
}

fn parse_optional_f64(value: &Value, column: &str) -> BackupResult<Option<f64>> {
    match value {
        Value::Null => Ok(None),
        Value::Number(num) => Ok(num.as_f64().filter(|f| f.is_finite())),
        Value::String(text) => Ok(text.trim().parse::<f64>().ok().filter(|f| f.is_finite())),
        _ => Err(BackupError::InvalidFormat(format!(
            "invalid floating-point value for {column}"
        ))),
    }
}

fn parse_optional_timestamp(value: &Value, column: &str) -> BackupResult<Option<DateTime<Utc>>> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) if text.trim().is_empty() => Ok(None),
        Value::String(text) => Ok(Some(parse_time(text)?)),
        _ => Err(BackupError::InvalidFormat(format!(
            "invalid timestamp for {column}"
        ))),
    }
}

fn parse_optional_date(value: &Value, column: &str) -> BackupResult<Option<NaiveDate>> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) if text.trim().is_empty() => Ok(None),
        Value::String(text) => {
            let prefix = text.get(..10).unwrap_or(text.as_str());
            let parsed = NaiveDate::parse_from_str(prefix, "%Y-%m-%d").map_err(|_| {
                BackupError::InvalidFormat(format!("invalid date {text:?} for {column}"))
            })?;
            Ok(Some(parsed))
        }
        _ => Err(BackupError::InvalidFormat(format!(
            "invalid date for {column}"
        ))),
    }
}
