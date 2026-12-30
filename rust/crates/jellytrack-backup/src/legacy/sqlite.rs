//! SQLite transactional legacy backup restoration.

use chrono::Utc;
use jellytrack_db::format_utc;
use jellytrack_db::import_postgres::quote_identifier;
use serde_json::{Map, Value};
use sqlx::{Sqlite, Transaction};

use crate::error::{BackupError, BackupResult};
use crate::legacy::{
    bool_val, int_val, json_col, null_float_val, null_int_val, null_string_val, object_rows,
    string_val, time_text,
};
use crate::settings::restore_global_settings_sqlite;
use crate::snapshot::CLEAR_TABLES_ORDER;

pub(super) async fn clear_tables(tx: &mut Transaction<'_, Sqlite>) -> BackupResult<()> {
    for &table in CLEAR_TABLES_ORDER {
        let sql = format!("DELETE FROM {}", quote_identifier(table));
        sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx(format!("clear table {table}"), err))?;
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
pub(super) async fn insert_legacy(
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
        let created_at = time_text(row, "createdAt").unwrap_or_else(|| now.clone());
        let updated_at = time_text(row, "updatedAt").unwrap_or_else(|| created_at.clone());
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
        let created_at = time_text(row, "createdAt").unwrap_or_else(|| now.clone());
        let updated_at = time_text(row, "updatedAt").unwrap_or_else(|| created_at.clone());
        sqlx::query(
            r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username","isActive","lastActive","createdAt","updatedAt") VALUES (?,?,?,?,?,?,?,?)"#,
        )
        .bind(&id)
        .bind(&sid)
        .bind(string_val(row, "jellyfinUserId", &id))
        .bind(string_val(row, "username", "User"))
        .bind(i64::from(bool_val(row, "isActive", true)))
        .bind(time_text(row, "lastActive"))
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
        let created_at = time_text(row, "createdAt").unwrap_or_else(|| now.clone());
        let updated_at = time_text(row, "updatedAt").unwrap_or_else(|| created_at.clone());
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
        .bind(time_text(row, "dateAdded"))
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
        .bind(time_text(row, "startedAt").unwrap_or_else(|| now.clone()))
        .bind(time_text(row, "endedAt"))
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
        .bind(time_text(row, "createdAt").unwrap_or_else(|| now.clone()))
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
        .bind(time_text(row, "updatedAt").unwrap_or_else(|| now.clone()))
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
        .bind(time_text(row, "createdAt").unwrap_or_else(|| now.clone()))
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
        .bind(time_text(row, "createdAt").unwrap_or_else(|| now.clone()))
        .execute(&mut **tx)
        .await
        .map_err(|err| BackupError::sqlx("restore account association", err))?;
    }

    Ok(())
}
