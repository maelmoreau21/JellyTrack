//! MaxMind GeoIP `.mmdb` lookup and local/missing address classification.
//!
//! Mirrors Go's `internal/geoip/lookup.go`.

use std::collections::HashMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::GeoIpError;
use crate::security::{
    is_ipv4_link_local_multicast, is_ipv6_link_local_multicast, is_ipv6_link_local_unicast,
    is_ipv6_unique_local, unmap_ip,
};

/// Classification returned for a resolved or recorded geographic location.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GeoLocationKind {
    /// A country or city was resolved.
    Located,
    /// Private, loopback, or link-local network address.
    Local,
    /// Address could not be geolocated (or database unavailable).
    Missing,
}

impl GeoLocationKind {
    /// Returns the lowercase wire label (`"located"`, `"local"`, or `"missing"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Located => "located",
            Self::Local => "local",
            Self::Missing => "missing",
        }
    }
}

impl fmt::Display for GeoLocationKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Resolved country, city, and location classification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeoLocation {
    /// Resolved country name (preferring French, then English, then ISO code).
    pub country: String,
    /// Resolved city name (preferring French, then English).
    pub city: String,
    /// Classification (`located`, `local`, or `missing`).
    pub kind: GeoLocationKind,
}

impl GeoLocation {
    /// Convenience constructor for an unlocated/missing result.
    pub fn missing() -> Self {
        Self {
            country: String::new(),
            city: String::new(),
            kind: GeoLocationKind::Missing,
        }
    }

    /// Convenience constructor for a local/private network result.
    pub fn local() -> Self {
        Self {
            country: String::new(),
            city: String::new(),
            kind: GeoLocationKind::Local,
        }
    }
}

#[derive(Deserialize)]
struct GeoRecord {
    #[serde(default)]
    country: GeoCountry,
    #[serde(default)]
    city: GeoCity,
}

#[derive(Default, Deserialize)]
struct GeoCountry {
    #[serde(default)]
    names: HashMap<String, String>,
    #[serde(default)]
    iso_code: Option<String>,
}

#[derive(Default, Deserialize)]
struct GeoCity {
    #[serde(default)]
    names: HashMap<String, String>,
}

/// Wrapper over a MaxMind `.mmdb` reader with graceful fallback when no database is loaded.
pub struct Resolver {
    reader: Option<maxminddb::Reader<Vec<u8>>>,
}

impl fmt::Debug for Resolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resolver")
            .field("loaded", &self.reader.is_some())
            .finish()
    }
}

impl Default for Resolver {
    fn default() -> Self {
        Self::empty()
    }
}

impl Resolver {
    /// Creates a resolver without an `.mmdb` database; local networks are still classified.
    pub fn empty() -> Self {
        Self { reader: None }
    }

    /// Opens a MaxMind `.mmdb` file from disk.
    pub fn try_open(path: impl AsRef<Path>) -> Result<Self, GeoIpError> {
        let reader = maxminddb::Reader::open_readfile(path)?;
        Ok(Self {
            reader: Some(reader),
        })
    }

    /// Opens a MaxMind `.mmdb` file, returning an empty [`Resolver`] alongside the
    /// error if opening fails (matching Go's `geoip.Open` fallback semantics).
    pub fn open_or_empty(path: impl AsRef<Path>) -> (Self, Option<GeoIpError>) {
        match Self::try_open(path) {
            Ok(resolver) => (resolver, None),
            Err(err) => (Self::empty(), Some(err)),
        }
    }

    /// Loads a MaxMind `.mmdb` database from an in-memory byte buffer.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, GeoIpError> {
        let reader = maxminddb::Reader::from_source(bytes)?;
        Ok(Self {
            reader: Some(reader),
        })
    }

    /// Returns `true` if a MaxMind `.mmdb` database is currently loaded.
    pub fn is_loaded(&self) -> bool {
        self.reader.is_some()
    }

    /// Combines already-recorded country/city strings with fallback IP resolution,
    /// mirroring Go's `Resolver.Recorded`.
    pub fn recorded(&self, country: &str, city: &str, address: &str) -> GeoLocation {
        let city = if is_missing(city) { "" } else { city };
        let country = if is_missing(country) { "" } else { country };

        if matches!(
            country.trim().to_ascii_lowercase().as_str(),
            "local" | "local network" | "private" | "lan"
        ) {
            return GeoLocation::local();
        }
        if !country.is_empty() {
            return GeoLocation {
                country: country.to_owned(),
                city: city.to_owned(),
                kind: GeoLocationKind::Located,
            };
        }

        let mut resolved = self.lookup(address);
        if !city.is_empty() {
            city.clone_into(&mut resolved.city);
            if resolved.kind == GeoLocationKind::Missing {
                resolved.kind = GeoLocationKind::Located;
            }
        }
        resolved
    }

    /// Looks up an IP address (with optional `:port` or `[...]` brackets),
    /// classifying local networks without inventing public locations when no DB is loaded.
    pub fn lookup(&self, address: &str) -> GeoLocation {
        let Some(ip) = parse_lookup_ip(address) else {
            return GeoLocation::missing();
        };
        if ip.is_unspecified() {
            return GeoLocation::missing();
        }
        if is_local_ip(ip) {
            return GeoLocation::local();
        }
        if !is_global_unicast(ip) {
            return GeoLocation::missing();
        }
        let Some(reader) = &self.reader else {
            return GeoLocation::missing();
        };

        let Ok(record) = reader.lookup::<GeoRecord>(ip) else {
            return GeoLocation::missing();
        };

        let country = pick_name(&record.country.names)
            .or_else(|| record.country.iso_code.filter(|s| !s.is_empty()))
            .unwrap_or_default();
        if country.is_empty() {
            return GeoLocation::missing();
        }
        let city = pick_name(&record.city.names).unwrap_or_default();

        GeoLocation {
            country,
            city,
            kind: GeoLocationKind::Located,
        }
    }
}

/// Reports whether a recorded geographic string represents a missing/placeholder value.
pub fn is_missing(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "unknown" | "undefined" | "null" | "n/a" | "?"
    )
}

fn pick_name(names: &HashMap<String, String>) -> Option<String> {
    names
        .get("fr")
        .filter(|s| !s.is_empty())
        .or_else(|| names.get("en").filter(|s| !s.is_empty()))
        .cloned()
}

fn parse_lookup_ip(address: &str) -> Option<IpAddr> {
    let trimmed = address.trim();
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

fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || is_ipv4_link_local_multicast(v4)
        }
        IpAddr::V6(v6) => {
            is_ipv6_unique_local(v6)
                || v6.is_loopback()
                || is_ipv6_link_local_unicast(v6)
                || is_ipv6_link_local_multicast(v6)
        }
    }
}

/// Mirrors Go's `net.IP.IsGlobalUnicast()`.
fn is_global_unicast(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_unspecified()
                && !v4.is_loopback()
                && !v4.is_multicast()
                && !v4.is_link_local()
                && v4 != Ipv4Addr::BROADCAST
        }
        IpAddr::V6(v6) => {
            !v6.is_unspecified()
                && !v6.is_loopback()
                && !v6.is_multicast()
                && !is_ipv6_link_local_unicast(v6)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_local_and_never_invents_public_location() {
        let resolver = Resolver::empty();
        for ip in [
            "192.168.1.4",
            "10.0.0.2:1234",
            "127.0.0.1",
            "[::1]:123",
            "fd00::1",
        ] {
            let loc = resolver.lookup(ip);
            assert_eq!(loc, GeoLocation::local(), "expected local for {ip}");
        }

        for ip in ["8.8.8.8", "", "garbage", "0.0.0.0", "255.255.255.255"] {
            let loc = resolver.lookup(ip);
            assert_eq!(loc, GeoLocation::missing(), "expected missing for {ip}");
        }
    }

    #[test]
    fn missing_and_recorded_match_go_semantics() {
        for placeholder in ["", "unknown", "UNDEFINED", "null", "N/A", " ? "] {
            assert!(is_missing(placeholder), "expected missing: {placeholder:?}");
        }
        assert!(!is_missing("France"));

        let resolver = Resolver::empty();
        assert_eq!(
            resolver.recorded("Local Network", "", "8.8.8.8"),
            GeoLocation::local()
        );
        assert_eq!(
            resolver.recorded("France", "Paris", ""),
            GeoLocation {
                country: "France".to_owned(),
                city: "Paris".to_owned(),
                kind: GeoLocationKind::Located,
            }
        );
        assert_eq!(
            resolver.recorded("unknown", "Lyon", "8.8.8.8"),
            GeoLocation {
                country: String::new(),
                city: "Lyon".to_owned(),
                kind: GeoLocationKind::Located,
            }
        );
        assert_eq!(
            resolver.recorded("", "", "192.168.1.10"),
            GeoLocation::local()
        );
    }

    #[test]
    fn open_or_empty_handles_missing_file_gracefully() {
        let (resolver, err) = Resolver::open_or_empty("/nonexistent/path/GeoLite2-Country.mmdb");
        assert!(err.is_some());
        assert!(!resolver.is_loaded());
        assert_eq!(resolver.lookup("192.168.0.1"), GeoLocation::local());
    }

    #[test]
    fn rejects_invalid_or_empty_mmdb_and_falls_back_safely() {
        assert!(Resolver::from_bytes(Vec::new()).is_err());
        assert!(Resolver::from_bytes(b"not a maxmind db".to_vec()).is_err());

        let tmp = tempfile::NamedTempFile::new().unwrap();
        let (resolver, err) = Resolver::open_or_empty(tmp.path());
        assert!(err.is_some());
        assert!(!resolver.is_loaded());
        assert_eq!(resolver.lookup("10.0.0.5"), GeoLocation::local());
        assert_eq!(resolver.lookup("8.8.8.8"), GeoLocation::missing());
    }
}
