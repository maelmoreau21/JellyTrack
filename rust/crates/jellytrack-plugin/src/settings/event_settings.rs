//! Settings needed to process one plugin event.

use jellytrack_db::{Database, list_text};
use serde_json::{Map, Value};

use super::normalize_telemetry;
use crate::error::PluginResult;
use crate::keys::KeySnapshot;

/// Default delay during which a stopped playback can be resumed, in seconds.
const DEFAULT_MERGE_WINDOW_SECONDS: i64 = 1800;

/// `GlobalSettings` values read once per event and handed to every step, so that a
/// large library batch does not read them again for each item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventSettings {
    /// Plugin API key hashes and expiry dates.
    pub keys: KeySnapshot,
    /// Libraries whose events are ignored.
    pub excluded_libraries: Vec<String>,
    /// Delay during which a stopped playback can be resumed, in seconds.
    pub merge_window_seconds: i64,
}

impl Default for EventSettings {
    fn default() -> Self {
        Self {
            keys: KeySnapshot::default(),
            excluded_libraries: Vec::new(),
            merge_window_seconds: DEFAULT_MERGE_WINDOW_SECONDS,
        }
    }
}

type SettingsRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
);

/// Reads the settings of the event being processed.
pub async fn read_event_settings(db: &Database) -> PluginResult<EventSettings> {
    let excluded = list_text(db.driver(), r#""excludedLibraries""#);
    let sql = format!(
        r#"SELECT "pluginApiKey","pluginPreviousApiKey",CAST("pluginPreviousApiKeyExpiresAt" AS TEXT),CAST("pluginKeyExpiresAt" AS TEXT),{excluded},CAST("pluginTelemetrySettings" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#
    );
    let row: Option<SettingsRow> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .fetch_optional(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .fetch_optional(pool)
                .await?
        }
    };
    let Some((current, previous, previous_expires_at, expires_at, excluded, telemetry)) = row
    else {
        return Ok(EventSettings::default());
    };
    let telemetry = telemetry.and_then(|raw| serde_json::from_str::<Map<String, Value>>(&raw).ok());
    Ok(EventSettings {
        keys: KeySnapshot {
            current,
            previous,
            previous_expires_at,
            expires_at,
        },
        excluded_libraries: serde_json::from_str(&excluded).unwrap_or_default(),
        merge_window_seconds: normalize_telemetry(telemetry.as_ref())
            .get("mergeWindowSeconds")
            .and_then(Value::as_i64)
            .unwrap_or(DEFAULT_MERGE_WINDOW_SECONDS),
    })
}
