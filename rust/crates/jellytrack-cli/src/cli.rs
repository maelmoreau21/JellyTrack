//! Command-line interface definitions matching `cmd/jellytrack/main.go`.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// Default SQLite output path for `import-postgres`.
pub const DEFAULT_IMPORT_TARGET: &str = "./jellytrack.db";

/// JellyTrack server and operations CLI.
#[derive(Debug, Clone, PartialEq, Eq, Parser)]
#[command(
    name = "jellytrack",
    version,
    about = "JellyTrack media analytics server and operations CLI"
)]
pub struct Cli {
    /// Subcommand to execute (defaults to `serve` when omitted).
    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Cli {
    /// Returns the explicit subcommand, or [`Command::Serve`] when none was passed.
    pub fn resolved_command(self) -> Command {
        self.command.unwrap_or(Command::Serve)
    }
}

/// Supported JellyTrack CLI subcommands.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Start the JellyTrack HTTP server (default when no subcommand is provided).
    Serve,

    /// Check local `/api/health` availability over loopback (`127.0.0.1`).
    Healthcheck,

    /// Decrypt an encrypted v2 backup file (`BACKUP_ENCRYPTION_KEY` required).
    #[command(name = "decrypt-backup")]
    DecryptBackup {
        /// Path to the encrypted backup input file.
        input: PathBuf,
        /// Path to the decrypted output file (must not already exist).
        output: PathBuf,
    },

    /// Re-encrypt a v2 backup file using the active `BACKUP_ENCRYPTION_KEY`.
    #[command(name = "reencrypt-backup")]
    ReencryptBackup {
        /// Path to the existing encrypted backup file.
        input: PathBuf,
        /// Path to the re-encrypted output file (must not already exist).
        output: PathBuf,
    },

    /// Import a consistent PostgreSQL snapshot into a new SQLite database file.
    #[command(name = "import-postgres")]
    ImportPostgres {
        /// New SQLite database path (must not already exist).
        #[arg(long, default_value = DEFAULT_IMPORT_TARGET)]
        target: PathBuf,
    },
}
