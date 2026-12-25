//! Short-TTL in-memory cache for expensive admin dashboard JSON responses.
//!
//! Mirrors Go's `internal/api/dashboard_cache.go`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

/// Default dashboard response cache lifetime (30 seconds).
pub const DASHBOARD_CACHE_TTL: Duration = Duration::from_secs(30);

const MAX_CACHE_ENTRIES: usize = 32;

#[derive(Debug, Clone)]
struct CacheEntry {
    data: Vec<u8>,
    expires: Instant,
}

/// Thread-safe bounded TTL cache for serialized dashboard JSON payloads.
#[derive(Debug, Clone, Default)]
pub struct DashboardCache {
    inner: Arc<Mutex<HashMap<String, CacheEntry>>>,
}

impl DashboardCache {
    /// Returns cached payload bytes if present and not expired.
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let guard = self.inner.lock().ok()?;
        let entry = guard.get(key)?;
        if Instant::now() < entry.expires {
            Some(entry.data.clone())
        } else {
            None
        }
    }

    /// Stores serialized payload bytes for [`DASHBOARD_CACHE_TTL`].
    pub fn store(&self, key: String, data: Vec<u8>) {
        if let Ok(mut guard) = self.inner.lock() {
            if guard.len() >= MAX_CACHE_ENTRIES {
                guard.clear();
            }
            guard.insert(
                key,
                CacheEntry {
                    data,
                    expires: Instant::now() + DASHBOARD_CACHE_TTL,
                },
            );
        }
    }

    /// Evicts all cached dashboard entries.
    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.clear();
        }
    }
}

/// Writes pre-serialized dashboard JSON with `Cache-Control: private, no-store`.
pub fn dashboard_json_response(data: Vec<u8>) -> Response {
    let mut response = (StatusCode::OK, data).into_response();
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}
