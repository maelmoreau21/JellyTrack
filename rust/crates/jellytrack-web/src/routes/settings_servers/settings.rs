//! Global settings and SSO configuration endpoints.
//!
//! Mirrors Go's `internal/api/settings_handlers.go`, `internal/api/settings_recovery.go`,
//! and `getSSO`/`updateSSO` in `internal/api/admin_handlers.go`.

use std::collections::HashSet;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::{NaiveDate, Utc};
use jellytrack_auth::AdminPrincipal;
use jellytrack_core::config::{environment_bool, environment_override};
use jellytrack_core::security::is_valid_discord_webhook;
use jellytrack_db::{Database, format_utc, list_json, list_text};
use jellytrack_plugin::settings::{normalize_telemetry, validate_scheduler_intervals};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::Row;
use url::Url;

use crate::audit::record_audit;
use crate::responses::{first_non_empty, json_error, json_response, parse_string_list};
use crate::state::AppState;

const MAX_SETTINGS_BODY_BYTES: usize = 65_536;

const ALLOWED_LOCALES: &[&str] = &[
    "fr", "en", "de", "es", "it", "nl", "pl", "pt-BR", "ru", "zh",
];

const ALLOWED_ALERT_CONDITIONS: &[&str] = &["ALL", "TRANSCODE_ONLY", "NEW_IP_ONLY"];

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryScope {
    server_id: String,
    library_name: String,
}

/// `GET /api/settings` — returns global settings, normalized telemetry, scheduler intervals,
/// and discovered Jellyfin libraries.
#[allow(clippy::too_many_lines)]
pub async fn get_settings(State(state): State<AppState>) -> Response {
    let excluded_expr = list_text(state.driver(), r#""excludedLibraries""#);

    let row_data = match fetch_settings_row(&state.db, &excluded_expr).await {
        Ok(Some(data)) => data,
        Ok(None) => {
            if ensure_global_settings_row(&state.db).await.is_err() {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible d'initialiser les réglages.",
                );
            }
            match fetch_settings_row(&state.db, &excluded_expr).await {
                Ok(Some(data)) => data,
                _ => {
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de lire les réglages.",
                    );
                }
            }
        }
        Err(_) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de lire les réglages.",
            );
        }
    };

    let avail_libs: Vec<String> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_scalar(
            r#"SELECT DISTINCT "libraryName" FROM "Media" WHERE "libraryName" IS NOT NULL AND "libraryName" != '' ORDER BY "libraryName" ASC"#,
        )
        .fetch_all(pool)
        .await
        .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_scalar(
            r#"SELECT DISTINCT "libraryName" FROM "Media" WHERE "libraryName" IS NOT NULL AND "libraryName" != '' ORDER BY "libraryName" ASC"#,
        )
        .fetch_all(pool)
        .await
        .unwrap_or_default(),
    };

    let scope_rows: Vec<(String, String)> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(
            r#"SELECT DISTINCT "serverId", "libraryName" FROM "Media" WHERE "libraryName" IS NOT NULL AND "libraryName" != '' ORDER BY "libraryName" ASC"#,
        )
        .fetch_all(pool)
        .await
        .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(
            r#"SELECT DISTINCT "serverId", "libraryName" FROM "Media" WHERE "libraryName" IS NOT NULL AND "libraryName" != '' ORDER BY "libraryName" ASC"#,
        )
        .fetch_all(pool)
        .await
        .unwrap_or_default(),
    };
    let avail_scopes: Vec<LibraryScope> = scope_rows
        .into_iter()
        .map(|(server_id, library_name)| LibraryScope {
            server_id,
            library_name,
        })
        .collect();

    let mut scheduler_intervals = Map::new();
    scheduler_intervals.insert("recentSyncEveryHours".to_owned(), Value::from(6));
    scheduler_intervals.insert("fullSyncEveryHours".to_owned(), Value::from(48));
    scheduler_intervals.insert("backupEveryHours".to_owned(), Value::from(24));
    scheduler_intervals.insert("integrityCheckEveryHours".to_owned(), Value::from(6));
    scheduler_intervals.insert("logRetentionDays".to_owned(), Value::from(30));

    let res_obj: Option<Map<String, Value>> = row_data
        .resolution_thresholds
        .as_deref()
        .filter(|s| !s.is_empty())
        .and_then(|s| serde_json::from_str::<Map<String, Value>>(s).ok());
    if let Some(ref obj) = res_obj
        && let Some(si) = obj.get("schedulerIntervals").and_then(Value::as_object)
    {
        for (k, v) in si {
            scheduler_intervals.insert(k.clone(), v.clone());
        }
    }

    let plug_obj: Option<Map<String, Value>> = row_data
        .plugin_telemetry_settings
        .as_deref()
        .filter(|s| !s.is_empty())
        .and_then(|s| serde_json::from_str::<Map<String, Value>>(s).ok());

    json_response(
        StatusCode::OK,
        &json!({
            "discordWebhookUrl": row_data.discord_webhook_url.unwrap_or_default(),
            "discordAlertCondition": row_data.discord_alert_condition.unwrap_or_default(),
            "discordAlertsEnabled": row_data.discord_alerts_enabled,
            "maxConcurrentTranscodes": row_data.max_concurrent_transcodes,
            "excludedLibraries": parse_string_list(row_data.excluded_libraries.as_deref().unwrap_or("[]")),
            "syncCronHour": row_data.sync_cron_hour,
            "syncCronMinute": row_data.sync_cron_minute,
            "backupCronHour": row_data.backup_cron_hour,
            "backupCronMinute": row_data.backup_cron_minute,
            "defaultLocale": row_data.default_locale.unwrap_or_default(),
            "timeFormat": row_data.time_format.unwrap_or_default(),
            "wrappedVisible": row_data.wrapped_visible,
            "wrappedPeriodEnabled": row_data.wrapped_period_enabled,
            "wrappedStartMonth": row_data.wrapped_start_month,
            "wrappedStartDay": row_data.wrapped_start_day,
            "wrappedEndMonth": row_data.wrapped_end_month,
            "wrappedEndDay": row_data.wrapped_end_day,
            "authRememberThirtyDaysEnabled": row_data.auth_remember_thirty_days_enabled,
            "resolutionThresholds": res_obj,
            "schedulerIntervals": scheduler_intervals,
            "pluginTelemetrySettings": normalize_telemetry(plug_obj.as_ref()),
            "availableLibraries": avail_libs,
            "availableLibraryScopes": avail_scopes,
        }),
    )
}

#[allow(clippy::struct_excessive_bools)]
struct SettingsRowData {
    discord_webhook_url: Option<String>,
    discord_alert_condition: Option<String>,
    discord_alerts_enabled: bool,
    max_concurrent_transcodes: i32,
    excluded_libraries: Option<String>,
    sync_cron_hour: i32,
    sync_cron_minute: i32,
    backup_cron_hour: i32,
    backup_cron_minute: i32,
    default_locale: Option<String>,
    time_format: Option<String>,
    wrapped_visible: bool,
    wrapped_period_enabled: bool,
    wrapped_start_month: i32,
    wrapped_start_day: i32,
    wrapped_end_month: i32,
    wrapped_end_day: i32,
    auth_remember_thirty_days_enabled: bool,
    resolution_thresholds: Option<String>,
    plugin_telemetry_settings: Option<String>,
}

async fn ensure_global_settings_row(db: &Database) -> Result<(), sqlx::Error> {
    const SQL: &str =
        r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT DO NOTHING"#;
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(SQL).execute(pool).await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(SQL).execute(pool).await?;
        }
    }
    Ok(())
}

async fn fetch_settings_row(
    db: &Database,
    excluded_expr: &str,
) -> Result<Option<SettingsRowData>, sqlx::Error> {
    match db {
        Database::Sqlite(pool) => {
            let query = format!(
                r#"SELECT "discordWebhookUrl","discordAlertCondition","discordAlertsEnabled","maxConcurrentTranscodes",{excluded_expr} AS "excludedLibraries","syncCronHour","syncCronMinute","backupCronHour","backupCronMinute","defaultLocale","timeFormat","wrappedVisible","wrappedPeriodEnabled","wrappedStartMonth","wrappedStartDay","wrappedEndMonth","wrappedEndDay","authRememberThirtyDaysEnabled","resolutionThresholds","pluginTelemetrySettings" FROM "GlobalSettings" WHERE "id"='global'"#
            );
            let Some(row) = sqlx::query(&query).fetch_optional(pool).await? else {
                return Ok(None);
            };
            Ok(Some(SettingsRowData {
                discord_webhook_url: row.try_get("discordWebhookUrl")?,
                discord_alert_condition: row.try_get("discordAlertCondition")?,
                discord_alerts_enabled: row.try_get("discordAlertsEnabled")?,
                max_concurrent_transcodes: row.try_get("maxConcurrentTranscodes")?,
                excluded_libraries: row.try_get("excludedLibraries")?,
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
                auth_remember_thirty_days_enabled: row.try_get("authRememberThirtyDaysEnabled")?,
                resolution_thresholds: row.try_get("resolutionThresholds")?,
                plugin_telemetry_settings: row.try_get("pluginTelemetrySettings")?,
            }))
        }
        Database::Postgres(pool) => {
            let query = format!(
                r#"SELECT "discordWebhookUrl","discordAlertCondition","discordAlertsEnabled","maxConcurrentTranscodes",{excluded_expr} AS "excludedLibraries","syncCronHour","syncCronMinute","backupCronHour","backupCronMinute","defaultLocale","timeFormat","wrappedVisible","wrappedPeriodEnabled","wrappedStartMonth","wrappedStartDay","wrappedEndMonth","wrappedEndDay","authRememberThirtyDaysEnabled","resolutionThresholds"::text AS "resolutionThresholds","pluginTelemetrySettings"::text AS "pluginTelemetrySettings" FROM "GlobalSettings" WHERE "id"='global'"#
            );
            let Some(row) = sqlx::query(&query).fetch_optional(pool).await? else {
                return Ok(None);
            };
            Ok(Some(SettingsRowData {
                discord_webhook_url: row.try_get("discordWebhookUrl")?,
                discord_alert_condition: row.try_get("discordAlertCondition")?,
                discord_alerts_enabled: row.try_get("discordAlertsEnabled")?,
                max_concurrent_transcodes: row.try_get("maxConcurrentTranscodes")?,
                excluded_libraries: row.try_get("excludedLibraries")?,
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
                auth_remember_thirty_days_enabled: row.try_get("authRememberThirtyDaysEnabled")?,
                resolution_thresholds: row.try_get("resolutionThresholds")?,
                plugin_telemetry_settings: row.try_get("pluginTelemetrySettings")?,
            }))
        }
    }
}

enum SettingFieldValue {
    Bool(bool),
    Int(i32),
    Text(String),
    StringList(Vec<String>),
    JsonText(String),
}

/// `POST /api/settings` — validates and atomically persists partial global settings updates.
#[allow(clippy::too_many_lines)]
pub async fn update_settings(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_SETTINGS_BODY_BYTES {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    }
    let Ok(Value::Object(input)) = serde_json::from_slice::<Value>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    };

    let mut updates: Vec<(String, SettingFieldValue)> = Vec::new();
    let mut handled_keys: HashSet<&str> = HashSet::new();

    for key in [
        "discordAlertsEnabled",
        "wrappedVisible",
        "wrappedPeriodEnabled",
        "authRememberThirtyDaysEnabled",
    ] {
        if let Some(raw) = input.get(key) {
            let Some(val) = raw.as_bool() else {
                return json_error(StatusCode::BAD_REQUEST, format!("{key}: booléen requis."));
            };
            updates.push((key.to_owned(), SettingFieldValue::Bool(val)));
            handled_keys.insert(key);
        }
    }

    let ranges: [(&str, i32, i32); 9] = [
        ("maxConcurrentTranscodes", 0, 1_000_000),
        ("syncCronHour", 0, 23),
        ("syncCronMinute", 0, 59),
        ("backupCronHour", 0, 23),
        ("backupCronMinute", 0, 59),
        ("wrappedStartMonth", 1, 12),
        ("wrappedEndMonth", 1, 12),
        ("wrappedStartDay", 1, 31),
        ("wrappedEndDay", 1, 31),
    ];
    let mut wrapped_overrides: Map<String, Value> = Map::new();
    for (key, min, max) in ranges {
        if let Some(raw) = input.get(key) {
            let Some(val) = raw.as_i64().and_then(|n| i32::try_from(n).ok()) else {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    format!("{key}: valeur entre {min} et {max} requise."),
                );
            };
            if val < min || val > max {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    format!("{key}: valeur entre {min} et {max} requise."),
                );
            }
            if key.starts_with("wrapped") {
                wrapped_overrides.insert(key.to_owned(), Value::from(val));
            }
            updates.push((key.to_owned(), SettingFieldValue::Int(val)));
            handled_keys.insert(key);
        }
    }

    for key in [
        "discordWebhookUrl",
        "discordAlertCondition",
        "defaultLocale",
        "timeFormat",
    ] {
        if let Some(raw) = input.get(key) {
            let value = if raw.is_null() && key == "discordWebhookUrl" {
                String::new()
            } else if let Some(text) = raw.as_str() {
                text.trim().to_owned()
            } else {
                return json_error(StatusCode::BAD_REQUEST, format!("{key}: texte requis."));
            };

            let valid = match key {
                "discordWebhookUrl" => {
                    value.is_empty()
                        || (is_valid_discord_webhook(&value)
                            && Url::parse(&value).is_ok_and(|u| {
                                u.username().is_empty()
                                    && u.password().is_none()
                                    && u.port().is_none()
                                    && u.path().trim_matches('/').split('/').count() >= 4
                            }))
                }
                "discordAlertCondition" => ALLOWED_ALERT_CONDITIONS.contains(&value.as_str()),
                "defaultLocale" => ALLOWED_LOCALES.contains(&value.as_str()),
                "timeFormat" => matches!(value.as_str(), "12h" | "24h"),
                _ => false,
            };
            if !valid {
                return json_error(StatusCode::BAD_REQUEST, format!("{key}: valeur invalide."));
            }
            updates.push((key.to_owned(), SettingFieldValue::Text(value)));
            handled_keys.insert(key);
        }
    }

    if let Some(raw) = input.get("excludedLibraries") {
        let Some(arr) = raw.as_array() else {
            return json_error(StatusCode::BAD_REQUEST, "excludedLibraries: liste requise.");
        };
        let mut clean = Vec::new();
        let mut seen = HashSet::new();
        for item in arr {
            let Some(text) = item.as_str() else {
                return json_error(StatusCode::BAD_REQUEST, "excludedLibraries: liste requise.");
            };
            let trimmed = text.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
                clean.push(trimmed.to_owned());
            }
        }
        updates.push((
            "excludedLibraries".to_owned(),
            SettingFieldValue::StringList(clean),
        ));
        handled_keys.insert("excludedLibraries");
    }

    let mut res_thresholds_obj: Option<Map<String, Value>> = None;
    let mut scheduler_intervals_obj: Option<Map<String, Value>> = None;
    let mut telemetry_obj: Option<Map<String, Value>> = None;

    for key in [
        "resolutionThresholds",
        "schedulerIntervals",
        "pluginTelemetrySettings",
    ] {
        if let Some(raw) = input.get(key) {
            let Some(obj) = raw.as_object() else {
                return json_error(StatusCode::BAD_REQUEST, format!("{key}: objet requis."));
            };
            if key == "schedulerIntervals"
                && let Err(err) = validate_scheduler_intervals(obj)
            {
                return json_error(StatusCode::BAD_REQUEST, err.to_string());
            }
            match key {
                "resolutionThresholds" => res_thresholds_obj = Some(obj.clone()),
                "schedulerIntervals" => scheduler_intervals_obj = Some(obj.clone()),
                "pluginTelemetrySettings" => telemetry_obj = Some(obj.clone()),
                _ => {}
            }
            handled_keys.insert(key);
        }
    }

    let mut sso_button_label: Option<String> = None;
    if let Some(raw) = input.get("ssoButtonLabel") {
        let Some(label) = raw.as_str() else {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Libellé SSO invalide (80 caractères maximum).",
            );
        };
        let trimmed = label.trim();
        if trimmed.chars().count() > 80 {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Libellé SSO invalide (80 caractères maximum).",
            );
        }
        sso_button_label = Some(trimmed.to_owned());
        handled_keys.insert("ssoButtonLabel");
    }

    for key in input.keys() {
        if !handled_keys.contains(key.as_str()) {
            return json_error(
                StatusCode::BAD_REQUEST,
                format!("Réglage non supporté: {key}"),
            );
        }
    }

    if let Some(obj) = telemetry_obj {
        let normalized = normalize_telemetry(Some(&obj));
        let Ok(text) = serde_json::to_string(&normalized) else {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible d'enregistrer les réglages.",
            );
        };
        updates.push((
            "pluginTelemetrySettings".to_owned(),
            SettingFieldValue::JsonText(text),
        ));
    }

    let date_changed = !wrapped_overrides.is_empty();
    let merge_thresholds = res_thresholds_obj.is_some()
        || scheduler_intervals_obj.is_some()
        || sso_button_label.is_some();

    let commit_result = apply_settings_transaction(
        &state.db,
        updates,
        date_changed,
        &wrapped_overrides,
        merge_thresholds,
        res_thresholds_obj.as_ref(),
        scheduler_intervals_obj.as_ref(),
        sso_button_label.as_deref(),
    )
    .await;

    if let Err((status, msg)) = commit_result {
        return json_error(status, msg);
    }

    state.clear_library_access_cache();

    let mut changed: Vec<String> = input.keys().cloned().collect();
    changed.sort();
    // Names only: values can contain the Discord webhook URL.
    let audit_details = json!({ "fields": changed });
    record_audit(
        &state,
        Some(&principal),
        &headers,
        None,
        "settings.updated",
        None,
        Some(&audit_details),
    )
    .await;

    json_response(StatusCode::OK, &json!({ "ok": true }))
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn apply_settings_transaction(
    db: &Database,
    mut updates: Vec<(String, SettingFieldValue)>,
    date_changed: bool,
    wrapped_overrides: &Map<String, Value>,
    merge_thresholds: bool,
    res_thresholds_obj: Option<&Map<String, Value>>,
    scheduler_intervals_obj: Option<&Map<String, Value>>,
    sso_button_label: Option<&str>,
) -> Result<(), (StatusCode, &'static str)> {
    let now = Utc::now();

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool.begin().await.map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible d'enregistrer les réglages.",
                )
            })?;
            sqlx::query(
                r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT DO NOTHING"#,
            )
            .execute(&mut *tx)
            .await
            .map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible d'enregistrer les réglages.",
                )
            })?;

            let (mut sm, mut sd, mut em, mut ed): (i32, i32, i32, i32) = sqlx::query_as(
                r#"SELECT "wrappedStartMonth","wrappedStartDay","wrappedEndMonth","wrappedEndDay" FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les réglages.",
                )
            })?;

            apply_wrapped_date_check(
                date_changed,
                wrapped_overrides,
                &mut sm,
                &mut sd,
                &mut em,
                &mut ed,
            )?;

            if merge_thresholds {
                let raw: Option<String> = sqlx::query_scalar(
                    r#"SELECT "resolutionThresholds" FROM "GlobalSettings" WHERE "id"='global'"#,
                )
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de lire les réglages.",
                    )
                })?;
                let merged_json = merge_resolution_thresholds(
                    raw.as_deref(),
                    res_thresholds_obj,
                    scheduler_intervals_obj,
                    sso_button_label,
                )?;
                updates.push((
                    "resolutionThresholds".to_owned(),
                    SettingFieldValue::JsonText(merged_json),
                ));
            }

            updates.sort_by(|a, b| a.0.cmp(&b.0));
            for (key, value) in updates {
                let sql = format!(r#"UPDATE "GlobalSettings" SET "{key}"=? WHERE "id"='global'"#);
                let exec_res = match value {
                    SettingFieldValue::Bool(v) => sqlx::query(&sql).bind(v).execute(&mut *tx).await,
                    SettingFieldValue::Int(v) => sqlx::query(&sql).bind(v).execute(&mut *tx).await,
                    SettingFieldValue::Text(v) | SettingFieldValue::JsonText(v) => {
                        sqlx::query(&sql).bind(v).execute(&mut *tx).await
                    }
                    SettingFieldValue::StringList(list) => {
                        let json_str = list_json(&list).map_err(|_| {
                            (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                "Impossible d'enregistrer les réglages.",
                            )
                        })?;
                        sqlx::query(&sql).bind(json_str).execute(&mut *tx).await
                    }
                };
                exec_res.map_err(|_| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible d'enregistrer les réglages.",
                    )
                })?;
            }

            sqlx::query(r#"UPDATE "GlobalSettings" SET "updatedAt"=? WHERE "id"='global'"#)
                .bind(format_utc(now))
                .execute(&mut *tx)
                .await
                .map_err(|_| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible d'enregistrer les réglages.",
                    )
                })?;

            tx.commit().await.map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible d'enregistrer les réglages.",
                )
            })?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await.map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible d'enregistrer les réglages.",
                )
            })?;
            sqlx::query(
                r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT DO NOTHING"#,
            )
            .execute(&mut *tx)
            .await
            .map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible d'enregistrer les réglages.",
                )
            })?;

            let (mut sm, mut sd, mut em, mut ed): (i32, i32, i32, i32) = sqlx::query_as(
                r#"SELECT "wrappedStartMonth","wrappedStartDay","wrappedEndMonth","wrappedEndDay" FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les réglages.",
                )
            })?;

            apply_wrapped_date_check(
                date_changed,
                wrapped_overrides,
                &mut sm,
                &mut sd,
                &mut em,
                &mut ed,
            )?;

            if merge_thresholds {
                let raw: Option<String> = sqlx::query_scalar(
                    r#"SELECT "resolutionThresholds"::text FROM "GlobalSettings" WHERE "id"='global'"#,
                )
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible de lire les réglages.",
                    )
                })?;
                let merged_json = merge_resolution_thresholds(
                    raw.as_deref(),
                    res_thresholds_obj,
                    scheduler_intervals_obj,
                    sso_button_label,
                )?;
                updates.push((
                    "resolutionThresholds".to_owned(),
                    SettingFieldValue::JsonText(merged_json),
                ));
            }

            updates.sort_by(|a, b| a.0.cmp(&b.0));
            for (key, value) in updates {
                let exec_res = match value {
                    SettingFieldValue::Bool(v) => {
                        let sql = format!(
                            r#"UPDATE "GlobalSettings" SET "{key}"=$1 WHERE "id"='global'"#
                        );
                        sqlx::query(&sql).bind(v).execute(&mut *tx).await
                    }
                    SettingFieldValue::Int(v) => {
                        let sql = format!(
                            r#"UPDATE "GlobalSettings" SET "{key}"=$1 WHERE "id"='global'"#
                        );
                        sqlx::query(&sql).bind(v).execute(&mut *tx).await
                    }
                    SettingFieldValue::Text(v) => {
                        let sql = format!(
                            r#"UPDATE "GlobalSettings" SET "{key}"=$1 WHERE "id"='global'"#
                        );
                        sqlx::query(&sql).bind(v).execute(&mut *tx).await
                    }
                    SettingFieldValue::StringList(list) => {
                        let sql = format!(
                            r#"UPDATE "GlobalSettings" SET "{key}"=$1 WHERE "id"='global'"#
                        );
                        sqlx::query(&sql).bind(list).execute(&mut *tx).await
                    }
                    SettingFieldValue::JsonText(v) => {
                        let sql = format!(
                            r#"UPDATE "GlobalSettings" SET "{key}"=CAST($1 AS JSONB) WHERE "id"='global'"#
                        );
                        sqlx::query(&sql).bind(v).execute(&mut *tx).await
                    }
                };
                exec_res.map_err(|_| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible d'enregistrer les réglages.",
                    )
                })?;
            }

            sqlx::query(r#"UPDATE "GlobalSettings" SET "updatedAt"=$1 WHERE "id"='global'"#)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(|_| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Impossible d'enregistrer les réglages.",
                    )
                })?;

            tx.commit().await.map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible d'enregistrer les réglages.",
                )
            })?;
        }
    }

    Ok(())
}

fn apply_wrapped_date_check(
    date_changed: bool,
    overrides: &Map<String, Value>,
    sm: &mut i32,
    sd: &mut i32,
    em: &mut i32,
    ed: &mut i32,
) -> Result<(), (StatusCode, &'static str)> {
    if let Some(v) = overrides.get("wrappedStartMonth").and_then(Value::as_i64)
        && let Ok(n) = i32::try_from(v)
    {
        *sm = n;
    }
    if let Some(v) = overrides.get("wrappedStartDay").and_then(Value::as_i64)
        && let Ok(n) = i32::try_from(v)
    {
        *sd = n;
    }
    if let Some(v) = overrides.get("wrappedEndMonth").and_then(Value::as_i64)
        && let Ok(n) = i32::try_from(v)
    {
        *em = n;
    }
    if let Some(v) = overrides.get("wrappedEndDay").and_then(Value::as_i64)
        && let Ok(n) = i32::try_from(v)
    {
        *ed = n;
    }

    if date_changed {
        let start_ok = u32::try_from(*sm)
            .ok()
            .zip(u32::try_from(*sd).ok())
            .and_then(|(m, d)| NaiveDate::from_ymd_opt(2024, m, d))
            .is_some();
        let end_ok = u32::try_from(*em)
            .ok()
            .zip(u32::try_from(*ed).ok())
            .and_then(|(m, d)| NaiveDate::from_ymd_opt(2024, m, d))
            .is_some();
        if !start_ok || !end_ok {
            return Err((StatusCode::BAD_REQUEST, "Date Wrapped invalide."));
        }
    }
    Ok(())
}

fn merge_resolution_thresholds(
    existing_raw: Option<&str>,
    res_thresholds_obj: Option<&Map<String, Value>>,
    scheduler_intervals_obj: Option<&Map<String, Value>>,
    sso_button_label: Option<&str>,
) -> Result<String, (StatusCode, &'static str)> {
    let mut merged: Map<String, Value> = match existing_raw {
        Some(raw) if !raw.is_empty() => serde_json::from_str(raw).map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Configuration existante invalide.",
            )
        })?,
        _ => Map::new(),
    };

    if let Some(label) = sso_button_label {
        merged.insert("ssoButtonLabel".to_owned(), Value::String(label.to_owned()));
    }
    if let Some(obj) = res_thresholds_obj {
        for (k, v) in obj {
            merged.insert(k.clone(), v.clone());
        }
    }
    if let Some(obj) = scheduler_intervals_obj {
        let mut current = merged
            .get("schedulerIntervals")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for (k, v) in obj {
            current.insert(k.clone(), v.clone());
        }
        merged.insert("schedulerIntervals".to_owned(), Value::Object(current));
    }

    serde_json::to_string(&merged).map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible d'enregistrer les réglages.",
        )
    })
}

/// `GET /api/settings/sso` — exposes environment-controlled OIDC/SSO status with secret redaction.
pub async fn get_sso() -> Response {
    let read = |keys: &[&str]| -> String { environment_override("", keys).0 };
    let secret = read(&["OIDC_CLIENT_SECRET"]);
    let (auto_raw, _) = environment_override("true", &["OIDC_AUTO_REDIRECT", "OIDC_AUTO_LOGIN"]);
    let client_id_env = read(&["OIDC_CLIENT_ID"]);
    let client_id = first_non_empty(&[Some(client_id_env.as_str()), Some("jellytrack")]);

    json_response(
        StatusCode::OK,
        &json!({
            "enabled": environment_bool(&read(&["OIDC_ENABLED"])),
            "url": read(&["OIDC_ISSUER", "OIDC_URL", "AUTHENTIK_URL", "JELLYTRACK_AUTHENTIK_URL"]),
            "clientId": client_id,
            "hasClientSecret": !secret.is_empty(),
            "clientSecretMasked": if secret.is_empty() { "" } else { "••••••••" },
            "userGroup": read(&["OIDC_USER_GROUP"]),
            "adminGroup": read(&["OIDC_ADMIN_GROUP"]),
            "autoRedirect": environment_bool(&auto_raw),
            "configurationSource": "environment",
            "isEnvControlled": {
                "enabled": true,
                "url": true,
                "clientId": true,
                "clientSecret": true,
                "userGroup": true,
                "adminGroup": true,
                "autoRedirect": true,
            },
            "callbackPath": "/api/auth/callback/oidc",
        }),
    )
}

/// `PUT /api/settings/sso` — returns `410 Gone` because SSO is configured exclusively via env vars.
pub async fn update_sso() -> Response {
    json_error(
        StatusCode::GONE,
        "Le SSO est configuré uniquement par les variables d’environnement.",
    )
}
