//! Legacy (pre-`snapshotFormat`) backup validation and atomic restoration.
//!
//! Supports both v2 ZIP exports and raw JSON backups across SQLite and
//! PostgreSQL, validating required columns before entering the destructive
//! transaction and preserving playback data on settings-only imports.

use chrono::{DateTime, NaiveDate, Utc};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::import_postgres::quote_identifier;
use jellytrack_db::{Database, bind_query, format_utc, parse_time};
use serde_json::{Map, Value};
use sqlx::{Postgres, Sqlite, Transaction};

use crate::error::{BackupError, BackupResult};
use crate::settings::{
    json_to_string_list, restore_global_settings_postgres, restore_global_settings_sqlite,
};
use crate::snapshot::CLEAR_TABLES_ORDER;

const LEGACY_TABLE_SPECS: &[(&str, &[&str])] = &[
    ("servers", &["id"]),
    ("users", &["id", "serverId"]),
    ("media", &["id", "serverId"]),
    ("playbackHistory", &["id", "serverId", "mediaId"]),
    ("telemetryEvents", &["id", "serverId", "playbackId"]),
    ("dailyStats", &["id", "date"]),
    ("adminAuditLogs", &["id", "action"]),
    ("personAccounts", &["accountId", "personId"]),
];

const NON_SERVER_TABLES: &[&str] = &[
    "users",
    "media",
    "playbackHistory",
    "telemetryEvents",
    "dailyStats",
    "adminAuditLogs",
    "personAccounts",
];

/// Restores either a settings-only export or a full legacy v2 backup atomically.
pub(crate) async fn restore_legacy(
    db: &Database,
    db_data: &Map<String, Value>,
    set_data: &Map<String, Value>,
) -> BackupResult<()> {
    if !db_data.contains_key("servers") {
        return restore_settings_only(db, db_data, set_data).await;
    }

    validate_legacy_tables(db_data)?;

    let settings_obj = set_data
        .get("settings")
        .and_then(Value::as_object)
        .or_else(|| db_data.get("settings").and_then(Value::as_object));

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin legacy restore", err))?;

            clear_tables_sqlite(&mut tx).await?;
            insert_legacy_sqlite(&mut tx, db_data, settings_obj).await?;

            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("commit legacy restore", err))?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin legacy restore", err))?;

            clear_tables_postgres(&mut tx).await?;
            insert_legacy_postgres(&mut tx, db_data, settings_obj).await?;

            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("commit legacy restore", err))?;
        }
    }

    Ok(())
}

async fn restore_settings_only(
    db: &Database,
    db_data: &Map<String, Value>,
    set_data: &Map<String, Value>,
) -> BackupResult<()> {
    let Some(settings) = set_data.get("settings").and_then(Value::as_object) else {
        return Err(BackupError::InvalidFormat(
            "invalid backup: missing database tables or settings".to_owned(),
        ));
    };
    if settings.is_empty() {
        return Err(BackupError::InvalidFormat(
            "invalid backup: missing database tables or settings".to_owned(),
        ));
    }

    for &key in NON_SERVER_TABLES {
        if db_data.contains_key(key) {
            return Err(BackupError::InvalidFormat(format!(
                "invalid backup: {key} without servers"
            )));
        }
    }

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin settings restore", err))?;
            restore_global_settings_sqlite(&mut tx, settings).await?;
            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("commit settings restore", err))?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool
                .begin()
                .await
                .map_err(|err| BackupError::sqlx("begin settings restore", err))?;
            restore_global_settings_postgres(&mut tx, settings).await?;
            tx.commit()
                .await
                .map_err(|err| BackupError::sqlx("commit settings restore", err))?;
        }
    }

    Ok(())
}

fn validate_legacy_tables(db_data: &Map<String, Value>) -> BackupResult<()> {
    for &(key, required) in LEGACY_TABLE_SPECS {
        let Some(raw) = db_data.get(key) else {
            continue;
        };
        let Some(rows) = raw.as_array() else {
            return Err(BackupError::InvalidFormat(format!(
                "invalid backup table {key}"
            )));
        };
        for raw_row in rows {
            let Some(row) = raw_row.as_object() else {
                return Err(BackupError::InvalidFormat(format!("invalid {key} row")));
            };
            for &req in required {
                if string_val(row, req, "").is_empty() {
                    return Err(BackupError::InvalidFormat(format!(
                        "invalid {key} row: missing {req}"
                    )));
                }
            }
        }
    }
    Ok(())
}

async fn clear_tables_sqlite(tx: &mut Transaction<'_, Sqlite>) -> BackupResult<()> {
    for &table in CLEAR_TABLES_ORDER {
        let sql = format!("DELETE FROM {}", quote_identifier(table));
        sqlx::query(&sql)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("clear table {table}"), err))?;
    }
    Ok(())
}

async fn clear_tables_postgres(tx: &mut Transaction<'_, Postgres>) -> BackupResult<()> {
    for &table in CLEAR_TABLES_ORDER {
        let sql = format!("DELETE FROM {}", quote_identifier(table));
        sqlx::query(&sql)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("clear table {table}"), err))?;
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
async fn insert_legacy_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    db_data: &Map<String, Value>,
    settings_obj: Option<&Map<String, Value>>,
) -> BackupResult<()> {
    let now = format_utc(Utc::now());

    for row in object_rows(db_data, "servers") {
        let id = string_val(row, "id", "");
        if id.is_empty() {
            continue;
        }
        let created_at = string_val(row, "createdAt", &now);
        let updated_at = string_val(row, "updatedAt", &created_at);
        sqlx::query(
            r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url","jellyfinApiKey","allowAuthFallback","isActive","createdAt","updatedAt") VALUES (?,?,?,?,?,?,?,?,?)"#,
        )
        .bind(&id)
        .bind(string_val(row, "jellyfinServerId", &id))
        .bind(string_val(row, "name", "Imported Server"))
        .bind(string_val(row, "url", ""))
        .bind(null_string_val(row, "jellyfinApiKey"))
        .bind(i64::from(bool_val(row, "allowAuthFallback", false)))
        .bind(i64::from(bool_val(row, "isActive", true)))
        .bind(&created_at)
        .bind(&updated_at)
        .execute(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx(format!("insert server {id}"), err))?;
    }

    for row in object_rows(db_data, "users") {
        let id = string_val(row, "id", "");
        let sid = string_val(row, "serverId", "");
        if id.is_empty() || sid.is_empty() {
            continue;
        }
        let created_at = string_val(row, "createdAt", &now);
        let updated_at = string_val(row, "updatedAt", &created_at);
        sqlx::query(
            r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username","isActive","lastActive","createdAt","updatedAt") VALUES (?,?,?,?,?,?,?,?)"#,
        )
        .bind(&id)
        .bind(&sid)
        .bind(string_val(row, "jellyfinUserId", &id))
        .bind(string_val(row, "username", "User"))
        .bind(i64::from(bool_val(row, "isActive", true)))
        .bind(null_string_val(row, "lastActive"))
        .bind(&created_at)
        .bind(&updated_at)
        .execute(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx(format!("insert user {id}"), err))?;
    }

    for row in object_rows(db_data, "media") {
        let id = string_val(row, "id", "");
        let sid = string_val(row, "serverId", "");
        if id.is_empty() || sid.is_empty() {
            continue;
        }
        let created_at = string_val(row, "createdAt", &now);
        let updated_at = string_val(row, "updatedAt", &created_at);
        sqlx::query(
            r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","collectionType","libraryName","genres","resolution","durationMs","size","directors","actors","studios","parentId","artist","dateAdded","createdAt","updatedAt") VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"#,
        )
        .bind(&id)
        .bind(&sid)
        .bind(string_val(row, "jellyfinMediaId", &id))
        .bind(string_val(row, "title", "Unknown"))
        .bind(string_val(row, "type", "Unknown"))
        .bind(null_string_val(row, "collectionType"))
        .bind(null_string_val(row, "libraryName"))
        .bind(json_col(row, "genres", "[]"))
        .bind(null_string_val(row, "resolution"))
        .bind(null_int_val(row, "durationMs"))
        .bind(null_int_val(row, "size"))
        .bind(json_col(row, "directors", "[]"))
        .bind(json_col(row, "actors", "[]"))
        .bind(json_col(row, "studios", "[]"))
        .bind(null_string_val(row, "parentId"))
        .bind(null_string_val(row, "artist"))
        .bind(null_string_val(row, "dateAdded"))
        .bind(&created_at)
        .bind(&updated_at)
        .execute(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx(format!("insert media {id}"), err))?;
    }

    for row in object_rows(db_data, "playbackHistory") {
        let id = string_val(row, "id", "");
        let sid = string_val(row, "serverId", "");
        let mid = string_val(row, "mediaId", "");
        if id.is_empty() || sid.is_empty() || mid.is_empty() {
            continue;
        }
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","eventSource","sourceEventId","clientName","deviceName","ipAddress","country","city","durationWatched","startedAt","endedAt","audioLanguage","audioCodec","subtitleLanguage","subtitleCodec","bitrate","pauseCount","audioChanges","subtitleChanges","seekCount","rewatchCount","speedChangeCount","maxPlaybackRate") VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"#,
        )
        .bind(&id)
        .bind(&sid)
        .bind(null_string_val(row, "userId"))
        .bind(&mid)
        .bind(string_val(row, "playMethod", "DirectPlay"))
        .bind(string_val(row, "eventSource", "playback"))
        .bind(null_string_val(row, "sourceEventId"))
        .bind(null_string_val(row, "clientName"))
        .bind(null_string_val(row, "deviceName"))
        .bind(null_string_val(row, "ipAddress"))
        .bind(null_string_val(row, "country"))
        .bind(null_string_val(row, "city"))
        .bind(int_val(row, "durationWatched", 0))
        .bind(string_val(row, "startedAt", &now))
        .bind(null_string_val(row, "endedAt"))
        .bind(null_string_val(row, "audioLanguage"))
        .bind(null_string_val(row, "audioCodec"))
        .bind(null_string_val(row, "subtitleLanguage"))
        .bind(null_string_val(row, "subtitleCodec"))
        .bind(null_int_val(row, "bitrate"))
        .bind(int_val(row, "pauseCount", 0))
        .bind(int_val(row, "audioChanges", 0))
        .bind(int_val(row, "subtitleChanges", 0))
        .bind(int_val(row, "seekCount", 0))
        .bind(int_val(row, "rewatchCount", 0))
        .bind(int_val(row, "speedChangeCount", 0))
        .bind(null_float_val(row, "maxPlaybackRate"))
        .execute(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx(format!("insert playback history {id}"), err))?;
    }

    for row in object_rows(db_data, "telemetryEvents") {
        let id = string_val(row, "id", "");
        let sid = string_val(row, "serverId", "");
        let pid = string_val(row, "playbackId", "");
        if id.is_empty() || sid.is_empty() || pid.is_empty() {
            continue;
        }
        sqlx::query(
            r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES (?,?,?,?,?,?,?)"#,
        )
        .bind(&id)
        .bind(&sid)
        .bind(&pid)
        .bind(string_val(row, "eventType", "progress"))
        .bind(int_val(row, "positionMs", 0))
        .bind(null_string_val(row, "metadata"))
        .bind(string_val(row, "createdAt", &now))
        .execute(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx(format!("insert telemetry {id}"), err))?;
    }

    for row in object_rows(db_data, "dailyStats") {
        let id = string_val(row, "id", "");
        let date = string_val(row, "date", "");
        if id.is_empty() || date.is_empty() {
            continue;
        }
        sqlx::query(
            r#"INSERT INTO "DailyStats" ("id","date","userId","libraryName","mediaType","totalPlays","totalDuration","directPlays","transcodes","uniqueMedia","updatedAt") VALUES (?,?,?,?,?,?,?,?,?,?,?)"#,
        )
        .bind(&id)
        .bind(&date)
        .bind(null_string_val(row, "userId"))
        .bind(null_string_val(row, "libraryName"))
        .bind(null_string_val(row, "mediaType"))
        .bind(int_val(row, "totalPlays", 0))
        .bind(int_val(row, "totalDuration", 0))
        .bind(int_val(row, "directPlays", 0))
        .bind(int_val(row, "transcodes", 0))
        .bind(int_val(row, "uniqueMedia", 0))
        .bind(string_val(row, "updatedAt", &now))
        .execute(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx(format!("insert daily stats {id}"), err))?;
    }

    for row in object_rows(db_data, "adminAuditLogs") {
        let id = string_val(row, "id", "");
        let action = string_val(row, "action", "");
        if id.is_empty() || action.is_empty() {
            continue;
        }
        sqlx::query(
            r#"INSERT INTO "AdminAuditLog" ("id","action","actorUserId","actorUsername","target","ipAddress","details","createdAt") VALUES (?,?,?,?,?,?,?,?)"#,
        )
        .bind(&id)
        .bind(&action)
        .bind(null_string_val(row, "actorUserId"))
        .bind(null_string_val(row, "actorUsername"))
        .bind(null_string_val(row, "target"))
        .bind(null_string_val(row, "ipAddress"))
        .bind(json_col(row, "details", "{}"))
        .bind(string_val(row, "createdAt", &now))
        .execute(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx(format!("insert audit log {id}"), err))?;
    }

    if let Some(settings) = settings_obj {
        restore_global_settings_sqlite(tx, settings).await?;
    }

    for row in object_rows(db_data, "personAccounts") {
        sqlx::query(
            r#"INSERT INTO "PersonAccount"("accountId","personId","createdAt") VALUES(?,?,?)"#,
        )
        .bind(string_val(row, "accountId", ""))
        .bind(string_val(row, "personId", ""))
        .bind(string_val(row, "createdAt", &now))
        .execute(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx("restore account association", err))?;
    }

    Ok(())
}

#[allow(clippy::too_many_lines)]
async fn insert_legacy_postgres(
    tx: &mut Transaction<'_, Postgres>,
    db_data: &Map<String, Value>,
    settings_obj: Option<&Map<String, Value>>,
) -> BackupResult<()> {
    let now_dt = Utc::now();
    let now_str = format_utc(now_dt);

    let server_sql = bind_query(
        r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url","jellyfinApiKey","allowAuthFallback","isActive","createdAt","updatedAt") VALUES (?,?,?,?,?,?,?,?,?)"#,
        DatabaseDriver::Postgres,
    );
    for row in object_rows(db_data, "servers") {
        let id = string_val(row, "id", "");
        if id.is_empty() {
            continue;
        }
        let created = ts_val(row, "createdAt", now_dt)?;
        let updated = ts_val(row, "updatedAt", created)?;
        sqlx::query(&server_sql)
            .bind(&id)
            .bind(string_val(row, "jellyfinServerId", &id))
            .bind(string_val(row, "name", "Imported Server"))
            .bind(string_val(row, "url", ""))
            .bind(null_string_val(row, "jellyfinApiKey"))
            .bind(bool_val(row, "allowAuthFallback", false))
            .bind(bool_val(row, "isActive", true))
            .bind(created)
            .bind(updated)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("insert server {id}"), err))?;
    }

    let user_sql = bind_query(
        r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username","isActive","lastActive","createdAt","updatedAt") VALUES (?,?,?,?,?,?,?,?)"#,
        DatabaseDriver::Postgres,
    );
    for row in object_rows(db_data, "users") {
        let id = string_val(row, "id", "");
        let sid = string_val(row, "serverId", "");
        if id.is_empty() || sid.is_empty() {
            continue;
        }
        let created = ts_val(row, "createdAt", now_dt)?;
        let updated = ts_val(row, "updatedAt", created)?;
        sqlx::query(&user_sql)
            .bind(&id)
            .bind(&sid)
            .bind(string_val(row, "jellyfinUserId", &id))
            .bind(string_val(row, "username", "User"))
            .bind(bool_val(row, "isActive", true))
            .bind(opt_ts_val(row, "lastActive")?)
            .bind(created)
            .bind(updated)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("insert user {id}"), err))?;
    }

    let media_sql = bind_query(
        r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","collectionType","libraryName","genres","resolution","durationMs","size","directors","actors","studios","parentId","artist","dateAdded","createdAt","updatedAt") VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"#,
        DatabaseDriver::Postgres,
    );
    for row in object_rows(db_data, "media") {
        let id = string_val(row, "id", "");
        let sid = string_val(row, "serverId", "");
        if id.is_empty() || sid.is_empty() {
            continue;
        }
        let created = ts_val(row, "createdAt", now_dt)?;
        let updated = ts_val(row, "updatedAt", created)?;
        sqlx::query(&media_sql)
            .bind(&id)
            .bind(&sid)
            .bind(string_val(row, "jellyfinMediaId", &id))
            .bind(string_val(row, "title", "Unknown"))
            .bind(string_val(row, "type", "Unknown"))
            .bind(null_string_val(row, "collectionType"))
            .bind(null_string_val(row, "libraryName"))
            .bind(string_list_col(row, "genres")?)
            .bind(null_string_val(row, "resolution"))
            .bind(null_int_val(row, "durationMs"))
            .bind(null_int_val(row, "size"))
            .bind(string_list_col(row, "directors")?)
            .bind(string_list_col(row, "actors")?)
            .bind(string_list_col(row, "studios")?)
            .bind(null_string_val(row, "parentId"))
            .bind(null_string_val(row, "artist"))
            .bind(opt_ts_val(row, "dateAdded")?)
            .bind(created)
            .bind(updated)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("insert media {id}"), err))?;
    }

    let pb_sql = bind_query(
        r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","eventSource","sourceEventId","clientName","deviceName","ipAddress","country","city","durationWatched","startedAt","endedAt","audioLanguage","audioCodec","subtitleLanguage","subtitleCodec","bitrate","pauseCount","audioChanges","subtitleChanges","seekCount","rewatchCount","speedChangeCount","maxPlaybackRate") VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"#,
        DatabaseDriver::Postgres,
    );
    for row in object_rows(db_data, "playbackHistory") {
        let id = string_val(row, "id", "");
        let sid = string_val(row, "serverId", "");
        let mid = string_val(row, "mediaId", "");
        if id.is_empty() || sid.is_empty() || mid.is_empty() {
            continue;
        }
        sqlx::query(&pb_sql)
            .bind(&id)
            .bind(&sid)
            .bind(null_string_val(row, "userId"))
            .bind(&mid)
            .bind(string_val(row, "playMethod", "DirectPlay"))
            .bind(string_val(row, "eventSource", "playback"))
            .bind(null_string_val(row, "sourceEventId"))
            .bind(null_string_val(row, "clientName"))
            .bind(null_string_val(row, "deviceName"))
            .bind(null_string_val(row, "ipAddress"))
            .bind(null_string_val(row, "country"))
            .bind(null_string_val(row, "city"))
            .bind(i32_clamped(int_val(row, "durationWatched", 0)))
            .bind(ts_val(row, "startedAt", now_dt)?)
            .bind(opt_ts_val(row, "endedAt")?)
            .bind(null_string_val(row, "audioLanguage"))
            .bind(null_string_val(row, "audioCodec"))
            .bind(null_string_val(row, "subtitleLanguage"))
            .bind(null_string_val(row, "subtitleCodec"))
            .bind(null_int_val(row, "bitrate").map(i32_clamped))
            .bind(i32_clamped(int_val(row, "pauseCount", 0)))
            .bind(i32_clamped(int_val(row, "audioChanges", 0)))
            .bind(i32_clamped(int_val(row, "subtitleChanges", 0)))
            .bind(i32_clamped(int_val(row, "seekCount", 0)))
            .bind(i32_clamped(int_val(row, "rewatchCount", 0)))
            .bind(i32_clamped(int_val(row, "speedChangeCount", 0)))
            .bind(null_float_val(row, "maxPlaybackRate"))
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("insert playback history {id}"), err))?;
    }

    let te_sql = bind_query(
        r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES (?,?,?,?,?,?,?)"#,
        DatabaseDriver::Postgres,
    );
    for row in object_rows(db_data, "telemetryEvents") {
        let id = string_val(row, "id", "");
        let sid = string_val(row, "serverId", "");
        let pid = string_val(row, "playbackId", "");
        if id.is_empty() || sid.is_empty() || pid.is_empty() {
            continue;
        }
        sqlx::query(&te_sql)
            .bind(&id)
            .bind(&sid)
            .bind(&pid)
            .bind(string_val(row, "eventType", "progress"))
            .bind(int_val(row, "positionMs", 0))
            .bind(null_string_val(row, "metadata"))
            .bind(ts_val(row, "createdAt", now_dt)?)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("insert telemetry {id}"), err))?;
    }

    let ds_sql = bind_query(
        r#"INSERT INTO "DailyStats" ("id","date","userId","libraryName","mediaType","totalPlays","totalDuration","directPlays","transcodes","uniqueMedia","updatedAt") VALUES (?,?,?,?,?,?,?,?,?,?,?)"#,
        DatabaseDriver::Postgres,
    );
    for row in object_rows(db_data, "dailyStats") {
        let id = string_val(row, "id", "");
        let date_str = string_val(row, "date", "");
        if id.is_empty() || date_str.is_empty() {
            continue;
        }
        let date = parse_naive_date(&date_str)?;
        sqlx::query(&ds_sql)
            .bind(&id)
            .bind(date)
            .bind(null_string_val(row, "userId"))
            .bind(null_string_val(row, "libraryName"))
            .bind(null_string_val(row, "mediaType"))
            .bind(i32_clamped(int_val(row, "totalPlays", 0)))
            .bind(i32_clamped(int_val(row, "totalDuration", 0)))
            .bind(i32_clamped(int_val(row, "directPlays", 0)))
            .bind(i32_clamped(int_val(row, "transcodes", 0)))
            .bind(i32_clamped(int_val(row, "uniqueMedia", 0)))
            .bind(ts_val(row, "updatedAt", now_dt)?)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("insert daily stats {id}"), err))?;
    }

    let al_sql = r#"INSERT INTO "AdminAuditLog" ("id","action","actorUserId","actorUsername","target","ipAddress","details","createdAt") VALUES ($1,$2,$3,$4,$5,$6,$7::jsonb,$8)"#;
    for row in object_rows(db_data, "adminAuditLogs") {
        let id = string_val(row, "id", "");
        let action = string_val(row, "action", "");
        if id.is_empty() || action.is_empty() {
            continue;
        }
        sqlx::query(al_sql)
            .bind(&id)
            .bind(&action)
            .bind(null_string_val(row, "actorUserId"))
            .bind(null_string_val(row, "actorUsername"))
            .bind(null_string_val(row, "target"))
            .bind(null_string_val(row, "ipAddress"))
            .bind(json_col(row, "details", "{}"))
            .bind(ts_val(row, "createdAt", now_dt)?)
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("insert audit log {id}"), err))?;
    }

    if let Some(settings) = settings_obj {
        restore_global_settings_postgres(tx, settings).await?;
    }

    let person_account_sql = bind_query(
        r#"INSERT INTO "PersonAccount"("accountId","personId","createdAt") VALUES(?,?,?)"#,
        DatabaseDriver::Postgres,
    );
    for row in object_rows(db_data, "personAccounts") {
        sqlx::query(&person_account_sql)
            .bind(string_val(row, "accountId", ""))
            .bind(string_val(row, "personId", ""))
            .bind(string_val(row, "createdAt", &now_str))
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx("restore account association", err))?;
    }

    Ok(())
}

fn object_rows<'a>(db_data: &'a Map<String, Value>, key: &str) -> Vec<&'a Map<String, Value>> {
    db_data
        .get(key)
        .and_then(Value::as_array)
        .map_or_default(|arr| arr.iter().filter_map(Value::as_object).collect())
}

fn string_val(row: &Map<String, Value>, key: &str, fallback: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| fallback.to_owned(), str::to_owned)
}

fn null_string_val(row: &Map<String, Value>, key: &str) -> Option<String> {
    row.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn int_val(row: &Map<String, Value>, key: &str, fallback: i64) -> i64 {
    null_int_val(row, key).unwrap_or(fallback)
}

fn null_int_val(row: &Map<String, Value>, key: &str) -> Option<i64> {
    match row.get(key)? {
        Value::Number(num) => num.as_i64().or_else(|| {
            #[allow(clippy::cast_possible_truncation)]
            num.as_f64().filter(|f| f.is_finite()).map(|f| f as i64)
        }),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn null_float_val(row: &Map<String, Value>, key: &str) -> Option<f64> {
    match row.get(key)? {
        Value::Number(num) => num.as_f64().filter(|f| f.is_finite()),
        Value::String(text) => text.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        _ => None,
    }
}

fn bool_val(row: &Map<String, Value>, key: &str, fallback: bool) -> bool {
    match row.get(key) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(num)) => num
            .as_i64()
            .map_or_else(|| num.as_f64() == Some(1.0), |n| n == 1),
        Some(Value::String(text)) => text.eq_ignore_ascii_case("true") || text == "1",
        Some(Value::Null) | None => fallback,
        _ => false,
    }
}

fn json_col(row: &Map<String, Value>, key: &str, fallback: &str) -> String {
    match row.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => text.trim().to_owned(),
        Some(val @ (Value::Array(_) | Value::Object(_))) => {
            serde_json::to_string(val).unwrap_or_else(|_| fallback.to_owned())
        }
        _ => fallback.to_owned(),
    }
}

fn string_list_col(row: &Map<String, Value>, key: &str) -> BackupResult<Vec<String>> {
    match row.get(key) {
        Some(val) if !val.is_null() => json_to_string_list(val),
        _ => Ok(Vec::new()),
    }
}

fn ts_val(
    row: &Map<String, Value>,
    key: &str,
    fallback: DateTime<Utc>,
) -> BackupResult<DateTime<Utc>> {
    Ok(opt_ts_val(row, key)?.unwrap_or(fallback))
}

fn opt_ts_val(row: &Map<String, Value>, key: &str) -> BackupResult<Option<DateTime<Utc>>> {
    match null_string_val(row, key) {
        Some(text) => Ok(Some(parse_time(&text)?)),
        None => Ok(None),
    }
}

fn parse_naive_date(text: &str) -> BackupResult<NaiveDate> {
    let prefix = text.get(..10).unwrap_or(text);
    NaiveDate::parse_from_str(prefix, "%Y-%m-%d")
        .map_err(|_| BackupError::InvalidFormat(format!("invalid date {text:?}")))
}

fn i32_clamped(val: i64) -> i32 {
    i32::try_from(val).unwrap_or(if val < 0 { i32::MIN } else { i32::MAX })
}
