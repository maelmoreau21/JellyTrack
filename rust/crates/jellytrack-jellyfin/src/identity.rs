//! Jellyfin server and object identity normalization.
//!
//! Mirrors Go's `internal/jellyfin/identity.go`: handles legacy host aliases
//! (`master`, `srv:<host>`) and keeps the spelling already stored for a server's
//! objects. UUID spellings themselves live in `jellytrack_core::identity`.

use std::collections::HashMap;

use jellytrack_core::identity::{compact_uuid, normalize_id};
use jellytrack_db::{Database, bind_query};

use crate::error::JellyfinResult;

/// Reports whether `value` is a legacy address-derived server alias (`master` or `srv:<host>`).
///
/// Older JellyTrack installations used an alias before the Jellyfin system identifier
/// was available, and plugin keys can still carry this scope.
pub fn is_legacy_server_alias(value: &str) -> bool {
    if value == "master" {
        return true;
    }
    let Some(rest) = value.strip_prefix("srv:") else {
        return false;
    };
    !rest.is_empty()
        && rest.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
}

/// Normalizes a Jellyfin object ID for map keys (lowercase compact 32-hex UUID if valid).
pub(crate) fn catalog_key(id: &str) -> String {
    let trimmed = id.trim();
    compact_uuid(trimmed).unwrap_or_else(|| trimmed.to_owned())
}

/// Serializes provider IDs as compact JSON (`"{}"` when empty).
pub(crate) fn provider_json(ids: &HashMap<String, String>) -> String {
    if ids.is_empty() {
        return "{}".to_owned();
    }
    serde_json::to_string(ids).unwrap_or_else(|_| "{}".to_owned())
}

/// Resolves the canonical stored Jellyfin ID for a `User` or `Media` row within `server_id`.
///
/// Compact and dashed UUIDs describe the same remote object within a server:
/// if a matching row already exists in `table`, its existing spelling is preserved;
/// otherwise a valid 32-hex UUID is formatted in lowercase dashed form.
pub(crate) async fn sync_identity(
    db: &Database,
    table: &str,
    column: &str,
    server_id: &str,
    raw: &str,
) -> JellyfinResult<String> {
    let key = raw.trim();
    let Some(compact) = compact_uuid(key) else {
        return Ok(key.to_owned());
    };
    let sql = bind_query(
        format!(
            r#"SELECT "{column}" FROM "{table}" WHERE "serverId"=? AND LOWER(REPLACE("{column}",'-',''))=? ORDER BY "createdAt","id" LIMIT 1"#
        ),
        db.driver(),
    );

    let existing: Option<String> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .bind(&compact)
                .fetch_optional(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .bind(&compact)
                .fetch_optional(pool)
                .await?
        }
    };

    Ok(existing.unwrap_or_else(|| normalize_id(key)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_legacy_server_aliases() {
        assert!(is_legacy_server_alias("master"));
        assert!(is_legacy_server_alias("srv:jellyfin_8096"));
        assert!(is_legacy_server_alias("srv:my-host.local"));
        assert!(!is_legacy_server_alias("srv:"));
        assert!(!is_legacy_server_alias("srv:UPPER"));
        assert!(!is_legacy_server_alias("1866d4f56378459384d54b130423a9e8"));
    }
}
