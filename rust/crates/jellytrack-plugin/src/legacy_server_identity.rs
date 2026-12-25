//! Multi-server legacy alias identity verification matching Go's
//! `internal/plugin/legacy_server_identity.go`.
//!
//! Older JellyTrack installations used aliases such as `"master"` or `"srv:host"`
//! before the plugin started emitting Jellyfin's `SystemId`. This module resolves
//! such aliases ONLY by probing the administrator-configured Jellyfin URL's
//! `/System/Info/Public` endpoint without credentials or redirects.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use jellytrack_core::security::{
    require_tls_upstream, validate_safe_server_url, validate_upstream_target,
};
use jellytrack_db::Database;
use serde::Deserialize;
use tokio::net::lookup_host;
use url::Url;

use crate::catalogue::ServerInfo;
use crate::notifications::build_server_http_client;
use crate::payload::{is_compact_jellyfin_uuid, is_dashed_jellyfin_uuid, normalize_id};

/// Maximum response body size accepted from `/System/Info/Public` (64 KiB).
const MAX_PUBLIC_INFO_BYTES: usize = 64 * 1024;

/// Cache TTL for a verified legacy alias mapping.
const LEGACY_IDENTITY_CACHE_TTL: Duration = Duration::from_secs(30);

/// Maximum cached verified legacy alias mappings.
const MAX_CACHED_IDENTITIES: usize = 256;

/// Probe timeout for `/System/Info/Public`.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LegacyIdentityKey {
    scope: String,
    remote_id: String,
    url: String,
}

/// Bounded 30-second cache of verified legacy server alias mappings.
#[derive(Debug, Default)]
pub struct LegacyIdentityCache {
    entries: Mutex<HashMap<LegacyIdentityKey, Instant>>,
}

impl LegacyIdentityCache {
    /// Creates an empty legacy identity cache.
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Expires all cached mappings immediately (useful in tests and after server URL changes).
    pub fn clear(&self) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.clear();
    }

    fn is_valid(&self, key: &LegacyIdentityKey) -> bool {
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .get(key)
            .is_some_and(|expires| Instant::now() < *expires)
    }

    fn insert(&self, key: LegacyIdentityKey) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() >= MAX_CACHED_IDENTITIES {
            guard.clear();
        }
        guard.insert(key, Instant::now() + LEGACY_IDENTITY_CACHE_TTL);
    }
}

#[derive(Deserialize)]
struct PublicSystemInfo {
    #[serde(rename = "Id")]
    id: Option<String>,
}

/// Verifies that a legacy server alias `scope` (e.g. `"master"`) belongs to the
/// Jellyfin instance reporting `remote_id` by probing the configured server's
/// `/System/Info/Public` endpoint.
pub async fn verify_legacy_server(
    db: &Database,
    cache: &LegacyIdentityCache,
    scope: &str,
    remote_id: &str,
) -> Option<ServerInfo> {
    if is_compact_jellyfin_uuid(scope) || is_dashed_jellyfin_uuid(scope) || remote_id.is_empty() {
        return None;
    }

    let select_server_sql = db.bind(
        r#"SELECT "jellyfinServerId","name","url" FROM "Server" WHERE "jellyfinServerId"=? AND "isActive"=TRUE"#,
    );
    let configured_row: Option<(String, String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(&select_server_sql)
            .bind(scope)
            .fetch_optional(pool)
            .await
            .ok()?,
        Database::Postgres(pool) => sqlx::query_as(&select_server_sql)
            .bind(scope)
            .fetch_optional(pool)
            .await
            .ok()?,
    };
    let (cfg_id, cfg_name, cfg_url) = configured_row?;
    let configured = ServerInfo {
        id: cfg_id,
        name: cfg_name,
        url: cfg_url,
    };

    // Do not map an alias onto an identity already assigned to another server row.
    let all_ids: Vec<String> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server""#)
            .fetch_all(pool)
            .await
            .ok()?,
        Database::Postgres(pool) => {
            sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server""#)
                .fetch_all(pool)
                .await
                .ok()?
        }
    };
    let normalized_remote = normalize_id(remote_id);
    if all_ids
        .iter()
        .any(|id| id != scope && normalize_id(id) == normalized_remote)
    {
        return None;
    }

    let mut parsed = validate_safe_server_url(&configured.url).ok()?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }

    let cache_key = LegacyIdentityKey {
        scope: scope.to_owned(),
        remote_id: normalized_remote,
        url: configured.url.clone(),
    };
    if cache.is_valid(&cache_key) {
        return Some(configured);
    }

    // Validate resolved IPs against SSRF & plaintext upstream policies before dialing.
    if !validate_url_target(&parsed).await {
        return None;
    }

    let base_path = parsed.path().trim_end_matches('/');
    parsed.set_path(&format!("{base_path}/System/Info/Public"));

    let client = build_server_http_client(PROBE_TIMEOUT).ok()?;
    let response = client
        .get(parsed.as_str())
        .header(http::header::ACCEPT, "application/json")
        .send()
        .await
        .ok()?;
    if response.status() != reqwest::StatusCode::OK {
        return None;
    }

    let body = read_bounded_body(response, MAX_PUBLIC_INFO_BYTES).await?;
    let info: PublicSystemInfo = serde_json::from_slice(&body).ok()?;
    let reported_id = info.id.as_deref()?.trim();
    if reported_id.is_empty() || normalize_id(reported_id) != cache_key.remote_id {
        return None;
    }

    cache.insert(cache_key);
    Some(configured)
}

async fn validate_url_target(parsed: &Url) -> bool {
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let Some(port) = parsed.port_or_known_default() else {
        return false;
    };
    let clean_host = host.trim_matches(['[', ']']);
    let Ok(addrs) = lookup_host((clean_host, port)).await else {
        return false;
    };
    let ips: Vec<_> = addrs.map(|sock| sock.ip()).collect();
    let plaintext = parsed.scheme().eq_ignore_ascii_case("http");
    validate_upstream_target(clean_host, &ips, plaintext, require_tls_upstream()).is_ok()
}

async fn read_bounded_body(mut response: reqwest::Response, max_bytes: usize) -> Option<Vec<u8>> {
    if let Some(len) = response.content_length()
        && usize::try_from(len).is_ok_and(|n| n > max_bytes)
    {
        return None;
    }
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }
    Some(buf)
}
