//! JellyTrack CLI command dispatch, environment loading, scheduler lifecycle, and loopback healthcheck.

pub mod cli;
pub mod scheduler;
pub mod tls;

use std::fs::OpenOptions;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::time::Duration;

use jellytrack_backup::{decrypt_backup_bytes, reencrypt_backup_bytes};
use jellytrack_core::config::{Config, load_dotenv as core_load_dotenv, resolve_postgres_url};
use jellytrack_core::logging::init_json_logging;
use jellytrack_core::pqtls;
use jellytrack_db::{Database, IMPORT_TABLES, import_postgres};
use jellytrack_web::state::AppState;
use thiserror::Error;
use tokio::net::TcpListener;
use tracing::{info, warn};

use crate::cli::{Cli, Command};
use crate::scheduler::{Scheduler, SchedulerConfig};

/// Default HTTP listen port matching Go's `internal/config`.
pub const DEFAULT_PORT: u16 = 3000;

/// Timeout used for loopback self-checks in `healthcheck`.
const HEALTHCHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// Errors returned by CLI subcommands.
#[derive(Debug, Error)]
pub enum CliError {
    /// Invalid runtime configuration (port, TLS file pairing, etc.).
    #[error("configuration error: {0}")]
    Config(String),

    /// Database open or migration error.
    #[error("database startup failed: {0}")]
    Database(#[from] jellytrack_db::DbError),

    /// Web application state initialization error.
    #[error("web startup failed: {0}")]
    Web(#[from] jellytrack_web::state::WebError),

    /// Backup decryption/re-encryption failure.
    #[error("{operation} failed: {source}")]
    Backup {
        /// Subcommand name (`decrypt-backup` or `reencrypt-backup`).
        operation: &'static str,
        /// Underlying backup error.
        #[source]
        source: jellytrack_backup::BackupError,
    },

    /// Network or filesystem I/O failure.
    #[error("server error: {0}")]
    Io(#[from] std::io::Error),

    /// HTTP client construction or request error during `healthcheck`.
    #[error("health endpoint is unavailable: {0}")]
    HealthUnavailable(#[from] reqwest::Error),

    /// Non-200 HTTP status returned by `/api/health`.
    #[error("health endpoint returned {0}")]
    HealthStatus(reqwest::StatusCode),

    /// PostgreSQL import failure.
    #[error("import failed: {0}")]
    Import(String),
}

/// Loads `.env.local` and `.env` if present without overriding existing process env vars.
pub fn load_dotenv() {
    core_load_dotenv();
}

/// Resolves the listening port from `JELLYTRACK_PORT`, `PORT`, or [`DEFAULT_PORT`].
pub fn resolve_port() -> Result<u16, CliError> {
    parse_port_from(
        std::env::var("JELLYTRACK_PORT").ok().as_deref(),
        std::env::var("PORT").ok().as_deref(),
    )
}

/// Parses and validates a port value from candidate environment values.
pub fn parse_port_from(jellytrack_port: Option<&str>, port: Option<&str>) -> Result<u16, CliError> {
    let raw = [jellytrack_port, port]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty());

    let Some(raw_port) = raw else {
        return Ok(DEFAULT_PORT);
    };

    match raw_port.parse::<u16>() {
        Ok(value) if value >= 1 => Ok(value),
        _ => Err(CliError::Config(
            "PORT must be a number between 1 and 65535".to_owned(),
        )),
    }
}

/// Reads `TLS_CERT_FILE` and `TLS_KEY_FILE`, rejecting half-configured TLS.
pub fn tls_files_from_env() -> Result<Option<(String, String)>, CliError> {
    validate_tls_files(
        std::env::var("TLS_CERT_FILE").ok().as_deref(),
        std::env::var("TLS_KEY_FILE").ok().as_deref(),
    )
}

/// Validates that certificate and key paths are either both present or both absent.
pub fn validate_tls_files(
    cert: Option<&str>,
    key: Option<&str>,
) -> Result<Option<(String, String)>, CliError> {
    let cert_trimmed = cert.map(str::trim).filter(|v| !v.is_empty());
    let key_trimmed = key.map(str::trim).filter(|v| !v.is_empty());

    match (cert_trimmed, key_trimmed) {
        (Some(c), Some(k)) => Ok(Some((c.to_owned(), k.to_owned()))),
        (None, None) => Ok(None),
        _ => Err(CliError::Config(
            "TLS_CERT_FILE and TLS_KEY_FILE must be set together".to_owned(),
        )),
    }
}

/// Writes `data` to `output` exclusively (`create_new`), refusing to overwrite existing files.
///
/// Mirrors Go's `os.OpenFile(output, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)`.
pub fn write_exclusive_file(output: &Path, data: &[u8]) -> Result<(), std::io::Error> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(output)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

/// Performs `decrypt-backup` or `reencrypt-backup` between `input` and `output`.
pub fn run_backup_transform(input: &Path, output: &Path, reencrypt: bool) -> Result<(), CliError> {
    let operation = if reencrypt {
        "reencrypt-backup"
    } else {
        "decrypt-backup"
    };
    let raw = std::fs::read(input)?;
    let transformed = if reencrypt {
        reencrypt_backup_bytes(&raw)
    } else {
        decrypt_backup_bytes(&raw)
    }
    .map_err(|source| CliError::Backup { operation, source })?;
    write_exclusive_file(output, &transformed)?;
    Ok(())
}

/// Performs an HTTP GET against the given health endpoint URL and requires `200 OK`.
pub async fn check_health_url(url: &str, insecure_tls: bool) -> Result<(), CliError> {
    let client = reqwest::Client::builder()
        .timeout(HEALTHCHECK_TIMEOUT)
        .danger_accept_invalid_certs(insecure_tls)
        .build()?;

    let response = client.get(url).send().await?;
    let status = response.status();
    if status != reqwest::StatusCode::OK {
        return Err(CliError::HealthStatus(status));
    }
    Ok(())
}

/// Executes the `healthcheck` subcommand against loopback `127.0.0.1:<port>/api/health`.
pub async fn run_healthcheck() -> Result<(), CliError> {
    let cfg = Config::load().map_err(|e| CliError::Config(e.to_string()))?;
    let has_tls = tls_files_from_env()?.is_some();
    let scheme = if has_tls { "https" } else { "http" };
    let url = format!("{scheme}://127.0.0.1:{}/api/health", cfg.port);
    check_health_url(&url, has_tls).await
}

/// Executes the `import-postgres` subcommand matching Go's `database.RunPostgresImport`.
pub async fn run_import_postgres(target: &Path) -> Result<(), CliError> {
    let source_url = std::env::var("DATABASE_URL")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let resolved = resolve_postgres_url();
            (!resolved.is_empty()).then_some(resolved)
        })
        .ok_or_else(|| {
            CliError::Import(
                "DATABASE_URL (or POSTGRES_* environment variables) must be configured to connect to PostgreSQL"
                    .to_owned(),
            )
        })?;

    let counts = import_postgres(&source_url, target)
        .await
        .map_err(|e| CliError::Import(e.to_string()))?;

    for table in IMPORT_TABLES {
        let count = counts.get(*table).map_or(0, |c| c.target);
        println!("{table:<22} {count} rows verified");
    }
    println!("SQLite database created: {}", target.display());
    Ok(())
}

/// Executes the parsed CLI command.
pub async fn run(cli: Cli) -> Result<(), CliError> {
    match cli.resolved_command() {
        Command::Serve => run_serve().await,
        Command::Healthcheck => run_healthcheck().await,
        Command::DecryptBackup { input, output } => run_backup_transform(&input, &output, false),
        Command::ReencryptBackup { input, output } => run_backup_transform(&input, &output, true),
        Command::ImportPostgres { target } => run_import_postgres(&target).await,
    }
}

async fn run_serve() -> Result<(), CliError> {
    let cfg = Config::load().map_err(|e| CliError::Config(e.to_string()))?;
    let _ = init_json_logging(cfg.log_level);

    let tls_files = tls_files_from_env()?;
    let pq_strict = pqtls::strict();

    let db = Database::open(&cfg).await?;
    let scheduler = Scheduler::start(&db, SchedulerConfig::default());

    let state = AppState::new(db.clone(), cfg.clone())?;
    let app = jellytrack_web::build_router(state);

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), cfg.port);
    let listener = TcpListener::bind(addr).await?;

    if tls_files.is_none() {
        warn!(
            "HTTPS is not enabled: terminate TLS 1.3 with X25519MLKEM768 on the reverse proxy, or set TLS_CERT_FILE and TLS_KEY_FILE"
        );
    }
    if !pq_strict {
        warn!(
            "PQ_STRICT=false: classical TLS key exchange is allowed; traffic recorded today could be decrypted by a future quantum computer"
        );
    }

    info!(
        address = %addr,
        database_mode = cfg.database_driver.as_str(),
        https = tls_files.is_some(),
        pq_strict,
        "starting JellyTrack"
    );

    let serve_result = if let Some((cert_file, key_file)) = tls_files {
        let acceptor =
            tls::build_tls_acceptor(Path::new(&cert_file), Path::new(&key_file), pq_strict)?;
        tls::serve_tls_with_shutdown(listener, acceptor, app, shutdown_signal()).await
    } else {
        jellytrack_web::serve_router_with_shutdown(listener, app, shutdown_signal())
            .await
            .map_err(CliError::from)
    };

    scheduler.stop().await;
    db.close().await;
    info!("server stopped");
    serve_result
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut sigterm) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = sigterm.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::Parser;
    use tokio::net::TcpListener;
    use tokio::sync::oneshot;

    use crate::cli::{Cli, Command, DEFAULT_IMPORT_TARGET};
    use crate::{
        DEFAULT_PORT, check_health_url, parse_port_from, validate_tls_files, write_exclusive_file,
    };

    #[test]
    fn cli_defaults_to_serve_when_no_subcommand_given() {
        let parsed = Cli::try_parse_from(["jellytrack"]).unwrap();
        assert_eq!(parsed.resolved_command(), Command::Serve);
    }

    #[test]
    fn cli_parses_explicit_serve_and_healthcheck() {
        let serve = Cli::try_parse_from(["jellytrack", "serve"]).unwrap();
        assert_eq!(serve.resolved_command(), Command::Serve);

        let hc = Cli::try_parse_from(["jellytrack", "healthcheck"]).unwrap();
        assert_eq!(hc.resolved_command(), Command::Healthcheck);
    }

    #[test]
    fn cli_parses_backup_subcommands() {
        let dec = Cli::try_parse_from([
            "jellytrack",
            "decrypt-backup",
            "in.backup.enc",
            "out.backup.zip",
        ])
        .unwrap();
        assert_eq!(
            dec.resolved_command(),
            Command::DecryptBackup {
                input: PathBuf::from("in.backup.enc"),
                output: PathBuf::from("out.backup.zip"),
            }
        );

        let reenc =
            Cli::try_parse_from(["jellytrack", "reencrypt-backup", "old.enc", "new.enc"]).unwrap();
        assert_eq!(
            reenc.resolved_command(),
            Command::ReencryptBackup {
                input: PathBuf::from("old.enc"),
                output: PathBuf::from("new.enc"),
            }
        );

        assert!(Cli::try_parse_from(["jellytrack", "decrypt-backup", "only-one"]).is_err());
    }

    #[test]
    fn cli_parses_import_postgres_default_and_custom_target() {
        let default_import = Cli::try_parse_from(["jellytrack", "import-postgres"]).unwrap();
        assert_eq!(
            default_import.resolved_command(),
            Command::ImportPostgres {
                target: PathBuf::from(DEFAULT_IMPORT_TARGET),
            }
        );

        let custom_import = Cli::try_parse_from([
            "jellytrack",
            "import-postgres",
            "--target",
            "/data/migrated.db",
        ])
        .unwrap();
        assert_eq!(
            custom_import.resolved_command(),
            Command::ImportPostgres {
                target: PathBuf::from("/data/migrated.db"),
            }
        );
    }

    #[test]
    fn port_parsing_matches_go_precedence_and_validation() {
        assert_eq!(parse_port_from(None, None).unwrap(), DEFAULT_PORT);
        assert_eq!(parse_port_from(Some("8080"), Some("3000")).unwrap(), 8080);
        assert_eq!(parse_port_from(Some("   "), Some("4000")).unwrap(), 4000);
        assert!(parse_port_from(Some("0"), None).is_err());
        assert!(parse_port_from(Some("70000"), None).is_err());
        assert!(parse_port_from(Some("not-a-port"), None).is_err());
    }

    #[test]
    fn tls_file_validation_requires_pair_or_neither() {
        assert_eq!(validate_tls_files(None, None).unwrap(), None);
        assert_eq!(
            validate_tls_files(Some("cert.pem"), Some("key.pem")).unwrap(),
            Some(("cert.pem".to_owned(), "key.pem".to_owned()))
        );
        assert!(validate_tls_files(Some("cert.pem"), None).is_err());
        assert!(validate_tls_files(None, Some("key.pem")).is_err());
    }

    #[test]
    fn write_exclusive_file_refuses_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.bin");
        write_exclusive_file(&target, b"hello").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"hello");
        assert!(write_exclusive_file(&target, b"overwrite").is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"hello");
    }

    #[tokio::test]
    async fn loopback_healthcheck_succeeds_against_live_router() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = oneshot::channel::<()>();

        let server_task = tokio::spawn(async move {
            let _ = jellytrack_web::serve_with_shutdown(listener, async {
                let _ = rx.await;
            })
            .await;
        });

        let health_url = format!("http://{addr}/api/health");
        check_health_url(&health_url, false).await.unwrap();

        let missing_url = format!("http://{addr}/api/does-not-exist");
        assert!(check_health_url(&missing_url, false).await.is_err());

        let _ = tx.send(());
        server_task.await.unwrap();
    }
}
