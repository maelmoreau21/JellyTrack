//! Security primitives, SSRF/URL validation, upstream TLS policy, and audit/plugin status DTOs.
//!
//! Mirrors Go's `internal/security` (`url.go`, `http.go`, `security.go`, `plugin_status.go`)
//! plus constant-time comparison, secure random token generation, and SHA-256/HMAC helpers.
//! Database-backed audit queries (`LogAudit`, `GetSecurityOverview`, `ListAuditLogs`) live in
//! `jellytrack-db` / the web API layer to keep `jellytrack-core` free of database dependencies.

mod crypto;
mod url;

#[cfg(test)]
mod tests;

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub use crypto::{
    constant_time_eq, encode_hex, generate_audit_id, generate_hex_token, generate_random_bytes,
    hmac_sha256, sha256_hex,
};
pub use url::{
    is_cloud_metadata_host, is_private_or_loopback, is_unsafe_server_ip, is_valid_discord_webhook,
    require_tls_upstream, require_tls_upstream_with, validate_safe_server_url,
    validate_upstream_target,
};
pub(crate) use url::{
    is_ipv4_link_local_multicast, is_ipv6_link_local_multicast, is_ipv6_link_local_unicast,
    is_ipv6_unique_local, unmap_ip,
};

/// Default plugin heartbeat interval in seconds (`PluginConfiguration.cs`).
pub const DEFAULT_HEARTBEAT_INTERVAL_SECS: u64 = 600;
/// Maximum accepted plugin-reported heartbeat interval in seconds (24 hours).
pub const MAX_HEARTBEAT_INTERVAL_SECS: u64 = 86_400;
/// Default page size for audit log listings (`ListAuditLogs`).
pub const DEFAULT_AUDIT_PAGE_SIZE: i64 = 25;
/// Maximum allowed page size for audit log listings (`ListAuditLogs`).
pub const MAX_AUDIT_PAGE_SIZE: i64 = 100;

/// Exposes received plugin telemetry without ever leaking the authentication key.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginStatus {
    /// Whether the plugin heartbeat is within the online timeout window.
    pub connected: bool,
    /// Last reported Jellyfin server display name.
    pub server_name: Option<String>,
    /// Last reported plugin version.
    pub version: Option<String>,
    /// Last observed plugin heartbeat timestamp.
    pub last_seen: Option<String>,
}

/// Aggregated 24h and 30d security metrics (`internal/security.SecurityOverviewResult`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityOverviewResult {
    /// Current plugin connection status.
    pub plugin: PluginStatus,
    /// Total audit log entries in the past 24 hours.
    pub total_audit_24h: i64,
    /// Unauthorized plugin event attempts in the past 24 hours.
    pub unauthorized_24h: i64,
    /// Rate-limited plugin event attempts in the past 24 hours.
    pub rate_limited_24h: i64,
    /// Requests authenticated using the previous rotated key in the past 24 hours.
    pub previous_key_used_24h: i64,
    /// Plugin key generation/rotation events in the past 30 days.
    pub key_actions_30d: i64,
    /// Plugin key revocation events in the past 30 days.
    pub revocations_30d: i64,
    /// Plugin key policy updates in the past 30 days.
    pub policy_changes_30d: i64,
    /// Up to 10 most recent security event payloads.
    pub recent_security_events: Vec<serde_json::Value>,
}

/// Computes the plugin offline timeout from `PLUGIN_HEARTBEAT_TIMEOUT_SEC` (when positive)
/// or `2.5 * reported_interval` (defaulting to `600s` -> `1500s`).
pub fn plugin_timeout_from_env_or_interval(
    env_override: Option<&str>,
    reported_interval_secs: Option<u64>,
) -> Duration {
    if let Some(raw) = env_override
        && let Ok(seconds) = raw.trim().parse::<u64>()
        && seconds > 0
    {
        return Duration::from_secs(seconds);
    }
    let interval = reported_interval_secs
        .filter(|&v| v > 0 && v <= MAX_HEARTBEAT_INTERVAL_SECS)
        .unwrap_or(DEFAULT_HEARTBEAT_INTERVAL_SECS);
    Duration::from_secs(interval.saturating_mul(5) / 2)
}

/// Reports whether a plugin heartbeat timestamp is within `timeout` of `now`.
///
/// Mirrors Go's `PluginOnline`: future timestamps (`now < last_seen`) return `false`.
pub fn plugin_online(last_seen: DateTime<Utc>, now: DateTime<Utc>, timeout: Duration) -> bool {
    let Ok(gap) = (now - last_seen).to_std() else {
        return false;
    };
    gap <= timeout
}

/// Normalizes `(page, page_size)` for `ListAuditLogs` (`page >= 1`, `1..=100` defaulting to `25`).
pub fn normalize_audit_pagination(page: i64, page_size: i64) -> (i64, i64, i64) {
    let page = if page < 1 { 1 } else { page };
    let page_size = if (1..=MAX_AUDIT_PAGE_SIZE).contains(&page_size) {
        page_size
    } else {
        DEFAULT_AUDIT_PAGE_SIZE
    };
    let offset = (page - 1).saturating_mul(page_size);
    (page, page_size, offset)
}
