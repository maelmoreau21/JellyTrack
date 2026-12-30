//! Flexible, zero-copy-first JSON field extraction helpers for plugin event payloads.

use std::net::IpAddr;

use chrono::{DateTime, TimeZone, Utc};
use serde::Serialize;
use serde_json::{Map, Value};

/// Returns a borrowed reference to the first matching nested JSON object (zero allocation).
pub fn object_ref<'a>(
    payload: &'a Map<String, Value>,
    keys: &[&str],
) -> Option<&'a Map<String, Value>> {
    for key in keys {
        if let Some(Value::Object(map)) = payload.get(*key) {
            return Some(map);
        }
    }
    None
}

/// Returns the first matching nested JSON object cloned, or an empty owned map.
pub fn object_value(payload: &Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    object_ref(payload, keys).cloned().unwrap_or_default()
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

/// Returns the first matching trimmed string slice without allocating, or `""`.
pub fn first_str<'a>(payload: &'a Map<String, Value>, keys: &[&str]) -> &'a str {
    for key in keys {
        if let Some(Value::String(text)) = payload.get(*key) {
            return text.trim();
        }
    }
    ""
}

/// Returns the first matching trimmed string field, or an empty string.
pub fn string_value(payload: &Map<String, Value>, keys: &[&str]) -> String {
    first_str(payload, keys).to_owned()
}

/// Alias for [`string_value`].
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

/// Parses the first comma-separated IP address from `raw` and normalizes it.
///
/// An IPv4 address mapped to IPv6 (`::ffff:192.0.2.1`), as dual-stack servers report
/// it, becomes plain IPv4: one client must not look like two.
pub fn normalized_ip(raw: &str) -> Option<String> {
    let first = raw.split(',').next().unwrap_or("").trim();
    let address = first.parse::<IpAddr>().ok()?;
    Some(address.to_canonical().to_string())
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
    fn mapped_ipv4_addresses_become_plain_ipv4() {
        for raw in [
            "203.0.113.10",
            "::ffff:203.0.113.10",
            " 203.0.113.10 , 10.0.0.1",
        ] {
            assert_eq!(normalized_ip(raw).as_deref(), Some("203.0.113.10"), "{raw}");
        }
        assert_eq!(normalized_ip("2001:DB8::1").as_deref(), Some("2001:db8::1"));
        assert_eq!(normalized_ip("unknown"), None);
    }

    #[test]
    fn parses_timestamps_rates_and_labels() {
        let p = json!({ "observedAtUtc": "2026-05-28T12:00:00Z" });
        let map = p.as_object().unwrap();
        let ts = event_time(map).unwrap();
        assert_eq!(ts.year(), 2026);

        let meta = json!({ "toRate": "x1.5" });
        let empty = Map::new();
        assert_eq!(parse_rate(&empty, &empty, meta.as_object()), Some(1.5));
        assert_eq!(position_label(3_661_000), "1:01:01");
        assert_eq!(position_label(65_000), "1:05");
    }
}
