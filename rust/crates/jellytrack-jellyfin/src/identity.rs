//! Jellyfin server and object identity normalization.
//!
//! Mirrors Go's `internal/jellyfin/identity.go`: handles legacy host aliases
//! (`master`, `srv:<host>`), UUID dashed/compact equivalence, and per-server
//! identity preservation across sync and plugin ingestion.

use std::collections::HashMap;
use std::hash::BuildHasher;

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

/// Reports whether `compact` is a 32-character hexadecimal UUID (without dashes).
pub fn is_compact_hex_uuid(compact: &str) -> bool {
    compact.len() == 32 && compact.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reports whether two Jellyfin server IDs refer to the same remote server,
/// ignoring UUID dash formatting and hex case differences.
pub fn same_jellyfin_server_id(lhs: &str, rhs: &str) -> bool {
    if lhs == rhs {
        return true;
    }
    let compact_lhs = lhs.replace('-', "");
    let compact_rhs = rhs.replace('-', "");
    is_compact_hex_uuid(&compact_lhs)
        && is_compact_hex_uuid(&compact_rhs)
        && compact_lhs.eq_ignore_ascii_case(&compact_rhs)
}

/// Normalizes a Jellyfin object ID for map keys (lowercase compact 32-hex UUID if valid).
pub fn catalog_key(id: &str) -> String {
    let trimmed = id.trim();
    let compact = trimmed.replace('-', "");
    if is_compact_hex_uuid(&compact) {
        compact.to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

/// Serializes provider IDs as compact JSON (`"{}"` when empty).
pub fn provider_json<S: BuildHasher>(ids: &HashMap<String, String, S>) -> String {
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
    let compact = key.replace('-', "");
    if !is_compact_hex_uuid(&compact) || !is_standard_or_compact_uuid_shape(key) {
        return Ok(key.to_owned());
    }
    let compact_lower = compact.to_ascii_lowercase();
    let sql = bind_query(
        &format!(
            r#"SELECT "{column}" FROM "{table}" WHERE "serverId"=? AND LOWER(REPLACE("{column}",'-',''))=? ORDER BY "createdAt","id" LIMIT 1"#
        ),
        db.driver(),
    );

    let existing: Option<String> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(&sql)
                .bind(server_id)
                .bind(&compact_lower)
                .fetch_optional(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(&sql)
                .bind(server_id)
                .bind(&compact_lower)
                .fetch_optional(pool)
                .await?
        }
    };

    if let Some(found) = existing {
        return Ok(found);
    }

    Ok(format_dashed_uuid(&compact_lower))
}

fn is_standard_or_compact_uuid_shape(key: &str) -> bool {
    if key.len() == 32 {
        return true;
    }
    let bytes = key.as_bytes();
    bytes.len() == 36
        && bytes[8] == b'-'
        && bytes[13] == b'-'
        && bytes[18] == b'-'
        && bytes[23] == b'-'
}

fn format_dashed_uuid(compact_lower: &str) -> String {
    format!(
        "{}-{}-{}-{}-{}",
        &compact_lower[0..8],
        &compact_lower[8..12],
        &compact_lower[12..16],
        &compact_lower[16..20],
        &compact_lower[20..32]
    )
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

    #[test]
    fn compares_jellyfin_server_ids_across_uuid_formats() {
        let compact = "edd627c376f2402bb03cd2e31e574198";
        let dashed = "edd627c3-76f2-402b-b03c-d2e31e574198";
        assert!(same_jellyfin_server_id(compact, dashed));
        assert!(same_jellyfin_server_id(
            &compact.to_ascii_uppercase(),
            dashed
        ));
        assert!(!same_jellyfin_server_id(compact, "other-id"));
    }
}
