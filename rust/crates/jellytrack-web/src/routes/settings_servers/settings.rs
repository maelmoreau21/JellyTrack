//! Global settings read (`GET /api/settings`) and SSO configuration endpoints
//! (`GET /api/settings/sso`, `PUT /api/settings/sso`).
//!
//! Mirrors Go's `internal/api/settings_handlers.go` and `getSSO`/`updateSSO`
//! in `internal/api/admin_handlers.go`.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use jellytrack_core::config::{environment_bool, environment_override};
use jellytrack_db::{Database, list_text};
use jellytrack_plugin::settings::normalize_telemetry;
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::Row;

use crate::responses::{
    first_non_empty, json_error, json_response, parse_string_list, server_error,
};
use crate::state::AppState;

pub use super::settings_update::update_settings;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryScope {
    server_id: String,
    library_name: String,
}

/// `GET /api/settings` — returns global settings, normalized telemetry, scheduler intervals,
/// and discovered Jellyfin libraries.
pub async fn get_settings(State(state): State<AppState>) -> Response {
    let excluded_expr = list_text(state.driver(), r#""excludedLibraries""#);
    let mut row = fetch_settings_row(&state.db, &excluded_expr).await;
    if matches!(row, Ok(None)) {
        if ensure_global_settings_row(&state.db).await.is_err() {
            return server_error("Impossible d'initialiser les réglages.");
        }
        row = fetch_settings_row(&state.db, &excluded_expr).await;
    }
    let Ok(Some(row_data)) = row else {
        return server_error("Impossible de lire les réglages.");
    };
    let avail_scopes = fetch_library_scopes(&state.db).await;
    let mut avail_libs: Vec<&str> = avail_scopes
        .iter()
        .map(|scope| scope.library_name.as_str())
        .collect();
    avail_libs.dedup();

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
            "newsletterAccess": row_data.newsletter_access,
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
    newsletter_access: String,
    resolution_thresholds: Option<String>,
    plugin_telemetry_settings: Option<String>,
}

/// Lists the libraries of every server, ordered by library name.
async fn fetch_library_scopes(db: &Database) -> Vec<LibraryScope> {
    let sql = r#"SELECT DISTINCT "serverId", "libraryName" FROM "Media" WHERE "libraryName" IS NOT NULL AND "libraryName" != '' ORDER BY "libraryName" ASC"#;
    let rows: Result<Vec<(String, String)>, sqlx::Error> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await,
    };
    rows.unwrap_or_default()
        .into_iter()
        .map(|(server_id, library_name)| LibraryScope {
            server_id,
            library_name,
        })
        .collect()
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
                r#"SELECT "discordWebhookUrl","discordAlertCondition","discordAlertsEnabled","maxConcurrentTranscodes",{excluded_expr} AS "excludedLibraries","syncCronHour","syncCronMinute","backupCronHour","backupCronMinute","defaultLocale","timeFormat","wrappedVisible","wrappedPeriodEnabled","wrappedStartMonth","wrappedStartDay","wrappedEndMonth","wrappedEndDay","authRememberThirtyDaysEnabled","newsletterAccess","resolutionThresholds","pluginTelemetrySettings" FROM "GlobalSettings" WHERE "id"='global'"#
            );
            let Some(row) = sqlx::query(sqlx::AssertSqlSafe(&*query))
                .fetch_optional(pool)
                .await?
            else {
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
                newsletter_access: row.try_get("newsletterAccess")?,
                resolution_thresholds: row.try_get("resolutionThresholds")?,
                plugin_telemetry_settings: row.try_get("pluginTelemetrySettings")?,
            }))
        }
        Database::Postgres(pool) => {
            let query = format!(
                r#"SELECT "discordWebhookUrl","discordAlertCondition","discordAlertsEnabled","maxConcurrentTranscodes",{excluded_expr} AS "excludedLibraries","syncCronHour","syncCronMinute","backupCronHour","backupCronMinute","defaultLocale","timeFormat","wrappedVisible","wrappedPeriodEnabled","wrappedStartMonth","wrappedStartDay","wrappedEndMonth","wrappedEndDay","authRememberThirtyDaysEnabled","newsletterAccess","resolutionThresholds"::text AS "resolutionThresholds","pluginTelemetrySettings"::text AS "pluginTelemetrySettings" FROM "GlobalSettings" WHERE "id"='global'"#
            );
            let Some(row) = sqlx::query(sqlx::AssertSqlSafe(&*query))
                .fetch_optional(pool)
                .await?
            else {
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
                newsletter_access: row.try_get("newsletterAccess")?,
                resolution_thresholds: row.try_get("resolutionThresholds")?,
                plugin_telemetry_settings: row.try_get("pluginTelemetrySettings")?,
            }))
        }
    }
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
