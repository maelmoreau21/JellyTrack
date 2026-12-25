//! SSRF-hardened Jellyfin media & user image proxy handlers.
//!
//! Mirrors Go's `internal/api/proxy_handlers.go`: enforces per-user library and
//! self-avatar access, blocks redirects and cloud metadata / unsafe upstream IPs,
//! whitelists image MIME types, caps response size at 16 MiB, and falls back to
//! safe SVG placeholders (or 404 when `?fallback=none`).

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::Extension;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jellytrack_auth::{Principal, jellyfin_id_forms, resolve_account};
use jellytrack_core::security::{
    require_tls_upstream, validate_safe_server_url, validate_upstream_target,
};
use jellytrack_db::{Database, bind_query};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use url::Url;

use crate::library_access::library_access_clause;
use crate::responses::{first_non_empty, query_map};
use crate::routes::media_streams::sql_rows::{SqlArg, query_scalar_i64};
use crate::state::AppState;

const PROXY_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_PROXY_IMAGE_BYTES: usize = 16 << 20;

const ALLOWED_IMAGE_TYPES: &[&str] = &["Primary", "Thumb", "Backdrop", "Banner", "Logo", "Art"];

const FALLBACK_POSTER_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="450" viewBox="0 0 300 450" fill="none">
  <rect width="300" height="450" fill="#181920"/>
  <rect x="20" y="20" width="260" height="410" rx="8" fill="#21232d" stroke="#2e3240" stroke-width="2"/>
  <circle cx="150" cy="190" r="40" fill="#2e3240"/>
  <path d="M140 175l30 15-30 15z" fill="#00a4dc"/>
  <rect x="70" y="260" width="160" height="12" rx="6" fill="#3a3f52"/>
  <rect x="100" y="285" width="100" height="8" rx="4" fill="#2e3240"/>
</svg>"##;

const FALLBACK_AVATAR_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128" fill="none">
  <rect width="128" height="128" rx="64" fill="#21232d"/>
  <circle cx="64" cy="50" r="22" fill="#3a3f52"/>
  <path d="M34 104c0-16.569 13.431-30 30-30s30 13.431 30 30" fill="#3a3f52"/>
</svg>"##;

#[derive(Debug, Clone)]
struct SafeUpstreamResolver {
    plaintext: bool,
}

impl Resolve for SafeUpstreamResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let plaintext = self.plaintext;
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let ips: Vec<IpAddr> = addrs.iter().map(SocketAddr::ip).collect();
            validate_upstream_target(&host, &ips, plaintext, require_tls_upstream())
                .map_err(|err| Box::new(err) as Box<dyn std::error::Error + Send + Sync>)?;
            let iter: Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

/// Builds a bounded, no-redirect, no-proxy, SSRF-hardened `reqwest::Client` for `url`.
pub(super) fn build_safe_http_client(url: &Url, timeout: Duration) -> Result<reqwest::Client, ()> {
    let plaintext = url.scheme() == "http";
    if let Some(host) = url.host_str() {
        let clean = host
            .strip_prefix('[')
            .unwrap_or(host)
            .strip_suffix(']')
            .unwrap_or(host);
        if let Ok(ip) = clean.parse::<IpAddr>()
            && validate_upstream_target(clean, &[ip], plaintext, require_tls_upstream()).is_err()
        {
            return Err(());
        }
    }
    reqwest::Client::builder()
        .timeout(timeout)
        .no_proxy()
        .redirect(Policy::none())
        .dns_resolver(Arc::new(SafeUpstreamResolver { plaintext }))
        .build()
        .map_err(|_| ())
}

/// Reads an HTTP response body up to `max_bytes`, failing cleanly if exceeded.
pub(super) async fn read_bounded_bytes(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, ()> {
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| ())? {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// `GET /api/jellyfin/image` (user-protected)
pub async fn jellyfin_image_proxy(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let fallback_none = query.get("fallback").map(String::as_str) == Some("none");
    let fallback = || {
        if fallback_none {
            StatusCode::NOT_FOUND.into_response()
        } else {
            serve_fallback_svg(FALLBACK_POSTER_SVG)
        }
    };

    let mut server_id = query.get("serverId").map_or("", |s| s.trim()).to_owned();
    let media_id = first_non_empty(&[
        query.get("mediaId").map(String::as_str),
        query.get("id").map(String::as_str),
        query.get("itemId").map(String::as_str),
    ]);

    let access = library_access_clause(&state, Some(&principal), "m").await;
    if access.clause != "1=1" {
        if server_id.is_empty()
            && let Some(first_arg) = access.args.first()
        {
            server_id.clone_from(first_arg);
        }
        let mut sql = format!(
            r#"SELECT COUNT(*) FROM "Media" m WHERE (m."id"=? OR m."jellyfinMediaId"=?) AND ({})"#,
            access.clause
        );
        let mut args = vec![
            SqlArg::Text(media_id.clone()),
            SqlArg::Text(media_id.clone()),
        ];
        args.extend(access.args.into_iter().map(SqlArg::Text));
        if !server_id.is_empty() {
            sql.push_str(r#" AND m."serverId"=?"#);
            args.push(SqlArg::Text(server_id.clone()));
        }
        let allowed_count = query_scalar_i64(&state.db, &sql, &args).await.unwrap_or(0);
        if allowed_count == 0 {
            return StatusCode::NOT_FOUND.into_response();
        }
    }

    let raw_image_type = first_non_empty(&[
        query.get("imageType").map(String::as_str),
        query.get("type").map(String::as_str),
    ]);
    let image_type = if ALLOWED_IMAGE_TYPES.contains(&raw_image_type.as_str()) {
        raw_image_type.as_str()
    } else {
        "Primary"
    };

    let Some((srv_url, api_key)) = resolve_image_server(&state.db, &server_id).await else {
        return fallback();
    };
    if media_id.is_empty() {
        return fallback();
    }
    let Ok(mut target_url) = validate_safe_server_url(&srv_url) else {
        return fallback();
    };
    {
        let Ok(mut segments) = target_url.path_segments_mut() else {
            return fallback();
        };
        segments.pop_if_empty();
        segments.push("Items");
        segments.push(&media_id);
        segments.push("Images");
        segments.push(image_type);
    }
    append_image_query_params(
        &mut target_url,
        &query,
        &[
            "maxWidth",
            "maxHeight",
            "width",
            "height",
            "quality",
            "tag",
            "fillWidth",
            "fillHeight",
        ],
    );

    proxy_fetch_image(target_url, api_key.as_deref())
        .await
        .unwrap_or_else(fallback)
}

/// `GET /api/jellyfin/user-image` (user-protected)
pub async fn jellyfin_user_image_proxy(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let fallback_none = query.get("fallback").map(String::as_str) == Some("none");
    let fallback = || {
        if fallback_none {
            let mut resp = StatusCode::NOT_FOUND.into_response();
            resp.headers_mut().insert(
                CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=60"),
            );
            resp
        } else {
            serve_fallback_svg(FALLBACK_AVATAR_SVG)
        }
    };

    let mut server_id = query.get("serverId").map_or("", |s| s.trim()).to_owned();
    let mut user_id = first_non_empty(&[
        query.get("userId").map(String::as_str),
        query.get("id").map(String::as_str),
    ]);

    if !principal.is_admin() {
        let Ok(identity) = resolve_account(&state.db, &principal).await else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if (!server_id.is_empty() && server_id != identity.server_id)
            || !same_jf_id(&user_id, &identity.jellyfin_user_id)
        {
            return StatusCode::NOT_FOUND.into_response();
        }
        server_id = identity.server_id;
        user_id = identity.jellyfin_user_id;
    }

    let Some((srv_url, api_key)) = resolve_image_server(&state.db, &server_id).await else {
        return fallback();
    };
    if user_id.is_empty() {
        return fallback();
    }
    let Ok(mut target_url) = validate_safe_server_url(&srv_url) else {
        return fallback();
    };
    {
        let Ok(mut segments) = target_url.path_segments_mut() else {
            return fallback();
        };
        segments.pop_if_empty();
        segments.push("Users");
        segments.push(&user_id);
        segments.push("Images");
        segments.push("Primary");
    }
    append_image_query_params(
        &mut target_url,
        &query,
        &["maxWidth", "maxHeight", "width", "height", "quality", "tag"],
    );

    proxy_fetch_image(target_url, api_key.as_deref())
        .await
        .unwrap_or_else(fallback)
}

async fn proxy_fetch_image(target_url: Url, api_key: Option<&str>) -> Option<Response> {
    let client = build_safe_http_client(&target_url, PROXY_TIMEOUT).ok()?;
    let mut req = client.get(target_url);
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        req = req.header("X-Emby-Token", key);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }

    let raw_ct = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())?;
    let media_type = raw_ct.split(';').next()?.trim().to_ascii_lowercase();
    let canonical_ct = match media_type.as_str() {
        "image/jpeg" => "image/jpeg",
        "image/png" => "image/png",
        "image/gif" => "image/gif",
        "image/webp" => "image/webp",
        "image/avif" => "image/avif",
        _ => return None,
    };

    let bytes = read_bounded_bytes(resp, MAX_PROXY_IMAGE_BYTES).await.ok()?;
    let mut out = (StatusCode::OK, bytes).into_response();
    out.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(canonical_ct));
    out.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    out.headers_mut()
        .insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    Some(out)
}

async fn resolve_image_server(db: &Database, id: &str) -> Option<(String, Option<String>)> {
    if !id.is_empty() {
        let sql = bind_query(
            r#"SELECT "url","jellyfinApiKey" FROM "Server" WHERE "id"=? OR "jellyfinServerId"=?"#,
            db.driver(),
        );
        let row: Option<(String, Option<String>)> = match db {
            Database::Sqlite(pool) => sqlx::query_as(&sql)
                .bind(id)
                .bind(id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(&sql)
                .bind(id)
                .bind(id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        };
        return row.filter(|(u, _)| !u.is_empty());
    }

    let count = query_scalar_i64(db, r#"SELECT COUNT(*) FROM "Server""#, &[])
        .await
        .ok()?;
    if count > 1 {
        return None;
    }
    if count == 1 {
        let sql = r#"SELECT "url","jellyfinApiKey" FROM "Server" WHERE "isActive"=TRUE"#;
        let row: Option<(String, Option<String>)> = match db {
            Database::Sqlite(pool) => sqlx::query_as(sql)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(sql)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        };
        return row.filter(|(u, _)| !u.is_empty());
    }

    let env_url = std::env::var("JELLYFIN_URL").ok()?;
    if env_url.is_empty() {
        return None;
    }
    let env_key = std::env::var("JELLYFIN_API_KEY").ok();
    Some((env_url, env_key))
}

fn append_image_query_params(
    url: &mut Url,
    query: &std::collections::HashMap<String, String>,
    allowed: &[&str],
) {
    let pairs: Vec<(&str, &str)> = allowed
        .iter()
        .filter_map(|&k| {
            query
                .get(k)
                .filter(|v| !v.is_empty())
                .map(|v| (k, v.as_str()))
        })
        .collect();
    if !pairs.is_empty() {
        let mut qp = url.query_pairs_mut();
        for (k, v) in pairs {
            qp.append_pair(k, v);
        }
    }
}

fn serve_fallback_svg(svg: &'static str) -> Response {
    let mut resp = (StatusCode::OK, svg).into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("image/svg+xml"));
    resp.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
    );
    resp
}

fn same_jf_id(left: &str, right: &str) -> bool {
    let left_forms = jellyfin_id_forms(left);
    let right_forms = jellyfin_id_forms(right);
    left_forms
        .iter()
        .any(|a| !a.is_empty() && right_forms.iter().any(|b| a == b))
}
