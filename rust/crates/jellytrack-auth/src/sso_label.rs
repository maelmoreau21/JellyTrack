//! SSO presentation label lookup from `"GlobalSettings"`.
//!
//! Mirrors Go's `internal/auth/sso_label.go`.

use jellytrack_db::Database;
use serde_json::Value;

/// Reads the optional custom SSO button label from `"GlobalSettings"."resolutionThresholds"`.
///
/// Only exposes the `"ssoButtonLabel"` presentation string (trimmed, <= 80 Unicode
/// scalar values); all other settings fields are ignored.
pub async fn sso_button_label(db: &Database) -> String {
    let query =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<Option<String>> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(query).fetch_optional(pool).await.ok(),
        Database::Postgres(pool) => sqlx::query_scalar(query).fetch_optional(pool).await.ok(),
    };

    let Some(Some(json_str)) = raw else {
        return String::new();
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&json_str) else {
        return String::new();
    };
    let Some(label) = map.get("ssoButtonLabel").and_then(Value::as_str) else {
        return String::new();
    };
    let trimmed = label.trim();
    if trimmed.chars().count() > 80 {
        return String::new();
    }
    trimmed.to_owned()
}
