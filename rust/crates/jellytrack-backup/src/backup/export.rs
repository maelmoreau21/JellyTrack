//! Database snapshot export into ZIP archives (plain redacted or AES-256-GCM v2).

use std::collections::BTreeMap;
use std::io::{self, Cursor, Write as _};

use chrono::Utc;
use jellytrack_db::{Database, format_utc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::Executor as _;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::backup::{DEFAULT_MAX_BACKUP_IMPORT_BYTES, ExportData, Manifest, run_blocking};
use crate::encryption::{BackupKey, current_backup_key_from_env, redact_settings};
use crate::error::{BackupError, BackupResult};
use crate::settings::{export_global_settings_postgres, export_global_settings_sqlite};
use crate::snapshot::{
    SNAPSHOT_TABLES, export_snapshot_rows_postgres, export_snapshot_rows_sqlite,
};

/// Dumps all persisted tables into a ZIP archive with credentials redacted.
pub async fn create_zip_backup(db: &Database) -> BackupResult<Vec<u8>> {
    create_archive(db, None, DEFAULT_MAX_BACKUP_IMPORT_BYTES).await
}

/// Dumps all persisted tables into a redacted ZIP archive enforcing a custom
/// uncompressed content size cap (returns [`BackupError::TooLarge`] if exceeded).
pub async fn create_zip_backup_with_limit(
    db: &Database,
    max_content_bytes: usize,
) -> BackupResult<Vec<u8>> {
    create_archive(db, None, max_content_bytes).await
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
    create_archive(db, Some(key.clone()), DEFAULT_MAX_BACKUP_IMPORT_BYTES).await
}

/// Exports the database, sealed with `key` and complete, or redacted without a key.
async fn create_archive(
    db: &Database,
    key: Option<BackupKey>,
    max_content_bytes: usize,
) -> BackupResult<Vec<u8>> {
    let data = fetch_export_data(db).await?;
    run_blocking(move || {
        let archive = build_zip(data, key.is_some(), max_content_bytes)?;
        match key {
            Some(key) => key.encrypt_v2(&archive),
            None => Ok(archive),
        }
    })
    .await
}

type Rows = [Map<String, Value>];

/// Content of `database.json`. It borrows the rows: `json!` would hold a second copy
/// of the whole database in memory.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DatabaseDocument<'a> {
    snapshot_format: u8,
    person_accounts: &'a Rows,
    servers: &'a Rows,
    users: &'a Rows,
    media: &'a Rows,
    playback_history: &'a Rows,
    telemetry_events: &'a Rows,
    daily_stats: &'a Rows,
    admin_audit_logs: &'a Rows,
}

fn build_zip(
    mut data: ExportData,
    include_secrets: bool,
    max_content_bytes: usize,
) -> BackupResult<Vec<u8>> {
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

    let db_content = DatabaseDocument {
        snapshot_format: 1,
        person_accounts: &data.person_accounts,
        servers: &data.servers,
        users: &data.users,
        media: &data.media,
        playback_history: &data.playback_history,
        telemetry_events: &data.telemetry_events,
        daily_stats: &data.daily_stats,
        admin_audit_logs: &data.admin_audit_logs,
    };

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
