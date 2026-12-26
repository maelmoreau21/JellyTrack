//! Playback lifecycle, active stream tracking, download ingestion, and telemetry recording.
//!
//! Mirrors Go's `internal/plugin/playback.go` with optional MaxMind GeoIP enrichment
//! via `jellytrack_core::geoip::Resolver`.

pub(crate) mod active_stream;
pub(crate) mod download;
pub(crate) mod progress;
pub(crate) mod resume;
pub(crate) mod start;
pub(crate) mod state_change;
pub(crate) mod stop;

use std::sync::Arc;

use jellytrack_core::geoip::{GeoLocationKind, Resolver as GeoIpResolver};

pub(crate) use download::handle_media_downloaded;
pub(crate) use progress::handle_playback_progress;
pub(crate) use start::handle_playback_start;
pub(crate) use state_change::handle_state_changed;
pub(crate) use stop::handle_playback_end;

/// Resolves `(country, city)` via `geoip` when an IP is present and geolocated.
pub(crate) fn resolve_geo(
    geoip: &GeoIpResolver,
    ip: Option<&str>,
) -> (Option<String>, Option<String>) {
    let Some(address) = ip else {
        return (None, None);
    };
    let loc = geoip.lookup(address);
    if loc.kind != GeoLocationKind::Located || loc.country.is_empty() {
        return (None, None);
    }
    let city = if loc.city.is_empty() {
        None
    } else {
        Some(loc.city)
    };
    (Some(loc.country), city)
}

/// Converts an `i64` into an `i32` saturating safely for PostgreSQL `INTEGER` columns.
pub(crate) fn to_pg_i32(value: i64) -> i32 {
    i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX })
}

/// Helper for callers wanting a shared default GeoIP resolver.
pub fn empty_geoip_resolver() -> Arc<GeoIpResolver> {
    Arc::new(GeoIpResolver::empty())
}
