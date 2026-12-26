//! ZIP/JSON database backup export, restore, and auto-backup file management.

mod auto;
mod export;
mod restore;

use std::collections::BTreeMap;
use std::io;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub use auto::{
    get_backup_directory, get_backup_directory_with, is_valid_auto_backup_filename,
    list_auto_backups, resolve_auto_backup_file, trigger_auto_backup, trigger_auto_backup_with_key,
};
pub use export::{
    create_encrypted_backup, create_encrypted_backup_with_key, create_zip_backup,
    create_zip_backup_with_limit,
};
pub use restore::{restore_backup_buffer, restore_backup_buffer_with_keys};

use crate::error::{BackupError, BackupResult};

/// Runs archive work (compression, encryption, JSON, file writes) off the async
/// workers: on one CPU it would freeze the HTTP server for the whole backup.
async fn run_blocking<T, F>(work: F) -> BackupResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> BackupResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| BackupError::io("run backup worker", io::Error::other(err)))?
}

/// Maximum accepted compressed upload size (256 MiB).
pub const MAX_BACKUP_UPLOAD_BYTES: usize = 256 * 1024 * 1024;
/// Maximum accepted decompressed backup content size (512 MiB).
pub const DEFAULT_MAX_BACKUP_IMPORT_BYTES: usize = 512 * 1024 * 1024;
/// Maximum retained backups per kind (`auto` and `manual` rotate separately).
pub const MAX_RETAINED_BACKUPS: usize = 10;

/// Environment variable overriding the auto-backup storage directory.
pub const BACKUP_DIR_ENV: &str = "BACKUP_DIR";

/// Complete exported database payload (matching Go `backup.ExportData`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportData {
    pub person_accounts: Vec<Map<String, Value>>,
    pub servers: Vec<Map<String, Value>>,
    pub users: Vec<Map<String, Value>>,
    pub media: Vec<Map<String, Value>>,
    pub playback_history: Vec<Map<String, Value>>,
    pub telemetry_events: Vec<Map<String, Value>>,
    pub daily_stats: Vec<Map<String, Value>>,
    pub admin_audit_logs: Vec<Map<String, Value>>,
    pub settings: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_health: Option<Map<String, Value>>,
}

/// Metadata written to `manifest.json` inside every ZIP backup archive.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub generator: String,
    pub version: String,
    pub format: String,
    pub export_date: String,
    pub tables: BTreeMap<String, usize>,
}

/// Descriptor for a stored auto/manual backup file (matching Go `BackupItem`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupItem {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub size: u64,
    pub size_mb: String,
    pub date: String,
}

/// Format detected and restored by [`restore_backup_buffer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreMode {
    Zip,
    Json,
}

impl RestoreMode {
    /// Returns `"zip"` or `"json"` matching Go's `RestoreBackupBuffer` return value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Json => "json",
        }
    }
}
