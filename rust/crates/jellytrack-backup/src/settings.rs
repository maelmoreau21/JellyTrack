//! Export and partial-safe restore of `GlobalSettings`.
//!
//! Legacy backups may omit newer settings fields; restoration updates ONLY the
//! columns present in the backup payload so existing secrets and policies are
//! never wiped by an older export.

use chrono::{DateTime, Utc};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, bind_query, parse_time};
use serde_json::{Map, Value};
use sqlx::sqlite::SqliteRow;
use sqlx::{
    Column as _, Executor, Postgres, Row as _, Sqlite, Transaction, TypeInfo as _, ValueRef,
};

use crate::error::{BackupError, BackupResult};

const GLOBAL_SETTINGS_COLUMNS: &[&str] = &[
    "discordWebhookUrl",
    "discordAlertCondition",
    "discordAlertsEnabled",
    "maxConcurrentTranscodes",
    "excludedLibraries",
    "syncCronHour",
    "syncCronMinute",
    "backupCronHour",
    "backupCronMinute",
    "defaultLocale",
    "timeFormat",
    "wrappedVisible",
    "wrappedPeriodEnabled",
    "wrappedStartMonth",
    "wrappedStartDay",
    "wrappedEndMonth",
    "wrappedEndDay",
    "pluginApiKey",
    "pluginPreviousApiKey",
    "pluginPreviousApiKeyExpiresAt",
    "pluginKeyCreatedAt",
    "pluginKeyExpiresAt",
    "pluginKeyRotationDays",
    "pluginAutoRotateEnabled",
    "pluginKeyRotationGraceHours",
    "pluginLastSeen",
    "pluginVersion",
    "pluginServerName",
    "pluginTelemetrySettings",
    "authRememberThirtyDaysEnabled",
    "newsletterAccess",
    "resolutionThresholds",
    "ssoSettings",
];

fn is_json_field(column: &str) -> bool {
    matches!(
        column,
        "excludedLibraries" | "resolutionThresholds" | "ssoSettings" | "pluginTelemetrySettings"
    )
}

fn is_bool_field(column: &str) -> bool {
    matches!(
        column,
        "discordAlertsEnabled"
            | "wrappedVisible"
            | "wrappedPeriodEnabled"
            | "pluginAutoRotateEnabled"
            | "authRememberThirtyDaysEnabled"
    )
}

fn is_postgres_int4_field(column: &str) -> bool {
    matches!(
        column,
        "maxConcurrentTranscodes"
            | "syncCronHour"
            | "syncCronMinute"
            | "backupCronHour"
            | "backupCronMinute"
            | "wrappedStartMonth"
            | "wrappedStartDay"
            | "wrappedEndMonth"
            | "wrappedEndDay"
            | "pluginKeyRotationDays"
            | "pluginKeyRotationGraceHours"
    )
}

fn is_postgres_timestamp_field(column: &str) -> bool {
    matches!(
        column,
        "pluginPreviousApiKeyExpiresAt"
            | "pluginKeyCreatedAt"
            | "pluginKeyExpiresAt"
            | "pluginLastSeen"
    )
}

/// Exports the `"GlobalSettings"` row (`id = 'global'`) as a JSON object.
pub async fn export_global_settings(db: &Database) -> BackupResult<Map<String, Value>> {
    match db {
        Database::Sqlite(pool) => export_global_settings_sqlite(pool).await,
        Database::Postgres(pool) => export_global_settings_postgres(pool).await,
    }
}

pub(crate) async fn export_global_settings_sqlite<'e, E>(
    executor: E,
) -> BackupResult<Map<String, Value>>
where
    E: Executor<'e, Database = Sqlite>,
{
    let Some(row) = sqlx::query(r#"SELECT * FROM "GlobalSettings" WHERE "id" = 'global'"#)
        .fetch_optional(executor)
        .await
        .map_err(|err| BackupError::sqlx("export global settings", err))?
    else {
        return Ok(Map::new());
    };

    let mut result = Map::with_capacity(row.len());
    for (idx, column) in row.columns().iter().enumerate() {
        let name = column.name();
        let mut value = sqlite_cell_to_json(&row, idx)?;

        if is_bool_field(name)
            && let Value::Number(num) = &value
            && let Some(int_val) = num.as_i64()
        {
            value = Value::Bool(int_val != 0);
        }

        if is_json_field(name)
            && let Value::String(text) = &value
            && !text.is_empty()
            && let Ok(parsed) = serde_json::from_str::<Value>(text)
        {
            value = parsed;
        }

        result.insert(name.to_owned(), value);
    }

    Ok(result)
}

pub(crate) async fn export_global_settings_postgres<'e, E>(
    executor: E,
) -> BackupResult<Map<String, Value>>
where
    E: Executor<'e, Database = Postgres>,
{
    let Some(raw): Option<String> = sqlx::query_scalar(
        r#"SELECT row_to_json(t)::text FROM "GlobalSettings" t WHERE "id" = 'global'"#,
    )
    .fetch_optional(executor)
    .await
    .map_err(|err| BackupError::sqlx("export global settings", err))?
    else {
        return Ok(Map::new());
    };

    let parsed: Value = serde_json::from_str(&raw)?;
    match parsed {
        Value::Object(map) => Ok(map),
        _ => Err(BackupError::InvalidFormat(
            "exported GlobalSettings row is not a JSON object".to_owned(),
        )),
    }
}

/// Restores only the settings columns present in `source` inside an active
/// SQLite transaction.
pub(crate) async fn restore_global_settings_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    source: &Map<String, Value>,
) -> BackupResult<()> {
    sqlx::query(r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT DO NOTHING"#)
        .execute(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx("ensure GlobalSettings row", err))?;

    for &column in GLOBAL_SETTINGS_COLUMNS {
        let Some(value) = source.get(column) else {
            continue;
        };

        let sql = format!(r#"UPDATE "GlobalSettings" SET "{column}" = ? WHERE "id" = 'global'"#);
        let mut query = sqlx::query(sqlx::AssertSqlSafe(&*sql));

        if value.is_null() {
            query = query.bind(Option::<String>::None);
        } else if is_json_field(column) {
            let encoded = match value {
                Value::String(text) => text.clone(),
                other => serde_json::to_string(other)?,
            };
            query = query.bind(encoded);
        } else if is_bool_field(column) {
            let flag = json_to_bool(value, column)?;
            query = query.bind(i64::from(flag));
        } else {
            query = bind_sqlite_scalar(query, value, column)?;
        }

        query
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("restore setting {column}"), err))?;
    }

    Ok(())
}

/// Restores only the settings columns present in `source` inside an active
/// PostgreSQL transaction.
pub(crate) async fn restore_global_settings_postgres(
    tx: &mut Transaction<'_, Postgres>,
    source: &Map<String, Value>,
) -> BackupResult<()> {
    sqlx::query(r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT DO NOTHING"#)
        .execute(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx("ensure GlobalSettings row", err))?;

    for &column in GLOBAL_SETTINGS_COLUMNS {
        let Some(value) = source.get(column) else {
            continue;
        };
        restore_single_postgres_setting(tx, column, value).await?;
    }

    Ok(())
}

async fn restore_single_postgres_setting(
    tx: &mut Transaction<'_, Postgres>,
    column: &str,
    value: &Value,
) -> BackupResult<()> {
    if column == "excludedLibraries" {
        let sql = bind_query(
            r#"UPDATE "GlobalSettings" SET "excludedLibraries" = ? WHERE "id" = 'global'"#,
            DatabaseDriver::Postgres,
        );
        let libs = json_to_string_list(value)?;
        sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(libs)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("restore setting {column}"), err))?;
        return Ok(());
    }

    if is_json_field(column) {
        let sql =
            format!(r#"UPDATE "GlobalSettings" SET "{column}" = $1::jsonb WHERE "id" = 'global'"#);
        let encoded: Option<String> = match value {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            other => Some(serde_json::to_string(other)?),
        };
        sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(encoded)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("restore setting {column}"), err))?;
        return Ok(());
    }

    let sql = bind_query(
        format!(r#"UPDATE "GlobalSettings" SET "{column}" = ? WHERE "id" = 'global'"#),
        DatabaseDriver::Postgres,
    );

    if is_bool_field(column) {
        let flag = (!value.is_null())
            .then(|| json_to_bool(value, column))
            .transpose()?;
        sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(flag)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("restore setting {column}"), err))?;
    } else if is_postgres_int4_field(column) {
        let int_val = (!value.is_null())
            .then(|| {
                let parsed = json_to_i64(value, column)?;
                i32::try_from(parsed).map_err(|_| {
                    BackupError::InvalidFormat(format!(
                        "setting {column} value {parsed} out of INT4 range"
                    ))
                })
            })
            .transpose()?;
        sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(int_val)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("restore setting {column}"), err))?;
    } else if is_postgres_timestamp_field(column) {
        let ts: Option<DateTime<Utc>> = match value {
            Value::Null => None,
            Value::String(text) if text.trim().is_empty() => None,
            Value::String(text) => Some(parse_time(text)?),
            _ => {
                return Err(BackupError::InvalidFormat(format!(
                    "invalid timestamp for setting {column}"
                )));
            }
        };
        sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(ts)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("restore setting {column}"), err))?;
    } else {
        let text: Option<String> = match value {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            other => Some(other.to_string()),
        };
        sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(text)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("restore setting {column}"), err))?;
    }

    Ok(())
}

/// Converts a single dynamic SQLite row cell into a [`serde_json::Value`],
/// preserving full `i64` integer precision.
pub(crate) fn sqlite_cell_to_json(row: &SqliteRow, idx: usize) -> BackupResult<Value> {
    let raw = row
        .try_get_raw(idx)
        .map_err(|err| BackupError::sqlx("read sqlite column value", err))?;

    if raw.is_null() {
        return Ok(Value::Null);
    }

    match raw.type_info().name() {
        "INTEGER" => {
            let val: i64 = row
                .try_get(idx)
                .map_err(|err| BackupError::sqlx("decode sqlite integer", err))?;
            Ok(Value::Number(val.into()))
        }
        "REAL" => {
            let val: f64 = row
                .try_get(idx)
                .map_err(|err| BackupError::sqlx("decode sqlite real", err))?;
            Ok(serde_json::Number::from_f64(val).map_or(Value::Null, Value::Number))
        }
        "TEXT" => {
            let val: String = row
                .try_get(idx)
                .map_err(|err| BackupError::sqlx("decode sqlite text", err))?;
            Ok(Value::String(val))
        }
        "BLOB" => {
            let bytes: Vec<u8> = row
                .try_get(idx)
                .map_err(|err| BackupError::sqlx("decode sqlite blob", err))?;
            Ok(Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        }
        _ => {
            if let Ok(val) = row.try_get::<String, _>(idx) {
                Ok(Value::String(val))
            } else if let Ok(val) = row.try_get::<i64, _>(idx) {
                Ok(Value::Number(val.into()))
            } else if let Ok(val) = row.try_get::<f64, _>(idx) {
                Ok(serde_json::Number::from_f64(val).map_or(Value::Null, Value::Number))
            } else {
                Ok(Value::Null)
            }
        }
    }
}

pub(crate) fn json_to_bool(value: &Value, field: &str) -> BackupResult<bool> {
    match value {
        Value::Bool(flag) => Ok(*flag),
        Value::Number(num) => {
            if let Some(int_val) = num.as_i64() {
                Ok(int_val != 0)
            } else if let Some(float_val) = num.as_f64() {
                Ok(float_val != 0.0)
            } else {
                Err(BackupError::InvalidFormat(format!(
                    "invalid boolean number for {field}"
                )))
            }
        }
        Value::String(text) => Ok(text.eq_ignore_ascii_case("true") || text == "1"),
        _ => Err(BackupError::InvalidFormat(format!(
            "invalid boolean value for {field}"
        ))),
    }
}

pub(crate) fn json_to_i64(value: &Value, field: &str) -> BackupResult<i64> {
    match value {
        Value::Number(num) => {
            if let Some(int_val) = num.as_i64() {
                Ok(int_val)
            } else if let Some(float_val) = num.as_f64()
                && float_val.is_finite()
            {
                #[allow(clippy::cast_possible_truncation)]
                Ok(float_val as i64)
            } else {
                Err(BackupError::InvalidFormat(format!(
                    "invalid integer for {field}"
                )))
            }
        }
        Value::String(text) => text
            .trim()
            .parse::<i64>()
            .map_err(|_| BackupError::InvalidFormat(format!("invalid integer for {field}"))),
        _ => Err(BackupError::InvalidFormat(format!(
            "invalid integer for {field}"
        ))),
    }
}

pub(crate) fn json_to_string_list(value: &Value) -> BackupResult<Vec<String>> {
    match value {
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Value::String(text) = item else {
                    return Err(BackupError::InvalidFormat(
                        "invalid backup library".to_owned(),
                    ));
                };
                out.push(text.clone());
            }
            Ok(out)
        }
        Value::String(raw) => {
            let parsed: Vec<String> = serde_json::from_str(raw)?;
            Ok(parsed)
        }
        Value::Null => Ok(Vec::new()),
        _ => Err(BackupError::InvalidFormat(
            "invalid backup library".to_owned(),
        )),
    }
}

fn bind_sqlite_scalar<'q>(
    query: sqlx::query::Query<'q, Sqlite, sqlx::sqlite::SqliteArguments>,
    value: &Value,
    field: &str,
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
                    "invalid numeric value for {field}"
                )))
            }
        }
        Value::String(text) => Ok(query.bind(text.clone())),
        Value::Array(_) | Value::Object(_) => Ok(query.bind(serde_json::to_string(value)?)),
    }
}
