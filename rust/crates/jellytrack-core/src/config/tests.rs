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
    assert_eq!(cfg.timezone, "UTC");
    assert_eq!(cfg.database_driver, DatabaseDriver::Sqlite);
    assert_eq!(cfg.database_path, "/data/jellytrack.db");
    assert_eq!(cfg.log_level, LogLevel::Info);
    assert_eq!(cfg.jellyfin_server_id, "master");
    assert_eq!(cfg.jellyfin_server_name, "Master Jellyfin");
    assert_eq!(cfg.geoip_database_path, "/data/GeoLite2-Country.mmdb");
    assert_eq!(cfg, Config::default());
}

#[test]
fn supports_port_and_database_overrides() {
    let cfg = Config::load_from_env(env_from(&[
        ("PORT", "8080"),
        ("DATABASE_DRIVER", "postgres"),
        ("DATABASE_URL", "postgresql://db.example/jellytrack"),
        ("LOG_LEVEL", "warning"),
    ]))
    .unwrap();
    assert_eq!(cfg.port, 8080);
    assert_eq!(cfg.database_driver, DatabaseDriver::Postgres);
    assert_eq!(cfg.database_url, "postgresql://db.example/jellytrack");
    assert_eq!(cfg.log_level, LogLevel::Warn);

    let cfg_prefixed = Config::load_from_env(env_from(&[
        ("JELLYTRACK_PORT", "4000"),
        ("PORT", "8080"),
        ("JELLYTRACK_JELLYFIN_API_KEY", "fallback-key"),
    ]))
    .unwrap();
    assert_eq!(cfg_prefixed.port, 4000);
    assert_eq!(cfg_prefixed.jellyfin_api_key, "fallback-key");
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
fn postgres_credentials_and_name_are_fully_encoded() {
    let url = resolve_postgres_url_with(env_from(&[
        ("DB_HOST", "db"),
        ("DB_USER", "50%40"),
        ("DB_PASSWORD", "a%40b+c 100%"),
        ("DB_NAME", "tracks?#1%20"),
    ]));
    assert_eq!(
        url,
        "postgres://50%2540:a%2540b%2Bc%20100%25@db:5432/tracks%3F%231%2520?sslmode=disable"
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
fn parses_dotenv_entries() {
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
fn dotenv_values_reach_the_environment_unchanged() {
    // `PATH` is always set and must survive; the other names exist only here.
    let path = std::env::var("PATH").unwrap();
    apply_dotenv(
        "\
PATH=overwritten
JT_DOTENV_NAME=Master Jellyfin
JT_DOTENV_SECRET=pa$$HOME\\n'x\"y #z\\
bad-key=skipped
JT_DOTENV_QUOTED='a b'
JT_DOTENV_QUOTED=second
JT_DOTENV_LAST=end
",
    );
    let var = |key: &str| std::env::var(key).unwrap();
    assert_eq!(var("PATH"), path);
    assert_eq!(var("JT_DOTENV_NAME"), "Master Jellyfin");
    assert_eq!(var("JT_DOTENV_SECRET"), "pa$$HOME\\n'x\"y #z\\");
    assert_eq!(var("JT_DOTENV_QUOTED"), "a b");
    assert_eq!(var("JT_DOTENV_LAST"), "end");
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
