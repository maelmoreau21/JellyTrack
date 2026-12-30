//! Legacy (pre-`snapshotFormat`) backup validation and atomic restoration.
//!
//! Supports both v2 ZIP exports and raw JSON backups across SQLite and
//! PostgreSQL, validating required columns before entering the destructive
//! transaction and preserving playback data on settings-only imports.

mod postgres;
mod sqlite;

use chrono::{DateTime, NaiveDate, Utc};
use jellytrack_db::{Database, api_time, parse_time};
use serde_json::{Map, Value};

use crate::error::{BackupError, BackupResult};
use crate::settings::{
    json_to_string_list, restore_global_settings_postgres, restore_global_settings_sqlite,
};

const LEGACY_TABLE_SPECS: &[(&str, &[&str])] = &[
    ("servers", &["id"]),
    ("users", &["id", "serverId"]),
    ("media", &["id", "serverId"]),
    ("playbackHistory", &["id", "serverId", "mediaId"]),
    ("telemetryEvents", &["id", "serverId", "playbackId"]),
    ("dailyStats", &["id", "date"]),
    ("adminAuditLogs", &["id", "action"]),
    ("personAccounts", &["accountId", "personId"]),
];

const NON_SERVER_TABLES: &[&str] = &[
    "users",
    "media",
    "playbackHistory",
    "telemetryEvents",
    "dailyStats",
    "adminAuditLogs",
    "personAccounts",
];

/// Restores either a settings-only export or a full legacy v2 backup atomically.
pub(crate) async fn restore_legacy(
    db: &Database,
    db_data: &Map<String, Value>,
    set_data: &Map<String, Value>,
) -> BackupResult<()> {
    if !db_data.contains_key("servers") {
        return restore_settings_only(db, db_data, set_data).await;
    }

    validate_legacy_tables(db_data)?;

    let settings_obj = set_data
        .get("settings")
        .and_then(Value::as_object)
        .or_else(|| db_data.get("settings").and_then(Value::as_object));

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin legacy restore", err))?;

            sqlite::clear_tables(&mut tx).await?;
            sqlite::insert_legacy(&mut tx, db_data, settings_obj).await?;

            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("commit legacy restore", err))?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin legacy restore", err))?;

            postgres::clear_tables(&mut tx).await?;
            postgres::insert_legacy(&mut tx, db_data, settings_obj).await?;

            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("commit legacy restore", err))?;
        }
    }

    Ok(())
}

async fn restore_settings_only(
    db: &Database,
    db_data: &Map<String, Value>,
    set_data: &Map<String, Value>,
) -> BackupResult<()> {
    let Some(settings) = set_data.get("settings").and_then(Value::as_object) else {
        return Err(BackupError::InvalidFormat(
            "invalid backup: missing database tables or settings".to_owned(),
        ));
    };
    if settings.is_empty() {
        return Err(BackupError::InvalidFormat(
            "invalid backup: missing database tables or settings".to_owned(),
        ));
    }

    for &key in NON_SERVER_TABLES {
        if db_data.contains_key(key) {
            return Err(BackupError::InvalidFormat(format!(
                "invalid backup: {key} without servers"
            )));
        }
    }

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin settings restore", err))?;
            restore_global_settings_sqlite(&mut tx, settings).await?;
            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("commit settings restore", err))?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin settings restore", err))?;
            restore_global_settings_postgres(&mut tx, settings).await?;
            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("commit settings restore", err))?;
        }
    }

    Ok(())
}

fn validate_legacy_tables(db_data: &Map<String, Value>) -> BackupResult<()> {
    for &(key, required) in LEGACY_TABLE_SPECS {
        let Some(raw) = db_data.get(key) else {
            continue;
        };
        let Some(rows) = raw.as_array() else {
            return Err(BackupError::InvalidFormat(format!(
                "invalid backup table {key}"
            )));
        };
        for raw_row in rows {
            let Some(row) = raw_row.as_object() else {
                return Err(BackupError::InvalidFormat(format!("invalid {key} row")));
            };
            for &req in required {
                if string_val(row, req, "").is_empty() {
                    return Err(BackupError::InvalidFormat(format!(
                        "invalid {key} row: missing {req}"
                    )));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn object_rows<'a>(
    db_data: &'a Map<String, Value>,
    key: &str,
) -> Vec<&'a Map<String, Value>> {
    db_data
        .get(key)
        .and_then(Value::as_array)
        .map_or_default(|arr| arr.iter().filter_map(Value::as_object).collect())
}

pub(super) fn string_val(row: &Map<String, Value>, key: &str, fallback: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| fallback.to_owned(), str::to_owned)
}

pub(super) fn null_string_val(row: &Map<String, Value>, key: &str) -> Option<String> {
    row.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Instant as the UTC text that SQLite date filters compare.
pub(super) fn time_text(row: &Map<String, Value>, key: &str) -> Option<String> {
    null_string_val(row, key).map(api_time)
}

pub(super) fn int_val(row: &Map<String, Value>, key: &str, fallback: i64) -> i64 {
    null_int_val(row, key).unwrap_or(fallback)
}

pub(super) fn null_int_val(row: &Map<String, Value>, key: &str) -> Option<i64> {
    match row.get(key)? {
        Value::Number(num) => num.as_i64().or_else(|| {
            #[allow(clippy::cast_possible_truncation)]
            num.as_f64().filter(|f| f.is_finite()).map(|f| f as i64)
        }),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

pub(super) fn null_float_val(row: &Map<String, Value>, key: &str) -> Option<f64> {
    match row.get(key)? {
        Value::Number(num) => num.as_f64().filter(|f| f.is_finite()),
        Value::String(text) => text.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        _ => None,
    }
}

pub(super) fn bool_val(row: &Map<String, Value>, key: &str, fallback: bool) -> bool {
    match row.get(key) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(num)) => num
            .as_i64()
            .map_or_else(|| num.as_f64() == Some(1.0), |n| n == 1),
        Some(Value::String(text)) => text.eq_ignore_ascii_case("true") || text == "1",
        Some(Value::Null) | None => fallback,
        _ => false,
    }
}

pub(super) fn json_col(row: &Map<String, Value>, key: &str, fallback: &str) -> String {
    match row.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => text.trim().to_owned(),
        Some(val @ (Value::Array(_) | Value::Object(_))) => {
            serde_json::to_string(val).unwrap_or_else(|_| fallback.to_owned())
        }
        _ => fallback.to_owned(),
    }
}

pub(super) fn string_list_col(row: &Map<String, Value>, key: &str) -> BackupResult<Vec<String>> {
    match row.get(key) {
        Some(val) if !val.is_null() => json_to_string_list(val),
        _ => Ok(Vec::new()),
    }
}

pub(super) fn ts_val(
    row: &Map<String, Value>,
    key: &str,
    fallback: DateTime<Utc>,
) -> BackupResult<DateTime<Utc>> {
    Ok(opt_ts_val(row, key)?.unwrap_or(fallback))
}

pub(super) fn opt_ts_val(
    row: &Map<String, Value>,
    key: &str,
) -> BackupResult<Option<DateTime<Utc>>> {
    match null_string_val(row, key) {
        Some(text) => Ok(Some(parse_time(&text)?)),
        None => Ok(None),
    }
}

pub(super) fn parse_naive_date(text: &str) -> BackupResult<NaiveDate> {
    let prefix = text.get(..10).unwrap_or(text);
    NaiveDate::parse_from_str(prefix, "%Y-%m-%d")
        .map_err(|_| BackupError::InvalidFormat(format!("invalid date {text:?}")))
}

pub(super) fn i32_clamped(val: i64) -> i32 {
    i32::try_from(val).unwrap_or(if val < 0 { i32::MIN } else { i32::MAX })
}
