//! Embedded Svelte 5 static assets, pre-compressed cache, SPA fallback, and security headers.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::header::{
    ACCEPT_ENCODING, ALLOW, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, ETAG, IF_NONE_MATCH,
    RANGE, VARY,
};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use flate2::Compression;
use flate2::write::GzEncoder;
use include_dir::{Dir, include_dir};
use sha2::{Digest, Sha256};

use crate::compression::accepts_gzip;

static EMBEDDED_SVELTE: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../../web/svelte");

const PAGE_METHOD_NOT_ALLOWED_BODY: &str = r#"{"error":"This address is a JellyTrack page and records nothing. Plugin events go to /api/plugin/events: use only the base address in the plugin."}"#;

#[derive(Debug, Clone)]
struct PrecompressedAsset {
    plain: Bytes,
    compressed: Option<Bytes>,
    etag: HeaderValue,
    gzip_etag: HeaderValue,
    etag_str: String,
    gzip_etag_str: String,
    content_type: &'static str,
}

#[derive(Debug)]
enum AssetSource {
    Disk(PathBuf),
    Embedded(&'static Dir<'static>),
}

/// Static asset store with startup gzip pre-compression for public JS/CSS/JSON/SVG bundles.
#[derive(Debug)]
pub struct StaticAssets {
    source: AssetSource,
    precompressed: HashMap<String, PrecompressedAsset>,
}

static DEFAULT_ASSETS: OnceLock<Arc<StaticAssets>> = OnceLock::new();

impl StaticAssets {
    /// Returns the shared process-wide static asset store (disk `web/svelte` or `svelte`, else embedded).
    pub fn global() -> Arc<Self> {
        Arc::clone(DEFAULT_ASSETS.get_or_init(|| Arc::new(Self::load_default())))
    }

    /// Loads static assets preferring disk `web/svelte` -> `svelte` -> embedded bundle.
    pub fn load_default() -> Self {
        if Path::new("web/svelte").is_dir() {
            Self::from_disk(PathBuf::from("web/svelte"))
        } else if Path::new("svelte").is_dir() {
            Self::from_disk(PathBuf::from("svelte"))
        } else {
            Self::from_embedded(&EMBEDDED_SVELTE)
        }
    }

    /// Loads static assets from an on-disk directory.
    pub fn from_disk(root: PathBuf) -> Self {
        let mut precompressed = HashMap::new();
        for subdir in ["assets", "_app"] {
            let dir_path = root.join(subdir);
            collect_disk_assets(&root, &dir_path, &mut precompressed);
        }
        Self {
            source: AssetSource::Disk(root),
            precompressed,
        }
    }

    /// Loads static assets from the compile-time embedded `web/svelte` bundle.
    pub fn from_embedded(dir: &'static Dir<'static>) -> Self {
        let mut precompressed = HashMap::new();
        for subdir in ["assets", "_app"] {
            if let Some(sub) = dir.get_dir(subdir) {
                collect_embedded_assets(sub, &mut precompressed);
            }
        }
        Self {
            source: AssetSource::Embedded(dir),
            precompressed,
        }
    }

    fn read_raw(&self, rel_path: &str) -> Option<Vec<u8>> {
        let clean = sanitize_relative_path(rel_path)?;
        match &self.source {
            AssetSource::Disk(root) => {
                let full = root.join(&clean);
                if full.is_file() {
                    std::fs::read(full).ok()
                } else {
                    None
                }
            }
            AssetSource::Embedded(dir) => dir
                .get_file(clean.to_string_lossy().replace('\\', "/"))
                .map(|file| file.contents().to_vec()),
        }
    }

    /// Handles a non-`/api/` HTTP request (static asset or SPA fallback).
    pub fn serve(&self, req: &Request) -> Response {
        let url_path = req.uri().path();
        let trimmed = url_path.trim_start_matches('/');
        let method = req.method();

        if (method == Method::GET || method == Method::HEAD)
            && let Some(asset) = self.precompressed.get(url_path)
        {
            return serve_precompressed(req, url_path, asset);
        }

        if !trimmed.is_empty() {
            if let Some(bytes) = self.read_raw(trimmed) {
                let ct = mime_for_path(trimmed);
                return serve_bytes(method, ct, bytes, None);
            }
            if trimmed.starts_with("assets/") || trimmed.starts_with("_app/") {
                return (StatusCode::NOT_FOUND, "404 page not found\n").into_response();
            }
        }

        if method != Method::GET && method != Method::HEAD {
            let mut resp =
                (StatusCode::METHOD_NOT_ALLOWED, PAGE_METHOD_NOT_ALLOWED_BODY).into_response();
            resp.headers_mut()
                .insert(ALLOW, HeaderValue::from_static("GET, HEAD"));
            resp.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            );
            return resp;
        }

        if let Some(index_bytes) = self.read_raw("index.html") {
            return serve_bytes(method, "text/html; charset=utf-8", index_bytes, None);
        }

        (StatusCode::NOT_FOUND, "index.html not found").into_response()
    }
}

fn serve_precompressed(req: &Request, url_path: &str, asset: &PrecompressedAsset) -> Response {
    let use_gzip = asset.compressed.is_some()
        && !req.headers().contains_key(RANGE)
        && req
            .headers()
            .get(ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .is_some_and(accepts_gzip);

    let (data, etag_str, etag_val) = if use_gzip && let Some(ref gz) = asset.compressed {
        (gz.clone(), asset.gzip_etag_str.as_str(), &asset.gzip_etag)
    } else {
        (asset.plain.clone(), asset.etag_str.as_str(), &asset.etag)
    };

    let cache_control = asset_cache_control(url_path);
    // A proxy that compresses marks the tag as weak (`W/"..."`).
    let not_modified = req
        .headers()
        .get(IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|inm| {
            inm.split(',')
                .any(|tag| tag.trim().trim_start_matches("W/") == etag_str)
        });

    let mut resp = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else if req.method() == Method::HEAD {
        Response::new(Body::empty())
    } else {
        (StatusCode::OK, data).into_response()
    };

    let headers = resp.headers_mut();
    headers.insert(VARY, HeaderValue::from_static("Accept-Encoding"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(asset.content_type));
    if use_gzip {
        headers.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    headers.insert(ETAG, etag_val.clone());
    resp
}

fn serve_bytes(
    method: &Method,
    content_type: &'static str,
    bytes: Vec<u8>,
    cache_control: Option<&'static str>,
) -> Response {
    let mut resp = if method == Method::HEAD {
        Response::new(Body::empty())
    } else {
        (StatusCode::OK, bytes).into_response()
    };
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Some(cc) = cache_control {
        resp.headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static(cc));
    }
    resp
}

fn build_precompressed(path: &str, data: Vec<u8>) -> PrecompressedAsset {
    let mut encoder = GzEncoder::new(Vec::with_capacity(data.len() / 2), Compression::best());
    let compressed = if encoder.write_all(&data).is_ok() {
        encoder
            .finish()
            .ok()
            .filter(|gz| gz.len() < data.len())
            .map(Bytes::from)
    } else {
        None
    };

    let digest = hex::encode(Sha256::digest(&data));
    let etag_str = format!("\"{digest}\"");
    let gzip_etag_str = format!("\"{digest}-gzip\"");
    let etag =
        HeaderValue::from_str(&etag_str).unwrap_or_else(|_| HeaderValue::from_static("\"\""));
    let gzip_etag =
        HeaderValue::from_str(&gzip_etag_str).unwrap_or_else(|_| HeaderValue::from_static("\"\""));
    PrecompressedAsset {
        plain: Bytes::from(data),
        compressed,
        etag,
        gzip_etag,
        etag_str,
        gzip_etag_str,
        content_type: mime_for_path(path),
    }
}

fn is_precompressible_ext(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("js")
                || ext.eq_ignore_ascii_case("css")
                || ext.eq_ignore_ascii_case("json")
                || ext.eq_ignore_ascii_case("svg")
        })
}

fn collect_disk_assets(root: &Path, dir: &Path, out: &mut HashMap<String, PrecompressedAsset>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_disk_assets(root, &path, out);
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let url_path = format!("/{}", rel.to_string_lossy().replace('\\', "/"));
            if is_precompressible_ext(&url_path)
                && let Ok(data) = std::fs::read(&path)
            {
                let asset = build_precompressed(&url_path, data);
                out.insert(url_path, asset);
            }
        }
    }
}

fn collect_embedded_assets(dir: &Dir<'_>, out: &mut HashMap<String, PrecompressedAsset>) {
    for file in dir.files() {
        let url_path = format!("/{}", file.path().to_string_lossy().replace('\\', "/"));
        if is_precompressible_ext(&url_path) {
            let asset = build_precompressed(&url_path, file.contents().to_vec());
            out.insert(url_path, asset);
        }
    }
    for sub in dir.dirs() {
        collect_embedded_assets(sub, out);
    }
}

fn sanitize_relative_path(raw: &str) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

/// Returns the `Cache-Control` header of an asset: only fingerprinted names are kept
/// for good, so an old script never pairs with a new release.
pub fn asset_cache_control(url_path: &str) -> &'static str {
    let is_bootstrap_js = url_path.starts_with("/_app/jellytrack-start.")
        && Path::new(url_path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("js"));
    if url_path.starts_with("/_app/immutable/") || is_bootstrap_js {
        "public, max-age=31536000, immutable"
    } else {
        "public, no-cache"
    }
}

/// Maps common web asset extensions to canonical MIME types.
pub fn mime_for_path(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Axum fallback handler serving static assets and SPA routes.
pub async fn spa_fallback(req: Request) -> Response {
    StaticAssets::global().serve(&req)
}

/// Axum middleware applying JellyTrack's standard browser security headers.
///
/// Scripts and styles come from bundled files only.
pub async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'",
        ),
    );
    headers.insert(
        HeaderName::from_static("strict-transport-security"),
        HeaderValue::from_static("max-age=63072000; includeSubDomains"),
    );
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("camera=(), geolocation=(), microphone=(), payment=(), usb=()"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::asset_cache_control;

    #[test]
    fn only_fingerprinted_assets_are_cached_for_good() {
        assert_eq!(
            asset_cache_control("/_app/immutable/chunks/abc.js"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            asset_cache_control("/_app/jellytrack-start.a1a0388c7c3da5f4.js"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(asset_cache_control("/assets/app.css"), "public, no-cache");
    }
}
