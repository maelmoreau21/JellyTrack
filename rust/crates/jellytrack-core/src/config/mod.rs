//! Runtime environment configuration loading and validation.

mod postgres;
#[cfg(test)]
mod tests;

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::ConfigError;

pub use postgres::{resolve_postgres_url, resolve_postgres_url_with};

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

/// Runtime log verbosity levels accepted by `LOG_LEVEL`.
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
        }
    }
}

impl Config {
    /// Loads and validates configuration from the current process environment.
    pub fn load() -> Result<Self, ConfigError> {
        Self::load_from_env(|key| std::env::var(key).ok())
    }

    /// Loads and validates configuration using a custom environment lookup function.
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
        let (database_driver, database_url, database_path) = postgres::resolve_database_with(&get)?;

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
        })
    }
}

/// Loads `.env.local` and `.env` into the process environment if present.
///
/// Values in `.env.local` take precedence over `.env`, while non-empty process
/// environment variables are preserved. Missing or unreadable files are ignored.
pub fn load_dotenv() {
    for name in [".env.local", ".env"] {
        if let Ok(content) = std::fs::read(name) {
            apply_dotenv(&String::from_utf8_lossy(&content));
        }
    }
}

/// Sets every entry of `content` whose variable is unset or empty.
fn apply_dotenv(content: &str) {
    for (key, value) in parse_dotenv_entries(content) {
        if std::env::var_os(&key).is_some_and(|current| !current.is_empty()) {
            continue;
        }
        // Setting a variable is unsafe in this edition, so dotenvy does it. It gets
        // the parsed value fully escaped: its own rules stop at the first unquoted
        // space and expand `$NAME`, while `.env` values are taken literally here.
        let line = format!("{key}={}", quote_dotenv_value(&value));
        if value.contains('\0') || dotenvy::from_read_override(line.as_bytes()).is_err() {
            tracing::warn!(key, "ignored an invalid .env entry");
        }
    }
}

fn quote_dotenv_value(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for ch in value.chars() {
        if matches!(ch, '\\' | '"' | '$') {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted.push('"');
    quoted
}

/// Parses `.env` contents: `#` comment lines, an optional `export ` prefix and one pair
/// of surrounding quotes. Values are literal, with no escape, expansion or end comment.
fn parse_dotenv_entries(content: &str) -> Vec<(String, String)> {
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

pub(super) fn first_non_empty(values: &[Option<&str>]) -> String {
    for value in values.iter().flatten() {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    String::new()
}
