//! Security primitives, SSRF/URL validation, upstream TLS policy, and audit/plugin status DTOs.
//!
//! Mirrors Go's `internal/security` (`url.go`, `http.go`, `security.go`, `plugin_status.go`)
//! plus constant-time comparison, secure random token generation, and SHA-256/HMAC helpers.
//! Database-backed audit queries (`LogAudit`, `GetSecurityOverview`, `ListAuditLogs`) live in
//! `jellytrack-db` / the web API layer to keep `jellytrack-core` free of database dependencies.

use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::SecurityError;

/// Default plugin heartbeat interval in seconds (`PluginConfiguration.cs`).
pub const DEFAULT_HEARTBEAT_INTERVAL_SECS: u64 = 600;
/// Maximum accepted plugin-reported heartbeat interval in seconds (24 hours).
pub const MAX_HEARTBEAT_INTERVAL_SECS: u64 = 86_400;
/// Default page size for audit log listings (`ListAuditLogs`).
pub const DEFAULT_AUDIT_PAGE_SIZE: i64 = 25;
/// Maximum allowed page size for audit log listings (`ListAuditLogs`).
pub const MAX_AUDIT_PAGE_SIZE: i64 = 100;

const CLOUD_METADATA_HOSTS: &[&str] = &[
    "169.254.169.254",
    "metadata.google.internal",
    "metadata.azure.com",
    "instance-data",
    "::",
    "metadata.internal",
    "100.100.100.200", // Alibaba Cloud metadata
    "fd00:ec2::254",   // AWS IPv6 metadata
];

const CLOUD_METADATA_SUFFIXES: &[&str] = &[
    ".metadata.google.internal",
    ".metadata.azure.com",
    ".metadata.internal",
    ".instance-data",
];

const CLOUD_METADATA_SUBSTRINGS: &[&str] =
    &["169.254.", "169-254-", "100.100.100.200", "100-100-100-200"];

const DISCORD_WEBHOOK_HOSTS: &[&str] = &[
    "discord.com",
    "discordapp.com",
    "canary.discord.com",
    "ptb.discord.com",
];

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

/// Returns `true` if `hostname` points to a known cloud instance metadata service
/// or link-local unicast address.
pub fn is_cloud_metadata_host(hostname: &str) -> bool {
    let trimmed = hostname.trim().to_ascii_lowercase();
    let h = trimmed
        .strip_prefix('[')
        .unwrap_or(&trimmed)
        .strip_suffix(']')
        .unwrap_or(&trimmed);
    if h.is_empty() {
        return false;
    }
    if CLOUD_METADATA_HOSTS.contains(&h) {
        return true;
    }
    if CLOUD_METADATA_SUFFIXES
        .iter()
        .any(|suffix| h.ends_with(suffix))
    {
        return true;
    }
    if CLOUD_METADATA_SUBSTRINGS
        .iter()
        .any(|embedded| h.contains(embedded))
    {
        return true;
    }
    if is_ipv4_link_local_pattern(h) || h.starts_with("fd00:ec2:") {
        return true;
    }
    if let Ok(ip) = h.parse::<IpAddr>() {
        return is_link_local_unicast(unmap_ip(ip));
    }
    false
}

/// Validates that `raw_url` is a legitimate HTTPS Discord webhook endpoint.
pub fn is_valid_discord_webhook(raw_url: &str) -> bool {
    let raw = raw_url.trim();
    if raw.is_empty() {
        return false;
    }
    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    if !parsed.scheme().eq_ignore_ascii_case("https") {
        return false;
    }
    let Some(host) = parsed.host_str().map(normalize_host) else {
        return false;
    };
    if !DISCORD_WEBHOOK_HOSTS.contains(&host.as_str()) {
        return false;
    }
    if is_cloud_metadata_host(&host) {
        return false;
    }
    parsed.path().starts_with("/api/webhooks/")
}

/// Ensures `raw_url` is a valid `http://` or `https://` URL with no embedded
/// credentials, no `#fragment`, and no cloud metadata target.
pub fn validate_safe_server_url(raw_url: &str) -> Result<Url, SecurityError> {
    let raw = raw_url.trim();
    if raw.is_empty() {
        return Err(SecurityError::EmptyUrl);
    }
    let parsed = Url::parse(raw).map_err(|_| SecurityError::InvalidUrlFormat)?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(SecurityError::InvalidUrlScheme);
    }
    let host = parsed
        .host_str()
        .map(normalize_host)
        .filter(|h| !h.is_empty())
        .ok_or(SecurityError::MissingHostname)?;
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
        return Err(SecurityError::CredentialsOrFragmentNotAllowed);
    }
    if is_cloud_metadata_host(&host) {
        return Err(SecurityError::CloudMetadataTarget);
    }
    Ok(parsed)
}

/// Reports whether plaintext `http://` requests to public addresses are refused.
///
/// Defaults to `true` (`REQUIRE_TLS_UPSTREAM` unset). Returns `false` only when
/// `REQUIRE_TLS_UPSTREAM` is `false`, `0`, `no`, or `off` (case-insensitive).
pub fn require_tls_upstream() -> bool {
    require_tls_upstream_with(|key| std::env::var(key).ok())
}

/// Custom-env variant of [`require_tls_upstream`] for deterministic testing.
pub fn require_tls_upstream_with<F>(get: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    let raw = get("REQUIRE_TLS_UPSTREAM").map_or_default(|s| s.trim().to_ascii_lowercase());
    !matches!(raw.as_str(), "false" | "0" | "no" | "off")
}

/// Returns `true` if `ip` must never be dialed for an upstream server request.
///
/// Mirrors Go's `unsafeServerIP`: blocks unspecified, multicast, link-local
/// unicast/multicast, and cloud metadata addresses (including IPv4-mapped IPv6).
pub fn is_unsafe_server_ip(ip: IpAddr) -> bool {
    let ip = unmap_ip(ip);
    let prohibited_class = match ip {
        IpAddr::V4(v4) => {
            v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_link_local()
                || is_ipv4_link_local_multicast(v4)
        }
        IpAddr::V6(v6) => {
            v6.is_unspecified()
                || v6.is_multicast()
                || is_ipv6_link_local_unicast(v6)
                || is_ipv6_link_local_multicast(v6)
        }
    };
    prohibited_class || is_cloud_metadata_host(&ip.to_string())
}

/// Returns `true` if `ip` is a private (RFC 1918 / RFC 4193) or loopback address.
pub fn is_private_or_loopback(ip: IpAddr) -> bool {
    match unmap_ip(ip) {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback() || is_ipv6_unique_local(v6),
    }
}

/// Validates a resolved upstream host and IP set before connecting, enforcing
/// SSRF protections and `REQUIRE_TLS_UPSTREAM` (matching Go's `safeServerDial`).
pub fn validate_upstream_target(
    host: &str,
    resolved_ips: &[IpAddr],
    plaintext: bool,
    require_tls: bool,
) -> Result<(), SecurityError> {
    if host.trim().is_empty() || is_cloud_metadata_host(host) {
        return Err(SecurityError::UnsafeServerAddress);
    }
    if resolved_ips.is_empty() {
        return Err(SecurityError::NoServerAddresses);
    }
    for &ip in resolved_ips {
        if is_unsafe_server_ip(ip) {
            return Err(SecurityError::ProhibitedAddress);
        }
        if plaintext && require_tls && !is_private_or_loopback(ip) {
            return Err(SecurityError::PlaintextUpstream);
        }
    }
    Ok(())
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

/// Constant-time byte-slice equality comparison without early exit on differing bytes.
///
/// Returns `false` immediately only when slice lengths differ.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&lhs, &rhs) in a.iter().zip(b.iter()) {
        diff |= lhs ^ rhs;
    }
    diff == 0
}

/// Generates `len` cryptographically secure random bytes.
pub fn generate_random_bytes(len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    rand::rng().fill_bytes(&mut buf);
    buf
}

/// Generates `byte_len` cryptographically secure random bytes encoded as lowercase hex.
pub fn generate_hex_token(byte_len: usize) -> String {
    encode_hex(&generate_random_bytes(byte_len))
}

/// Generates a 16-byte (32 lowercase hex chars) audit record identifier matching Go's `LogAudit`.
pub fn generate_audit_id() -> String {
    generate_hex_token(16)
}

/// Computes the lowercase hex-encoded SHA-256 digest of `input`.
pub fn sha256_hex(input: &[u8]) -> String {
    let digest = Sha256::digest(input);
    encode_hex(&digest)
}

/// Computes an HMAC-SHA256 tag over `data` with `key`.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<Vec<u8>, SecurityError> {
    type HmacSha256 = Hmac<Sha256>;
    let mut mac =
        HmacSha256::new_from_slice(key).map_err(|e| SecurityError::Crypto(e.to_string()))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().to_vec())
}

/// Verifies an HMAC-SHA256 tag in constant time.
pub fn verify_hmac_sha256(
    key: &[u8],
    data: &[u8],
    expected_mac: &[u8],
) -> Result<bool, SecurityError> {
    let computed = hmac_sha256(key, data)?;
    Ok(constant_time_eq(&computed, expected_mac))
}

/// Encodes `bytes` as lowercase hexadecimal.
pub fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Unmaps IPv4-mapped IPv6 addresses (`::ffff:a.b.c.d`) into plain IPv4 addresses.
pub(crate) fn unmap_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        IpAddr::V4(v4) => IpAddr::V4(v4),
    }
}

fn normalize_host(host: &str) -> String {
    let lower = host.trim().to_ascii_lowercase();
    lower
        .strip_prefix('[')
        .unwrap_or(&lower)
        .strip_suffix(']')
        .unwrap_or(&lower)
        .to_owned()
}

fn is_ipv4_link_local_pattern(host: &str) -> bool {
    let mut parts = host.split('.');
    let (Some(oct1), Some(oct2), Some(oct3), Some(oct4), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    oct1 == "169"
        && oct2 == "254"
        && (1..=3).contains(&oct3.len())
        && oct3.bytes().all(|byte| byte.is_ascii_digit())
        && (1..=3).contains(&oct4.len())
        && oct4.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_link_local_unicast(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => is_ipv6_link_local_unicast(v6),
    }
}

pub(crate) fn is_ipv4_link_local_multicast(v4: Ipv4Addr) -> bool {
    let [a, b, c, _] = v4.octets();
    a == 224 && b == 0 && c == 0
}

pub(crate) fn is_ipv6_link_local_unicast(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xffc0) == 0xfe80
}

pub(crate) fn is_ipv6_link_local_multicast(v6: Ipv6Addr) -> bool {
    let seg = v6.segments()[0];
    (seg & 0xff0f) == 0xff02 || (seg & 0xff0f) == 0xff01
}

pub(crate) fn is_ipv6_unique_local(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xfe00) == 0xfc00
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn cloud_metadata_host_matches_go_cases() {
        let metadata_hosts = [
            "169.254.169.254",
            "metadata.google.internal",
            "metadata.internal",
            "100.100.100.200",
            "fd00:ec2::254",
            "[fd00:ec2::254]",
            "169.254.1.1",
            "169.254.254.254",
            "sub.metadata.google.internal",
            "metadata.azure.com",
            "sub.metadata.azure.com",
            "instance-data",
            "sub.instance-data",
            "169.254.169.254.nip.io",
            "169-254-169-254.sslip.io",
            "100.100.100.200.nip.io",
            "100-100-100-200.sslip.io",
            "::",
        ];
        for h in metadata_hosts {
            assert!(is_cloud_metadata_host(h), "expected metadata host: {h}");
        }

        let safe_hosts = [
            "jellyfin.local",
            "192.168.1.100",
            "10.0.0.1",
            "example.com",
            "google.com",
            "localhost",
            "127.0.0.1",
        ];
        for h in safe_hosts {
            assert!(!is_cloud_metadata_host(h), "expected safe host: {h}");
        }
    }

    #[test]
    fn discord_webhook_validation_matches_go() {
        for u in [
            "https://discord.com/api/webhooks/123456789/abcdef",
            "https://discordapp.com/api/webhooks/123456789/abcdef",
            "https://canary.discord.com/api/webhooks/123/token",
            "https://ptb.discord.com/api/webhooks/123/token",
        ] {
            assert!(is_valid_discord_webhook(u), "expected valid webhook: {u}");
        }

        for u in [
            "http://discord.com/api/webhooks/123456789/abcdef",
            "https://evil.com/api/webhooks/123",
            "https://discord.com/something/else",
            "https://169.254.169.254/api/webhooks/123",
            "",
        ] {
            assert!(
                !is_valid_discord_webhook(u),
                "expected invalid webhook: {u}"
            );
        }
    }

    #[test]
    fn validate_safe_server_url_matches_go() {
        assert!(validate_safe_server_url("http://192.168.1.50:8096").is_ok());
        assert!(validate_safe_server_url("https://jellyfin.example.com").is_ok());

        assert_eq!(
            validate_safe_server_url("http://169.254.169.254:8096"),
            Err(SecurityError::CloudMetadataTarget)
        );
        assert_eq!(
            validate_safe_server_url("ftp://server.example.com"),
            Err(SecurityError::InvalidUrlScheme)
        );
        assert_eq!(
            validate_safe_server_url("https://user:pass@jellyfin.example.com"),
            Err(SecurityError::CredentialsOrFragmentNotAllowed)
        );
        assert_eq!(
            validate_safe_server_url("https://jellyfin.example.com/#frag"),
            Err(SecurityError::CredentialsOrFragmentNotAllowed)
        );
        assert_eq!(validate_safe_server_url(""), Err(SecurityError::EmptyUrl));
    }

    #[test]
    fn unsafe_server_ip_and_plaintext_policy_match_go() {
        for ip in [
            "169.254.169.254",
            "::ffff:169.254.169.254",
            "100.100.100.200",
            "fd00:ec2::254",
            "fe80::1",
            "0.0.0.0",
            "224.0.0.1",
        ] {
            assert!(
                is_unsafe_server_ip(IpAddr::from_str(ip).unwrap()),
                "prohibited IP accepted: {ip}"
            );
        }

        for ip in ["192.168.1.20", "10.0.0.1", "127.0.0.1", "::1", "fd12::1"] {
            assert!(
                !is_unsafe_server_ip(IpAddr::from_str(ip).unwrap()),
                "legitimate private server blocked: {ip}"
            );
        }

        let public_ip = IpAddr::from_str("203.0.113.10").unwrap();
        assert_eq!(
            validate_upstream_target("203.0.113.10", &[public_ip], true, true),
            Err(SecurityError::PlaintextUpstream)
        );
        assert!(validate_upstream_target("203.0.113.10", &[public_ip], true, false).is_ok());
        assert!(validate_upstream_target("203.0.113.10", &[public_ip], false, true).is_ok());

        let loopback = IpAddr::from_str("127.0.0.1").unwrap();
        assert!(validate_upstream_target("127.0.0.1", &[loopback], true, true).is_ok());

        assert!(require_tls_upstream_with(|_| None));
        assert!(require_tls_upstream_with(|_| Some("true".to_owned())));
        for off in ["false", "0", "no", "off", " FALSE "] {
            assert!(!require_tls_upstream_with(|_| Some(off.to_owned())));
        }
    }

    #[test]
    fn plugin_timeout_and_online_status() {
        assert_eq!(
            plugin_timeout_from_env_or_interval(None, None),
            Duration::from_mins(25)
        );
        assert_eq!(
            plugin_timeout_from_env_or_interval(Some("300"), Some(600)),
            Duration::from_mins(5)
        );
        assert_eq!(
            plugin_timeout_from_env_or_interval(Some("invalid"), Some(120)),
            Duration::from_mins(5)
        );
        assert_eq!(
            plugin_timeout_from_env_or_interval(None, Some(999_999)),
            Duration::from_mins(25)
        );

        let now = Utc::now();
        assert!(plugin_online(
            now - chrono::Duration::seconds(60),
            now,
            Duration::from_mins(2)
        ));
        assert!(!plugin_online(
            now - chrono::Duration::seconds(121),
            now,
            Duration::from_mins(2)
        ));
        assert!(!plugin_online(
            now + chrono::Duration::seconds(10),
            now,
            Duration::from_mins(2)
        ));
    }

    #[test]
    fn crypto_helpers_and_constant_time_eq() {
        assert!(constant_time_eq(b"secret-key", b"secret-key"));
        assert!(!constant_time_eq(b"secret-key", b"secret-keX"));
        assert!(!constant_time_eq(b"short", b"longer"));

        let id = generate_audit_id();
        assert_eq!(id.len(), 32);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));

        assert_eq!(
            sha256_hex(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );

        let mac = hmac_sha256(b"key", b"payload").unwrap();
        assert!(verify_hmac_sha256(b"key", b"payload", &mac).unwrap());
        assert!(!verify_hmac_sha256(b"key", b"tampered", &mac).unwrap());
    }

    #[test]
    fn security_overview_json_parity() {
        let overview = SecurityOverviewResult::default();
        let val = serde_json::to_value(&overview).unwrap();
        assert!(val.get("totalAudit24h").is_some());
        assert!(val.get("unauthorized24h").is_some());
        assert!(val.get("rateLimited24h").is_some());
        assert!(val.get("previousKeyUsed24h").is_some());
        assert!(val.get("keyActions30d").is_some());
        assert!(val.get("revocations30d").is_some());
        assert!(val.get("policyChanges30d").is_some());
        assert!(val.get("recentSecurityEvents").is_some());
        assert_eq!(val["plugin"]["connected"], false);
    }
}
