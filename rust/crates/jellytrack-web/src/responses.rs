//! Shared HTTP response, query-parsing, pagination, and SQL clause helpers.
//!
//! Mirrors Go's `internal/api/responses.go`.

use std::collections::HashMap;
use std::hash::BuildHasher;

use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jellytrack_core::config::DatabaseDriver;
use serde::Serialize;
use serde_json::json;

/// Extracts `(limit, offset)` pagination bounds matching Go's `page(r)`.
///
/// Defaults: `limit = 50` (clamped `1..=200`), `offset = 0` (clamped `0..=10_000_000`).
pub fn page<S: BuildHasher>(query: &HashMap<String, String, S>) -> (i64, i64) {
    let limit = bounded_int(query.get("limit").map(String::as_str), 50, 1, 200);
    let offset = bounded_int(query.get("offset").map(String::as_str), 0, 0, 10_000_000);
    (limit, offset)
}

/// Parses an integer string with default and inclusive `[min, max]` clamping.
pub fn bounded_int(raw: Option<&str>, default: i64, min: i64, max: i64) -> i64 {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return default;
    };
    match trimmed.parse::<i64>() {
        Ok(value) => value.clamp(min, max),
        Err(_) => min,
    }
}

/// Serializes `value` as UTF-8 JSON with `Cache-Control: no-store`.
pub fn json_response<T: Serialize + ?Sized>(status: StatusCode, value: &T) -> Response {
    let body = serde_json::to_string(value)
        .unwrap_or_else(|_| r#"{"error":"serialization failed"}"#.to_owned());
    json_raw(status, body)
}

/// Builds a raw UTF-8 JSON response with `Cache-Control: no-store`.
pub fn json_raw(status: StatusCode, body: String) -> Response {
    let mut response = (status, body).into_response();
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Builds a standard JellyTrack JSON error response `{"error": msg}`.
pub fn json_error(status: StatusCode, msg: impl Into<String>) -> Response {
    json_response(status, &json!({ "error": msg.into() }))
}

/// Returns the first non-empty trimmed string from `values`, or an empty string.
pub fn first_non_empty(values: &[Option<&str>]) -> String {
    for value in values.iter().flatten() {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    String::new()
}

/// Returns the driver-specific SQL predicate excluding libraries configured in `GlobalSettings`.
pub fn excluded_libraries_clause(driver: DatabaseDriver, media_alias: &str) -> String {
    jellytrack_jellyfin::media::excluded_libraries_clause(driver, media_alias)
}

/// Parses a JSON string array into a `Vec<String>`, returning an empty vector on empty/invalid input.
pub fn parse_string_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<String>>(trimmed).unwrap_or_default()
}

/// Decodes URL query parameters into a `HashMap<String, String>` (first value wins, matching Go's `url.Values.Get`).
pub fn query_map(uri: &Uri) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Some(raw) = uri.query() {
        for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
            map.entry(key.into_owned())
                .or_insert_with(|| value.into_owned());
        }
    }
    map
}

/// Decodes all URL query parameters preserving order and repeated keys.
pub fn query_all(uri: &Uri) -> Vec<(String, String)> {
    uri.query().map_or_default(|raw| {
        url::form_urlencoded::parse(raw.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    })
}
