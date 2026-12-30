//! Transactional persistence of partial global settings changes.

use axum::http::StatusCode;
use chrono::{NaiveDate, Utc};
use jellytrack_db::{Database, format_utc, list_json};
use serde_json::{Map, Value};

pub(crate) enum SettingFieldValue {
    Bool(bool),
    Int(i32),
    Text(String),
    StringList(Vec<String>),
    JsonText(String),
}

type SettingsError = (StatusCode, &'static str);

const SAVE_FAILED: SettingsError = (
    StatusCode::INTERNAL_SERVER_ERROR,
    "Impossible d'enregistrer les réglages.",
);
const READ_FAILED: SettingsError = (
    StatusCode::INTERNAL_SERVER_ERROR,
    "Impossible de lire les réglages.",
);
const ENSURE_ROW: &str =
    r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT DO NOTHING"#;

/// Wrapped period (start month, start day, end month, end day) and raw thresholds.
type StoredSettings = (i32, i32, i32, i32, Option<String>);

/// A partial settings change; absent parts keep their stored value.
#[derive(Default)]
pub(crate) struct SettingsUpdate {
    /// Validated columns to overwrite.
    pub columns: Vec<(String, SettingFieldValue)>,
    /// `resolutionThresholds` keys to merge.
    pub thresholds: Option<Map<String, Value>>,
    /// `resolutionThresholds.schedulerIntervals` keys to merge.
    pub scheduler_intervals: Option<Map<String, Value>>,
    /// `resolutionThresholds.ssoButtonLabel`.
    pub sso_button_label: Option<String>,
}

/// Merges `update` into the stored settings; nothing is written when a part is invalid
/// or when the stored thresholds cannot be read.
pub(crate) async fn apply_settings_update(
    db: &Database,
    update: SettingsUpdate,
) -> Result<(), SettingsError> {
    let now = Utc::now();
    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool.begin().await.map_err(|_| SAVE_FAILED)?;
            sqlx::query(ENSURE_ROW)
                .execute(&mut *tx)
                .await
                .map_err(|_| SAVE_FAILED)?;
            let stored: StoredSettings = sqlx::query_as(
                r#"SELECT "wrappedStartMonth","wrappedStartDay","wrappedEndMonth","wrappedEndDay","resolutionThresholds" FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| READ_FAILED)?;

            for (key, value) in resolve_columns(stored, update)? {
                let sql = format!(r#"UPDATE "GlobalSettings" SET "{key}"=? WHERE "id"='global'"#);
                let query = sqlx::query(sqlx::AssertSqlSafe(&*sql));
                let query = match value {
                    SettingFieldValue::Bool(v) => query.bind(v),
                    SettingFieldValue::Int(v) => query.bind(v),
                    SettingFieldValue::Text(v) | SettingFieldValue::JsonText(v) => query.bind(v),
                    SettingFieldValue::StringList(list) => {
                        query.bind(list_json(&list).map_err(|_| SAVE_FAILED)?)
                    }
                };
                query.execute(&mut *tx).await.map_err(|_| SAVE_FAILED)?;
            }

            sqlx::query(r#"UPDATE "GlobalSettings" SET "updatedAt"=? WHERE "id"='global'"#)
                .bind(format_utc(now))
                .execute(&mut *tx)
                .await
                .map_err(|_| SAVE_FAILED)?;
            tx.commit().await.map_err(|_| SAVE_FAILED)
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await.map_err(|_| SAVE_FAILED)?;
            sqlx::query(ENSURE_ROW)
                .execute(&mut *tx)
                .await
                .map_err(|_| SAVE_FAILED)?;
            // Locked: a concurrent change must not be lost between this read and the write.
            let stored: StoredSettings = sqlx::query_as(
                r#"SELECT "wrappedStartMonth","wrappedStartDay","wrappedEndMonth","wrappedEndDay","resolutionThresholds"::text FROM "GlobalSettings" WHERE "id"='global' FOR UPDATE"#,
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| READ_FAILED)?;

            for (key, value) in resolve_columns(stored, update)? {
                let parameter = if matches!(value, SettingFieldValue::JsonText(_)) {
                    "CAST($1 AS JSONB)"
                } else {
                    "$1"
                };
                let sql = format!(
                    r#"UPDATE "GlobalSettings" SET "{key}"={parameter} WHERE "id"='global'"#
                );
                let query = sqlx::query(sqlx::AssertSqlSafe(&*sql));
                let query = match value {
                    SettingFieldValue::Bool(v) => query.bind(v),
                    SettingFieldValue::Int(v) => query.bind(v),
                    SettingFieldValue::Text(v) | SettingFieldValue::JsonText(v) => query.bind(v),
                    SettingFieldValue::StringList(list) => query.bind(list),
                };
                query.execute(&mut *tx).await.map_err(|_| SAVE_FAILED)?;
            }

            sqlx::query(r#"UPDATE "GlobalSettings" SET "updatedAt"=$1 WHERE "id"='global'"#)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(|_| SAVE_FAILED)?;
            tx.commit().await.map_err(|_| SAVE_FAILED)
        }
    }
}

/// Checks `update` against the stored values and returns the columns to write.
fn resolve_columns(
    (start_month, start_day, end_month, end_day, raw_thresholds): StoredSettings,
    update: SettingsUpdate,
) -> Result<Vec<(String, SettingFieldValue)>, SettingsError> {
    let mut columns = update.columns;
    if columns.iter().any(|(key, _)| is_wrapped_date(key)) {
        let date_part = |name: &str, stored: i32| {
            columns
                .iter()
                .find_map(|(key, value)| match value {
                    SettingFieldValue::Int(v) if key == name => Some(*v),
                    _ => None,
                })
                .unwrap_or(stored)
        };
        let is_date = |month: i32, day: i32| {
            u32::try_from(month)
                .ok()
                .zip(u32::try_from(day).ok())
                .and_then(|(month, day)| NaiveDate::from_ymd_opt(2024, month, day))
                .is_some()
        };
        if !is_date(
            date_part("wrappedStartMonth", start_month),
            date_part("wrappedStartDay", start_day),
        ) || !is_date(
            date_part("wrappedEndMonth", end_month),
            date_part("wrappedEndDay", end_day),
        ) {
            return Err((StatusCode::BAD_REQUEST, "Date Wrapped invalide."));
        }
    }

    if update.thresholds.is_some()
        || update.scheduler_intervals.is_some()
        || update.sso_button_label.is_some()
    {
        let merged = merge_resolution_thresholds(
            raw_thresholds.as_deref(),
            update.thresholds,
            update.scheduler_intervals,
            update.sso_button_label,
        )?;
        columns.push((
            "resolutionThresholds".to_owned(),
            SettingFieldValue::JsonText(merged),
        ));
    }
    Ok(columns)
}

fn is_wrapped_date(key: &str) -> bool {
    matches!(
        key,
        "wrappedStartMonth" | "wrappedStartDay" | "wrappedEndMonth" | "wrappedEndDay"
    )
}

fn merge_resolution_thresholds(
    existing_raw: Option<&str>,
    thresholds: Option<Map<String, Value>>,
    scheduler_intervals: Option<Map<String, Value>>,
    sso_button_label: Option<String>,
) -> Result<String, SettingsError> {
    let mut merged: Map<String, Value> = match existing_raw {
        // Earlier versions may have stored a JSON `null`.
        Some(raw) if !raw.is_empty() => serde_json::from_str::<Option<_>>(raw)
            .map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Configuration existante invalide.",
                )
            })?
            .unwrap_or_default(),
        _ => Map::new(),
    };

    if let Some(label) = sso_button_label {
        merged.insert("ssoButtonLabel".to_owned(), Value::String(label));
    }
    merged.extend(thresholds.unwrap_or_default());
    if let Some(intervals) = scheduler_intervals {
        let mut current = merged
            .get("schedulerIntervals")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        current.extend(intervals);
        merged.insert("schedulerIntervals".to_owned(), Value::Object(current));
    }

    serde_json::to_string(&merged).map_err(|_| SAVE_FAILED)
}
