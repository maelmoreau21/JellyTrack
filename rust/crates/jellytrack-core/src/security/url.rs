//! SSRF URL validation, cloud metadata blocking, and upstream TLS/IP safety rules.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::Url;

use crate::error::SecurityError;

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
