//! Client IP resolution with strict trusted-proxy CIDR enforcement.
//!
//! Mirrors Go's `internal/requestip/ip.go`. Forwarding headers (`X-Forwarded-For`,
//! `X-Real-IP`) are ignored unless proxy trust is explicitly enabled AND the
//! immediate TCP peer belongs to `TRUSTED_PROXY_CIDRS`.

use std::net::{IpAddr, SocketAddr};

use ipnet::{IpNet, Ipv6Net};
use rustls::NamedGroup;

use crate::security::unmap_ip;

/// Transport facts about a request, inserted by the server as a request extension.
#[derive(Debug, Clone, Default)]
pub struct PeerInfo {
    /// Immediate TCP peer address (`ip:port` or `ip`); empty when unknown.
    pub remote_addr: String,
    /// Whether the request arrived directly over TLS.
    pub is_tls: bool,
    /// Key exchange group negotiated by native TLS.
    pub tls_group: Option<NamedGroup>,
}

/// Resolves the client IP using the current process environment.
///
/// Pass every `X-Forwarded-For` header line in `forwarded_for_values`: proxies
/// may append an additional header line instead of extending the client's line.
pub fn client_ip(remote: &str, forwarded_for_values: &[&str], real_ip: Option<&str>) -> String {
    client_ip_with(remote, forwarded_for_values, real_ip, |key| {
        std::env::var(key).ok()
    })
}

/// Custom-env variant of [`client_ip`] for deterministic, race-free testing.
pub fn client_ip_with<F>(
    remote: &str,
    forwarded_for_values: &[&str],
    real_ip: Option<&str>,
    get: F,
) -> String
where
    F: Fn(&str) -> Option<String>,
{
    let Some(peer) = parse_addr(remote) else {
        return remote.to_owned();
    };
    if !trusted_peer_with(remote, &get) {
        return peer.to_string();
    }

    let joined = forwarded_for_values.join(",");
    let raw = joined.trim();
    if raw.is_empty() {
        if let Some(addr) = real_ip.and_then(parse_addr) {
            return addr.to_string();
        }
        return peer.to_string();
    }

    let parts: Vec<&str> = raw.split(',').collect();
    let fixed_hops = get("TRUSTED_PROXY_HOPS")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&hops| hops <= 10);

    let trusted_cidrs = parse_trusted_cidrs(&get);
    let mut client = peer;
    for (steps_from_right, part) in parts.iter().rev().enumerate() {
        let Some(addr) = parse_addr(part) else {
            // Entries left of an unreadable one cannot be attributed to a proxy.
            break;
        };
        client = addr;
        let reached_fixed_hop = fixed_hops == Some(steps_from_right);
        let untrusted_in_chain = fixed_hops.is_none() && !is_addr_in_cidrs(addr, &trusted_cidrs);
        if reached_fixed_hop || untrusted_in_chain {
            break;
        }
    }

    client.to_string()
}

/// Groups IPv6 addresses into `/64` subscriber prefixes for rate limiting,
/// leaving IPv4 addresses and non-IP values unchanged.
pub fn rate_limit_key(ip: &str) -> String {
    // Strip optional IPv6 zone suffix (e.g. `%eth0`) to match Go's `WithZone("")`.
    let candidate = ip.split('%').next().unwrap_or(ip);
    let Ok(addr) = candidate.parse::<IpAddr>() else {
        return ip.to_owned();
    };
    match addr {
        IpAddr::V4(_) => ip.to_owned(),
        IpAddr::V6(v6) => {
            Ipv6Net::new(v6, 64).map_or_else(|_| ip.to_owned(), |net| net.trunc().to_string())
        }
    }
}

/// Reports whether `remote` is a trusted proxy peer under the current environment.
///
/// Shared by client IP extraction, origin checks, and OIDC redirect handling.
pub fn trusted_peer(remote: &str) -> bool {
    trusted_peer_with(remote, |key| std::env::var(key).ok())
}

/// Custom-env variant of [`trusted_peer`].
pub fn trusted_peer_with<F>(remote: &str, get: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    let headers_enabled = get("TRUST_PROXY_HEADERS").is_some_and(|v| is_enabled(&v))
        || get("TRUST_PROXY").is_some_and(|v| is_enabled(&v));
    if !headers_enabled {
        return false;
    }
    let Some(addr) = parse_addr(remote) else {
        return false;
    };
    let cidrs = parse_trusted_cidrs(&get);
    is_addr_in_cidrs(addr, &cidrs)
}

/// Parses an IP address with or without `:port` or `[...]` brackets, unmapping
/// IPv4-mapped IPv6 addresses (`::ffff:10.0.0.1`) into IPv4 so they match IPv4 CIDRs.
pub fn parse_addr(value: &str) -> Option<IpAddr> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(sock) = trimmed.parse::<SocketAddr>() {
        return Some(unmap_ip(sock.ip()));
    }
    let stripped = trimmed
        .strip_prefix('[')
        .unwrap_or(trimmed)
        .strip_suffix(']')
        .unwrap_or(trimmed);
    stripped.parse::<IpAddr>().ok().map(unmap_ip)
}

fn parse_trusted_cidrs<F>(get: &F) -> Vec<IpNet>
where
    F: Fn(&str) -> Option<String>,
{
    let raw = get("TRUSTED_PROXY_CIDRS").unwrap_or_default();
    raw.split(',')
        .filter_map(|entry| entry.trim().parse::<IpNet>().ok())
        .collect()
}

fn is_addr_in_cidrs(addr: IpAddr, cidrs: &[IpNet]) -> bool {
    cidrs.iter().any(|net| net.contains(&addr))
}

fn is_enabled(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env_from(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |key: &str| map.get(key).cloned()
    }

    #[test]
    fn forwarded_ip_requires_trusted_peer() {
        let env = env_from(&[
            ("TRUST_PROXY_HEADERS", "true"),
            ("TRUSTED_PROXY_CIDRS", "10.0.0.0/8"),
            ("TRUSTED_PROXY_HOPS", "1"),
        ]);
        let xff = ["198.51.100.9, 10.1.2.3"];

        assert_eq!(
            client_ip_with("192.0.2.5:4000", &xff, None, &env),
            "192.0.2.5"
        );
        assert_eq!(
            client_ip_with("10.1.2.4:4000", &xff, None, &env),
            "198.51.100.9"
        );
    }

    #[test]
    fn remote_addr_default_ignores_forwarding_headers() {
        let env = env_from(&[("TRUST_PROXY_HEADERS", "false")]);
        assert_eq!(
            client_ip_with(
                "192.0.2.1:1234",
                &["203.0.113.7"],
                Some("198.51.100.1"),
                &env
            ),
            "192.0.2.1"
        );
    }

    #[test]
    fn spoofed_forwarded_for_does_not_change_client() {
        let cases = [
            (
                "single proxy appends real client",
                "",
                "1.2.3.4, 203.0.113.7",
                "203.0.113.7",
            ),
            (
                "trusted intermediate proxy",
                "",
                "1.2.3.4, 203.0.113.7, 10.0.0.9",
                "203.0.113.7",
            ),
            (
                "address with port",
                "",
                "1.2.3.4, 203.0.113.7:51000",
                "203.0.113.7",
            ),
            (
                "unreadable entry hides what precedes it",
                "",
                "1.2.3.4, unknown, 10.0.0.9",
                "10.0.0.9",
            ),
            ("only unreadable entries", "", "unknown", "10.0.0.1"),
            (
                "fixed zero hops",
                "0",
                "1.2.3.4, 203.0.113.7",
                "203.0.113.7",
            ),
            (
                "fixed one hop before peer",
                "1",
                "1.2.3.4, 203.0.113.7, 198.51.100.1",
                "203.0.113.7",
            ),
        ];

        for (name, hops, forwarded, want) in cases {
            let env = env_from(&[
                ("TRUST_PROXY_HEADERS", "true"),
                ("TRUSTED_PROXY_CIDRS", "10.0.0.0/8"),
                ("TRUSTED_PROXY_HOPS", hops),
            ]);
            for peer in ["10.0.0.1:4000", "[::ffff:10.0.0.1]:4000"] {
                let got = client_ip_with(peer, &[forwarded], None, &env);
                assert_eq!(got, want, "case {name} peer {peer}");
            }
        }
    }

    #[test]
    fn multiple_forwarded_for_header_lines_are_joined() {
        let env = env_from(&[
            ("TRUST_PROXY_HEADERS", "true"),
            ("TRUSTED_PROXY_CIDRS", "10.0.0.0/8"),
        ]);
        assert_eq!(
            client_ip_with("10.0.0.1:4000", &["1.2.3.4", "203.0.113.7"], None, &env),
            "203.0.113.7"
        );
    }

    #[test]
    fn falls_back_to_x_real_ip_when_xff_empty() {
        let env = env_from(&[("TRUST_PROXY", "1"), ("TRUSTED_PROXY_CIDRS", "10.0.0.0/8")]);
        assert_eq!(
            client_ip_with("10.0.0.1:4000", &[], Some("203.0.113.42"), &env),
            "203.0.113.42"
        );
        assert_eq!(
            client_ip_with("10.0.0.1:4000", &[], Some("not-an-ip"), &env),
            "10.0.0.1"
        );
    }

    #[test]
    fn rate_limit_key_groups_ipv6_subscribers() {
        assert_eq!(
            rate_limit_key("2001:db8::1"),
            rate_limit_key("2001:db8::ffff:2")
        );
        assert_ne!(
            rate_limit_key("2001:db8::1"),
            rate_limit_key("2001:db8:0:1::1")
        );
        assert_eq!(rate_limit_key("2001:db8::1"), "2001:db8::/64");
        assert_eq!(rate_limit_key("203.0.113.7"), "203.0.113.7");
        assert_eq!(rate_limit_key("bad"), "bad");
    }
}
