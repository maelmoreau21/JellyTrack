//! Auto-backup directory resolution, listing, atomic writes, rolling retention,
//! and safe filename resolution.

use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat, Utc};
use jellytrack_db::{Database, bind_query, format_utc};
use serde_json::json;

use crate::backup::{
    BACKUP_DIR_ENV, BackupItem, MAX_RETAINED_BACKUPS, create_encrypted_backup_with_key,
    create_zip_backup, run_blocking,
};
use crate::encryption::{BACKUP_ENCRYPTION_KEY_ENV, BackupKey, is_encrypted_backup};
use crate::error::{BackupError, BackupResult};

/// Resolves a writable auto-backup directory using `BACKUP_DIR` (if configured)
/// or standard fallback paths.
pub fn get_backup_directory() -> BackupResult<PathBuf> {
    let configured = std::env::var(BACKUP_DIR_ENV).ok();
    get_backup_directory_with(configured.as_deref())
}

/// Pure variant of [`get_backup_directory`] accepting an explicit configured
/// directory override.
///
/// When `configured` is non-empty, it is NEVER silently replaced by a fallback.
pub fn get_backup_directory_with(configured: Option<&str>) -> BackupResult<PathBuf> {
    let candidates: Vec<PathBuf> = match configured.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dir) => vec![PathBuf::from(dir)],
        None => vec![
            PathBuf::from("/data/backups"),
            PathBuf::from("backups"),
            std::env::temp_dir().join("jellytrack-backups"),
        ],
    };

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());

    for candidate in candidates {
        if std::fs::create_dir_all(&candidate).is_err() {
            continue;
        }
        let probe = candidate.join(format!(".write-test-{nanos}.tmp"));
        if std::fs::write(&probe, b"ok").is_ok() {
            let _ = std::fs::remove_file(&probe);
            return std::path::absolute(&candidate)
                .map_err(|err| BackupError::io("resolve absolute backup directory", err));
        }
    }

    Err(BackupError::NoWritableDirectory)
}

/// Validates a JellyTrack auto/manual backup filename against
/// `^JellyTrack-(auto|manuelle|manual)-\d{4}-\d{2}-\d{2}_\d{2}-\d{2}-\d{2}\.(zip|json|jtb)$`.
pub fn is_valid_auto_backup_filename(name: &str) -> bool {
    let rest = if let Some(r) = name.strip_prefix("JellyTrack-auto-") {
        r
    } else if let Some(r) = name.strip_prefix("JellyTrack-manuelle-") {
        r
    } else if let Some(r) = name.strip_prefix("JellyTrack-manual-") {
        r
    } else {
        return false;
    };

    let stem = if let Some(s) = rest.strip_suffix(".zip") {
        s
    } else if let Some(s) = rest.strip_suffix(".json") {
        s
    } else if let Some(s) = rest.strip_suffix(".jtb") {
        s
    } else {
        return false;
    };

    // Expected exact timestamp layout: YYYY-MM-DD_HH-MM-SS (19 ASCII bytes).
    let bytes = stem.as_bytes();
    if bytes.len() != 19 {
        return false;
    }

    let digit_positions = [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18];
    if !digit_positions.iter().all(|&i| bytes[i].is_ascii_digit()) {
        return false;
    }
    bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'_'
        && bytes[13] == b'-'
        && bytes[16] == b'-'
}

/// Lists valid auto and manual backups in `backup_dir`, sorted newest first.
pub fn list_auto_backups(backup_dir: &Path) -> BackupResult<Vec<BackupItem>> {
    let entries = match std::fs::read_dir(backup_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(BackupError::io("read backup directory", err)),
    };

    let mut items = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_valid_auto_backup_filename(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let kind = if name.starts_with("JellyTrack-auto-") {
            "auto"
        } else {
            "manual"
        };
        let size = meta.len();
        #[allow(clippy::cast_precision_loss)]
        let size_mb = format!("{:.2}", (size as f64) / 1024.0 / 1024.0);
        let modified: DateTime<Utc> = meta
            .modified()
            .map_or_else(|_| Utc::now(), DateTime::<Utc>::from);

        items.push(BackupItem {
            name,
            kind: kind.to_owned(),
            size,
            size_mb,
            date: modified.to_rfc3339_opts(SecondsFormat::Secs, true),
        });
    }

    items.sort_by(|left, right| {
        right
            .date
            .cmp(&left.date)
            .then_with(|| right.name.cmp(&left.name))
    });

    Ok(items)
}

/// Creates a backup archive in `backup_dir`, rotates older archives separately
/// for `auto` and `manual` kinds, and updates `"SystemHealthState"`.
pub async fn trigger_auto_backup(
    db: &Database,
    backup_dir: &Path,
    mode: &str,
) -> BackupResult<String> {
    let env_key = std::env::var(BACKUP_ENCRYPTION_KEY_ENV)
        .ok()
        .filter(|raw| !raw.trim().is_empty());

    let parsed_key = match env_key {
        Some(raw) => Some(BackupKey::parse(&raw)?),
        None => None,
    };

    trigger_auto_backup_with_key(db, backup_dir, mode, parsed_key.as_ref()).await
}

/// Pure variant of [`trigger_auto_backup`] accepting an optional explicit
/// [`BackupKey`].
pub async fn trigger_auto_backup_with_key(
    db: &Database,
    backup_dir: &Path,
    mode: &str,
    encryption_key: Option<&BackupKey>,
) -> BackupResult<String> {
    let prefix = if mode == "manuelle" || mode == "manual" {
        "JellyTrack-manuelle-"
    } else {
        "JellyTrack-auto-"
    };

    let archive_bytes = match encryption_key {
        Some(key) => create_encrypted_backup_with_key(db, key).await?,
        None => create_zip_backup(db).await?,
    };

    let now = Utc::now();
    let ext = if is_encrypted_backup(&archive_bytes) {
        "jtb"
    } else {
        "zip"
    };
    let file_name = format!(
        "{prefix}{}_{}.{ext}",
        now.format("%Y-%m-%d"),
        now.format("%H-%M-%S"),
    );
    let file_path = backup_dir.join(&file_name);

    let directory = backup_dir.to_path_buf();
    run_blocking(move || {
        write_file_atomic(&file_path, &archive_bytes)?;
        rotate_backups(&directory);
        Ok(())
    })
    .await?;

    record_backup_health_state(db, now, &file_name).await;

    Ok(file_name)
}

/// Keeps the newest archives of each kind: automatic backups never evict manual ones.
fn rotate_backups(backup_dir: &Path) {
    let Ok(items) = list_auto_backups(backup_dir) else {
        return;
    };
    let mut kept: BTreeMap<String, usize> = BTreeMap::new();
    for item in items {
        let count = kept.entry(item.kind).or_insert(0);
        *count += 1;
        if *count > MAX_RETAINED_BACKUPS {
            let _ = std::fs::remove_file(backup_dir.join(&item.name));
        }
    }
}

async fn record_backup_health_state(db: &Database, now: DateTime<Utc>, file_name: &str) {
    let finish_iso = format_utc(now);
    let state_json = json!({
        "status": "ok",
        "lastSuccessAt": finish_iso,
        "lastFinishedAt": finish_iso,
        "lastFileName": file_name,
    })
    .to_string();

    match db {
        Database::Sqlite(pool) => {
            let sql = r#"INSERT INTO "SystemHealthState" ("id", "backup", "updatedAt") VALUES ('global', ?, ?) ON CONFLICT("id") DO UPDATE SET "backup"=excluded."backup", "updatedAt"=excluded."updatedAt""#;
            let _ = sqlx::query(sql)
                .bind(&state_json)
                .bind(&finish_iso)
                .execute(pool)
                .await;
        }
        Database::Postgres(pool) => {
            let sql = bind_query(
                r#"INSERT INTO "SystemHealthState" ("id", "backup", "updatedAt") VALUES ('global', ?::jsonb, ?) ON CONFLICT("id") DO UPDATE SET "backup"=excluded."backup", "updatedAt"=excluded."updatedAt""#,
                jellytrack_core::config::DatabaseDriver::Postgres,
            );
            let _ = sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(&state_json)
                .bind(now)
                .execute(pool)
                .await;
        }
    }
}

fn write_file_atomic(path: &Path, data: &[u8]) -> BackupResult<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut temp = tempfile::Builder::new()
        .prefix(".jellytrack-backup-")
        .suffix(".tmp")
        .tempfile_in(parent)
        .map_err(|err| BackupError::io("create temporary backup file", err))?;

    temp.write_all(data)
        .map_err(|err| BackupError::io("write temporary backup file", err))?;
    temp.as_file()
        .sync_all()
        .map_err(|err| BackupError::io("sync temporary backup file", err))?;

    temp.persist(path)
        .map_err(|err| BackupError::io("publish backup file", err.error))?;

    Ok(())
}

/// Safely resolves a backup filename inside `backup_dir`, rejecting invalid
/// names and path traversal attempts.
pub fn resolve_auto_backup_file(backup_dir: &Path, file_name: &str) -> BackupResult<PathBuf> {
    let trimmed = file_name.trim();
    if !is_valid_auto_backup_filename(trimmed) {
        return Err(BackupError::InvalidFileName(trimmed.to_owned()));
    }
    if trimmed.contains('/') || trimmed.contains('\\') {
        return Err(BackupError::PathTraversal(trimmed.to_owned()));
    }

    let abs_dir = std::path::absolute(backup_dir)
        .map_err(|err| BackupError::io("resolve backup directory", err))?;
    let abs_target = std::path::absolute(abs_dir.join(trimmed))
        .map_err(|err| BackupError::io("resolve backup file path", err))?;

    if abs_target.parent() != Some(abs_dir.as_path()) {
        return Err(BackupError::PathTraversal(trimmed.to_owned()));
    }

    Ok(abs_target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_auto_backup_filenames_match_go_regex() {
        assert!(is_valid_auto_backup_filename(
            "JellyTrack-auto-2026-01-15_03-30-00.zip"
        ));
        assert!(is_valid_auto_backup_filename(
            "JellyTrack-manuelle-2026-12-31_23-59-59.jtb"
        ));
        assert!(is_valid_auto_backup_filename(
            "JellyTrack-manual-2026-06-01_00-00-00.json"
        ));

        assert!(!is_valid_auto_backup_filename("../evil.zip"));
        assert!(!is_valid_auto_backup_filename(
            "JellyTrack-auto-2026-01-15_03-30-00.tar.gz"
        ));
        assert!(!is_valid_auto_backup_filename(
            "JellyTrack-other-2026-01-15_03-30-00.zip"
        ));
        assert!(!is_valid_auto_backup_filename(
            "JellyTrack-auto-2026-1-15_03-30-00.zip"
        ));
    }

    #[test]
    fn configured_backup_directory_is_never_silently_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, b"").unwrap();
        let impossible = file.join("backups");

        let err = get_backup_directory_with(Some(&impossible.to_string_lossy())).unwrap_err();
        assert!(matches!(err, BackupError::NoWritableDirectory));
    }
}
