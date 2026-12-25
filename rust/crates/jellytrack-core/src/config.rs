//! Runtime environment configuration loading and validation.
//!
//! Mirrors Go's `internal/config` (`config.go`, `environment.go`, `location.go`).

use std::fmt;
use std::net::Ipv6Addr;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::ConfigError;

/// Default HTTP listen port when neither `JELLYTRACK_PORT` nor `PORT` is set.
pub const DEFAULT_PORT: u16 = 3000;
/// Default IANA timezone name used for charts, calendar days, and schedules.
pub const DEFAULT_TIMEZONE: &str = "UTC";
/// Default embedded SQLite database path.
pub const DEFAULT_DATABASE_PATH: &str = "/data/jellytrack.db";
/// Default primary Jellyfin server identifier.
pub const DEFAULT_JELLYFIN_SERVER_ID: &str = "master";
/// Default primary Jellyfin server display name.
pub const DEFAULT_JELLYFIN_SERVER_NAME: &str = "Master Jellyfin";
/// Default MaxMind GeoLite2 database path.
pub const DEFAULT_GEOIP_DATABASE_PATH: &str = "/data/GeoLite2-Country.mmdb";

/// Supported database engines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseDriver {
    /// Embedded SQLite database (default).
    #[default]
    Sqlite,
    /// External PostgreSQL database.
    Postgres,
}

impl DatabaseDriver {
    /// Returns the lowercase driver name used in configuration and SQL binding.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
        }
    }
}

impl fmt::Display for DatabaseDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DatabaseDriver {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sqlite" => Ok(Self::Sqlite),
            "postgres" => Ok(Self::Postgres),
            _ => Err(ConfigError::InvalidDatabaseDriver),
        }
    }
}

/// Runtime log verbosity levels matching Go `slog.Level` parsing in `config.Load()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    /// Verbose debugging output.
    Debug,
    /// Standard operational output (default).
    #[default]
    Info,
    /// Warnings and recoverable issues.
    Warn,
    /// Errors only.
    Error,
}

impl LogLevel {
    /// Returns the lowercase level directive string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    /// Converts this level into a [`tracing::Level`].
    pub fn to_tracing_level(self) -> tracing::Level {
        match self {
            Self::Debug => tracing::Level::DEBUG,
            Self::Info => tracing::Level::INFO,
            Self::Warn => tracing::Level::WARN,
            Self::Error => tracing::Level::ERROR,
        }
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LogLevel {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "info" => Ok(Self::Info),
            "debug" => Ok(Self::Debug),
            "warn" | "warning" => Ok(Self::Warn),
            "error" => Ok(Self::Error),
            _ => Err(ConfigError::InvalidLogLevel),
        }
    }
}

/// Validated JellyTrack runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// HTTP/HTTPS listen port (`JELLYTRACK_PORT`, `PORT`, default `3000`).
    pub port: u16,
    /// Display/calendar timezone name (`TZ`, default `"UTC"`).
    pub timezone: String,
    /// Structured log level (`LOG_LEVEL`, default `LogLevel::Info`).
    pub log_level: LogLevel,
    /// Active database backend (`sqlite` or `postgres`).
    pub database_driver: DatabaseDriver,
    /// Database connection URL (used for PostgreSQL or explicit `DATABASE_URL`).
    pub database_url: String,
    /// SQLite file path (`DATABASE_PATH`, default `"/data/jellytrack.db"`).
    pub database_path: String,
    /// Optional master Jellyfin URL (`JELLYFIN_URL`).
    pub jellyfin_url: String,
    /// Optional master Jellyfin API key (`JELLYFIN_API_KEY` or `JELLYTRACK_JELLYFIN_API_KEY`).
    pub jellyfin_api_key: String,
    /// Master Jellyfin server ID (`JELLYFIN_SERVER_ID`, default `"master"`).
    pub jellyfin_server_id: String,
    /// Master Jellyfin server display name (`JELLYFIN_SERVER_NAME`, default `"Master Jellyfin"`).
    pub jellyfin_server_name: String,
    /// Path to MaxMind GeoLite2 `.mmdb` file (`GEOIP_DATABASE_PATH`).
    pub geoip_database_path: String,
    /// Enables pprof/profiling endpoints (`ENABLE_PPROF` or `JELLYTRACK_PPROF`).
    pub enable_pprof: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            timezone: DEFAULT_TIMEZONE.to_owned(),
            log_level: LogLevel::Info,
            database_driver: DatabaseDriver::Sqlite,
            database_url: String::new(),
            database_path: DEFAULT_DATABASE_PATH.to_owned(),
            jellyfin_url: String::new(),
            jellyfin_api_key: String::new(),
            jellyfin_server_id: DEFAULT_JELLYFIN_SERVER_ID.to_owned(),
            jellyfin_server_name: DEFAULT_JELLYFIN_SERVER_NAME.to_owned(),
            geoip_database_path: DEFAULT_GEOIP_DATABASE_PATH.to_owned(),
            enable_pprof: false,
        }
    }
}

impl Config {
    /// Loads and validates configuration from the current process environment.
    pub fn load() -> Result<Self, ConfigError> {
        Self::load_from_env(|key| std::env::var(key).ok())
    }

    /// Loads and validates configuration using a custom environment lookup function.
    ///
    /// This enables deterministic, race-free unit testing without mutating process env vars.
    pub fn load_from_env<F>(get: F) -> Result<Self, ConfigError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let port_raw = first_non_empty(&[
            get("JELLYTRACK_PORT").as_deref(),
            get("PORT").as_deref(),
            Some("3000"),
        ]);
        let port = parse_port(&port_raw)?;

        let log_level = get("LOG_LEVEL").unwrap_or_default().parse::<LogLevel>()?;

        let (database_driver, database_url, database_path) = resolve_database_with(&get)?;

        let enable_pprof = get("ENABLE_PPROF").is_some_and(|v| v.eq_ignore_ascii_case("true"))
            || get("JELLYTRACK_PPROF").is_some_and(|v| v.eq_ignore_ascii_case("true"));

        Ok(Self {
            port,
            timezone: first_non_empty(&[get("TZ").as_deref(), Some(DEFAULT_TIMEZONE)]),
            log_level,
            database_driver,
            database_url,
            database_path,
            jellyfin_url: first_non_empty(&[get("JELLYFIN_URL").as_deref()]),
            jellyfin_api_key: first_non_empty(&[
                get("JELLYFIN_API_KEY").as_deref(),
                get("JELLYTRACK_JELLYFIN_API_KEY").as_deref(),
            ]),
            jellyfin_server_id: first_non_empty(&[
                get("JELLYFIN_SERVER_ID").as_deref(),
                Some(DEFAULT_JELLYFIN_SERVER_ID),
            ]),
            jellyfin_server_name: first_non_empty(&[
                get("JELLYFIN_SERVER_NAME").as_deref(),
                Some(DEFAULT_JELLYFIN_SERVER_NAME),
            ]),
            geoip_database_path: first_non_empty(&[
                get("GEOIP_DATABASE_PATH").as_deref(),
                Some(DEFAULT_GEOIP_DATABASE_PATH),
            ]),
            enable_pprof,
        })
    }

    /// Returns the port formatted as a decimal string (matching Go's `Config.Port`).
    pub fn port_string(&self) -> String {
        self.port.to_string()
    }
}

/// Loads `.env.local` and `.env` into the process environment if present.
///
/// Values in `.env.local` take precedence over `.env`, while existing process
/// environment variables are preserved. Missing or unreadable files are ignored.
pub fn load_dotenv() {
    let _ = dotenvy::from_filename(".env.local");
    let _ = dotenvy::from_filename(".env");
}

/// Parses `.env` file contents using Go's `LoadDotEnv` line-parsing rules.
///
/// Blank lines and `#` comments are skipped, optional `export ` prefixes are
/// stripped, and matching surrounding `"..."` or `'...'` quotes are unwrapped.
pub fn parse_dotenv_entries(content: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for raw_line in content.split('\n') {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("export ") {
            line = rest.trim();
        }
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        if key.is_empty() {
            continue;
        }
        let mut val = raw_val.trim();
        if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            val = &val[1..val.len() - 1];
        }
        entries.push((key.to_owned(), val.to_owned()));
    }
    entries
}

/// Extracts or constructs a PostgreSQL DSN from standard and legacy env vars.
pub fn resolve_postgres_url() -> String {
    resolve_postgres_url_with(|key| std::env::var(key).ok())
}

/// Extracts or constructs a PostgreSQL DSN using a custom environment lookup function.
pub fn resolve_postgres_url_with<F>(get: F) -> String
where
    F: Fn(&str) -> Option<String>,
{
    let raw = get("DATABASE_URL").map_or_default(|s| s.trim().to_owned());
    if raw.starts_with("postgres://") || raw.starts_with("postgresql://") {
        return raw;
    }

    let mut user = first_non_empty(&[
        get("JELLYTRACK_DB_USER").as_deref(),
        get("DB_USER").as_deref(),
        get("POSTGRES_USER").as_deref(),
    ]);
    let pass = first_non_empty(&[
        get("JELLYTRACK_DB_PASSWORD").as_deref(),
        get("DB_PASSWORD").as_deref(),
        get("POSTGRES_PASSWORD").as_deref(),
    ]);
    let mut host = first_non_empty(&[
        get("JELLYTRACK_DB_HOST").as_deref(),
        get("DB_HOST").as_deref(),
        get("POSTGRES_IP").as_deref(),
    ]);
    let mut port = first_non_empty(&[
        get("JELLYTRACK_DB_PORT").as_deref(),
        get("DB_PORT").as_deref(),
        get("POSTGRES_PORT").as_deref(),
        Some("5432"),
    ]);
    let mut db_name = first_non_empty(&[
        get("JELLYTRACK_DB_NAME").as_deref(),
        get("DB_NAME").as_deref(),
        get("POSTGRES_DB").as_deref(),
    ]);

    if user.is_empty()
        && pass.is_empty()
        && host.is_empty()
        && (db_name.is_empty() || db_name == "JellyTrack")
    {
        return String::new();
    }

    if user.is_empty() {
        "JellyTrack".clone_into(&mut user);
    }
    if host.is_empty() {
        "postgres".clone_into(&mut host);
    }
    if db_name.is_empty() {
        "JellyTrack".clone_into(&mut db_name);
    }

    if let Some((split_host, split_port)) = split_host_port(&host)
        && !split_host.is_empty()
    {
        let new_host = split_host.to_owned();
        let new_port = split_port.to_owned();
        host = new_host;
        if port == "5432" || port.is_empty() {
            port = new_port;
        }
    }

    let ssl_mode = first_non_empty(&[
        get("DB_SSLMODE").as_deref(),
        get("POSTGRES_SSLMODE").as_deref(),
        Some("disable"),
    ]);

    build_postgres_url(&user, &pass, &host, &port, &db_name, &ssl_mode)
}

/// Looks up environment variable aliases in order, distinguishing an explicitly
/// set empty value (`Some("")` -> `("", true)`) from absence (`(fallback, false)`).
pub fn environment_override(fallback: &str, keys: &[&str]) -> (String, bool) {
    environment_override_with(fallback, keys, |key| std::env::var(key).ok())
}

/// Custom-env variant of [`environment_override`] for deterministic testing.
pub fn environment_override_with<F>(fallback: &str, keys: &[&str], get: F) -> (String, bool)
where
    F: Fn(&str) -> Option<String>,
{
    for key in keys {
        if let Some(value) = get(key) {
            return (value.trim().to_owned(), true);
        }
    }
    (fallback.to_owned(), false)
}

/// Evaluates truthy boolean environment strings (`1`, `true`, `yes`, `on`, case-insensitive).
pub fn environment_bool(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed == "1"
        || trimmed.eq_ignore_ascii_case("true")
        || trimmed.eq_ignore_ascii_case("yes")
        || trimmed.eq_ignore_ascii_case("on")
}

/// Returns the configured display/calendar timezone (`TZ`), defaulting to `"UTC"`.
///
/// Matches Go's `config.Location()` convention where stored timestamps remain UTC
/// while charts, calendar days, and planned tasks follow `TZ`.
pub fn location_name() -> String {
    location_name_with(|key| std::env::var(key).ok())
}

/// Custom-env variant of [`location_name`].
pub fn location_name_with<F>(get: F) -> String
where
    F: Fn(&str) -> Option<String>,
{
    first_non_empty(&[get("TZ").as_deref(), Some(DEFAULT_TIMEZONE)])
}

fn parse_port(raw: &str) -> Result<u16, ConfigError> {
    let port: u16 = raw.parse().map_err(|_| ConfigError::InvalidPort)?;
    if port == 0 {
        return Err(ConfigError::InvalidPort);
    }
    Ok(port)
}

fn resolve_database_with<F>(get: &F) -> Result<(DatabaseDriver, String, String), ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    let explicit_driver = get("DATABASE_DRIVER").map_or_default(|s| s.trim().to_ascii_lowercase());
    let raw_url = get("DATABASE_URL").map_or_default(|s| s.trim().to_owned());
    let db_path = first_non_empty(&[get("DATABASE_PATH").as_deref(), Some(DEFAULT_DATABASE_PATH)]);

    let pg_url = resolve_postgres_url_with(get);
    let url_is_pg = raw_url.starts_with("postgres://") || raw_url.starts_with("postgresql://");

    match explicit_driver.as_str() {
        "sqlite" => Ok((DatabaseDriver::Sqlite, raw_url, db_path)),
        "postgres" => {
            if !raw_url.is_empty() {
                Ok((DatabaseDriver::Postgres, raw_url, db_path))
            } else if !pg_url.is_empty() {
                Ok((DatabaseDriver::Postgres, pg_url, db_path))
            } else {
                Err(ConfigError::MissingDatabaseUrl)
            }
        }
        "" => {
            if url_is_pg {
                Ok((DatabaseDriver::Postgres, raw_url, db_path))
            } else if !pg_url.is_empty() && has_postgres_config(get) {
                Ok((DatabaseDriver::Postgres, pg_url, db_path))
            } else {
                Ok((DatabaseDriver::Sqlite, raw_url, db_path))
            }
        }
        _ => Err(ConfigError::InvalidDatabaseDriver),
    }
}

fn has_postgres_config<F>(get: &F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    !first_non_empty(&[
        get("JELLYTRACK_DB_HOST").as_deref(),
        get("DB_HOST").as_deref(),
        get("POSTGRES_IP").as_deref(),
        get("JELLYTRACK_DB_PASSWORD").as_deref(),
        get("DB_PASSWORD").as_deref(),
        get("POSTGRES_PASSWORD").as_deref(),
        get("JELLYTRACK_DB_USER").as_deref(),
        get("DB_USER").as_deref(),
        get("POSTGRES_USER").as_deref(),
    ])
    .is_empty()
}

fn first_non_empty(values: &[Option<&str>]) -> String {
    for value in values.iter().flatten() {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    String::new()
}

/// Splits a `host:port` or `[ipv6]:port` string similarly to Go's `net.SplitHostPort`.
fn split_host_port(hostport: &str) -> Option<(&str, &str)> {
    if let Some(rest) = hostport.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = after.strip_prefix(':')?;
        return Some((host, port));
    }
    // Reject bare IPv6 addresses containing multiple colons without brackets.
    let (host, port) = hostport.rsplit_once(':')?;
    if host.contains(':') {
        return None;
    }
    Some((host, port))
}

fn build_postgres_url(
    user: &str,
    pass: &str,
    host: &str,
    port: &str,
    db_name: &str,
    ssl_mode: &str,
) -> String {
    let formatted_host = if host.parse::<Ipv6Addr>().is_ok() {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let authority = if port.is_empty() {
        formatted_host
    } else {
        format!("{formatted_host}:{port}")
    };
    let path = format!("/{}", db_name.trim_start_matches('/'));
    let base = format!("postgres://{authority}{path}?sslmode={ssl_mode}");
    if let Ok(mut parsed) = Url::parse(&base) {
        let _ = parsed.set_username(user);
        if !pass.is_empty() {
            let _ = parsed.set_password(Some(pass));
        }
        return parsed.into();
    }
    // Fallback if host/port cannot be parsed by `url::Url` (e.g. non-numeric port).
    let encoded_user = percent_encode_userinfo(user);
    if pass.is_empty() {
        format!("postgres://{encoded_user}@{authority}{path}?sslmode={ssl_mode}")
    } else {
        let encoded_pass = percent_encode_userinfo(pass);
        format!("postgres://{encoded_user}:{encoded_pass}@{authority}{path}?sslmode={ssl_mode}")
    }
}

fn percent_encode_userinfo(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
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
    fn defaults_to_embedded_sqlite() {
        let cfg = Config::load_from_env(env_from(&[])).unwrap();
        assert_eq!(cfg.port, 3000);
        assert_eq!(cfg.port_string(), "3000");
        assert_eq!(cfg.timezone, "UTC");
        assert_eq!(cfg.database_driver, DatabaseDriver::Sqlite);
        assert_eq!(cfg.database_path, "/data/jellytrack.db");
        assert_eq!(cfg.log_level, LogLevel::Info);
        assert_eq!(cfg.jellyfin_server_id, "master");
        assert_eq!(cfg.jellyfin_server_name, "Master Jellyfin");
        assert_eq!(cfg.geoip_database_path, "/data/GeoLite2-Country.mmdb");
        assert!(!cfg.enable_pprof);
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn supports_port_and_database_overrides() {
        let cfg = Config::load_from_env(env_from(&[
            ("PORT", "8080"),
            ("DATABASE_DRIVER", "postgres"),
            ("DATABASE_URL", "postgresql://db.example/jellytrack"),
            ("LOG_LEVEL", "warning"),
            ("ENABLE_PPROF", "true"),
        ]))
        .unwrap();
        assert_eq!(cfg.port, 8080);
        assert_eq!(cfg.database_driver, DatabaseDriver::Postgres);
        assert_eq!(cfg.database_url, "postgresql://db.example/jellytrack");
        assert_eq!(cfg.log_level, LogLevel::Warn);
        assert!(cfg.enable_pprof);

        let cfg_prefixed = Config::load_from_env(env_from(&[
            ("JELLYTRACK_PORT", "4000"),
            ("PORT", "8080"),
            ("JELLYTRACK_JELLYFIN_API_KEY", "fallback-key"),
            ("JELLYTRACK_PPROF", "TRUE"),
        ]))
        .unwrap();
        assert_eq!(cfg_prefixed.port, 4000);
        assert_eq!(cfg_prefixed.jellyfin_api_key, "fallback-key");
        assert!(cfg_prefixed.enable_pprof);
    }

    #[test]
    fn rejects_invalid_configuration() {
        assert_eq!(
            Config::load_from_env(env_from(&[
                ("PORT", "70000"),
                ("DATABASE_DRIVER", "sqlite")
            ])),
            Err(ConfigError::InvalidPort)
        );
        assert_eq!(
            Config::load_from_env(env_from(&[("PORT", "0")])),
            Err(ConfigError::InvalidPort)
        );
        assert_eq!(
            Config::load_from_env(env_from(&[("PORT", "abc")])),
            Err(ConfigError::InvalidPort)
        );
        assert_eq!(
            Config::load_from_env(env_from(&[("PORT", "3000"), ("DATABASE_DRIVER", "mysql")])),
            Err(ConfigError::InvalidDatabaseDriver)
        );
        assert_eq!(
            Config::load_from_env(env_from(&[
                ("PORT", "3000"),
                ("DATABASE_DRIVER", "postgres")
            ])),
            Err(ConfigError::MissingDatabaseUrl)
        );
        assert_eq!(
            Config::load_from_env(env_from(&[("LOG_LEVEL", "verbose")])),
            Err(ConfigError::InvalidLogLevel)
        );
    }

    #[test]
    fn auto_detects_postgres_from_url() {
        let cfg = Config::load_from_env(env_from(&[(
            "DATABASE_URL",
            "postgres://user:pass@localhost:5432/jellytrack",
        )]))
        .unwrap();
        assert_eq!(cfg.database_driver, DatabaseDriver::Postgres);
        assert_eq!(
            cfg.database_url,
            "postgres://user:pass@localhost:5432/jellytrack"
        );
    }

    #[test]
    fn auto_detects_postgres_from_postgres_env_vars() {
        let cfg = Config::load_from_env(env_from(&[
            ("POSTGRES_USER", "custom_user"),
            ("POSTGRES_PASSWORD", "secret123"),
            ("POSTGRES_IP", "10.0.0.5"),
            ("POSTGRES_PORT", "5433"),
            ("POSTGRES_DB", "custom_db"),
        ]))
        .unwrap();
        assert_eq!(cfg.database_driver, DatabaseDriver::Postgres);
        assert_eq!(
            cfg.database_url,
            "postgres://custom_user:secret123@10.0.0.5:5433/custom_db?sslmode=disable"
        );
    }

    #[test]
    fn auto_detects_postgres_from_db_env_vars() {
        let cfg = Config::load_from_env(env_from(&[
            ("DB_HOST", "postgres18"),
            ("DB_PORT", "5432"),
            ("DB_NAME", "jellytrack_db"),
            ("DB_USER", "jellytrack_user"),
            ("DB_PASSWORD", "jellytrack_pass"),
        ]))
        .unwrap();
        assert_eq!(cfg.database_driver, DatabaseDriver::Postgres);
        assert_eq!(
            cfg.database_url,
            "postgres://jellytrack_user:jellytrack_pass@postgres18:5432/jellytrack_db?sslmode=disable"
        );
    }

    #[test]
    fn auto_detects_postgres_from_jellytrack_db_env_vars_with_special_password() {
        let cfg = Config::load_from_env(env_from(&[
            ("DB_HOST", "192.168.1.50"),
            ("DB_PORT", "5432"),
            ("JELLYTRACK_DB_NAME", "nas_jellytrack"),
            ("JELLYTRACK_DB_USER", "nas_user"),
            ("JELLYTRACK_DB_PASSWORD", "p@ss:w#rd"),
        ]))
        .unwrap();
        assert_eq!(cfg.database_driver, DatabaseDriver::Postgres);
        assert_eq!(
            cfg.database_url,
            "postgres://nas_user:p%40ss%3Aw%23rd@192.168.1.50:5432/nas_jellytrack?sslmode=disable"
        );
    }

    #[test]
    fn supports_external_postgres_with_sslmode() {
        let cfg = Config::load_from_env(env_from(&[
            ("DATABASE_DRIVER", "postgres"),
            ("DB_HOST", "external-pg18"),
            ("DB_PORT", "5432"),
            ("DB_USER", "ext_admin"),
            ("DB_PASSWORD", "ext_secret"),
            ("DB_NAME", "jellytrack_prod"),
            ("DB_SSLMODE", "verify-full"),
        ]))
        .unwrap();
        assert_eq!(cfg.database_driver, DatabaseDriver::Postgres);
        assert_eq!(
            cfg.database_url,
            "postgres://ext_admin:ext_secret@external-pg18:5432/jellytrack_prod?sslmode=verify-full"
        );
    }

    #[test]
    fn splits_host_port_in_db_host() {
        let url = resolve_postgres_url_with(env_from(&[
            ("DB_HOST", "db.internal:5439"),
            ("DB_USER", "alice"),
        ]));
        assert_eq!(
            url,
            "postgres://alice@db.internal:5439/JellyTrack?sslmode=disable"
        );
    }

    #[test]
    fn parses_dotenv_entries_like_go() {
        let content = "\
# comment
  
export PORT=8080
SINGLE='hello world'
DOUBLE=\"foo=bar\"
PLAIN = value  
INVALID_LINE
=missing_key
";
        let entries = parse_dotenv_entries(content);
        assert_eq!(
            entries,
            vec![
                ("PORT".to_owned(), "8080".to_owned()),
                ("SINGLE".to_owned(), "hello world".to_owned()),
                ("DOUBLE".to_owned(), "foo=bar".to_owned()),
                ("PLAIN".to_owned(), "value".to_owned()),
            ]
        );
    }

    #[test]
    fn environment_override_distinguishes_empty_from_absent() {
        let env = env_from(&[("PRIMARY", ""), ("FALLBACK", "ignored")]);
        assert_eq!(
            environment_override_with("default", &["PRIMARY", "FALLBACK"], &env),
            (String::new(), true)
        );
        assert_eq!(
            environment_override_with("default", &["MISSING"], &env),
            ("default".to_owned(), false)
        );
    }

    #[test]
    fn environment_bool_matches_truthy_values() {
        for v in ["1", "true", "TRUE", "yes", "Yes", "on", "ON", " true "] {
            assert!(environment_bool(v), "expected {v:?} to be true");
        }
        for v in ["", "0", "false", "no", "off", "maybe"] {
            assert!(!environment_bool(v), "expected {v:?} to be false");
        }
    }
}
