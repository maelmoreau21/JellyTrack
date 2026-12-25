//! Origin verification, base URL detection, secure cookie attributes, and cookie helpers.
//!
//! Mirrors Go's `SameOrigin`, `extractOrigin`, `detectBaseURL`, and `cookieSecure`.

use std::fmt::Write as _;

use axum::http::{HeaderMap, Uri, header};
use chrono::{DateTime, Utc};
use jellytrack_core::requestip::{client_ip_with, trusted_peer_with};
use url::Url;

use crate::password::first_non_empty;

/// Extracts a normalized `scheme://host[:port]` origin from a URL string.
pub fn extract_origin(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return String::new();
    };
    let Some(host) = parsed.host_str() else {
        return String::new();
    };
    if host.is_empty() {
        return String::new();
    }
    let scheme = if parsed.scheme().is_empty() {
        "http"
    } else {
        parsed.scheme()
    };
    match parsed.port() {
        Some(port) => format!("{scheme}://{host}:{port}").to_ascii_lowercase(),
        None => format!("{scheme}://{host}").to_ascii_lowercase(),
    }
}

/// Resolves the HTTP `Host` string from request headers or URI authority.
pub fn request_host(headers: &HeaderMap, uri: &Uri) -> String {
    if let Some(host) = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return host.to_owned();
    }
    uri.authority().map_or_default(|a| a.as_str().to_owned())
}

/// Extracts the client IP from HTTP headers and peer address using the current environment.
pub fn client_ip_from_headers(remote_addr: &str, headers: &HeaderMap) -> String {
    client_ip_from_headers_with(remote_addr, headers, |k| std::env::var(k).ok())
}

/// Custom-env variant of [`client_ip_from_headers`].
pub fn client_ip_from_headers_with<F>(remote_addr: &str, headers: &HeaderMap, get: F) -> String
where
    F: Fn(&str) -> Option<String>,
{
    let xff_values: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    let real_ip = headers.get("x-real-ip").and_then(|v| v.to_str().ok());
    client_ip_with(remote_addr, &xff_values, real_ip, get)
}

/// Validates that a mutating request comes from an allowed same-origin source.
///
/// Mirrors Go's `SameOrigin`: `X-Forwarded-Host` is honored ONLY when `remote_addr`
/// belongs to a trusted proxy peer (`TRUST_PROXY_HEADERS` + `TRUSTED_PROXY_CIDRS`).
pub fn same_origin(headers: &HeaderMap, host: &str, remote_addr: &str) -> bool {
    same_origin_with(headers, host, remote_addr, |k| std::env::var(k).ok())
}

/// Custom-env variant of [`same_origin`] for deterministic testing.
pub fn same_origin_with<F>(headers: &HeaderMap, host: &str, remote_addr: &str, get: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    let origin_header = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get(header::REFERER)
                .and_then(|v| v.to_str().ok())
                .filter(|s| !s.is_empty())
        });

    let Some(origin_header) = origin_header else {
        return get("ALLOW_MISSING_ORIGIN_FOR_MUTATIONS")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    };

    let request_origin = extract_origin(origin_header);
    if request_origin.is_empty() {
        return false;
    }

    if !host.is_empty()
        && (request_origin.eq_ignore_ascii_case(&format!("http://{host}"))
            || request_origin.eq_ignore_ascii_case(&format!("https://{host}")))
    {
        return true;
    }

    if let Some(forwarded_host) = headers
        .get("x-forwarded-host")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && trusted_peer_with(remote_addr, &get)
    {
        for fh in forwarded_host.split(',') {
            let fh = fh.trim();
            if request_origin.eq_ignore_ascii_case(&format!("http://{fh}"))
                || request_origin.eq_ignore_ascii_case(&format!("https://{fh}"))
            {
                return true;
            }
        }
    }

    for env_key in [
        "JELLYTRACK_URL",
        "AUTH_URL",
        "AUTH_TRUSTED_ORIGIN",
        "AUTH_TRUSTED_ORIGINS",
        "JELLYGATE_URL",
    ] {
        if let Some(val) = get(env_key) {
            for item in val.split(',') {
                let candidate = extract_origin(item);
                if !candidate.is_empty() && request_origin.eq_ignore_ascii_case(&candidate) {
                    return true;
                }
            }
        }
    }

    false
}

/// Detects the public base URL used for OIDC callbacks.
///
/// Mirrors Go's `detectBaseURL`.
pub fn detect_base_url(
    headers: Option<&HeaderMap>,
    host: &str,
    remote_addr: &str,
    is_tls: bool,
) -> String {
    detect_base_url_with(headers, host, remote_addr, is_tls, |k| {
        std::env::var(k).ok()
    })
}

/// Custom-env variant of [`detect_base_url`] for deterministic testing.
pub fn detect_base_url_with<F>(
    headers: Option<&HeaderMap>,
    host: &str,
    remote_addr: &str,
    is_tls: bool,
    get: F,
) -> String
where
    F: Fn(&str) -> Option<String>,
{
    let j_url = get("JELLYTRACK_URL");
    let a_url = get("AUTH_URL");
    let n_url = get("NEXTAUTH_URL");
    let base = first_non_empty(&[j_url.as_deref(), a_url.as_deref(), n_url.as_deref()])
        .trim_end_matches('/')
        .to_owned();

    if !base.is_empty() && !base.contains("localhost:3000") && !base.contains("127.0.0.1:3000") {
        return base;
    }

    if let Some(hdrs) = headers {
        let trusted = trusted_peer_with(remote_addr, &get);
        let mut resolved_host = if trusted {
            hdrs.get("x-forwarded-host")
                .and_then(|v| v.to_str().ok())
                .map_or_default(str::trim)
                .to_owned()
        } else {
            String::new()
        };
        if resolved_host.is_empty() {
            host.clone_into(&mut resolved_host);
        }
        if let Some((first_host, _)) = resolved_host.split_once(',') {
            resolved_host = first_host.trim().to_owned();
        }

        let mut proto = if trusted {
            hdrs.get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .map_or_default(str::trim)
                .to_owned()
        } else {
            String::new()
        };
        if proto.is_empty() {
            if is_tls { "https" } else { "http" }.clone_into(&mut proto);
        }
        if let Some((first_proto, _)) = proto.split_once(',') {
            proto = first_proto.trim().to_owned();
        }

        if !resolved_host.is_empty() {
            return format!("{proto}://{resolved_host}");
        }
    }

    if !base.is_empty() {
        return base;
    }
    "http://localhost:3000".to_owned()
}

/// Determines whether session/OIDC cookies should carry the `Secure` attribute.
///
/// Mirrors Go's `Manager.cookieSecure`.
pub fn cookie_secure(headers: Option<&HeaderMap>, remote_addr: &str, is_tls: bool) -> bool {
    cookie_secure_with(headers, remote_addr, is_tls, |k| std::env::var(k).ok())
}

/// Custom-env variant of [`cookie_secure`] for deterministic testing.
pub fn cookie_secure_with<F>(
    headers: Option<&HeaderMap>,
    remote_addr: &str,
    is_tls: bool,
    get: F,
) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(raw) = get("COOKIE_SECURE") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.eq_ignore_ascii_case("true") || trimmed == "1";
        }
    }
    if is_tls {
        return true;
    }
    if let Some(hdrs) = headers
        && trusted_peer_with(remote_addr, &get)
        && let Some(proto_raw) = hdrs.get("x-forwarded-proto").and_then(|v| v.to_str().ok())
    {
        let proto = proto_raw.split(',').next().map_or_default(str::trim);
        if proto.eq_ignore_ascii_case("https") {
            return true;
        }
    }
    get("JELLYTRACK_URL").is_some_and(|v| v.trim().to_ascii_lowercase().starts_with("https://"))
}

/// Extracts the value of the first cookie named `name` from `Cookie` request headers.
pub fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for header_val in headers.get_all(header::COOKIE) {
        let Ok(raw) = header_val.to_str() else {
            continue;
        };
        for part in raw.split(';') {
            let trimmed = part.trim();
            if let Some((k, v)) = trimmed.split_once('=')
                && k.trim() == name
            {
                let value = v.trim();
                let unquoted = value
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or(value);
                return Some(unquoted.to_owned());
            }
        }
    }
    None
}

/// `SameSite` cookie policy attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SameSite {
    /// `SameSite=Lax`.
    Lax,
    /// `SameSite=Strict`.
    Strict,
    /// `SameSite=None`.
    None,
}

impl SameSite {
    fn as_str(self) -> &'static str {
        match self {
            Self::Lax => "Lax",
            Self::Strict => "Strict",
            Self::None => "None",
        }
    }
}

/// Attributes used to format an RFC 6265 `Set-Cookie` header value.
#[derive(Debug, Clone)]
pub struct CookieOptions<'a> {
    /// Cookie path (for example `"/"` or `"/api/auth"`).
    pub path: &'a str,
    /// Optional explicit UTC expiry timestamp.
    pub expires: Option<DateTime<Utc>>,
    /// Optional `Max-Age` in seconds (negative deletes immediately via `Max-Age=0`).
    pub max_age: Option<i64>,
    /// Whether `HttpOnly` is set.
    pub http_only: bool,
    /// Whether `Secure` is set.
    pub secure: bool,
    /// `SameSite` attribute.
    pub same_site: SameSite,
}

/// Formats a `Set-Cookie` header string with `HttpOnly`, `SameSite`, `Secure`, `Path`,
/// `Expires`, and `Max-Age`.
pub fn build_set_cookie(name: &str, value: &str, opts: &CookieOptions<'_>) -> String {
    let mut out = format!("{name}={value}; Path={}", opts.path);
    if let Some(expires) = opts.expires {
        let formatted = expires.format("%a, %d %b %Y %H:%M:%S GMT");
        let _ = write!(out, "; Expires={formatted}");
    }
    if let Some(max_age) = opts.max_age {
        if max_age < 0 {
            out.push_str("; Max-Age=0");
        } else {
            let _ = write!(out, "; Max-Age={max_age}");
        }
    }
    if opts.http_only {
        out.push_str("; HttpOnly");
    }
    if opts.secure {
        out.push_str("; Secure");
    }
    let _ = write!(out, "; SameSite={}", opts.same_site.as_str());
    out
}
