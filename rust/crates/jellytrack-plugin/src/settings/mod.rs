//! Plugin API key rotation, telemetry normalization, and the settings events depend on.
//!
//! Mirrors Go's `internal/settings/settings.go` and `internal/settings/telemetry.go`.

pub mod event_settings;
pub mod keys;

use serde_json::{Map, Value};

use crate::error::{PluginError, PluginResult};

pub use event_settings::{EventSettings, read_event_settings};
pub use keys::{
    normalize_telemetry, revoke_global_plugin_key, rotate_global_plugin_key,
    rotate_global_plugin_key_with_pepper,
};

/// Default rotation period for plugin API keys in days.
pub const DEFAULT_PLUGIN_KEY_ROTATION_DAYS: i32 = 90;

/// Default grace period for previous plugin API keys in hours.
pub const DEFAULT_PLUGIN_KEY_GRACE_HOURS: i32 = 24;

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

#[cfg(test)]
mod tests {
    use jellytrack_db::TestDatabase;
    use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
    use serde_json::json;

    use super::*;
    use crate::keys::verify_hash;

    /// Every database available to the test: SQLite, and PostgreSQL when configured.
    async fn databases() -> Vec<TestDatabase> {
        let mut databases = vec![TestDatabase::sqlite_memory().await.unwrap()];
        databases.extend(
            TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
                .await
                .unwrap(),
        );
        databases
    }

    async fn execute(db: &TestDatabase, sql: &'static str) {
        match db.db() {
            jellytrack_db::Database::Sqlite(pool) => {
                sqlx::query(sql).execute(pool).await.unwrap();
            }
            jellytrack_db::Database::Postgres(pool) => {
                sqlx::query(sql).execute(pool).await.unwrap();
            }
        }
    }

    #[tokio::test]
    async fn event_settings_read_the_stored_row_or_defaults() {
        for db in databases().await {
            assert_eq!(
                read_event_settings(&db).await.unwrap(),
                EventSettings::default()
            );
            execute(
                &db,
                r#"INSERT INTO "GlobalSettings" ("id","pluginTelemetrySettings","pluginKeyExpiresAt") VALUES ('global','{"mergeWindowSeconds":60}','2026-01-01T00:00:00Z')"#,
            )
            .await;
            execute(
                &db,
                match db.db() {
                    jellytrack_db::Database::Sqlite(_) => {
                        r#"UPDATE "GlobalSettings" SET "excludedLibraries"='["Private"]'"#
                    }
                    jellytrack_db::Database::Postgres(_) => {
                        r#"UPDATE "GlobalSettings" SET "excludedLibraries"=ARRAY['Private']"#
                    }
                },
            )
            .await;
            let settings = read_event_settings(&db).await.unwrap();
            assert_eq!(settings.excluded_libraries, ["Private"]);
            assert_eq!(settings.merge_window_seconds, 60);
            assert!(settings.keys.is_expired());
        }
    }

    #[tokio::test]
    async fn rotate_and_revoke_plugin_key_archives_previous_hash() {
        for db in databases().await {
            let first = rotate_global_plugin_key_with_pepper(&db, "pep")
                .await
                .unwrap();
            let after_first = read_event_settings(&db).await.unwrap().keys;
            let peppers = ["pep".to_owned()];
            assert!(verify_hash(
                &first,
                after_first.current.as_deref().unwrap(),
                &peppers
            ));
            assert!(after_first.previous.is_none());

            execute(
                &db,
                r#"UPDATE "GlobalSettings" SET "pluginKeyRotationDays"=1,"pluginKeyRotationGraceHours"=48"#,
            )
            .await;
            let second = rotate_global_plugin_key_with_pepper(&db, "pep")
                .await
                .unwrap();
            let after_second = read_event_settings(&db).await.unwrap().keys;
            assert!(verify_hash(
                &second,
                after_second.current.as_deref().unwrap(),
                &peppers
            ));
            assert!(verify_hash(
                &first,
                after_second.previous.as_deref().unwrap(),
                &peppers
            ));
            let date =
                |raw: &Option<String>| jellytrack_db::parse_time(raw.as_deref().unwrap()).unwrap();
            assert_eq!(
                (date(&after_second.previous_expires_at) - date(&after_second.expires_at))
                    .num_hours(),
                24
            );

            revoke_global_plugin_key(&db).await.unwrap();
            assert_eq!(
                read_event_settings(&db).await.unwrap(),
                EventSettings::default()
            );
        }
    }

    #[test]
    fn scheduler_intervals_accept_only_known_keys_in_range() {
        let check = |value: Value| validate_scheduler_intervals(value.as_object().unwrap()).is_ok();
        assert!(check(
            json!({ "fullSyncEveryHours": 48, "logRetentionDays": 0 })
        ));
        assert!(!check(json!({ "fullSyncEveryHours": 25 })));
        assert!(!check(json!({ "backupEveryHours": 169 })));
        assert!(!check(json!({ "unknown": 1 })));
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
