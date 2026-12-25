//! Core foundations for JellyTrack: configuration, domain models, structured logging,
//! security primitives, client IP resolution, GeoIP lookup, and post-quantum TLS policy.

pub mod config;
pub mod error;
pub mod geoip;
pub mod logging;
pub mod models;
pub mod pqtls;
pub mod requestip;
pub mod security;

pub use config::{Config, DatabaseDriver, LogLevel};
pub use error::{ConfigError, CoreError, GeoIpError, LoggingError, SecurityError, TlsError};
