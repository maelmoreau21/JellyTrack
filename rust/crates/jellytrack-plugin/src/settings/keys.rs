//! Global plugin API key rotation, revocation, and telemetry normalization.

use chrono::{Duration as ChronoDuration, Utc};
use jellytrack_db::{Database, format_utc};
use serde_json::{Map, Value};

use super::{DEFAULT_PLUGIN_KEY_GRACE_HOURS, DEFAULT_PLUGIN_KEY_ROTATION_DAYS};
use crate::error::PluginResult;
use crate::keys::{generate_plugin_key, primary_pepper_from_env};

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
    let (rotation_days, grace_hours) = rotation_settings(db).await?;
    let now = Utc::now();
    let grace_expiry = now + ChronoDuration::hours(grace_hours);
    let key_expiry = now + ChronoDuration::days(rotation_days);

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"INSERT INTO "GlobalSettings" ("id") VALUES ('global') ON CONFLICT DO NOTHING"#,
            )
            .execute(&mut *tx)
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
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
    }

    Ok(raw_key)
}

/// Reads `(rotation period in days, previous-key grace period in hours)`.
async fn rotation_settings(db: &Database) -> PluginResult<(i64, i64)> {
    let sql = r#"SELECT "pluginKeyRotationDays","pluginKeyRotationGraceHours" FROM "GlobalSettings" WHERE "id"='global'"#;
    let row: Option<(i32, i32)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_optional(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_optional(pool).await?,
    };
    let (days, hours) = row.unwrap_or_default();
    let positive_or = |value: i32, default: i32| i64::from(if value > 0 { value } else { default });
    Ok((
        positive_or(days, DEFAULT_PLUGIN_KEY_ROTATION_DAYS),
        positive_or(hours, DEFAULT_PLUGIN_KEY_GRACE_HOURS),
    ))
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

/// Normalizes plugin telemetry settings: absent or invalid values take their default,
/// numbers are rounded and clamped. The result is sent to the plugin and drives merging.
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
