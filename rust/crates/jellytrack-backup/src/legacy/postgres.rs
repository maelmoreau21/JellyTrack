//! PostgreSQL transactional legacy backup restoration.

use chrono::Utc;
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::import_postgres::quote_identifier;
use jellytrack_db::{bind_query, format_utc};
use serde_json::{Map, Value};
use sqlx::{Postgres, Transaction};

use crate::error::{BackupError, BackupResult};
use crate::legacy::{
    bool_val, i32_clamped, int_val, json_col, null_float_val, null_int_val, null_string_val,
    object_rows, opt_ts_val, parse_naive_date, string_list_col, string_val, ts_val,
};
use crate::settings::restore_global_settings_postgres;
use crate::snapshot::CLEAR_TABLES_ORDER;

pub(super) async fn clear_tables(tx: &mut Transaction<'_, Postgres>) -> BackupResult<()> {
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
        sqlx::query(sqlx::AssertSqlSafe(&*server_sql))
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
        sqlx::query(sqlx::AssertSqlSafe(&*user_sql))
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
        sqlx::query(sqlx::AssertSqlSafe(&*media_sql))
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
        sqlx::query(sqlx::AssertSqlSafe(&*pb_sql))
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
        sqlx::query(sqlx::AssertSqlSafe(&*te_sql))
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
        sqlx::query(sqlx::AssertSqlSafe(&*ds_sql))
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
        sqlx::query(sqlx::AssertSqlSafe(&*person_account_sql))
            .bind(string_val(row, "accountId", ""))
            .bind(string_val(row, "personId", ""))
            .bind(string_val(row, "createdAt", &now_str))
            .execute(&mut **tx)
            .await
            .map_err(|err| BackupError::sqlx("restore account association", err))?;
    }

    Ok(())
}
