//! Partial update validation and HTTP handler for `POST /api/settings`.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use jellytrack_auth::AdminPrincipal;
use jellytrack_core::security::is_valid_discord_webhook;
use jellytrack_plugin::settings::{normalize_telemetry, validate_scheduler_intervals};
use serde_json::{Map, Value, json};
use url::Url;

use super::settings_tx::{SettingFieldValue, SettingsUpdate, apply_settings_update};
use crate::audit::record_audit;
use crate::responses::{json_error, json_response};
use crate::state::AppState;

const MAX_SETTINGS_BODY_BYTES: usize = 65_536;

const ALLOWED_LOCALES: &[&str] = &[
    "fr", "en", "de", "es", "it", "nl", "pl", "pt-BR", "ru", "zh",
];

const ALLOWED_ALERT_CONDITIONS: &[&str] = &["ALL", "TRANSCODE_ONLY", "NEW_IP_ONLY"];

type JsonMap = Map<String, Value>;

/// `POST /api/settings` — validates and atomically persists partial global settings updates.
pub async fn update_settings(
    State(state): State<AppState>,
    AdminPrincipal(principal): AdminPrincipal,
    body: Bytes,
) -> Response {
    if body.len() > MAX_SETTINGS_BODY_BYTES {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    }
    let Ok(Value::Object(input)) = serde_json::from_slice::<Value>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Payload JSON invalide.");
    };
    let mut changed: Vec<String> = input.keys().cloned().collect();
    changed.sort();

    let update = match parse_settings(input) {
        Ok(update) => update,
        Err(message) => return json_error(StatusCode::BAD_REQUEST, message),
    };
    if let Err((status, msg)) = apply_settings_update(&state.db, update).await {
        return json_error(status, msg);
    }

    // Names only: values can contain the Discord webhook URL.
    let audit_details = json!({ "fields": changed });
    // The dashboard must not go on showing the former figures.
    state.dashboard_cache.clear();
    record_audit(
        &state,
        Some(&principal),
        "settings.updated",
        None,
        Some(&audit_details),
    )
    .await;

    json_response(StatusCode::OK, &json!({ "ok": true }))
}

/// Validates every submitted setting; one invalid or unknown key refuses them all.
fn parse_settings(input: JsonMap) -> Result<SettingsUpdate, String> {
    let mut update = SettingsUpdate::default();
    for (key, raw) in input {
        let column = match key.as_str() {
            "discordAlertsEnabled"
            | "wrappedVisible"
            | "wrappedPeriodEnabled"
            | "authRememberThirtyDaysEnabled" => SettingFieldValue::Bool(
                raw.as_bool()
                    .ok_or_else(|| format!("{key}: booléen requis."))?,
            ),
            "maxConcurrentTranscodes" => parse_int(&key, &raw, 0, 1_000_000)?,
            "syncCronHour" | "backupCronHour" => parse_int(&key, &raw, 0, 23)?,
            "syncCronMinute" | "backupCronMinute" => parse_int(&key, &raw, 0, 59)?,
            "wrappedStartMonth" | "wrappedEndMonth" => parse_int(&key, &raw, 1, 12)?,
            "wrappedStartDay" | "wrappedEndDay" => parse_int(&key, &raw, 1, 31)?,
            "discordWebhookUrl"
            | "discordAlertCondition"
            | "defaultLocale"
            | "timeFormat"
            | "newsletterAccess" => parse_text(&key, &raw)?,
            "excludedLibraries" => parse_libraries(&raw)?,
            "pluginTelemetrySettings" => {
                let telemetry = normalize_telemetry(Some(&parse_object(&key, raw)?));
                SettingFieldValue::JsonText(
                    serde_json::to_string(&telemetry).map_err(|err| err.to_string())?,
                )
            }
            "resolutionThresholds" => {
                update.thresholds = Some(parse_object(&key, raw)?);
                continue;
            }
            "schedulerIntervals" => {
                let intervals = parse_object(&key, raw)?;
                validate_scheduler_intervals(&intervals).map_err(|err| err.to_string())?;
                update.scheduler_intervals = Some(intervals);
                continue;
            }
            "ssoButtonLabel" => {
                let label = raw
                    .as_str()
                    .map(str::trim)
                    .filter(|label| label.chars().count() <= 80)
                    .ok_or("Libellé SSO invalide (80 caractères maximum).")?;
                update.sso_button_label = Some(label.to_owned());
                continue;
            }
            _ => return Err(format!("Réglage non supporté: {key}")),
        };
        update.columns.push((key, column));
    }
    Ok(update)
}

fn parse_int(key: &str, raw: &Value, min: i32, max: i32) -> Result<SettingFieldValue, String> {
    raw.as_i64()
        .and_then(|value| i32::try_from(value).ok())
        .filter(|value| (min..=max).contains(value))
        .map(SettingFieldValue::Int)
        .ok_or_else(|| format!("{key}: valeur entre {min} et {max} requise."))
}

fn parse_text(key: &str, raw: &Value) -> Result<SettingFieldValue, String> {
    let value = match raw {
        Value::Null if key == "discordWebhookUrl" => "",
        Value::String(text) => text.trim(),
        _ => return Err(format!("{key}: texte requis.")),
    };
    let valid = match key {
        "discordWebhookUrl" => value.is_empty() || is_complete_webhook(value),
        "discordAlertCondition" => ALLOWED_ALERT_CONDITIONS.contains(&value),
        "defaultLocale" => ALLOWED_LOCALES.contains(&value),
        "timeFormat" => matches!(value, "12h" | "24h"),
        "newsletterAccess" => matches!(value, "admins" | "view" | "post"),
        _ => false,
    };
    if valid {
        Ok(SettingFieldValue::Text(value.to_owned()))
    } else {
        Err(format!("{key}: valeur invalide."))
    }
}

/// Requires a Discord webhook with its ID and token, without credentials or port.
fn is_complete_webhook(value: &str) -> bool {
    is_valid_discord_webhook(value)
        && Url::parse(value).is_ok_and(|url| {
            url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && url.path().trim_matches('/').split('/').count() >= 4
        })
}

fn parse_libraries(raw: &Value) -> Result<SettingFieldValue, String> {
    const LIST_REQUIRED: &str = "excludedLibraries: liste requise.";
    let mut libraries: Vec<String> = Vec::new();
    for item in raw.as_array().ok_or(LIST_REQUIRED)? {
        let name = item.as_str().ok_or(LIST_REQUIRED)?.trim();
        if !name.is_empty() && !libraries.iter().any(|known| known == name) {
            libraries.push(name.to_owned());
        }
    }
    Ok(SettingFieldValue::StringList(libraries))
}

fn parse_object(key: &str, raw: Value) -> Result<JsonMap, String> {
    match raw {
        Value::Object(object) => Ok(object),
        _ => Err(format!("{key}: objet requis.")),
    }
}
