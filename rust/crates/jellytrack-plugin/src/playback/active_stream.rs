//! Shared `ActiveStream` persistence helpers for playback session handlers.

use chrono::Utc;
use jellytrack_db::{Database, format_utc};
use serde_json::Value;

use crate::catalogue::ignored_library_response;
use crate::error::PluginResult;
use crate::playback::to_pg_i32;

pub(crate) struct ActiveStreamUpsert<'a> {
    pub stream_id: &'a str,
    pub server_id: &'a str,
    pub session_id: &'a str,
    pub user_id: &'a str,
    pub media_id: &'a str,
    pub playback_id: &'a str,
    pub play_method: &'a str,
    pub client: Option<&'a str>,
    pub device: Option<&'a str>,
    pub ip: Option<&'a str>,
    pub country: Option<&'a str>,
    pub city: Option<&'a str>,
    pub bitrate: Option<i64>,
    pub position: Option<i64>,
    pub video_codec: Option<&'a str>,
    pub audio_codec: Option<&'a str>,
    pub audio_lang: Option<&'a str>,
    pub sub_lang: Option<&'a str>,
    pub sub_codec: Option<&'a str>,
    pub playback_rate: Option<f64>,
    pub fps: Option<f64>,
}

const UPSERT_ACTIVE_STREAM: &str = r#"INSERT INTO "ActiveStream" ("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","clientName","deviceName","ipAddress","country","city","bitrate","positionTicks","videoCodec","audioCodec","audioLanguage","subtitleLanguage","subtitleCodec","playbackRate","transcodeFps","startedAt","lastPingAt")
    VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
    ON CONFLICT("sessionId","serverId") DO UPDATE SET
    "userId"=excluded."userId",
    "mediaId"=excluded."mediaId",
    "playbackId"=excluded."playbackId",
    "playMethod"=excluded."playMethod",
    "clientName"=excluded."clientName",
    "deviceName"=excluded."deviceName",
    "ipAddress"=excluded."ipAddress",
    "country"=COALESCE(excluded."country","ActiveStream"."country"),
    "city"=COALESCE(excluded."city","ActiveStream"."city"),
    "positionTicks"=excluded."positionTicks",
    "videoCodec"=excluded."videoCodec",
    "audioCodec"=excluded."audioCodec",
    "audioLanguage"=excluded."audioLanguage",
    "subtitleLanguage"=excluded."subtitleLanguage",
    "subtitleCodec"=excluded."subtitleCodec",
    "playbackRate"=COALESCE(excluded."playbackRate","ActiveStream"."playbackRate"),
    "transcodeFps"=COALESCE(excluded."transcodeFps","ActiveStream"."transcodeFps"),
    "lastPingAt"=excluded."lastPingAt""#;

pub(crate) async fn upsert_active_stream(
    db: &Database,
    row: &ActiveStreamUpsert<'_>,
) -> PluginResult<()> {
    let now = Utc::now();
    // Both drivers bind the same columns; only `bitrate` (`INTEGER` is 64-bit on
    // SQLite but 32-bit on PostgreSQL) and the timestamps differ. SQLite compares
    // timestamps as text, so they must not come from CURRENT_TIMESTAMP, whose
    // format sorts differently from RFC 3339.
    macro_rules! upsert {
        ($pool:expr, $bitrate:expr, $now:expr) => {
            sqlx::query(sqlx::AssertSqlSafe(db.bind(UPSERT_ACTIVE_STREAM)))
                .bind(row.stream_id)
                .bind(row.server_id)
                .bind(row.session_id)
                .bind(row.user_id)
                .bind(row.media_id)
                .bind(row.playback_id)
                .bind(row.play_method)
                .bind(row.client)
                .bind(row.device)
                .bind(row.ip)
                .bind(row.country)
                .bind(row.city)
                .bind($bitrate)
                .bind(row.position)
                .bind(row.video_codec)
                .bind(row.audio_codec)
                .bind(row.audio_lang)
                .bind(row.sub_lang)
                .bind(row.sub_codec)
                .bind(row.playback_rate)
                .bind(row.fps)
                .bind($now)
                .bind($now)
                .execute($pool)
                .await?
        };
    }
    match db {
        Database::Sqlite(pool) => {
            upsert!(pool, row.bitrate, format_utc(now));
        }
        Database::Postgres(pool) => {
            upsert!(pool, row.bitrate.map(to_pg_i32), now);
        }
    }
    Ok(())
}

pub(crate) async fn count_active_stream(
    db: &Database,
    server_id: &str,
    session_id: &str,
) -> PluginResult<i64> {
    let count: i64 = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(
                r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#,
            )
            .bind(server_id)
            .bind(session_id)
            .fetch_one(pool)
            .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(
                r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "serverId"=$1 AND "sessionId"=$2"#,
            )
            .bind(server_id)
            .bind(session_id)
            .fetch_one(pool)
            .await?
        }
    };
    Ok(count)
}

pub(crate) async fn delete_active_stream(
    db: &Database,
    server_id: &str,
    session_id: &str,
) -> PluginResult<()> {
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(r#"DELETE FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#)
                .bind(server_id)
                .bind(session_id)
                .execute(pool)
                .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(r#"DELETE FROM "ActiveStream" WHERE "serverId"=$1 AND "sessionId"=$2"#)
                .bind(server_id)
                .bind(session_id)
                .execute(pool)
                .await?;
        }
    }
    Ok(())
}

/// Closes any currently tracked playback when a session switches to an excluded library.
pub(crate) async fn leave_tracked_session(
    db: &Database,
    server_id: &str,
    session_id: &str,
) -> PluginResult<(u16, Value)> {
    let now = Utc::now();
    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"UPDATE "PlaybackHistory" SET "endedAt"=? WHERE "endedAt" IS NULL AND "id" IN (SELECT "playbackId" FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?)"#,
            )
            .bind(format_utc(now))
            .bind(server_id)
            .bind(session_id)
            .execute(&mut *tx)
            .await?;

            sqlx::query(r#"DELETE FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#)
                .bind(server_id)
                .bind(session_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"UPDATE "PlaybackHistory" SET "endedAt"=$1 WHERE "endedAt" IS NULL AND "id" IN (SELECT "playbackId" FROM "ActiveStream" WHERE "serverId"=$2 AND "sessionId"=$3)"#,
            )
            .bind(now)
            .bind(server_id)
            .bind(session_id)
            .execute(&mut *tx)
            .await?;

            sqlx::query(r#"DELETE FROM "ActiveStream" WHERE "serverId"=$1 AND "sessionId"=$2"#)
                .bind(server_id)
                .bind(session_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
    }
    Ok(ignored_library_response())
}
