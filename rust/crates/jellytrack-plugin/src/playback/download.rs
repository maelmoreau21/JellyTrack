//! `MediaDownloaded` (and aliases `ItemDownloaded`, `DownloadCompleted`) ingestion.

use chrono::{DateTime, Utc};
use jellytrack_db::{Database, format_utc};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::catalogue::{
    ignored_library_response, infer_library, is_library_excluded, upsert_media, upsert_user,
};
use crate::error::PluginResult;
use crate::events::PluginHandler;
use crate::payload::{
    event_time, first_str, first_string, has_object_key, json_text, normalized_ip, nullable_string,
    object_value,
};
use crate::playback::{resolve_geo, to_pg_i32};
use crate::settings::EventSettings;

/// Processes canonical `MediaDownloaded` (and aliases `ItemDownloaded` / `DownloadCompleted`).
///
/// Creates a closed `PlaybackHistory` row (`eventSource = "download"`, `playMethod = "Download"`,
/// full `durationWatched`) and a `TelemetryEvent` (`eventType = "download"`), deduplicating retries
/// per server via `sourceEventId`.
#[allow(
    clippy::too_many_lines,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss
)]
pub(crate) async fn handle_media_downloaded(
    handler: &PluginHandler,
    payload: &Map<String, Value>,
    server_id: &str,
    settings: &EventSettings,
) -> PluginResult<(u16, Value)> {
    let user = object_value(payload, &["user", "User"]);
    let media = object_value(payload, &["media", "Media", "item", "Item"]);
    let session = object_value(payload, &["session", "Session", "client", "Client"]);

    let mut user_key = first_string(&user, &["jellyfinUserId", "JellyfinUserId", "id", "Id"]);
    if user_key.is_empty() {
        user_key = first_string(payload, &["userId", "UserId"]);
    }
    let mut media_key = first_string(&media, &["jellyfinMediaId", "JellyfinMediaId", "id", "Id"]);
    if media_key.is_empty() {
        media_key = first_string(payload, &["mediaId", "MediaId", "itemId", "ItemId"]);
    }
    if user_key.is_empty() || media_key.is_empty() {
        return Ok((400, json!({ "error": "Missing userId or mediaId." })));
    }

    let mut username = first_string(&user, &["username", "Username", "name", "Name"]);
    if username.is_empty() {
        "Unknown".clone_into(&mut username);
    }
    let mut title = first_string(&media, &["title", "Title", "name", "Name"]);
    if title.is_empty() {
        "Unknown".clone_into(&mut title);
    }
    let mut type_name = first_string(&media, &["type", "Type"]);
    if type_name.is_empty() {
        "Unknown".clone_into(&mut type_name);
    }
    let mut collection = first_string(&media, &["collectionType", "CollectionType"]);
    if collection.is_empty() {
        collection = infer_library(&type_name);
    }
    let library = first_str(&media, &["libraryName", "LibraryName"]);

    if is_library_excluded(
        handler.db(),
        &settings.excluded_libraries,
        server_id,
        &media_key,
        library,
        &collection,
        &type_name,
    )
    .await
    {
        return Ok(ignored_library_response());
    }

    let user_db = upsert_user(handler.db(), server_id, &user_key, &username, true).await?;
    let (media_db, duration_ms, size) = upsert_media(
        handler.db(),
        server_id,
        &media,
        &media_key,
        &title,
        &type_name,
        &collection,
    )
    .await?;

    if duration_ms <= 0 {
        return Ok((
            400,
            json!({ "error": "Downloaded media requires a positive duration." }),
        ));
    }

    let observed = event_time(payload);
    let completed = observed.unwrap_or_else(Utc::now);

    let mut source_event_id = first_string(
        payload,
        &[
            "sourceEventId",
            "SourceEventId",
            "eventId",
            "EventId",
            "downloadId",
            "DownloadId",
        ],
    );
    if source_event_id.is_empty()
        && let Some(ts) = observed
    {
        let raw = format!(
            "{server_id}:{user_key}:{media_key}:{}",
            ts.timestamp_millis()
        );
        source_event_id = hex::encode(Sha256::digest(raw.as_bytes()));
    }

    if !source_event_id.is_empty()
        && let Some(existing) =
            find_existing_source_event(handler.db(), server_id, &source_event_id).await?
    {
        return Ok(duplicate_response(&existing));
    }

    let playback_id = Uuid::new_v4().to_string();
    let seconds = (duration_ms as f64 / 1000.0).ceil() as i64;
    let bitrate = if size > 0 {
        Some(((size as f64) * 8000.0 / (duration_ms as f64)).round() as i64)
    } else {
        None
    };

    let mut raw_ip = first_str(&session, &["ipAddress", "IpAddress"]);
    if raw_ip.is_empty() {
        raw_ip = first_str(payload, &["ipAddress", "IpAddress"]);
    }
    let ip = normalized_ip(raw_ip);
    let (country, city) = resolve_geo(handler.geoip(), ip.as_deref());

    let mut client = first_string(&session, &["clientName", "ClientName"]);
    if client.is_empty() {
        client = first_string(payload, &["clientName", "ClientName"]);
    }
    if client.is_empty() {
        "Download".clone_into(&mut client);
    }

    let device = if has_object_key(&session, &["deviceName", "DeviceName"]) {
        nullable_string(first_str(&session, &["deviceName", "DeviceName"]))
    } else {
        nullable_string(first_str(payload, &["deviceName", "DeviceName"]))
    };

    let audio_lang = nullable_string(first_str(&session, &["audioLanguage", "AudioLanguage"]));
    let audio_codec = nullable_string(first_str(&session, &["audioCodec", "AudioCodec"]));
    let sub_lang = nullable_string(first_str(
        &session,
        &["subtitleLanguage", "SubtitleLanguage"],
    ));
    let sub_codec = nullable_string(first_str(&session, &["subtitleCodec", "SubtitleCodec"]));
    let source_event_opt = nullable_string(&source_event_id);

    let telemetry_meta = json_text(&json!({
        "sourceEventId": source_event_id,
        "fullView": true,
        "durationMs": duration_ms,
        "event": "MediaDownloaded",
    }));

    let duplicate = store_download(
        handler.db(),
        &DownloadRow {
            playback_id: &playback_id,
            server_id,
            user_id: &user_db,
            media_id: &media_db,
            source_event_id: source_event_opt.as_deref(),
            client: &client,
            device: device.as_deref(),
            ip: ip.as_deref(),
            country: country.as_deref(),
            city: city.as_deref(),
            seconds,
            completed,
            bitrate,
            audio_lang: audio_lang.as_deref(),
            audio_codec: audio_codec.as_deref(),
            sub_lang: sub_lang.as_deref(),
            sub_codec: sub_codec.as_deref(),
            duration_ms,
            telemetry_meta: &telemetry_meta,
        },
    )
    .await?;
    if let Some(existing) = duplicate {
        return Ok(duplicate_response(&existing));
    }

    Ok((
        200,
        json!({
            "success": true,
            "playbackId": playback_id,
            "message": "MediaDownloaded processed.",
        }),
    ))
}

fn duplicate_response(playback_id: &str) -> (u16, Value) {
    (
        200,
        json!({
            "success": true,
            "duplicate": true,
            "playbackId": playback_id,
            "message": "MediaDownloaded already processed.",
        }),
    )
}

struct DownloadRow<'a> {
    playback_id: &'a str,
    server_id: &'a str,
    user_id: &'a str,
    media_id: &'a str,
    source_event_id: Option<&'a str>,
    client: &'a str,
    device: Option<&'a str>,
    ip: Option<&'a str>,
    country: Option<&'a str>,
    city: Option<&'a str>,
    seconds: i64,
    completed: DateTime<Utc>,
    bitrate: Option<i64>,
    audio_lang: Option<&'a str>,
    audio_codec: Option<&'a str>,
    sub_lang: Option<&'a str>,
    sub_codec: Option<&'a str>,
    duration_ms: i64,
    telemetry_meta: &'a str,
}

const INSERT_PLAYBACK: &str = r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","eventSource","sourceEventId","clientName","deviceName","ipAddress","country","city","durationWatched","startedAt","endedAt","bitrate","audioLanguage","audioCodec","subtitleLanguage","subtitleCodec")
    VALUES (?,?,?,?,'Download','download',?,?,?,?,?,?,?,?,?,?,?,?,?,?)"#;

const INSERT_TELEMETRY: &str = r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt")
    VALUES (?,?,?,'download',?,?,?)"#;

/// Stores a download, or returns the playback already recorded for its source event
/// when a concurrent retry of the same event was stored first.
async fn store_download(db: &Database, row: &DownloadRow<'_>) -> PluginResult<Option<String>> {
    let Err(err) = insert_download(db, row).await else {
        return Ok(None);
    };
    if let Some(source_event_id) = row.source_event_id
        && let Ok(Some(existing)) =
            find_existing_source_event(db, row.server_id, source_event_id).await
    {
        return Ok(Some(existing));
    }
    Err(err.into())
}

async fn insert_download(db: &Database, row: &DownloadRow<'_>) -> Result<(), sqlx::Error> {
    // Both drivers run the same statements; `INTEGER` is 32-bit on PostgreSQL and
    // SQLite stores timestamps as text.
    macro_rules! insert {
        ($pool:expr, $integer:expr, $time:expr) => {{
            let mut tx = $pool.begin().await?;
            sqlx::query(sqlx::AssertSqlSafe(db.bind(INSERT_PLAYBACK)))
                .bind(row.playback_id)
                .bind(row.server_id)
                .bind(row.user_id)
                .bind(row.media_id)
                .bind(row.source_event_id)
                .bind(row.client)
                .bind(row.device)
                .bind(row.ip)
                .bind(row.country)
                .bind(row.city)
                .bind($integer(row.seconds))
                .bind($time(row.completed))
                .bind($time(row.completed))
                .bind(row.bitrate.map($integer))
                .bind(row.audio_lang)
                .bind(row.audio_codec)
                .bind(row.sub_lang)
                .bind(row.sub_codec)
                .execute(&mut *tx)
                .await?;
            sqlx::query(sqlx::AssertSqlSafe(db.bind(INSERT_TELEMETRY)))
                .bind(Uuid::new_v4().to_string())
                .bind(row.server_id)
                .bind(row.playback_id)
                .bind(row.duration_ms)
                .bind(row.telemetry_meta)
                .bind($time(Utc::now()))
                .execute(&mut *tx)
                .await?;
            tx.commit().await
        }};
    }
    match db {
        Database::Sqlite(pool) => insert!(pool, std::convert::identity, format_utc),
        Database::Postgres(pool) => insert!(pool, to_pg_i32, std::convert::identity),
    }
}

async fn find_existing_source_event(
    db: &Database,
    server_id: &str,
    source_event_id: &str,
) -> PluginResult<Option<String>> {
    let existing: Option<String> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(
                r#"SELECT "id" FROM "PlaybackHistory" WHERE "serverId"=? AND "sourceEventId"=? LIMIT 1"#,
            )
            .bind(server_id)
            .bind(source_event_id)
            .fetch_optional(pool)
            .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(
                r#"SELECT "id" FROM "PlaybackHistory" WHERE "serverId"=$1 AND "sourceEventId"=$2 LIMIT 1"#,
            )
            .bind(server_id)
            .bind(source_event_id)
            .fetch_optional(pool)
            .await?
        }
    };
    Ok(existing)
}

#[cfg(test)]
mod tests {
    use jellytrack_db::TestDatabase;
    use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;

    use super::*;

    async fn assert_retry_returns_the_first_download(db: &Database) {
        for sql in [
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://s')"#,
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','U')"#,
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','jm','M','Movie')"#,
        ] {
            match db {
                Database::Sqlite(pool) => {
                    sqlx::query(sql).execute(pool).await.unwrap();
                }
                Database::Postgres(pool) => {
                    sqlx::query(sql).execute(pool).await.unwrap();
                }
            }
        }
        let row = |playback_id, source_event_id| DownloadRow {
            playback_id,
            server_id: "s",
            user_id: "u",
            media_id: "m",
            source_event_id,
            client: "Download",
            device: None,
            ip: None,
            country: None,
            city: None,
            seconds: 60,
            completed: Utc::now(),
            bitrate: Some(8_000),
            audio_lang: None,
            audio_codec: None,
            sub_lang: None,
            sub_codec: None,
            duration_ms: 60_000,
            telemetry_meta: "{}",
        };
        assert_eq!(
            store_download(db, &row("p1", Some("event"))).await.unwrap(),
            None
        );
        assert_eq!(
            store_download(db, &row("p2", Some("event"))).await.unwrap(),
            Some("p1".to_owned())
        );
        // Any other failure is still reported.
        assert!(store_download(db, &row("p1", None)).await.is_err());
    }

    #[tokio::test]
    async fn concurrent_retry_returns_the_first_download() {
        let sqlite = TestDatabase::sqlite_memory().await.unwrap();
        assert_retry_returns_the_first_download(&sqlite).await;
        if let Some(postgres) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
            .await
            .unwrap()
        {
            assert_retry_returns_the_first_download(&postgres).await;
        }
    }
}
