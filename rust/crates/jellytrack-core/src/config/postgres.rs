//! PostgreSQL DSN construction and database driver auto-detection helpers.

use std::net::Ipv6Addr;

use url::Url;

use crate::config::{DEFAULT_DATABASE_PATH, DatabaseDriver, first_non_empty};
use crate::error::ConfigError;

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

pub(super) fn resolve_database_with<F>(
    get: &F,
) -> Result<(DatabaseDriver, String, String), ConfigError>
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

/// Splits a `host:port` or `[ipv6]:port` string similarly to Go's `net.SplitHostPort`.
fn split_host_port(hostport: &str) -> Option<(&str, &str)> {
    if let Some(rest) = hostport.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = after.strip_prefix(':')?;
        return Some((host, port));
    }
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
