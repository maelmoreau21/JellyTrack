//! Shared HTTP client for every request sent to a configured media server.
//!
//! Mirrors Go's `security.ServerHTTPClient`: no redirects, no ambient proxy, TLS
//! 1.3 only, and resolved addresses are checked at dial time against cloud
//! metadata ranges and `REQUIRE_TLS_UPSTREAM`. Connections are pooled, so callers
//! set their own deadline with [`reqwest::RequestBuilder::timeout`].

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use jellytrack_core::security::{require_tls_upstream, validate_upstream_target};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::Url;

use crate::error::{JellyfinError, JellyfinResult};

/// Fallback deadline for requests that do not set a shorter one.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone)]
struct GuardedResolver {
    plaintext: bool,
}

impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let plaintext = self.plaintext;
        Box::pin(async move {
            let host = name.as_str();
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, 0)).await?.collect();
            let ips: Vec<IpAddr> = addrs.iter().map(SocketAddr::ip).collect();
            validate_upstream_target(host, &ips, plaintext, require_tls_upstream())?;
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// Returns the pooled client allowed to contact `url`, or an error when `url`
/// is a literal IP address that the upstream policy forbids.
pub fn upstream_client(url: &Url) -> JellyfinResult<reqwest::Client> {
    static HTTP: OnceLock<reqwest::Client> = OnceLock::new();
    static HTTPS: OnceLock<reqwest::Client> = OnceLock::new();

    let Some(host) = url.host_str() else {
        return Err(JellyfinError::InvalidConfig(
            "media server URL missing hostname".to_owned(),
        ));
    };
    let plaintext = url.scheme() == "http";
    let literal = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = literal.parse::<IpAddr>() {
        validate_upstream_target(literal, &[ip], plaintext, require_tls_upstream())?;
    }

    let slot = if plaintext { &HTTP } else { &HTTPS };
    if let Some(client) = slot.get() {
        return Ok(client.clone());
    }
    let client = reqwest::Client::builder()
        .timeout(DEFAULT_TIMEOUT)
        .min_tls_version(reqwest::tls::Version::TLS_1_3)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(GuardedResolver { plaintext }))
        .build()?;
    Ok(slot.get_or_init(|| client).clone())
}

/// Reads a response body, failing once it exceeds `max_bytes`.
pub async fn read_bounded_body(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> JellyfinResult<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err(JellyfinError::ResponseTooLarge { max_bytes });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_metadata_addresses_and_accepts_loopback() {
        let client = |url: &str| upstream_client(&Url::parse(url).unwrap());
        assert!(client("http://169.254.169.254/latest").is_err());
        assert!(client("http://[fd00:ec2::254]/latest").is_err());
        assert!(client("http://127.0.0.1:8096").is_ok());
        assert!(client("http://[::1]:8096").is_ok());
    }
}
