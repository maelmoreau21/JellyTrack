//! Playback lifecycle, active stream tracking, download ingestion, and telemetry recording.
//!
//! Addresses are located through `jellytrack_core::geoip::Resolver` when a MaxMind
//! database is configured.

pub(crate) mod active_stream;
pub(crate) mod download;
pub(crate) mod progress;
pub(crate) mod resume;
pub(crate) mod start;
pub(crate) mod state_change;
pub(crate) mod stop;

use std::sync::Arc;

use jellytrack_core::geoip::{GeoLocationKind, Resolver as GeoIpResolver};
use jellytrack_db::{Database, on_pool};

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

/// Clamps a number bound as `BIGINT` to what an `INTEGER` column of PostgreSQL can hold.
pub(crate) fn clamp_i32(value: i64) -> i64 {
    i64::from(to_pg_i32(value))
}

/// Reports whether the last pause or resume of a playback left it paused.
pub(crate) async fn is_paused(db: &Database, playback_id: &str) -> Result<bool, sqlx::Error> {
    let sql = db.bind(
        r#"SELECT "eventType" FROM "TelemetryEvent" WHERE "playbackId"=? AND "eventType" IN ('pause','resume') ORDER BY "createdAt" DESC LIMIT 1"#,
    );
    let last: Option<String> = on_pool!(db, pool => {
        sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
            .bind(playback_id)
            .fetch_optional(pool)
            .await?
    });
    Ok(last.as_deref() == Some("pause"))
}

/// Helper for callers wanting a shared default GeoIP resolver.
pub fn empty_geoip_resolver() -> Arc<GeoIpResolver> {
    Arc::new(GeoIpResolver::empty())
}
