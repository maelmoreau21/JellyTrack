//! Incoming Jellyfin plugin event payloads, strict structural validation,
//! and flexible field extraction matching Go's `internal/plugin/payload.go`
//! and `jellyfin-plugin-JellyTrack`'s JSON contracts.

use std::net::IpAddr;

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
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

/// Typed user snapshot emitted by `jellyfin-plugin-JellyTrack`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventUser {
    /// Jellyfin user identifier.
    #[serde(default)]
    pub jellyfin_user_id: String,
    /// Optional Jellyfin username.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// Typed media snapshot emitted by `jellyfin-plugin-JellyTrack`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventMedia {
    /// Jellyfin item identifier.
    #[serde(default)]
    pub jellyfin_media_id: String,
    /// Optional title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional item type (`"Movie"`, `"Episode"`, `"Audio"`, ...).
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// Optional Jellyfin collection type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_type: Option<String>,
    /// Optional series name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_name: Option<String>,
    /// Optional season name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season_name: Option<String>,
    /// Optional album name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_name: Option<String>,
    /// Optional album artist.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    /// Associated genres.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
    /// Optional video resolution label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    /// Runtime duration in milliseconds.
    #[serde(default)]
    pub duration_ms: i64,
    /// Optional parent item ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// Optional library display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_name: Option<String>,
    /// Optional artist name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
}

/// Typed playback session snapshot emitted by `jellyfin-plugin-JellyTrack`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSession {
    /// Jellyfin session identifier.
    #[serde(default)]
    pub session_id: String,
    /// Optional client application name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,
    /// Optional device name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    /// Optional play method (`"DirectPlay"`, `"DirectStream"`, `"Transcode"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play_method: Option<String>,
    /// Optional client IP address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip_address: Option<String>,
    /// Optional video codec.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_codec: Option<String>,
    /// Optional audio codec.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_codec: Option<String>,
    /// Optional audio language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_language: Option<String>,
    /// Optional subtitle language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_language: Option<String>,
    /// Optional subtitle codec.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_codec: Option<String>,
    /// Optional transcode frames per second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcode_fps: Option<f64>,
    /// Optional stream bitrate in bps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<i64>,
    /// Playback position in Jellyfin ticks (10,000 ticks = 1 ms).
    #[serde(default)]
    pub position_ticks: i64,
    /// Optional pause state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_paused: Option<bool>,
    /// Optional playback speed multiplier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playback_rate: Option<f64>,
}

/// Typed plugin metrics nested inside `Heartbeat` events.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatPluginMetrics {
    /// Current retry queue depth.
    #[serde(default)]
    pub queue_depth: i64,
    /// Number of delivery retries.
    #[serde(default)]
    pub retries: i64,
    /// Optional last HTTP status code returned by JellyTrack.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_http_code: Option<i64>,
    /// Number of coalesced progress events.
    #[serde(default)]
    pub coalesced_progress_events: i64,
}

/// Typed item entry emitted inside `LibraryChanged` events.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryItem {
    /// Jellyfin item identifier.
    #[serde(default)]
    pub jellyfin_media_id: String,
    /// Optional title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional item type.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// Optional collection type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_type: Option<String>,
    /// Associated genres.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
    /// Optional video resolution label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    /// Runtime duration in milliseconds.
    #[serde(default)]
    pub duration_ms: i64,
    /// Optional parent item ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// Optional library display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_name: Option<String>,
    /// Optional artist name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
}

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

/// Returns the first matching nested JSON object, or an empty owned map.
pub fn object_value(payload: &Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    for key in keys {
        if let Some(Value::Object(map)) = payload.get(*key) {
            return map.clone();
        }
    }
    Map::new()
}

/// Returns a slice of the first matching JSON array field.
pub fn array_value<'a>(payload: &'a Map<String, Value>, keys: &[&str]) -> &'a [Value] {
    for key in keys {
        if let Some(Value::Array(items)) = payload.get(*key) {
            return items.as_slice();
        }
    }
    &[]
}

/// Returns the first matching trimmed string field, or an empty string.
pub fn string_value(payload: &Map<String, Value>, keys: &[&str]) -> String {
    for key in keys {
        if let Some(Value::String(text)) = payload.get(*key) {
            return text.trim().to_owned();
        }
    }
    String::new()
}

/// Alias for [`string_value`] matching Go's `firstString`.
pub fn first_string(payload: &Map<String, Value>, keys: &[&str]) -> String {
    string_value(payload, keys)
}

/// Returns `true` if any of `keys` exists in `payload`.
pub fn has_object_key(payload: &Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter().any(|key| payload.contains_key(*key))
}

/// Extracts an integer from the first matching key (accepting JSON ints, rounded
/// finite floats, or base-10 numeric strings).
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
pub fn integer_value(payload: &Map<String, Value>, keys: &[&str]) -> i64 {
    for key in keys {
        match payload.get(*key) {
            Some(Value::Number(num)) => {
                if let Some(n) = num.as_i64() {
                    return n;
                }
                if let Some(u) = num.as_u64() {
                    return i64::try_from(u).unwrap_or(i64::MAX);
                }
                if let Some(f) = num.as_f64()
                    && f.is_finite()
                    && f >= i64::MIN as f64
                    && f <= i64::MAX as f64
                {
                    return f.round() as i64;
                }
            }
            Some(Value::String(text)) => {
                return text.trim().parse::<i64>().unwrap_or(0);
            }
            _ => {}
        }
    }
    0
}

/// Extracts a boolean from the first matching key.
pub fn bool_value(payload: &Map<String, Value>, keys: &[&str]) -> bool {
    for key in keys {
        if let Some(Value::Bool(b)) = payload.get(*key) {
            return *b;
        }
    }
    false
}

/// Parses a playback speed multiplier in `[0.25, 4.0]` from `metadata`, `payload`, or `session`.
pub fn parse_rate(
    payload: &Map<String, Value>,
    session: &Map<String, Value>,
    metadata: Option<&Map<String, Value>>,
) -> Option<f64> {
    let sources: [Option<&Map<String, Value>>; 3] = [metadata, Some(payload), Some(session)];
    let keys = [
        "toRate",
        "rate",
        "playbackRate",
        "PlaybackRate",
        "playbackSpeed",
        "PlaybackSpeed",
        "speed",
        "Speed",
    ];
    for source in sources.into_iter().flatten() {
        for key in keys {
            let parsed = match source.get(key) {
                Some(Value::Number(num)) => num.as_f64(),
                Some(Value::String(text)) => text
                    .trim()
                    .strip_prefix('x')
                    .unwrap_or(text.trim())
                    .parse::<f64>()
                    .ok(),
                _ => None,
            };
            if let Some(value) = parsed
                && value.is_finite()
                && (0.25..=4.0).contains(&value)
            {
                return Some(value);
            }
        }
    }
    None
}

/// Formats a millisecond offset as `H:MM:SS` or `M:SS`.
pub fn position_label(ms: i64) -> String {
    let clamped = ms.max(0);
    let total = clamped / 1000;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Trims a string and converts empty values into `None`.
pub fn nullable_string(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Returns the first whitespace-delimited token of `value`, or an empty string.
pub fn first_word(value: &str) -> String {
    value.split_whitespace().next().unwrap_or("").to_owned()
}

/// Converts `0` into `None` and any non-zero integer into `Some(v)`.
pub fn nullable_int(value: i64) -> Option<i64> {
    if value == 0 { None } else { Some(value) }
}

/// Serializes `value` as compact JSON text, falling back to `"{}"` on error.
pub fn json_text<T: Serialize + ?Sized>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned())
}

/// Returns `true` if `value` is a 32-character hexadecimal compact Jellyfin UUID.
pub fn is_compact_jellyfin_uuid(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Returns `true` if `value` is a standard 36-character dashed UUID (`8-4-4-4-12`).
pub fn is_dashed_jellyfin_uuid(value: &str) -> bool {
    if value.len() != 36 {
        return false;
    }
    let bytes = value.as_bytes();
    for (idx, &byte) in bytes.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// Canonicalizes compact or dashed Jellyfin UUIDs into lowercase dashed form;
/// leaves opaque non-UUID identifiers untouched (trimmed).
pub fn normalize_id(raw: &str) -> String {
    let value = raw.trim();
    if is_compact_jellyfin_uuid(value) {
        let lower = value.to_ascii_lowercase();
        return format!(
            "{}-{}-{}-{}-{}",
            &lower[0..8],
            &lower[8..12],
            &lower[12..16],
            &lower[16..20],
            &lower[20..32]
        );
    }
    if is_dashed_jellyfin_uuid(value) {
        return value.to_ascii_lowercase();
    }
    value.to_owned()
}

/// Returns both canonical and compact (no-dash lowercase) forms of an identifier
/// for backwards-compatible SQLite/PostgreSQL lookups.
pub fn jellyfin_id_forms(value: &str) -> [String; 2] {
    let compact = value.to_ascii_lowercase().replace('-', "");
    if compact == value {
        [value.to_owned(), String::new()]
    } else {
        [value.to_owned(), compact]
    }
}

/// Parses the first comma-separated IP address from `raw` and normalizes it.
pub fn normalized_ip(raw: &str) -> Option<String> {
    let first = raw.split(',').next().unwrap_or("").trim();
    first.parse::<IpAddr>().ok().map(|ip| ip.to_string())
}

/// Extracts non-empty trimmed strings from the first matching JSON array key.
pub fn string_array(payload: &Map<String, Value>, keys: &[&str]) -> Vec<String> {
    for key in keys {
        if let Some(Value::Array(values)) = payload.get(*key) {
            let mut out = Vec::with_capacity(values.len());
            for value in values {
                if let Value::String(text) = value {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        out.push(trimmed.to_owned());
                    }
                }
            }
            return out;
        }
    }
    Vec::new()
}

/// Extracts an event observation timestamp (`observedAtUtc` or `timestamp`) in UTC.
pub fn event_time(payload: &Map<String, Value>) -> Option<DateTime<Utc>> {
    for key in ["observedAtUtc", "ObservedAtUtc", "timestamp", "Timestamp"] {
        match payload.get(key) {
            Some(Value::String(text)) => {
                if let Ok(parsed) = DateTime::parse_from_rfc3339(text.trim()) {
                    return Some(parsed.with_timezone(&Utc));
                }
            }
            Some(Value::Number(num)) => {
                if let Some(raw) = num.as_f64()
                    && let Some(ts) = unix_time(raw)
                {
                    return Some(ts);
                }
            }
            _ => {}
        }
    }
    None
}

/// Extracts an item's `dateAdded` timestamp in UTC.
pub fn event_date(payload: &Map<String, Value>) -> Option<DateTime<Utc>> {
    for key in ["dateAdded", "DateAdded"] {
        if let Some(Value::String(text)) = payload.get(key)
            && let Ok(parsed) = DateTime::parse_from_rfc3339(text.trim())
        {
            return Some(parsed.with_timezone(&Utc));
        }
    }
    None
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn unix_time(raw: f64) -> Option<DateTime<Utc>> {
    if !raw.is_finite() {
        return None;
    }
    if raw > 1e10 {
        Utc.timestamp_millis_opt(raw as i64).single()
    } else {
        let secs = raw.trunc() as i64;
        let nanos = ((raw - raw.trunc()) * 1e9) as i64;
        if nanos < 0 {
            let adj_secs = secs.checked_sub(1)?;
            let adj_nanos = (1_000_000_000 + nanos) as u32;
            Utc.timestamp_opt(adj_secs, adj_nanos).single()
        } else {
            Utc.timestamp_opt(secs, nanos as u32).single()
        }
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

/// Returns `Some(max(0, v))` when any key is present in `payload`, or `None` otherwise.
pub fn non_negative_integer(payload: &Map<String, Value>, keys: &[&str]) -> Option<i64> {
    if !has_object_key(payload, keys) {
        return None;
    }
    Some(integer_value(payload, keys).max(0))
}

#[cfg(test)]
mod tests {
    use chrono::Datelike;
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
    fn normalizes_uuid_forms_and_preserves_opaque_ids() {
        assert_eq!(
            normalize_id("AABBCCDDEEFF00112233445566778899"),
            "aabbccdd-eeff-0011-2233-445566778899"
        );
        assert_eq!(
            normalize_id("AABBCCDD-EEFF-0011-2233-445566778899"),
            "aabbccdd-eeff-0011-2233-445566778899"
        );
        assert_eq!(normalize_id("Server-A"), "Server-A");
        assert_eq!(
            jellyfin_id_forms("aabbccdd-eeff-0011-2233-445566778899"),
            [
                "aabbccdd-eeff-0011-2233-445566778899".to_owned(),
                "aabbccddeeff00112233445566778899".to_owned(),
            ]
        );
    }

    #[test]
    fn parses_timestamps_schema_versions_and_rates() {
        let p = json!({ "observedAtUtc": "2026-05-28T12:00:00Z", "eventSchemaVersion": 3 });
        let map = p.as_object().unwrap();
        let ts = event_time(map).unwrap();
        assert_eq!(ts.year(), 2026);
        assert_eq!(schema_version(map), SchemaVersion::Valid(3));

        let bad_schema = json!({ "eventSchemaVersion": 3.5 });
        assert_eq!(
            schema_version(bad_schema.as_object().unwrap()),
            SchemaVersion::Invalid
        );

        let missing = json!({ "event": "Heartbeat" });
        assert_eq!(
            schema_version(missing.as_object().unwrap()),
            SchemaVersion::Missing
        );

        let meta = json!({ "toRate": "x1.5" });
        let empty = Map::new();
        assert_eq!(parse_rate(&empty, &empty, meta.as_object()), Some(1.5));
        assert_eq!(position_label(3_661_000), "1:01:01");
        assert_eq!(position_label(65_000), "1:05");
    }
}
