//! Core foundations for JellyTrack: configuration, structured logging,
//! security primitives, client IP resolution, GeoIP lookup, post-quantum TLS policy,
//! and multi-provider media server abstractions.

pub mod config;
pub mod error;
pub mod geoip;
pub mod identity;
pub mod logging;
pub mod pqtls;
pub mod provider;
pub mod requestip;
pub mod security;

pub use config::{Config, DatabaseDriver, LogLevel};
pub use error::{ConfigError, GeoIpError, LoggingError, SecurityError, TlsError};
pub use provider::{
    MediaServerProvider, ProviderCapabilities, ProviderCredentials, ProviderError, ProviderItem,
    ProviderKind, ProviderLibrary, ProviderServerInfo, ProviderSession, ProviderUser,
    ProviderUserAccess,
};
