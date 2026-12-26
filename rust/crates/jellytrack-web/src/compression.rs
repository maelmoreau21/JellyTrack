//! Selective gzip compression middleware for successful JSON API responses.
//!
//! Mirrors Go's `web/api_compression.go` and `web/assets.go:acceptsGzip`.

use std::io::Write;

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, VARY};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use flate2::Compression;
use flate2::write::GzEncoder;

const MAX_COMPRESSIBLE_BODY_BYTES: usize = 64 * 1024 * 1024;

const EXCLUDED_API_PREFIXES: &[&str] = &[
    "/api/logs/export",
    "/api/logs/system/download",
    "/api/backup/",
    "/api/admin/library-repair-backup/",
    "/api/jellyfin/image",
    "/api/jellyfin/user-image",
    "/api/auth/",
    "/api/plugin/",
    "/api/webhook/",
];

/// Returns `true` if `path` is eligible for dynamic JSON API gzip compression.
///
/// Mirrors Go's `compressiblePath(path)`.
pub fn compressible_path(path: &str) -> bool {
    if !path.starts_with("/api/") || path == "/api/dashboard/live" || path == "/api/health" {
        return false;
    }
    !EXCLUDED_API_PREFIXES
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

/// Parses an HTTP `Accept-Encoding` header for `gzip` (or `*`) with `q > 0`.
///
/// Mirrors Go's `acceptsGzip(header)`.
pub fn accepts_gzip(header: &str) -> bool {
    let mut wildcard = false;
    for item in header.split(',') {
        let mut parts = item.split(';');
        let encoding = parts.next().map_or("", str::trim);
        let mut quality = 1.0_f64;
        for param in parts {
            if let Some((k, v)) = param.trim().split_once('=')
                && k == "q"
            {
                quality = match v.parse::<f64>() {
                    Ok(q) if (0.0..=1.0).contains(&q) => q,
                    _ => 0.0,
                };
            }
        }
        if encoding == "gzip" {
            return quality > 0.0;
        }
        if encoding == "*" {
            wildcard = quality > 0.0;
        }
    }
    wildcard
}

/// Axum middleware compressing `200 OK` `application/json*` GET responses on eligible `/api/*` paths.
pub async fn compress_api_middleware(req: Request, next: Next) -> Response {
    if req.method() != Method::GET || !compressible_path(req.uri().path()) {
        return next.run(req).await;
    }

    let client_accepts_gzip = req
        .headers()
        .get(ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(accepts_gzip);

    let mut response = next.run(req).await;
    response
        .headers_mut()
        .append(VARY, HeaderValue::from_static("Accept-Encoding"));

    if !client_accepts_gzip || response.status() != StatusCode::OK {
        return response;
    }

    let is_json = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("application/json"));
    let already_encoded = response.headers().contains_key(CONTENT_ENCODING);

    if !is_json || already_encoded {
        return response;
    }

    let (mut parts, body) = response.into_parts();
    let Ok(raw_bytes) = to_bytes(body, MAX_COMPRESSIBLE_BODY_BYTES).await else {
        return Response::from_parts(parts, Body::empty());
    };

    let mut encoder = GzEncoder::new(
        Vec::with_capacity((raw_bytes.len() / 2).max(64)),
        Compression::fast(),
    );
    if encoder.write_all(&raw_bytes).is_err() {
        return Response::from_parts(parts, Body::from(raw_bytes));
    }
    let Ok(compressed) = encoder.finish() else {
        return Response::from_parts(parts, Body::from(raw_bytes));
    };

    parts.headers.remove(CONTENT_LENGTH);
    parts
        .headers
        .insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    Response::from_parts(parts, Body::from(compressed))
}

#[cfg(test)]
mod tests {
    use super::{accepts_gzip, compressible_path};

    #[test]
    fn compressible_path_matches_go_rules() {
        assert!(compressible_path("/api/dashboard"));
        assert!(compressible_path("/api/history"));
        assert!(!compressible_path("/api/health"));
        assert!(!compressible_path("/api/dashboard/live"));
        assert!(!compressible_path("/api/logs/export"));
        assert!(!compressible_path("/api/logs/system/download"));
        assert!(!compressible_path("/api/backup/export"));
        assert!(!compressible_path("/api/admin/library-repair-backup/a.jtb"));
        assert!(!compressible_path("/api/jellyfin/image"));
        assert!(!compressible_path("/api/jellyfin/user-image"));
        assert!(!compressible_path("/api/auth/me"));
        assert!(!compressible_path("/api/plugin/events"));
        assert!(!compressible_path("/api/webhook/jellyfin"));
        assert!(!compressible_path("/"));
    }

    #[test]
    fn accepts_gzip_respects_q_values() {
        assert!(accepts_gzip("gzip, deflate, br"));
        assert!(accepts_gzip("br;q=1.0, gzip;q=0.5"));
        assert!(!accepts_gzip("gzip;q=0, *;q=1"));
        assert!(accepts_gzip("*;q=0.8"));
        assert!(!accepts_gzip("*;q=0"));
        assert!(!accepts_gzip("br"));
    }
}
