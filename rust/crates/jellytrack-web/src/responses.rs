//! Shared HTTP response, query-parsing, pagination, and SQL clause helpers.

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io;
use std::path::Path;

use axum::body::{Body, Bytes};
use axum::http::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::json;
use tokio::fs::File;
use tokio::io::AsyncReadExt as _;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

pub use jellytrack_db::media::excluded_libraries_clause;

const FILE_CHUNK_BYTES: usize = 64 * 1024;

/// Extracts the `(limit, offset)` pagination bounds.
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

/// Builds a 500 JSON error with a user-facing message.
pub fn server_error(message: &str) -> Response {
    json_error(StatusCode::INTERNAL_SERVER_ERROR, message)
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

/// Streams a file: logs and database copies can be larger than the available memory.
pub async fn file_response(path: &Path) -> io::Result<Response> {
    let file = File::open(path).await?;
    // The active log keeps growing: send only what the announced length covers.
    let length = file.metadata().await?.len();
    let (sender, chunks) = mpsc::channel::<io::Result<Bytes>>(4);
    tokio::spawn(async move {
        let mut reader = file.take(length);
        loop {
            let mut chunk = vec![0; FILE_CHUNK_BYTES];
            let read = reader.read(&mut chunk).await.map(|count| {
                chunk.truncate(count);
                Bytes::from(chunk)
            });
            let finished = read.as_ref().map_or(true, Bytes::is_empty);
            if sender.send(read).await.is_err() || finished {
                break;
            }
        }
    });
    let mut response = Body::from_stream(ReceiverStream::new(chunks)).into_response();
    response
        .headers_mut()
        .insert(CONTENT_LENGTH, HeaderValue::from(length));
    Ok(response)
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

/// Parses a JSON string array into a `Vec<String>`, returning an empty vector on empty/invalid input.
pub fn parse_string_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<String>>(trimmed).unwrap_or_default()
}

/// Decodes URL query parameters into a `HashMap<String, String>` (the first value wins).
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
