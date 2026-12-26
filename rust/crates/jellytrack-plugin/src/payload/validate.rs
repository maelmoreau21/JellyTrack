//! Structural bounds validation and schema version parsing.

use serde_json::{Map, Value};

/// Maximum number of items allowed in batched arrays (`users`, `items`).
pub const MAX_COLLECTION_BATCH_SIZE: usize = 10_000;

/// Maximum JSON nesting depth permitted for incoming plugin events.
pub const MAX_JSON_DEPTH: usize = 32;

/// Maximum number of keys permitted in a single JSON object.
pub const MAX_OBJECT_FIELDS: usize = 100;

/// Maximum key name length in bytes.
pub const MAX_FIELD_NAME_LEN: usize = 128;

/// Maximum string value length in bytes.
pub const MAX_STRING_LEN: usize = 8_192;

/// Result of parsing `eventSchemaVersion` from an event payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaVersion {
    /// Field was absent or `null`.
    Missing,
    /// Field was present but not a positive integer.
    Invalid,
    /// Field was a valid positive integer.
    Valid(i32),
}

/// Validates structural depth, key/array/string bounds, and expected field types
/// on an incoming plugin event JSON object.
pub fn validate_payload(payload: &Map<String, Value>) -> Result<(), String> {
    validate_object(payload, 0)?;

    for key in [
        "user",
        "User",
        "media",
        "Media",
        "session",
        "Session",
        "server",
        "Server",
        "metadata",
        "Metadata",
        "pluginMetrics",
        "PluginMetrics",
    ] {
        if let Some(value) = payload.get(key)
            && !value.is_null()
            && !value.is_object()
        {
            return Err(format!("Field \"{key}\" must be an object."));
        }
    }

    for key in ["users", "Users", "items", "Items"] {
        if let Some(value) = payload.get(key)
            && !value.is_null()
        {
            match value.as_array() {
                Some(items) if items.len() <= MAX_COLLECTION_BATCH_SIZE => {}
                _ => {
                    return Err(format!(
                        "Field \"{key}\" must be an array of at most {MAX_COLLECTION_BATCH_SIZE} items."
                    ));
                }
            }
        }
    }

    Ok(())
}

fn validate_object(map: &Map<String, Value>, depth: usize) -> Result<(), String> {
    if depth > MAX_JSON_DEPTH {
        return Err("Event JSON is nested too deeply.".to_owned());
    }
    if map.len() > MAX_OBJECT_FIELDS {
        return Err("Too many event fields.".to_owned());
    }
    for (key, item) in map {
        if key.len() > MAX_FIELD_NAME_LEN {
            return Err("Invalid field name.".to_owned());
        }
        validate_json_value(item, depth + 1).map_err(|err| format!("Field \"{key}\": {err}"))?;
    }
    Ok(())
}

/// Validates a nested JSON value against depth, size, and string length limits.
pub fn validate_json_value(value: &Value, depth: usize) -> Result<(), String> {
    if depth > MAX_JSON_DEPTH {
        return Err("Event JSON is nested too deeply.".to_owned());
    }
    match value {
        Value::Object(map) => validate_object(map, depth),
        Value::Array(items) => {
            if items.len() > MAX_COLLECTION_BATCH_SIZE {
                return Err(format!(
                    "Event arrays may contain at most {MAX_COLLECTION_BATCH_SIZE} items."
                ));
            }
            for item in items {
                validate_json_value(item, depth + 1)?;
            }
            Ok(())
        }
        Value::String(text) => {
            if text.len() > MAX_STRING_LEN {
                return Err(format!(
                    "Event strings may contain at most {MAX_STRING_LEN} bytes."
                ));
            }
            Ok(())
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => Ok(()),
    }
}

/// Parses `eventSchemaVersion` / `schemaVersion`, requiring a positive integer.
pub fn schema_version(payload: &Map<String, Value>) -> SchemaVersion {
    for key in [
        "eventSchemaVersion",
        "EventSchemaVersion",
        "schemaVersion",
        "SchemaVersion",
    ] {
        let Some(value) = payload.get(key) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        return match value {
            Value::Number(num) => match num.as_i64() {
                Some(n) if n > 0 => {
                    i32::try_from(n).map_or(SchemaVersion::Invalid, SchemaVersion::Valid)
                }
                _ => SchemaVersion::Invalid,
            },
            Value::String(text) => match text.trim().parse::<i32>() {
                Ok(n) if n > 0 => SchemaVersion::Valid(n),
                _ => SchemaVersion::Invalid,
            },
            _ => SchemaVersion::Invalid,
        };
    }
    SchemaVersion::Missing
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn validates_nested_objects_arrays_and_limits() {
        let ok = json!({
            "event": "Heartbeat",
            "eventSchemaVersion": 3,
            "user": { "jellyfinUserId": "u1" },
            "users": [{ "id": "u1", "name": "Alice" }]
        });
        assert!(validate_payload(ok.as_object().unwrap()).is_ok());

        let bad_user = json!({ "user": "not-an-object" });
        assert!(validate_payload(bad_user.as_object().unwrap()).is_err());

        let oversized_users = json!({
            "users": vec![Value::Null; MAX_COLLECTION_BATCH_SIZE + 1]
        });
        assert!(validate_payload(oversized_users.as_object().unwrap()).is_err());

        let long_string = json!({ "title": "a".repeat(MAX_STRING_LEN + 1) });
        assert!(validate_payload(long_string.as_object().unwrap()).is_err());
    }

    #[test]
    fn parses_schema_versions() {
        let p = json!({ "eventSchemaVersion": 3 });
        assert_eq!(
            schema_version(p.as_object().unwrap()),
            SchemaVersion::Valid(3)
        );

        let bad = json!({ "eventSchemaVersion": 3.5 });
        assert_eq!(
            schema_version(bad.as_object().unwrap()),
            SchemaVersion::Invalid
        );

        let missing = json!({ "event": "Heartbeat" });
        assert_eq!(
            schema_version(missing.as_object().unwrap()),
            SchemaVersion::Missing
        );
    }
}
