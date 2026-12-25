//! Global settings CRUD, plugin key rotation, and telemetry normalization.
//!
//! Mirrors Go's `internal/settings/settings.go`, `internal/settings/telemetry.go`,
//! and the transactional partial-update rules in `internal/api/settings_recovery.go`.

use std::collections::HashSet;

use chrono::{DateTime, Duration as ChronoDuration, NaiveDate, Utc};
use jellytrack_core::models::GlobalSettings;
use jellytrack_core::security::is_valid_discord_webhook;
use jellytrack_db::{Database, format_utc, list_json, list_text, parse_time};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::Row;
use url::Url;

use crate::error::{PluginError, PluginResult};
use crate::keys::{generate_plugin_key, primary_pepper_from_env};

/// Default rotation period for plugin API keys in days.
pub const DEFAULT_PLUGIN_KEY_ROTATION_DAYS: i32 = 90;

/// Default grace period for previous plugin API keys in hours.
pub const DEFAULT_PLUGIN_KEY_GRACE_HOURS: i32 = 24;

const ALLOWED_LOCALES: &[&str] = &[
    "fr", "en", "de", "es", "it", "nl", "pl", "pt-BR", "ru", "zh",
];

const ALLOWED_ALERT_CONDITIONS: &[&str] = &["ALL", "TRANSCODE_ONLY", "NEW_IP_ONLY"];

/// Returns the default `GlobalSettings` record matching Go's `GetGlobalSettings` fallback.
pub fn default_global_settings() -> GlobalSettings {
    GlobalSettings {
        id: "global".to_owned(),
        discord_webhook_url: None,
        discord_alert_condition: "ALL".to_owned(),
        discord_alerts_enabled: false,
        max_concurrent_transcodes: 0,
        excluded_libraries: Vec::new(),
        sync_cron_hour: 3,
        sync_cron_minute: 0,
        backup_cron_hour: 3,
        backup_cron_minute: 30,
        default_locale: "en".to_owned(),
        time_format: "24h".to_owned(),
        wrapped_visible: true,
        wrapped_period_enabled: true,
        wrapped_start_month: 12,
        wrapped_start_day: 1,
        wrapped_end_month: 1,
        wrapped_end_day: 31,
        plugin_api_key: None,
        plugin_previous_api_key: None,
        plugin_previous_api_key_expires_at: None,
        plugin_key_created_at: None,
        plugin_key_expires_at: None,
        plugin_key_rotation_days: DEFAULT_PLUGIN_KEY_ROTATION_DAYS,
        plugin_auto_rotate_enabled: false,
        plugin_key_rotation_grace_hours: DEFAULT_PLUGIN_KEY_GRACE_HOURS,
        plugin_last_seen: None,
        plugin_version: None,
        plugin_server_name: None,
        plugin_telemetry_settings: None,
        auth_remember_thirty_days_enabled: true,
        auth_sessions_revoked_at: None,
        resolution_thresholds: None,
        sso_settings: None,
        updated_at: Utc::now(),
    }
}

/// Partial update payload for [`update_global_settings`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSettingsUpdate {
    /// Optional Discord webhook URL (`Some("")` clears it).
    pub discord_webhook_url: Option<String>,
    /// Discord alert condition (`"ALL"`, `"TRANSCODE_ONLY"`, `"NEW_IP_ONLY"`).
    pub discord_alert_condition: Option<String>,
    /// Enable/disable Discord alerts.
    pub discord_alerts_enabled: Option<bool>,
    /// Maximum concurrent transcodes alert threshold (`0..=1_000_000`).
    pub max_concurrent_transcodes: Option<i32>,
    /// Excluded libraries list.
    pub excluded_libraries: Option<Vec<String>>,
    /// Sync cron hour (`0..=23`).
    pub sync_cron_hour: Option<i32>,
    /// Sync cron minute (`0..=59`).
    pub sync_cron_minute: Option<i32>,
    /// Backup cron hour (`0..=23`).
    pub backup_cron_hour: Option<i32>,
    /// Backup cron minute (`0..=59`).
    pub backup_cron_minute: Option<i32>,
    /// UI default locale.
    pub default_locale: Option<String>,
    /// Preferred time format (`"12h"` or `"24h"`).
    pub time_format: Option<String>,
    /// Whether Wrapped is visible.
    pub wrapped_visible: Option<bool>,
    /// Whether Wrapped visibility is restricted to a calendar window.
    pub wrapped_period_enabled: Option<bool>,
    /// Wrapped start month (`1..=12`).
    pub wrapped_start_month: Option<i32>,
    /// Wrapped start day (`1..=31`).
    pub wrapped_start_day: Option<i32>,
    /// Wrapped end month (`1..=12`).
    pub wrapped_end_month: Option<i32>,
    /// Wrapped end day (`1..=31`).
    pub wrapped_end_day: Option<i32>,
    /// Whether 30-day "remember me" sessions are enabled.
    pub auth_remember_thirty_days_enabled: Option<bool>,
    /// Plugin key rotation period in days (`1..=3650`).
    pub plugin_key_rotation_days: Option<i32>,
    /// Automatic plugin key rotation toggle.
    pub plugin_auto_rotate_enabled: Option<bool>,
    /// Grace window in hours for the previous plugin key (`0..=720`).
    pub plugin_key_rotation_grace_hours: Option<i32>,
    /// Partial merge into `resolutionThresholds` JSON object.
    pub resolution_thresholds: Option<Map<String, Value>>,
    /// Partial merge into `resolutionThresholds.schedulerIntervals` (including `logRetentionDays`).
    pub scheduler_intervals: Option<Map<String, Value>>,
    /// Optional SSO login button label stored inside `resolutionThresholds.ssoButtonLabel`.
    pub sso_button_label: Option<String>,
    /// Normalized plugin telemetry configuration object.
    pub plugin_telemetry_settings: Option<Map<String, Value>>,
    /// Serialized SSO settings JSON object.
    pub sso_settings: Option<String>,
}

/// Retrieves the singleton `GlobalSettings` row, inserting defaults if absent.
#[allow(clippy::too_many_lines)]
pub async fn get_global_settings(db: &Database) -> PluginResult<GlobalSettings> {
    let excluded_expr = list_text(db.driver(), r#""excludedLibraries""#);

    match db {
        Database::Sqlite(pool) => {
            let query = format!(
                r#"SELECT "id", "discordWebhookUrl", "discordAlertCondition", "discordAlertsEnabled",
                          "maxConcurrentTranscodes", {excluded_expr} AS "excludedLibraries",
                          "syncCronHour", "syncCronMinute", "backupCronHour", "backupCronMinute",
                          "defaultLocale", "timeFormat", "wrappedVisible", "wrappedPeriodEnabled",
                          "wrappedStartMonth", "wrappedStartDay", "wrappedEndMonth", "wrappedEndDay",
                          "pluginApiKey", "pluginPreviousApiKey", "pluginPreviousApiKeyExpiresAt",
                          "pluginKeyCreatedAt", "pluginKeyExpiresAt", "pluginKeyRotationDays",
                          "pluginAutoRotateEnabled", "pluginKeyRotationGraceHours", "pluginLastSeen",
                          "pluginVersion", "pluginServerName", "pluginTelemetrySettings",
                          "authRememberThirtyDaysEnabled", "authSessionsRevokedAt",
                          "resolutionThresholds", "ssoSettings", "updatedAt"
                   FROM "GlobalSettings"
                   WHERE "id" = 'global'"#
            );
            let maybe_row = sqlx::query(&query).fetch_optional(pool).await?;
            let Some(row) = maybe_row else {
                let _ = sqlx::query(
                    r#"INSERT INTO "GlobalSettings" ("id") VALUES ('global') ON CONFLICT DO NOTHING"#,
                )
                .execute(pool)
                .await;
                return Ok(default_global_settings());
            };
            decode_sqlite_global_settings(&row)
        }
        Database::Postgres(pool) => {
            let query = format!(
                r#"SELECT "id", "discordWebhookUrl", "discordAlertCondition", "discordAlertsEnabled",
                          "maxConcurrentTranscodes", {excluded_expr} AS "excludedLibraries",
                          "syncCronHour", "syncCronMinute", "backupCronHour", "backupCronMinute",
                          "defaultLocale", "timeFormat", "wrappedVisible", "wrappedPeriodEnabled",
                          "wrappedStartMonth", "wrappedStartDay", "wrappedEndMonth", "wrappedEndDay",
                          "pluginApiKey", "pluginPreviousApiKey", "pluginPreviousApiKeyExpiresAt"::text,
                          "pluginKeyCreatedAt"::text, "pluginKeyExpiresAt"::text, "pluginKeyRotationDays",
                          "pluginAutoRotateEnabled", "pluginKeyRotationGraceHours", "pluginLastSeen"::text,
                          "pluginVersion", "pluginServerName", "pluginTelemetrySettings"::text,
                          "authRememberThirtyDaysEnabled", "authSessionsRevokedAt"::text,
                          "resolutionThresholds"::text, "ssoSettings"::text, "updatedAt"::text
                   FROM "GlobalSettings"
                   WHERE "id" = 'global'"#
            );
            let maybe_row = sqlx::query(&query).fetch_optional(pool).await?;
            let Some(row) = maybe_row else {
                let _ = sqlx::query(
                    r#"INSERT INTO "GlobalSettings" ("id") VALUES ('global') ON CONFLICT DO NOTHING"#,
                )
                .execute(pool)
                .await;
                return Ok(default_global_settings());
            };
            decode_postgres_global_settings(&row)
        }
    }
}

fn decode_sqlite_global_settings(row: &sqlx::sqlite::SqliteRow) -> PluginResult<GlobalSettings> {
    let excluded_raw: String = row.try_get("excludedLibraries")?;
    let updated_raw: String = row.try_get("updatedAt")?;
    Ok(GlobalSettings {
        id: row.try_get("id")?,
        discord_webhook_url: row.try_get("discordWebhookUrl")?,
        discord_alert_condition: row.try_get("discordAlertCondition")?,
        discord_alerts_enabled: row.try_get("discordAlertsEnabled")?,
        max_concurrent_transcodes: row.try_get("maxConcurrentTranscodes")?,
        excluded_libraries: parse_string_list(&excluded_raw),
        sync_cron_hour: row.try_get("syncCronHour")?,
        sync_cron_minute: row.try_get("syncCronMinute")?,
        backup_cron_hour: row.try_get("backupCronHour")?,
        backup_cron_minute: row.try_get("backupCronMinute")?,
        default_locale: row.try_get("defaultLocale")?,
        time_format: row.try_get("timeFormat")?,
        wrapped_visible: row.try_get("wrappedVisible")?,
        wrapped_period_enabled: row.try_get("wrappedPeriodEnabled")?,
        wrapped_start_month: row.try_get("wrappedStartMonth")?,
        wrapped_start_day: row.try_get("wrappedStartDay")?,
        wrapped_end_month: row.try_get("wrappedEndMonth")?,
        wrapped_end_day: row.try_get("wrappedEndDay")?,
        plugin_api_key: row.try_get("pluginApiKey")?,
        plugin_previous_api_key: row.try_get("pluginPreviousApiKey")?,
        plugin_previous_api_key_expires_at: parse_optional_time(
            row.try_get::<Option<String>, _>("pluginPreviousApiKeyExpiresAt")?,
        ),
        plugin_key_created_at: parse_optional_time(
            row.try_get::<Option<String>, _>("pluginKeyCreatedAt")?,
        ),
        plugin_key_expires_at: parse_optional_time(
            row.try_get::<Option<String>, _>("pluginKeyExpiresAt")?,
        ),
        plugin_key_rotation_days: row.try_get("pluginKeyRotationDays")?,
        plugin_auto_rotate_enabled: row.try_get("pluginAutoRotateEnabled")?,
        plugin_key_rotation_grace_hours: row.try_get("pluginKeyRotationGraceHours")?,
        plugin_last_seen: parse_optional_time(row.try_get::<Option<String>, _>("pluginLastSeen")?),
        plugin_version: row.try_get("pluginVersion")?,
        plugin_server_name: row.try_get("pluginServerName")?,
        plugin_telemetry_settings: row.try_get("pluginTelemetrySettings")?,
        auth_remember_thirty_days_enabled: row.try_get("authRememberThirtyDaysEnabled")?,
        auth_sessions_revoked_at: parse_optional_time(
            row.try_get::<Option<String>, _>("authSessionsRevokedAt")?,
        ),
        resolution_thresholds: row.try_get("resolutionThresholds")?,
        sso_settings: row.try_get("ssoSettings")?,
        updated_at: parse_time(&updated_raw).unwrap_or_else(|_| Utc::now()),
    })
}

fn decode_postgres_global_settings(row: &sqlx::postgres::PgRow) -> PluginResult<GlobalSettings> {
    let excluded_raw: String = row.try_get("excludedLibraries")?;
    let updated_raw: String = row.try_get("updatedAt")?;
    Ok(GlobalSettings {
        id: row.try_get("id")?,
        discord_webhook_url: row.try_get("discordWebhookUrl")?,
        discord_alert_condition: row.try_get("discordAlertCondition")?,
        discord_alerts_enabled: row.try_get("discordAlertsEnabled")?,
        max_concurrent_transcodes: row.try_get("maxConcurrentTranscodes")?,
        excluded_libraries: parse_string_list(&excluded_raw),
        sync_cron_hour: row.try_get("syncCronHour")?,
        sync_cron_minute: row.try_get("syncCronMinute")?,
        backup_cron_hour: row.try_get("backupCronHour")?,
        backup_cron_minute: row.try_get("backupCronMinute")?,
        default_locale: row.try_get("defaultLocale")?,
        time_format: row.try_get("timeFormat")?,
        wrapped_visible: row.try_get("wrappedVisible")?,
        wrapped_period_enabled: row.try_get("wrappedPeriodEnabled")?,
        wrapped_start_month: row.try_get("wrappedStartMonth")?,
        wrapped_start_day: row.try_get("wrappedStartDay")?,
        wrapped_end_month: row.try_get("wrappedEndMonth")?,
        wrapped_end_day: row.try_get("wrappedEndDay")?,
        plugin_api_key: row.try_get("pluginApiKey")?,
        plugin_previous_api_key: row.try_get("pluginPreviousApiKey")?,
        plugin_previous_api_key_expires_at: parse_optional_time(
            row.try_get::<Option<String>, _>("pluginPreviousApiKeyExpiresAt")?,
        ),
        plugin_key_created_at: parse_optional_time(
            row.try_get::<Option<String>, _>("pluginKeyCreatedAt")?,
        ),
        plugin_key_expires_at: parse_optional_time(
            row.try_get::<Option<String>, _>("pluginKeyExpiresAt")?,
        ),
        plugin_key_rotation_days: row.try_get("pluginKeyRotationDays")?,
        plugin_auto_rotate_enabled: row.try_get("pluginAutoRotateEnabled")?,
        plugin_key_rotation_grace_hours: row.try_get("pluginKeyRotationGraceHours")?,
        plugin_last_seen: parse_optional_time(row.try_get::<Option<String>, _>("pluginLastSeen")?),
        plugin_version: row.try_get("pluginVersion")?,
        plugin_server_name: row.try_get("pluginServerName")?,
        plugin_telemetry_settings: row.try_get("pluginTelemetrySettings")?,
        auth_remember_thirty_days_enabled: row.try_get("authRememberThirtyDaysEnabled")?,
        auth_sessions_revoked_at: parse_optional_time(
            row.try_get::<Option<String>, _>("authSessionsRevokedAt")?,
        ),
        resolution_thresholds: row.try_get("resolutionThresholds")?,
        sso_settings: row.try_get("ssoSettings")?,
        updated_at: parse_time(&updated_raw).unwrap_or_else(|_| Utc::now()),
    })
}

fn parse_optional_time(raw: Option<String>) -> Option<DateTime<Utc>> {
    raw.and_then(|text| parse_time(text.trim()).ok())
}

/// Validates and applies a partial transactional update to `GlobalSettings`,
/// returning the updated record.
#[allow(clippy::too_many_lines)]
pub async fn update_global_settings(
    db: &Database,
    update: &GlobalSettingsUpdate,
) -> PluginResult<GlobalSettings> {
    validate_settings_update(update)?;

    let mut current = get_global_settings(db).await?;

    if let Some(ref url) = update.discord_webhook_url {
        let trimmed = url.trim();
        current.discord_webhook_url = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        };
    }
    if let Some(ref cond) = update.discord_alert_condition {
        current.discord_alert_condition = cond.trim().to_owned();
    }
    if let Some(enabled) = update.discord_alerts_enabled {
        current.discord_alerts_enabled = enabled;
    }
    if let Some(v) = update.max_concurrent_transcodes {
        current.max_concurrent_transcodes = v;
    }
    if let Some(ref libs) = update.excluded_libraries {
        current.excluded_libraries = clean_unique_strings(libs);
    }
    if let Some(v) = update.sync_cron_hour {
        current.sync_cron_hour = v;
    }
    if let Some(v) = update.sync_cron_minute {
        current.sync_cron_minute = v;
    }
    if let Some(v) = update.backup_cron_hour {
        current.backup_cron_hour = v;
    }
    if let Some(v) = update.backup_cron_minute {
        current.backup_cron_minute = v;
    }
    if let Some(ref locale) = update.default_locale {
        current.default_locale = locale.trim().to_owned();
    }
    if let Some(ref fmt) = update.time_format {
        current.time_format = fmt.trim().to_owned();
    }
    if let Some(v) = update.wrapped_visible {
        current.wrapped_visible = v;
    }
    if let Some(v) = update.wrapped_period_enabled {
        current.wrapped_period_enabled = v;
    }
    if let Some(v) = update.wrapped_start_month {
        current.wrapped_start_month = v;
    }
    if let Some(v) = update.wrapped_start_day {
        current.wrapped_start_day = v;
    }
    if let Some(v) = update.wrapped_end_month {
        current.wrapped_end_month = v;
    }
    if let Some(v) = update.wrapped_end_day {
        current.wrapped_end_day = v;
    }

    let wrapped_date_changed = update.wrapped_start_month.is_some()
        || update.wrapped_start_day.is_some()
        || update.wrapped_end_month.is_some()
        || update.wrapped_end_day.is_some();
    if wrapped_date_changed {
        let start_ok = u32::try_from(current.wrapped_start_month)
            .ok()
            .zip(u32::try_from(current.wrapped_start_day).ok())
            .and_then(|(m, d)| NaiveDate::from_ymd_opt(2024, m, d))
            .is_some();
        let end_ok = u32::try_from(current.wrapped_end_month)
            .ok()
            .zip(u32::try_from(current.wrapped_end_day).ok())
            .and_then(|(m, d)| NaiveDate::from_ymd_opt(2024, m, d))
            .is_some();
        if !start_ok || !end_ok {
            return Err(PluginError::Validation("Invalid Wrapped date.".to_owned()));
        }
    }

    if let Some(v) = update.auth_remember_thirty_days_enabled {
        current.auth_remember_thirty_days_enabled = v;
    }
    if let Some(v) = update.plugin_key_rotation_days {
        current.plugin_key_rotation_days = v;
    }
    if let Some(v) = update.plugin_auto_rotate_enabled {
        current.plugin_auto_rotate_enabled = v;
    }
    if let Some(v) = update.plugin_key_rotation_grace_hours {
        current.plugin_key_rotation_grace_hours = v;
    }

    if update.resolution_thresholds.is_some()
        || update.scheduler_intervals.is_some()
        || update.sso_button_label.is_some()
    {
        let mut merged: Map<String, Value> = match current.resolution_thresholds.as_deref() {
            Some(raw) if !raw.trim().is_empty() => serde_json::from_str(raw).map_err(|_| {
                PluginError::Validation("Existing resolutionThresholds JSON is invalid.".to_owned())
            })?,
            _ => Map::new(),
        };
        if let Some(ref label) = update.sso_button_label {
            merged.insert(
                "ssoButtonLabel".to_owned(),
                Value::String(label.trim().to_owned()),
            );
        }
        if let Some(ref obj) = update.resolution_thresholds {
            for (k, v) in obj {
                merged.insert(k.clone(), v.clone());
            }
        }
        if let Some(ref intervals) = update.scheduler_intervals {
            let mut existing = merged
                .get("schedulerIntervals")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            for (k, v) in intervals {
                existing.insert(k.clone(), v.clone());
            }
            merged.insert("schedulerIntervals".to_owned(), Value::Object(existing));
        }
        current.resolution_thresholds = Some(serde_json::to_string(&merged)?);
    }

    if let Some(ref telemetry) = update.plugin_telemetry_settings {
        let normalized = normalize_telemetry(Some(telemetry));
        current.plugin_telemetry_settings = Some(serde_json::to_string(&normalized)?);
    }

    if let Some(ref sso) = update.sso_settings {
        current.sso_settings = if sso.trim().is_empty() {
            None
        } else {
            Some(sso.clone())
        };
    }

    let now = Utc::now();
    current.updated_at = now;

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"INSERT INTO "GlobalSettings" ("id") VALUES ('global') ON CONFLICT DO NOTHING"#,
            )
            .execute(&mut *tx)
            .await?;
            let excluded_json = list_json(&current.excluded_libraries)?;
            sqlx::query(
                r#"UPDATE "GlobalSettings"
                   SET "discordWebhookUrl" = ?,
                       "discordAlertCondition" = ?,
                       "discordAlertsEnabled" = ?,
                       "maxConcurrentTranscodes" = ?,
                       "excludedLibraries" = ?,
                       "syncCronHour" = ?,
                       "syncCronMinute" = ?,
                       "backupCronHour" = ?,
                       "backupCronMinute" = ?,
                       "defaultLocale" = ?,
                       "timeFormat" = ?,
                       "wrappedVisible" = ?,
                       "wrappedPeriodEnabled" = ?,
                       "wrappedStartMonth" = ?,
                       "wrappedStartDay" = ?,
                       "wrappedEndMonth" = ?,
                       "wrappedEndDay" = ?,
                       "pluginKeyRotationDays" = ?,
                       "pluginAutoRotateEnabled" = ?,
                       "pluginKeyRotationGraceHours" = ?,
                       "pluginTelemetrySettings" = ?,
                       "authRememberThirtyDaysEnabled" = ?,
                       "resolutionThresholds" = ?,
                       "ssoSettings" = ?,
                       "updatedAt" = ?
                   WHERE "id" = 'global'"#,
            )
            .bind(current.discord_webhook_url.as_deref())
            .bind(&current.discord_alert_condition)
            .bind(current.discord_alerts_enabled)
            .bind(current.max_concurrent_transcodes)
            .bind(&excluded_json)
            .bind(current.sync_cron_hour)
            .bind(current.sync_cron_minute)
            .bind(current.backup_cron_hour)
            .bind(current.backup_cron_minute)
            .bind(&current.default_locale)
            .bind(&current.time_format)
            .bind(current.wrapped_visible)
            .bind(current.wrapped_period_enabled)
            .bind(current.wrapped_start_month)
            .bind(current.wrapped_start_day)
            .bind(current.wrapped_end_month)
            .bind(current.wrapped_end_day)
            .bind(current.plugin_key_rotation_days)
            .bind(current.plugin_auto_rotate_enabled)
            .bind(current.plugin_key_rotation_grace_hours)
            .bind(current.plugin_telemetry_settings.as_deref())
            .bind(current.auth_remember_thirty_days_enabled)
            .bind(current.resolution_thresholds.as_deref())
            .bind(current.sso_settings.as_deref())
            .bind(format_utc(now))
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"INSERT INTO "GlobalSettings" ("id") VALUES ('global') ON CONFLICT DO NOTHING"#,
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                r#"UPDATE "GlobalSettings"
                   SET "discordWebhookUrl" = $1,
                       "discordAlertCondition" = $2,
                       "discordAlertsEnabled" = $3,
                       "maxConcurrentTranscodes" = $4,
                       "excludedLibraries" = $5,
                       "syncCronHour" = $6,
                       "syncCronMinute" = $7,
                       "backupCronHour" = $8,
                       "backupCronMinute" = $9,
                       "defaultLocale" = $10,
                       "timeFormat" = $11,
                       "wrappedVisible" = $12,
                       "wrappedPeriodEnabled" = $13,
                       "wrappedStartMonth" = $14,
                       "wrappedStartDay" = $15,
                       "wrappedEndMonth" = $16,
                       "wrappedEndDay" = $17,
                       "pluginKeyRotationDays" = $18,
                       "pluginAutoRotateEnabled" = $19,
                       "pluginKeyRotationGraceHours" = $20,
                       "pluginTelemetrySettings" = CAST($21 AS JSONB),
                       "authRememberThirtyDaysEnabled" = $22,
                       "resolutionThresholds" = CAST($23 AS JSONB),
                       "ssoSettings" = CAST($24 AS JSONB),
                       "updatedAt" = $25
                   WHERE "id" = 'global'"#,
            )
            .bind(current.discord_webhook_url.as_deref())
            .bind(&current.discord_alert_condition)
            .bind(current.discord_alerts_enabled)
            .bind(current.max_concurrent_transcodes)
            .bind(&current.excluded_libraries)
            .bind(current.sync_cron_hour)
            .bind(current.sync_cron_minute)
            .bind(current.backup_cron_hour)
            .bind(current.backup_cron_minute)
            .bind(&current.default_locale)
            .bind(&current.time_format)
            .bind(current.wrapped_visible)
            .bind(current.wrapped_period_enabled)
            .bind(current.wrapped_start_month)
            .bind(current.wrapped_start_day)
            .bind(current.wrapped_end_month)
            .bind(current.wrapped_end_day)
            .bind(current.plugin_key_rotation_days)
            .bind(current.plugin_auto_rotate_enabled)
            .bind(current.plugin_key_rotation_grace_hours)
            .bind(current.plugin_telemetry_settings.as_deref())
            .bind(current.auth_remember_thirty_days_enabled)
            .bind(current.resolution_thresholds.as_deref())
            .bind(current.sso_settings.as_deref())
            .bind(now)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
    }

    Ok(current)
}

fn validate_settings_update(update: &GlobalSettingsUpdate) -> PluginResult<()> {
    if let Some(ref raw_url) = update.discord_webhook_url {
        let trimmed = raw_url.trim();
        if !trimmed.is_empty() {
            let valid = is_valid_discord_webhook(trimmed)
                && Url::parse(trimmed).is_ok_and(|u| {
                    u.username().is_empty()
                        && u.password().is_none()
                        && u.port().is_none()
                        && u.path().trim_matches('/').split('/').count() >= 4
                });
            if !valid {
                return Err(PluginError::Validation(
                    "discordWebhookUrl: invalid Discord webhook URL.".to_owned(),
                ));
            }
        }
    }
    if let Some(ref cond) = update.discord_alert_condition
        && !ALLOWED_ALERT_CONDITIONS.contains(&cond.trim())
    {
        return Err(PluginError::Validation(
            "discordAlertCondition: invalid value.".to_owned(),
        ));
    }
    if let Some(ref locale) = update.default_locale
        && !ALLOWED_LOCALES.contains(&locale.trim())
    {
        return Err(PluginError::Validation(
            "defaultLocale: invalid locale.".to_owned(),
        ));
    }
    if let Some(ref fmt) = update.time_format
        && !matches!(fmt.trim(), "12h" | "24h")
    {
        return Err(PluginError::Validation(
            "timeFormat: must be '12h' or '24h'.".to_owned(),
        ));
    }
    check_range(
        "maxConcurrentTranscodes",
        update.max_concurrent_transcodes,
        0,
        1_000_000,
    )?;
    check_range("syncCronHour", update.sync_cron_hour, 0, 23)?;
    check_range("syncCronMinute", update.sync_cron_minute, 0, 59)?;
    check_range("backupCronHour", update.backup_cron_hour, 0, 23)?;
    check_range("backupCronMinute", update.backup_cron_minute, 0, 59)?;
    check_range("wrappedStartMonth", update.wrapped_start_month, 1, 12)?;
    check_range("wrappedEndMonth", update.wrapped_end_month, 1, 12)?;
    check_range("wrappedStartDay", update.wrapped_start_day, 1, 31)?;
    check_range("wrappedEndDay", update.wrapped_end_day, 1, 31)?;
    check_range(
        "pluginKeyRotationDays",
        update.plugin_key_rotation_days,
        1,
        3650,
    )?;
    check_range(
        "pluginKeyRotationGraceHours",
        update.plugin_key_rotation_grace_hours,
        0,
        720,
    )?;

    if let Some(ref label) = update.sso_button_label
        && label.trim().chars().count() > 80
    {
        return Err(PluginError::Validation(
            "ssoButtonLabel: maximum 80 characters.".to_owned(),
        ));
    }
    if let Some(ref intervals) = update.scheduler_intervals {
        validate_scheduler_intervals(intervals)?;
    }

    Ok(())
}

fn check_range(name: &str, value: Option<i32>, min: i32, max: i32) -> PluginResult<()> {
    if let Some(v) = value
        && (v < min || v > max)
    {
        return Err(PluginError::Validation(format!(
            "{name}: value must be between {min} and {max}."
        )));
    }
    Ok(())
}

/// Validates scheduler & retention intervals (`recentSyncEveryHours`, `fullSyncEveryHours`,
/// `backupEveryHours`, `integrityCheckEveryHours`, `logRetentionDays`).
pub fn validate_scheduler_intervals(intervals: &Map<String, Value>) -> PluginResult<()> {
    for (key, value) in intervals {
        let bounds = match key.as_str() {
            "recentSyncEveryHours" | "backupEveryHours" | "integrityCheckEveryHours" => (1, 168),
            "fullSyncEveryHours" => (24, 168),
            "logRetentionDays" => (0, 365),
            _ => {
                return Err(PluginError::Validation(format!(
                    "Invalid scheduler interval: {key}"
                )));
            }
        };
        let Some(n) = value.as_i64() else {
            return Err(PluginError::Validation(format!(
                "Invalid scheduler interval: {key}"
            )));
        };
        if n < bounds.0 || n > bounds.1 || (key == "fullSyncEveryHours" && n % 24 != 0) {
            return Err(PluginError::Validation(format!(
                "Invalid scheduler interval: {key}"
            )));
        }
    }
    Ok(())
}

/// Rotates the global plugin API key using the environment pepper, archiving the
/// previous key for the configured grace period.
pub async fn rotate_global_plugin_key(db: &Database) -> PluginResult<String> {
    let pepper = primary_pepper_from_env();
    rotate_global_plugin_key_with_pepper(db, &pepper).await
}

/// Rotates the global plugin API key using an explicit `pepper`, returning the new raw key.
pub async fn rotate_global_plugin_key_with_pepper(
    db: &Database,
    pepper: &str,
) -> PluginResult<String> {
    let (raw_key, hashed_key) = generate_plugin_key(pepper)?;
    let current = get_global_settings(db)
        .await
        .unwrap_or_else(|_| default_global_settings());
    let now = Utc::now();
    let grace_hours = i64::from(if current.plugin_key_rotation_grace_hours <= 0 {
        DEFAULT_PLUGIN_KEY_GRACE_HOURS
    } else {
        current.plugin_key_rotation_grace_hours
    });
    let rotation_days = i64::from(if current.plugin_key_rotation_days <= 0 {
        DEFAULT_PLUGIN_KEY_ROTATION_DAYS
    } else {
        current.plugin_key_rotation_days
    });
    let grace_expiry = now + ChronoDuration::hours(grace_hours);
    let key_expiry = now + ChronoDuration::days(rotation_days);

    match db {
        Database::Sqlite(pool) => {
            sqlx::query(
                r#"INSERT INTO "GlobalSettings" ("id") VALUES ('global') ON CONFLICT DO NOTHING"#,
            )
            .execute(pool)
            .await?;
            sqlx::query(
                r#"UPDATE "GlobalSettings"
                   SET "pluginPreviousApiKey" = "pluginApiKey",
                       "pluginPreviousApiKeyExpiresAt" = ?,
                       "pluginApiKey" = ?,
                       "pluginKeyCreatedAt" = ?,
                       "pluginKeyExpiresAt" = ?,
                       "updatedAt" = ?
                   WHERE "id" = 'global'"#,
            )
            .bind(format_utc(grace_expiry))
            .bind(&hashed_key)
            .bind(format_utc(now))
            .bind(format_utc(key_expiry))
            .bind(format_utc(now))
            .execute(pool)
            .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(
                r#"INSERT INTO "GlobalSettings" ("id") VALUES ('global') ON CONFLICT DO NOTHING"#,
            )
            .execute(pool)
            .await?;
            sqlx::query(
                r#"UPDATE "GlobalSettings"
                   SET "pluginPreviousApiKey" = "pluginApiKey",
                       "pluginPreviousApiKeyExpiresAt" = $1,
                       "pluginApiKey" = $2,
                       "pluginKeyCreatedAt" = $3,
                       "pluginKeyExpiresAt" = $4,
                       "updatedAt" = $5
                   WHERE "id" = 'global'"#,
            )
            .bind(grace_expiry)
            .bind(&hashed_key)
            .bind(now)
            .bind(key_expiry)
            .bind(now)
            .execute(pool)
            .await?;
        }
    }

    Ok(raw_key)
}

/// Revokes both active and previous plugin API keys immediately.
pub async fn revoke_global_plugin_key(db: &Database) -> PluginResult<()> {
    let now = Utc::now();
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(
                r#"UPDATE "GlobalSettings"
                   SET "pluginApiKey" = NULL,
                       "pluginPreviousApiKey" = NULL,
                       "pluginPreviousApiKeyExpiresAt" = NULL,
                       "pluginKeyCreatedAt" = NULL,
                       "pluginKeyExpiresAt" = NULL,
                       "updatedAt" = ?
                   WHERE "id" = 'global'"#,
            )
            .bind(format_utc(now))
            .execute(pool)
            .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(
                r#"UPDATE "GlobalSettings"
                   SET "pluginApiKey" = NULL,
                       "pluginPreviousApiKey" = NULL,
                       "pluginPreviousApiKeyExpiresAt" = NULL,
                       "pluginKeyCreatedAt" = NULL,
                       "pluginKeyExpiresAt" = NULL,
                       "updatedAt" = $1
                   WHERE "id" = 'global'"#,
            )
            .bind(now)
            .execute(pool)
            .await?;
        }
    }
    Ok(())
}

/// Normalizes plugin telemetry settings with exact Go `settings.NormalizeTelemetry` defaults and clamps.
#[allow(clippy::cast_possible_truncation)]
pub fn normalize_telemetry(source: Option<&Map<String, Value>>) -> Map<String, Value> {
    let mut result = Map::new();
    result.insert(
        "precisionProfile".to_owned(),
        Value::String("very_precise".to_owned()),
    );
    result.insert("playingIntervalSeconds".to_owned(), Value::from(5));
    result.insert("pausedIntervalSeconds".to_owned(), Value::from(30));
    result.insert("staleSessionTimeoutSeconds".to_owned(), Value::from(90));
    result.insert("mergeWindowSeconds".to_owned(), Value::from(1800));
    result.insert("seekThresholdSeconds".to_owned(), Value::from(20));
    result.insert("trackPauseResume".to_owned(), Value::Bool(true));
    result.insert("trackSeek".to_owned(), Value::Bool(true));
    result.insert("trackAudioSubtitleChanges".to_owned(), Value::Bool(true));
    result.insert("trackSessionEnded".to_owned(), Value::Bool(true));
    result.insert("retryQueueSize".to_owned(), Value::from(500));
    result.insert("retryFlushBatchSize".to_owned(), Value::from(50));

    let Some(src) = source else {
        return result;
    };

    let limits: [(&str, i64, i64); 7] = [
        ("playingIntervalSeconds", 1, 3600),
        ("pausedIntervalSeconds", 5, 3600),
        ("staleSessionTimeoutSeconds", 30, 86_400),
        ("mergeWindowSeconds", 0, 86_400),
        ("seekThresholdSeconds", 5, 300),
        ("retryQueueSize", 10, 5000),
        ("retryFlushBatchSize", 1, 500),
    ];

    for (key, min, max) in limits {
        if let Some(num) = src.get(key).and_then(Value::as_f64)
            && num.is_finite()
        {
            let rounded = num.round() as i64;
            result.insert(key.to_owned(), Value::from(rounded.clamp(min, max)));
        }
    }

    for key in [
        "trackPauseResume",
        "trackSeek",
        "trackAudioSubtitleChanges",
        "trackSessionEnded",
    ] {
        if let Some(b) = src.get(key).and_then(Value::as_bool) {
            result.insert(key.to_owned(), Value::Bool(b));
        }
    }

    if let Some(profile) = src.get("precisionProfile").and_then(Value::as_str)
        && matches!(profile, "balanced" | "minimal")
    {
        result.insert(
            "precisionProfile".to_owned(),
            Value::String(profile.to_owned()),
        );
    }

    result
}

/// Parses a JSON-encoded string list column (`[]`), returning an empty `Vec` on failure.
pub fn parse_string_list(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

fn clean_unique_strings(values: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(values.len());
    for item in values {
        let trimmed = item.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use jellytrack_db::TestDatabase;
    use serde_json::json;

    use super::*;
    use crate::keys::verify_hash;

    #[tokio::test]
    async fn global_settings_defaults_and_crud_work() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        let initial = get_global_settings(test_db.db()).await.unwrap();
        assert_eq!(initial.default_locale, "en");
        assert_eq!(initial.discord_alert_condition, "ALL");
        assert_eq!(initial.plugin_key_rotation_days, 90);
        assert_eq!(initial.excluded_libraries, Vec::<String>::new());

        let mut intervals = Map::new();
        intervals.insert("logRetentionDays".to_owned(), Value::from(14));
        intervals.insert("fullSyncEveryHours".to_owned(), Value::from(48));

        let mut telemetry = Map::new();
        telemetry.insert("mergeWindowSeconds".to_owned(), Value::from(0));
        telemetry.insert("precisionProfile".to_owned(), Value::from("balanced"));

        let updated = update_global_settings(
            test_db.db(),
            &GlobalSettingsUpdate {
                default_locale: Some("fr".to_owned()),
                discord_alerts_enabled: Some(true),
                discord_webhook_url: Some(
                    "https://discord.com/api/webhooks/123456789/abcdef".to_owned(),
                ),
                discord_alert_condition: Some("TRANSCODE_ONLY".to_owned()),
                excluded_libraries: Some(vec![
                    "Private".to_owned(),
                    "Private".to_owned(),
                    "  ".to_owned(),
                ]),
                scheduler_intervals: Some(intervals),
                plugin_telemetry_settings: Some(telemetry),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert_eq!(updated.default_locale, "fr");
        assert!(updated.discord_alerts_enabled);
        assert_eq!(updated.excluded_libraries, vec!["Private"]);

        let reloaded = get_global_settings(test_db.db()).await.unwrap();
        assert_eq!(reloaded.default_locale, "fr");
        assert_eq!(reloaded.excluded_libraries, vec!["Private"]);
        assert!(reloaded.resolution_thresholds.unwrap().contains("14"));
        assert!(
            reloaded
                .plugin_telemetry_settings
                .unwrap()
                .contains("\"balanced\"")
        );
    }

    #[tokio::test]
    async fn rotate_and_revoke_plugin_key_archives_previous_hash() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        let first = rotate_global_plugin_key_with_pepper(test_db.db(), "pep")
            .await
            .unwrap();
        let after_first = get_global_settings(test_db.db()).await.unwrap();
        assert!(verify_hash(
            &first,
            after_first.plugin_api_key.as_deref().unwrap(),
            &["pep".to_owned()]
        ));
        assert!(after_first.plugin_previous_api_key.is_none());

        let second = rotate_global_plugin_key_with_pepper(test_db.db(), "pep")
            .await
            .unwrap();
        let after_second = get_global_settings(test_db.db()).await.unwrap();
        assert!(verify_hash(
            &second,
            after_second.plugin_api_key.as_deref().unwrap(),
            &["pep".to_owned()]
        ));
        assert!(verify_hash(
            &first,
            after_second.plugin_previous_api_key.as_deref().unwrap(),
            &["pep".to_owned()]
        ));
        assert!(after_second.plugin_previous_api_key_expires_at.is_some());

        revoke_global_plugin_key(test_db.db()).await.unwrap();
        let after_revoke = get_global_settings(test_db.db()).await.unwrap();
        assert!(after_revoke.plugin_api_key.is_none());
        assert!(after_revoke.plugin_previous_api_key.is_none());
    }

    #[test]
    fn normalize_telemetry_clamps_and_defaults() {
        let src = json!({
            "precisionProfile": "minimal",
            "playingIntervalSeconds": 0,
            "pausedIntervalSeconds": 99999,
            "mergeWindowSeconds": 0,
            "trackSeek": false
        });
        let norm = normalize_telemetry(src.as_object());
        assert_eq!(norm["precisionProfile"], "minimal");
        assert_eq!(norm["playingIntervalSeconds"], 1);
        assert_eq!(norm["pausedIntervalSeconds"], 3600);
        assert_eq!(norm["mergeWindowSeconds"], 0);
        assert_eq!(norm["trackSeek"], false);
        assert_eq!(norm["retryQueueSize"], 500);
    }
}
