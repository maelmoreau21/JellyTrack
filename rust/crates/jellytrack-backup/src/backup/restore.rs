//! Plain and encrypted ZIP/JSON backup restoration with Zip Slip & zip-bomb guards.

use std::io::{Cursor, Read as _};
use std::path::{Component, Path};

use jellytrack_db::Database;
use serde_json::{Map, Value};
use zip::ZipArchive;

use crate::backup::{DEFAULT_MAX_BACKUP_IMPORT_BYTES, RestoreMode, run_blocking};
use crate::encryption::{BackupKeyRing, is_encrypted_backup};
use crate::error::{BackupError, BackupResult};
use crate::legacy::restore_legacy;
use crate::snapshot::{decode_backup_json, restore_snapshot};

/// Decoded backup, ready for the restore transaction.
struct ParsedBackup {
    mode: RestoreMode,
    database: Map<String, Value>,
    /// Settings document of a ZIP; a JSON backup keeps everything in `database`.
    settings: Option<Map<String, Value>>,
}

/// Restores a plain or encrypted ZIP/JSON backup buffer into `db`, using
/// `BACKUP_ENCRYPTION_KEY` / `BACKUP_ENCRYPTION_PREVIOUS_KEYS` if encrypted.
///
/// Takes the buffer by value so that decoding runs off the async workers.
pub async fn restore_backup_buffer<B>(
    db: &Database,
    buffer: B,
    max_bytes: usize,
) -> BackupResult<RestoreMode>
where
    B: AsRef<[u8]> + Send + 'static,
{
    restore_backup_buffer_with_keys(db, buffer, max_bytes, None).await
}

/// Restores a plain or encrypted ZIP/JSON backup buffer into `db`, optionally
/// using an explicit [`BackupKeyRing`] instead of process environment variables.
pub async fn restore_backup_buffer_with_keys<B>(
    db: &Database,
    buffer: B,
    max_bytes: usize,
    keys: Option<&BackupKeyRing>,
) -> BackupResult<RestoreMode>
where
    B: AsRef<[u8]> + Send + 'static,
{
    let limit = if max_bytes == 0 {
        DEFAULT_MAX_BACKUP_IMPORT_BYTES
    } else {
        max_bytes
    };
    let keys = keys.cloned();
    let parsed = run_blocking(move || parse_backup(buffer.as_ref(), limit, keys)).await?;

    let settings = parsed.settings.as_ref().unwrap_or(&parsed.database);
    apply_restoration(db, &parsed.database, settings).await?;
    Ok(parsed.mode)
}

fn parse_backup(
    buffer: &[u8],
    limit: usize,
    keys: Option<BackupKeyRing>,
) -> BackupResult<ParsedBackup> {
    if buffer.len() > limit {
        return Err(BackupError::PayloadTooLarge);
    }

    let decrypted: Vec<u8>;
    let payload: &[u8] = if is_encrypted_backup(buffer) {
        let ring = keys.map_or_else(BackupKeyRing::from_env, Ok)?;
        decrypted = ring.decrypt_if_encrypted(buffer)?;
        &decrypted
    } else {
        buffer
    };

    match ZipArchive::new(Cursor::new(payload)) {
        Ok(mut archive) => parse_zip(&mut archive, limit),
        Err(_) => parse_json(payload),
    }
}

fn parse_zip(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    max_bytes: usize,
) -> BackupResult<ParsedBackup> {
    let mut db_bytes: Option<Vec<u8>> = None;
    let mut set_bytes: Option<Vec<u8>> = None;
    let mut total_extracted: usize = 0;

    for idx in 0..archive.len() {
        let entry = archive
            .by_index(idx)
            .map_err(|err| BackupError::Zip(err.to_string()))?;
        let raw_name = entry
            .name()
            .map_err(|err| BackupError::Zip(err.to_string()))?
            .into_owned();
        if has_zip_path_traversal(&raw_name) {
            return Err(BackupError::PathTraversal(raw_name));
        }

        let normalized = normalize_zip_entry_name(&raw_name);
        if normalized == "database.json" || normalized == "settings.json" {
            let remaining = max_bytes.saturating_sub(total_extracted);
            let mut limited = entry.take((remaining as u64).saturating_add(1));
            let mut data = Vec::new();
            limited
                .read_to_end(&mut data)
                .map_err(|err| BackupError::io(format!("read zip entry {raw_name}"), err))?;

            total_extracted = total_extracted.saturating_add(data.len());
            if total_extracted > max_bytes {
                return Err(BackupError::UncompressedTooLarge);
            }

            if normalized == "database.json" {
                db_bytes = Some(data);
            } else {
                set_bytes = Some(data);
            }
        }
    }

    let has_db = db_bytes.as_ref().is_some_and(|b| !b.is_empty());
    let has_set = set_bytes.as_ref().is_some_and(|b| !b.is_empty());
    if !has_db && !has_set {
        return Err(BackupError::InvalidFormat(
            "invalid backup archive: missing database.json or settings.json".to_owned(),
        ));
    }

    let database = match db_bytes {
        Some(bytes) if !bytes.is_empty() => decode_object(&bytes, "invalid database.json in zip")?,
        _ => Map::new(),
    };
    let settings = match set_bytes {
        Some(bytes) if !bytes.is_empty() => decode_object(&bytes, "invalid settings.json")?,
        _ => Map::new(),
    };
    Ok(ParsedBackup {
        mode: RestoreMode::Zip,
        database,
        settings: Some(settings),
    })
}

fn parse_json(buffer: &[u8]) -> BackupResult<ParsedBackup> {
    let Ok(Value::Object(mut root)) = decode_backup_json(buffer) else {
        return Err(BackupError::InvalidFormat(
            "invalid backup format: must be valid ZIP or JSON".to_owned(),
        ));
    };
    let database = match root.remove("data") {
        Some(Value::Object(data)) => data,
        _ => root,
    };
    Ok(ParsedBackup {
        mode: RestoreMode::Json,
        database,
        settings: None,
    })
}

async fn apply_restoration(
    db: &Database,
    db_data: &Map<String, Value>,
    set_data: &Map<String, Value>,
) -> BackupResult<()> {
    if let Some(version) = db_data.get("snapshotFormat") {
        let is_v1 = match version {
            Value::Number(num) => num.as_i64() == Some(1),
            Value::String(text) => text == "1",
            _ => false,
        };
        if !is_v1 {
            return Err(BackupError::InvalidFormat(
                "unsupported snapshot format".to_owned(),
            ));
        }
        return restore_snapshot(db, db_data, set_data).await;
    }

    restore_legacy(db, db_data, set_data).await
}

fn decode_object(bytes: &[u8], context: &str) -> BackupResult<Map<String, Value>> {
    let value = decode_backup_json(bytes)
        .map_err(|err| BackupError::InvalidFormat(format!("{context}: {err}")))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(BackupError::InvalidFormat(format!(
            "{context}: expected JSON object"
        ))),
    }
}

fn has_zip_path_traversal(name: &str) -> bool {
    if name.starts_with('/') || name.starts_with('\\') || name.contains('\\') {
        return true;
    }
    for component in Path::new(name).components() {
        if matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return true;
        }
    }
    false
}

fn normalize_zip_entry_name(name: &str) -> String {
    let mut parts = Vec::new();
    for component in Path::new(name).components() {
        if let Component::Normal(segment) = component {
            parts.push(segment.to_string_lossy());
        }
    }
    parts.join("/")
}
