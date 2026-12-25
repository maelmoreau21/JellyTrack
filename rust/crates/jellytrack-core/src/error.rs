//! Shared error types for `jellytrack-core`.

use thiserror::Error;

/// Top-level error enum aggregating all `jellytrack-core` error domains.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Configuration loading or validation failed.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// Security validation or cryptographic operation failed.
    #[error(transparent)]
    Security(#[from] SecurityError),
    /// GeoIP database open or lookup failed.
    #[error(transparent)]
    GeoIp(#[from] GeoIpError),
    /// Post-quantum TLS policy or configuration error.
    #[error(transparent)]
    Tls(#[from] TlsError),
    /// Structured logging initialization failed.
    #[error(transparent)]
    Logging(#[from] LoggingError),
    /// Underlying I/O error.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// JSON serialization or deserialization error.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Errors produced when loading or validating runtime configuration.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// `PORT` / `JELLYTRACK_PORT` is not an integer between 1 and 65535.
    #[error("PORT must be a number between 1 and 65535")]
    InvalidPort,
    /// `LOG_LEVEL` is not one of `debug`, `info`, `warn`, `warning`, or `error`.
    #[error("LOG_LEVEL must be debug, info, warn, or error")]
    InvalidLogLevel,
    /// `DATABASE_DRIVER` is not `sqlite` or `postgres`.
    #[error("DATABASE_DRIVER must be sqlite or postgres")]
    InvalidDatabaseDriver,
    /// `DATABASE_DRIVER=postgres` was requested without a URL or Postgres env vars.
    #[error("DATABASE_URL is required when DATABASE_DRIVER=postgres")]
    MissingDatabaseUrl,
}

/// Errors returned by URL/SSRF validation, upstream TLS policy, or crypto helpers.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SecurityError {
    /// An empty URL string was supplied.
    #[error("empty URL")]
    EmptyUrl,
    /// The URL could not be parsed.
    #[error("invalid URL format")]
    InvalidUrlFormat,
    /// The URL scheme is neither `http` nor `https`.
    #[error("URL scheme must be http or https")]
    InvalidUrlScheme,
    /// The URL has no host component.
    #[error("URL missing hostname")]
    MissingHostname,
    /// The URL contains embedded credentials or a `#fragment`.
    #[error("URL must not contain credentials or fragments")]
    CredentialsOrFragmentNotAllowed,
    /// The URL targets a cloud instance metadata endpoint.
    #[error("URL cannot target cloud metadata services")]
    CloudMetadataTarget,
    /// The upstream dial address could not be parsed or targets cloud metadata.
    #[error("unsafe server address")]
    UnsafeServerAddress,
    /// DNS resolution produced no IP addresses.
    #[error("server has no addresses")]
    NoServerAddresses,
    /// The resolved IP address is unspecified, multicast, link-local, or cloud metadata.
    #[error("server resolves to a prohibited address")]
    ProhibitedAddress,
    /// Plaintext `http://` to a public address is forbidden while `REQUIRE_TLS_UPSTREAM` is on.
    #[error(
        "unencrypted http:// to a public address is refused: use https:// (or REQUIRE_TLS_UPSTREAM=false)"
    )]
    PlaintextUpstream,
    /// Invalid key length or cryptographic primitive failure.
    #[error("cryptographic operation failed: {0}")]
    Crypto(String),
}

/// Errors produced when opening or querying a MaxMind `.mmdb` database.
#[derive(Debug, Error)]
pub enum GeoIpError {
    /// Failed to open or decode a MaxMind database file.
    #[error("geoip database error: {0}")]
    Database(#[from] maxminddb::MaxMindDBError),
}

/// Errors produced by post-quantum TLS policy checks or `rustls` configuration builders.
#[derive(Debug, Error)]
pub enum TlsError {
    /// A peer negotiated a classical (quantum-vulnerable) key exchange while `PQ_STRICT` is on.
    #[error(
        "post-quantum key exchange required: peer negotiated a classical group (set PQ_STRICT=false to allow it temporarily)"
    )]
    ClassicalKeyExchange,
    /// Building a `rustls` client or server configuration failed.
    #[error("tls configuration error: {0}")]
    Rustls(#[from] rustls::Error),
}

/// Errors produced while configuring structured logging.
#[derive(Debug, Error)]
pub enum LoggingError {
    /// A global tracing subscriber was already installed.
    #[error("global tracing subscriber already initialized: {0}")]
    AlreadyInitialized(String),
}
