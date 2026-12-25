//! ZIP/JSON database backup export, restore, and auto-backup file management.

use std::collections::BTreeMap;
use std::io::{self, Cursor, Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat, Utc};
use jellytrack_db::{Database, bind_query, format_utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::Executor as _;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::encryption::{
    BACKUP_ENCRYPTION_KEY_ENV, BackupKey, BackupKeyRing, current_backup_key_from_env,
    is_encrypted_backup, redact_settings,
};
use crate::error::{BackupError, BackupResult};
use crate::legacy::restore_legacy;
use crate::settings::{export_global_settings_postgres, export_global_settings_sqlite};
use crate::snapshot::{
    SNAPSHOT_TABLES, decode_backup_json, export_snapshot_rows_postgres,
    export_snapshot_rows_sqlite, restore_snapshot,
};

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

/// Dumps all persisted tables into a ZIP archive with credentials redacted.
pub async fn create_zip_backup(db: &Database) -> BackupResult<Vec<u8>> {
    create_zip_backup_internal(db, false, DEFAULT_MAX_BACKUP_IMPORT_BYTES).await
}

/// Dumps all persisted tables into a redacted ZIP archive enforcing a custom
/// uncompressed content size cap (returns [`BackupError::TooLarge`] if exceeded).
pub async fn create_zip_backup_with_limit(
    db: &Database,
    max_content_bytes: usize,
) -> BackupResult<Vec<u8>> {
    create_zip_backup_internal(db, false, max_content_bytes).await
}

/// Creates an AES-256-GCM v2 encrypted backup including credentials, using
/// `BACKUP_ENCRYPTION_KEY`.
pub async fn create_encrypted_backup(db: &Database) -> BackupResult<Vec<u8>> {
    let key = current_backup_key_from_env()?;
    create_encrypted_backup_with_key(db, &key).await
}

/// Creates an AES-256-GCM v2 encrypted backup including credentials, sealed
/// with an explicit [`BackupKey`].
pub async fn create_encrypted_backup_with_key(
    db: &Database,
    key: &BackupKey,
) -> BackupResult<Vec<u8>> {
    let plain = create_zip_backup_internal(db, true, DEFAULT_MAX_BACKUP_IMPORT_BYTES).await?;
    key.encrypt_v2(&plain)
}

async fn create_zip_backup_internal(
    db: &Database,
    include_secrets: bool,
    max_content_bytes: usize,
) -> BackupResult<Vec<u8>> {
    let mut data = fetch_export_data(db).await?;
    if !include_secrets {
        for server in &mut data.servers {
            server.remove("jellyfinApiKey");
        }
        redact_settings(&mut data.settings);
    }

    let export_date = format_utc(Utc::now());
    let mut tables = BTreeMap::new();
    tables.insert("servers".to_owned(), data.servers.len());
    tables.insert("users".to_owned(), data.users.len());
    tables.insert("media".to_owned(), data.media.len());
    tables.insert("playbackHistory".to_owned(), data.playback_history.len());
    tables.insert("telemetryEvents".to_owned(), data.telemetry_events.len());
    tables.insert("dailyStats".to_owned(), data.daily_stats.len());
    tables.insert("adminAuditLogs".to_owned(), data.admin_audit_logs.len());

    let manifest = Manifest {
        generator: "JellyTrack Backup Engine v3.0".to_owned(),
        version: "3.0".to_owned(),
        format: "zip-json".to_owned(),
        export_date: export_date.clone(),
        tables,
    };

    let db_content = json!({
        "snapshotFormat": 1,
        "personAccounts": data.person_accounts,
        "servers": data.servers,
        "users": data.users,
        "media": data.media,
        "playbackHistory": data.playback_history,
        "telemetryEvents": data.telemetry_events,
        "dailyStats": data.daily_stats,
        "adminAuditLogs": data.admin_audit_logs,
    });

    let settings_content = json!({
        "version": "3.0",
        "exportDate": export_date,
        "settings": data.settings,
        "systemHealth": data.system_health,
    });

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let mut remaining = max_content_bytes;

        add_zip_json(&mut writer, "manifest.json", &manifest, &mut remaining)?;
        add_zip_json(&mut writer, "database.json", &db_content, &mut remaining)?;
        add_zip_json(
            &mut writer,
            "settings.json",
            &settings_content,
            &mut remaining,
        )?;

        writer
            .finish()
            .map_err(|err| BackupError::Zip(err.to_string()))?;
    }

    Ok(cursor.into_inner())
}

struct LimitedWriter<'a, W> {
    inner: W,
    remaining: &'a mut usize,
    exceeded: &'a mut bool,
}

impl<W: io::Write> io::Write for LimitedWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > *self.remaining {
            *self.exceeded = true;
            return Err(io::Error::other("backup content exceeds restorable size"));
        }
        *self.remaining -= buf.len();
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn add_zip_json<W: io::Write + io::Seek, T: Serialize>(
    writer: &mut ZipWriter<W>,
    name: &str,
    value: &T,
    remaining: &mut usize,
) -> BackupResult<()> {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer
        .start_file(name, options)
        .map_err(|err| BackupError::Zip(err.to_string()))?;

    let mut exceeded = false;
    let mut limited = LimitedWriter {
        inner: writer,
        remaining,
        exceeded: &mut exceeded,
    };

    if let Err(err) = serde_json::to_writer(&mut limited, value) {
        if exceeded {
            return Err(BackupError::TooLarge);
        }
        return Err(BackupError::Json(err));
    }
    if let Err(err) = limited.write_all(b"\n") {
        if exceeded {
            return Err(BackupError::TooLarge);
        }
        return Err(BackupError::io(format!("write zip entry {name}"), err));
    }
    Ok(())
}

async fn fetch_export_data(db: &Database) -> BackupResult<ExportData> {
    let mut data = ExportData::default();
    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin export transaction", err))?;

            let mut exported = Vec::with_capacity(SNAPSHOT_TABLES.len());
            for &(_, table) in SNAPSHOT_TABLES {
                exported.push(export_snapshot_rows_sqlite(&mut *tx, table).await?);
            }
            assign_exported_tables(&mut data, exported);
            data.settings = export_global_settings_sqlite(&mut *tx).await?;
            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("finish export transaction", err))?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin export transaction", err))?;
            tx.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
                .await
                .map_err(|err| BackupError::sqlx("set export isolation level", err))?;

            let mut exported = Vec::with_capacity(SNAPSHOT_TABLES.len());
            for &(_, table) in SNAPSHOT_TABLES {
                exported.push(export_snapshot_rows_postgres(&mut *tx, table).await?);
            }
            assign_exported_tables(&mut data, exported);
            data.settings = export_global_settings_postgres(&mut *tx).await?;
            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("finish export transaction", err))?;
        }
    }
    Ok(data)
}

fn assign_exported_tables(data: &mut ExportData, exported: Vec<Vec<Map<String, Value>>>) {
    let mut iter = exported.into_iter();
    if let Some(rows) = iter.next() {
        data.servers = rows;
    }
    if let Some(rows) = iter.next() {
        data.users = rows;
    }
    if let Some(rows) = iter.next() {
        data.media = rows;
    }
    if let Some(rows) = iter.next() {
        data.playback_history = rows;
    }
    if let Some(rows) = iter.next() {
        data.telemetry_events = rows;
    }
    if let Some(rows) = iter.next() {
        data.daily_stats = rows;
    }
    if let Some(rows) = iter.next() {
        data.admin_audit_logs = rows;
    }
    if let Some(rows) = iter.next() {
        data.person_accounts = rows;
    }
}

/// Restores a plain or encrypted ZIP/JSON backup buffer into `db`, using
/// `BACKUP_ENCRYPTION_KEY` / `BACKUP_ENCRYPTION_PREVIOUS_KEYS` if encrypted.
pub async fn restore_backup_buffer(
    db: &Database,
    buffer: &[u8],
    max_bytes: usize,
) -> BackupResult<RestoreMode> {
    restore_backup_buffer_with_keys(db, buffer, max_bytes, None).await
}

/// Restores a plain or encrypted ZIP/JSON backup buffer into `db`, optionally
/// using an explicit [`BackupKeyRing`] instead of process environment variables.
pub async fn restore_backup_buffer_with_keys(
    db: &Database,
    buffer: &[u8],
    max_bytes: usize,
    keys: Option<&BackupKeyRing>,
) -> BackupResult<RestoreMode> {
    let limit = if max_bytes == 0 {
        DEFAULT_MAX_BACKUP_IMPORT_BYTES
    } else {
        max_bytes
    };
    if buffer.len() > limit {
        return Err(BackupError::PayloadTooLarge);
    }

    let decrypted: Vec<u8>;
    let payload: &[u8] = if is_encrypted_backup(buffer) {
        decrypted = match keys {
            Some(ring) => ring.decrypt_if_encrypted(buffer)?,
            None => BackupKeyRing::from_env()?.decrypt_if_encrypted(buffer)?,
        };
        &decrypted
    } else {
        buffer
    };

    if let Ok(mut archive) = ZipArchive::new(Cursor::new(payload)) {
        return restore_zip(db, &mut archive, limit).await;
    }

    restore_json(db, payload).await
}

async fn restore_zip(
    db: &Database,
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    max_bytes: usize,
) -> BackupResult<RestoreMode> {
    let mut db_bytes: Option<Vec<u8>> = None;
    let mut set_bytes: Option<Vec<u8>> = None;
    let mut total_extracted: usize = 0;

    for idx in 0..archive.len() {
        let entry = archive
            .by_index(idx)
            .map_err(|err| BackupError::Zip(err.to_string()))?;
        let raw_name = entry.name().to_owned();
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

    let parsed_db = match db_bytes {
        Some(bytes) if !bytes.is_empty() => decode_object(&bytes, "invalid database.json in zip")?,
        _ => Map::new(),
    };
    let parsed_set = match set_bytes {
        Some(bytes) if !bytes.is_empty() => decode_object(&bytes, "invalid settings.json")?,
        _ => Map::new(),
    };

    apply_restoration(db, &parsed_db, &parsed_set).await?;
    Ok(RestoreMode::Zip)
}

async fn restore_json(db: &Database, buffer: &[u8]) -> BackupResult<RestoreMode> {
    let raw = decode_backup_json(buffer).map_err(|_| {
        BackupError::InvalidFormat("invalid backup format: must be valid ZIP or JSON".to_owned())
    })?;
    let Value::Object(root) = raw else {
        return Err(BackupError::InvalidFormat(
            "invalid backup format: must be valid ZIP or JSON".to_owned(),
        ));
    };

    let candidate = root.get("data").and_then(Value::as_object).unwrap_or(&root);

    apply_restoration(db, candidate, candidate).await?;
    Ok(RestoreMode::Json)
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

    write_file_atomic(&file_path, &archive_bytes)?;

    // Rolling rotation per kind: automatic backups never evict manual ones.
    if let Ok(items) = list_auto_backups(backup_dir) {
        let mut kept: BTreeMap<String, usize> = BTreeMap::new();
        for item in items {
            let count = kept.entry(item.kind).or_insert(0);
            *count += 1;
            if *count > MAX_RETAINED_BACKUPS {
                let _ = std::fs::remove_file(backup_dir.join(&item.name));
            }
        }
    }

    record_backup_health_state(db, now, &file_name).await;

    Ok(file_name)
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
            let _ = sqlx::query(&sql)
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
