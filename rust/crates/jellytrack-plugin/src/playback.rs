//! Playback lifecycle, active stream tracking, download ingestion, and telemetry recording.
//!
//! Mirrors Go's `internal/plugin/playback.go` with optional MaxMind GeoIP enrichment
//! via `jellytrack_core::geoip::Resolver`.

use std::sync::Arc;

use chrono::Utc;
use jellytrack_core::geoip::{GeoLocationKind, Resolver as GeoIpResolver};
use jellytrack_db::{Database, format_utc, parse_time};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::catalogue::{
    ignored_library_response, infer_library, is_library_excluded, upsert_media, upsert_user,
};
use crate::error::PluginResult;
use crate::events::PluginHandler;
use crate::notifications::{PlaybackStartNotification, notify_playback_start, transcode_rate};
use crate::payload::{
    bool_value, event_time, first_string, first_word, has_object_key, integer_value, json_text,
    normalized_ip, nullable_int, nullable_string, object_value, parse_rate, position_label,
};
use crate::settings::normalize_telemetry;

/// Resolves `(country, city)` via `geoip` when an IP is present and geolocated.
fn resolve_geo(geoip: &GeoIpResolver, ip: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(address) = ip else {
        return (None, None);
    };
    let loc = geoip.lookup(address);
    if loc.kind != GeoLocationKind::Located || loc.country.is_empty() {
        return (None, None);
    }
    let city = if loc.city.is_empty() {
        None
    } else {
        Some(loc.city)
    };
    (Some(loc.country), city)
}

/// Converts an `i64` into an `i32` saturating safely for PostgreSQL `INTEGER` columns.
fn to_pg_i32(value: i64) -> i32 {
    i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX })
}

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
    let library = first_string(&media, &["libraryName", "LibraryName"]);

    if is_library_excluded(
        handler.db(),
        server_id,
        &media_key,
        &library,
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
        return Ok((
            200,
            json!({
                "success": true,
                "duplicate": true,
                "playbackId": existing,
                "message": "MediaDownloaded already processed.",
            }),
        ));
    }

    let playback_id = Uuid::new_v4().to_string();
    let telemetry_id = Uuid::new_v4().to_string();
    let seconds = (duration_ms as f64 / 1000.0).ceil() as i64;
    let bitrate = if size > 0 {
        Some(((size as f64) * 8000.0 / (duration_ms as f64)).round() as i64)
    } else {
        None
    };

    let mut raw_ip = first_string(&session, &["ipAddress", "IpAddress"]);
    if raw_ip.is_empty() {
        raw_ip = first_string(payload, &["ipAddress", "IpAddress"]);
    }
    let ip = normalized_ip(&raw_ip);
    let (country, city) = resolve_geo(handler.geoip(), ip.as_deref());

    let mut client = first_string(&session, &["clientName", "ClientName"]);
    if client.is_empty() {
        client = first_string(payload, &["clientName", "ClientName"]);
    }
    if client.is_empty() {
        "Download".clone_into(&mut client);
    }

    let device = if has_object_key(&session, &["deviceName", "DeviceName"]) {
        nullable_string(&first_string(&session, &["deviceName", "DeviceName"]))
    } else {
        nullable_string(&first_string(payload, &["deviceName", "DeviceName"]))
    };

    let audio_lang = nullable_string(&first_string(&session, &["audioLanguage", "AudioLanguage"]));
    let audio_codec = nullable_string(&first_string(&session, &["audioCodec", "AudioCodec"]));
    let sub_lang = nullable_string(&first_string(
        &session,
        &["subtitleLanguage", "SubtitleLanguage"],
    ));
    let sub_codec = nullable_string(&first_string(&session, &["subtitleCodec", "SubtitleCodec"]));
    let source_event_opt = nullable_string(&source_event_id);

    let telemetry_meta = json_text(&json!({
        "sourceEventId": source_event_id,
        "fullView": true,
        "durationMs": duration_ms,
        "event": "MediaDownloaded",
    }));
    let now = Utc::now();

    let insert_result: Result<(), sqlx::Error> = match handler.db() {
        Database::Sqlite(pool) => {
            let mut tx = pool.begin().await?;
            let completed_str = format_utc(completed);
            let now_str = format_utc(now);
            sqlx::query(
                r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","eventSource","sourceEventId","clientName","deviceName","ipAddress","country","city","durationWatched","startedAt","endedAt","bitrate","audioLanguage","audioCodec","subtitleLanguage","subtitleCodec")
                   VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"#,
            )
            .bind(&playback_id)
            .bind(server_id)
            .bind(&user_db)
            .bind(&media_db)
            .bind("Download")
            .bind("download")
            .bind(source_event_opt.as_deref())
            .bind(&client)
            .bind(device.as_deref())
            .bind(ip.as_deref())
            .bind(country.as_deref())
            .bind(city.as_deref())
            .bind(seconds)
            .bind(&completed_str)
            .bind(&completed_str)
            .bind(bitrate)
            .bind(audio_lang.as_deref())
            .bind(audio_codec.as_deref())
            .bind(sub_lang.as_deref())
            .bind(sub_codec.as_deref())
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt")
                   VALUES (?,?,?,?,?,?,?)"#,
            )
            .bind(&telemetry_id)
            .bind(server_id)
            .bind(&playback_id)
            .bind("download")
            .bind(duration_ms)
            .bind(&telemetry_meta)
            .bind(&now_str)
            .execute(&mut *tx)
            .await?;

            tx.commit().await
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","eventSource","sourceEventId","clientName","deviceName","ipAddress","country","city","durationWatched","startedAt","endedAt","bitrate","audioLanguage","audioCodec","subtitleLanguage","subtitleCodec")
                   VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)"#,
            )
            .bind(&playback_id)
            .bind(server_id)
            .bind(&user_db)
            .bind(&media_db)
            .bind("Download")
            .bind("download")
            .bind(source_event_opt.as_deref())
            .bind(&client)
            .bind(device.as_deref())
            .bind(ip.as_deref())
            .bind(country.as_deref())
            .bind(city.as_deref())
            .bind(to_pg_i32(seconds))
            .bind(completed)
            .bind(completed)
            .bind(bitrate.map(to_pg_i32))
            .bind(audio_lang.as_deref())
            .bind(audio_codec.as_deref())
            .bind(sub_lang.as_deref())
            .bind(sub_codec.as_deref())
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt")
                   VALUES ($1,$2,$3,$4,$5,$6,$7)"#,
            )
            .bind(&telemetry_id)
            .bind(server_id)
            .bind(&playback_id)
            .bind("download")
            .bind(duration_ms)
            .bind(&telemetry_meta)
            .bind(now)
            .execute(&mut *tx)
            .await?;

            tx.commit().await
        }
    };

    if let Err(err) = insert_result {
        if !source_event_id.is_empty()
            && let Ok(Some(existing)) =
                find_existing_source_event(handler.db(), server_id, &source_event_id).await
        {
            return Ok((
                200,
                json!({
                    "success": true,
                    "duplicate": true,
                    "playbackId": existing,
                    "message": "MediaDownloaded already processed.",
                }),
            ));
        }
        return Err(err.into());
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

async fn find_existing_source_event(
    db: &Database,
    server_id: &str,
    source_event_id: &str,
) -> PluginResult<Option<String>> {
    let query = db.bind(
        r#"SELECT "id" FROM "PlaybackHistory" WHERE "serverId"=? AND "sourceEventId"=? LIMIT 1"#,
    );
    let existing: Option<String> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(&query)
                .bind(server_id)
                .bind(source_event_id)
                .fetch_optional(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(&query)
                .bind(server_id)
                .bind(source_event_id)
                .fetch_optional(pool)
                .await?
        }
    };
    Ok(existing)
}

/// Processes a `PlaybackStart` event.
#[allow(
    clippy::too_many_lines,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss
)]
pub(crate) async fn handle_playback_start(
    handler: &PluginHandler,
    payload: &Map<String, Value>,
    server_id: &str,
) -> PluginResult<(u16, Value)> {
    let notification_info = {
        let _guard = handler.session_lock().lock().await;
        let user = object_value(payload, &["user", "User"]);
        let media = object_value(payload, &["media", "Media"]);
        let session = object_value(payload, &["session", "Session"]);

        let user_key = first_string(&user, &["jellyfinUserId", "JellyfinUserId", "id", "Id"]);
        let media_key = first_string(&media, &["jellyfinMediaId", "JellyfinMediaId", "id", "Id"]);
        let mut session_id = first_string(&session, &["sessionId", "SessionId"]);
        if session_id.is_empty() {
            session_id = first_string(payload, &["sessionId", "SessionId"]);
        }

        if user_key.is_empty() || media_key.is_empty() {
            return Ok((400, json!({ "error": "Missing userId or mediaId." })));
        }
        if session_id.is_empty() {
            return Ok((400, json!({ "error": "Missing sessionId." })));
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

        let library = first_string(&media, &["libraryName", "LibraryName"]);
        if is_library_excluded(
            handler.db(),
            server_id,
            &media_key,
            &library,
            &collection,
            &type_name,
        )
        .await
        {
            return leave_tracked_session(handler.db(), server_id, &session_id).await;
        }

        let existing_stream = count_active_stream(handler.db(), server_id, &session_id).await?;
        handler.mark_monitor_poll(1).await?;

        let user_id = upsert_user(
            handler.db(),
            server_id,
            &user_key,
            &first_string(&user, &["username", "Username", "name", "Name"]),
            true,
        )
        .await?;
        let (media_id, media_duration, size) = upsert_media(
            handler.db(),
            server_id,
            &media,
            &media_key,
            &title,
            &type_name,
            &collection,
        )
        .await?;

        let playback_id = open_session_playback(
            handler.db(),
            server_id,
            &user_id,
            &media_id,
            &session_id,
            payload,
            &session,
        )
        .await?;

        let stream_id = Uuid::new_v4().to_string();
        let mut position = integer_value(payload, &["positionTicks", "PositionTicks"]);
        if position == 0 {
            position = integer_value(&session, &["positionTicks", "PositionTicks"]);
        }
        let mut play_method = first_string(&session, &["playMethod", "PlayMethod"]);
        if play_method.is_empty() {
            "Unknown".clone_into(&mut play_method);
        }
        let client = first_string(&session, &["clientName", "ClientName"]);
        let device = first_string(&session, &["deviceName", "DeviceName"]);
        let ip = normalized_ip(&first_string(&session, &["ipAddress", "IpAddress"]));
        let (country, city) = resolve_geo(handler.geoip(), ip.as_deref());

        let mut bitrate = integer_value(&session, &["bitrate", "Bitrate"]);
        if bitrate <= 0 && size > 0 && media_duration > 0 {
            bitrate = ((size as f64) * 8000.0 / (media_duration as f64)).round() as i64;
        }

        let audio_lang = nullable_string(&first_word(&first_string(
            &session,
            &["audioLanguage", "AudioLanguage"],
        )));
        let audio_codec = nullable_string(&first_string(&session, &["audioCodec", "AudioCodec"]));
        let sub_lang = nullable_string(&first_word(&first_string(
            &session,
            &["subtitleLanguage", "SubtitleLanguage"],
        )));
        let sub_codec =
            nullable_string(&first_string(&session, &["subtitleCodec", "SubtitleCodec"]));
        let video_codec = nullable_string(&first_string(&session, &["videoCodec", "VideoCodec"]));
        let playback_rate = parse_rate(&session, &session, None);
        let fps = transcode_rate(&session);

        match handler.db() {
            Database::Sqlite(pool) => {
                sqlx::query(
                    r#"UPDATE "PlaybackHistory"
                       SET "endedAt"=NULL,"playMethod"=?,"clientName"=?,"deviceName"=?,"ipAddress"=?,
                           "country"=COALESCE(?,"country"),"city"=COALESCE(?,"city"),
                           "bitrate"=COALESCE(?,"bitrate"),"audioLanguage"=?,"audioCodec"=?,"subtitleLanguage"=?,"subtitleCodec"=?
                       WHERE "id"=?"#,
                )
                .bind(&play_method)
                .bind(nullable_string(&client))
                .bind(nullable_string(&device))
                .bind(ip.as_deref())
                .bind(country.as_deref())
                .bind(city.as_deref())
                .bind(nullable_int(bitrate))
                .bind(audio_lang.as_deref())
                .bind(audio_codec.as_deref())
                .bind(sub_lang.as_deref())
                .bind(sub_codec.as_deref())
                .bind(&playback_id)
                .execute(pool)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "ActiveStream" ("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","clientName","deviceName","ipAddress","country","city","bitrate","positionTicks","videoCodec","audioCodec","audioLanguage","subtitleLanguage","subtitleCodec","playbackRate","transcodeFps")
                       VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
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
                         "lastPingAt"=CURRENT_TIMESTAMP"#,
                )
                .bind(&stream_id)
                .bind(server_id)
                .bind(&session_id)
                .bind(&user_id)
                .bind(&media_id)
                .bind(&playback_id)
                .bind(&play_method)
                .bind(nullable_string(&client))
                .bind(nullable_string(&device))
                .bind(ip.as_deref())
                .bind(country.as_deref())
                .bind(city.as_deref())
                .bind(nullable_int(bitrate))
                .bind(nullable_int(position))
                .bind(video_codec.as_deref())
                .bind(audio_codec.as_deref())
                .bind(audio_lang.as_deref())
                .bind(sub_lang.as_deref())
                .bind(sub_codec.as_deref())
                .bind(playback_rate)
                .bind(fps)
                .execute(pool)
                .await?;
            }
            Database::Postgres(pool) => {
                sqlx::query(
                    r#"UPDATE "PlaybackHistory"
                       SET "endedAt"=NULL,"playMethod"=$1,"clientName"=$2,"deviceName"=$3,"ipAddress"=$4,
                           "country"=COALESCE($5,"country"),"city"=COALESCE($6,"city"),
                           "bitrate"=COALESCE($7,"bitrate"),"audioLanguage"=$8,"audioCodec"=$9,"subtitleLanguage"=$10,"subtitleCodec"=$11
                       WHERE "id"=$12"#,
                )
                .bind(&play_method)
                .bind(nullable_string(&client))
                .bind(nullable_string(&device))
                .bind(ip.as_deref())
                .bind(country.as_deref())
                .bind(city.as_deref())
                .bind(nullable_int(bitrate).map(to_pg_i32))
                .bind(audio_lang.as_deref())
                .bind(audio_codec.as_deref())
                .bind(sub_lang.as_deref())
                .bind(sub_codec.as_deref())
                .bind(&playback_id)
                .execute(pool)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "ActiveStream" ("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","clientName","deviceName","ipAddress","country","city","bitrate","positionTicks","videoCodec","audioCodec","audioLanguage","subtitleLanguage","subtitleCodec","playbackRate","transcodeFps")
                       VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21)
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
                         "lastPingAt"=CURRENT_TIMESTAMP"#,
                )
                .bind(&stream_id)
                .bind(server_id)
                .bind(&session_id)
                .bind(&user_id)
                .bind(&media_id)
                .bind(&playback_id)
                .bind(&play_method)
                .bind(nullable_string(&client))
                .bind(nullable_string(&device))
                .bind(ip.as_deref())
                .bind(country.as_deref())
                .bind(city.as_deref())
                .bind(nullable_int(bitrate).map(to_pg_i32))
                .bind(nullable_int(position))
                .bind(video_codec.as_deref())
                .bind(audio_codec.as_deref())
                .bind(audio_lang.as_deref())
                .bind(sub_lang.as_deref())
                .bind(sub_codec.as_deref())
                .bind(playback_rate)
                .bind(fps)
                .execute(pool)
                .await?;
            }
        }

        (
            existing_stream == 0,
            user_id,
            playback_id,
            media_key,
            title,
            play_method,
            client,
            device,
            ip,
        )
    };

    let (should_notify, user_id, playback_id, media_key, title, play_method, client, device, ip) =
        notification_info;

    if should_notify {
        notify_playback_start(
            handler.db(),
            handler.notifications(),
            PlaybackStartNotification {
                server_id,
                user_id: &user_id,
                playback_id: &playback_id,
                media_key: &media_key,
                title: &title,
                play_method: &play_method,
                client: &client,
                device: &device,
                ip: ip.as_deref(),
            },
        )
        .await;
    }

    Ok((
        200,
        json!({
            "success": true,
            "message": "PlaybackStart processed.",
            "playbackId": playback_id,
        }),
    ))
}

async fn count_active_stream(
    db: &Database,
    server_id: &str,
    session_id: &str,
) -> PluginResult<i64> {
    let sql =
        db.bind(r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#);
    let count: i64 = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(&sql)
                .bind(server_id)
                .bind(session_id)
                .fetch_one(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(&sql)
                .bind(server_id)
                .bind(session_id)
                .fetch_one(pool)
                .await?
        }
    };
    Ok(count)
}

/// Closes any currently tracked playback when a session switches to an excluded library.
async fn leave_tracked_session(
    db: &Database,
    server_id: &str,
    session_id: &str,
) -> PluginResult<(u16, Value)> {
    let now = Utc::now();
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(
                r#"UPDATE "PlaybackHistory" SET "endedAt"=? WHERE "endedAt" IS NULL AND "id" IN (SELECT "playbackId" FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?)"#,
            )
            .bind(format_utc(now))
            .bind(server_id)
            .bind(session_id)
            .execute(pool)
            .await?;

            sqlx::query(r#"DELETE FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#)
                .bind(server_id)
                .bind(session_id)
                .execute(pool)
                .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(
                r#"UPDATE "PlaybackHistory" SET "endedAt"=$1 WHERE "endedAt" IS NULL AND "id" IN (SELECT "playbackId" FROM "ActiveStream" WHERE "serverId"=$2 AND "sessionId"=$3)"#,
            )
            .bind(now)
            .bind(server_id)
            .bind(session_id)
            .execute(pool)
            .await?;

            sqlx::query(r#"DELETE FROM "ActiveStream" WHERE "serverId"=$1 AND "sessionId"=$2"#)
                .bind(server_id)
                .bind(session_id)
                .execute(pool)
                .await?;
        }
    }
    Ok(ignored_library_response())
}

/// Processes a `PlaybackProgress` event.
#[allow(
    clippy::too_many_lines,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss
)]
pub(crate) async fn handle_playback_progress(
    handler: &PluginHandler,
    payload: &Map<String, Value>,
    server_id: &str,
) -> PluginResult<(u16, Value)> {
    let _guard = handler.session_lock().lock().await;
    let user = object_value(payload, &["user", "User"]);
    let media = object_value(payload, &["media", "Media"]);
    let session = object_value(payload, &["session", "Session"]);

    let user_key = first_string(&user, &["jellyfinUserId", "JellyfinUserId", "id", "Id"]);
    let media_key = first_string(&media, &["jellyfinMediaId", "JellyfinMediaId", "id", "Id"]);
    let mut session_id = first_string(payload, &["sessionId", "SessionId"]);
    if session_id.is_empty() {
        session_id = first_string(&session, &["sessionId", "SessionId"]);
    }
    if user_key.is_empty() || media_key.is_empty() || session_id.is_empty() {
        return Ok((
            400,
            json!({ "error": "Missing userId, mediaId, or sessionId." }),
        ));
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

    let library = first_string(&media, &["libraryName", "LibraryName"]);
    if is_library_excluded(
        handler.db(),
        server_id,
        &media_key,
        &library,
        &collection,
        &type_name,
    )
    .await
    {
        return leave_tracked_session(handler.db(), server_id, &session_id).await;
    }

    handler.mark_monitor_poll(1).await?;

    let user_id = upsert_user(
        handler.db(),
        server_id,
        &user_key,
        &first_string(&user, &["username", "Username", "name", "Name"]),
        true,
    )
    .await?;
    let (media_id, duration, size) = upsert_media(
        handler.db(),
        server_id,
        &media,
        &media_key,
        &title,
        &type_name,
        &collection,
    )
    .await?;
    let playback_id = open_session_playback(
        handler.db(),
        server_id,
        &user_id,
        &media_id,
        &session_id,
        payload,
        &session,
    )
    .await?;

    let mut position = integer_value(payload, &["positionTicks", "PositionTicks"]);
    if position == 0 {
        position = integer_value(&session, &["positionTicks", "PositionTicks"]);
    }

    let prior: Option<(Option<i64>, Option<String>, Option<String>)> = match handler.db() {
        Database::Sqlite(pool) => {
            sqlx::query_as(
                r#"SELECT "positionTicks","lastPingAt","playbackId" FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#,
            )
            .bind(server_id)
            .bind(&session_id)
            .fetch_optional(pool)
            .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(
                r#"SELECT "positionTicks","lastPingAt"::text,"playbackId" FROM "ActiveStream" WHERE "serverId"=$1 AND "sessionId"=$2"#,
            )
            .bind(server_id)
            .bind(&session_id)
            .fetch_optional(pool)
            .await?
        }
    };

    let (mut prior_ticks, mut prior_ping, prior_playback) = prior.unwrap_or((None, None, None));
    if prior_playback
        .as_deref()
        .is_some_and(|prev| prev != playback_id)
    {
        prior_ticks = None;
        prior_ping = None;
    }

    let paused = bool_value(payload, &["isPaused", "IsPaused"]);
    let mut method = first_string(&session, &["playMethod", "PlayMethod"]);
    if method.is_empty() {
        "Unknown".clone_into(&mut method);
    }
    let client = first_string(&session, &["clientName", "ClientName"]);
    let device = first_string(&session, &["deviceName", "DeviceName"]);
    let ip = normalized_ip(&first_string(&session, &["ipAddress", "IpAddress"]));
    let (country, city) = resolve_geo(handler.geoip(), ip.as_deref());
    let stream_id = Uuid::new_v4().to_string();

    let mut bitrate = integer_value(&session, &["bitrate", "Bitrate"]);
    if bitrate <= 0 && size > 0 && duration > 0 {
        bitrate = ((size as f64) * 8000.0 / (duration as f64)).round() as i64;
    }
    let playback_rate = parse_rate(payload, &session, None);
    let fps = transcode_rate(&session);

    let video_codec = nullable_string(&first_string(&session, &["videoCodec", "VideoCodec"]));
    let audio_codec = nullable_string(&first_string(&session, &["audioCodec", "AudioCodec"]));
    let audio_lang = nullable_string(&first_word(&first_string(
        &session,
        &["audioLanguage", "AudioLanguage"],
    )));
    let sub_lang = nullable_string(&first_word(&first_string(
        &session,
        &["subtitleLanguage", "SubtitleLanguage"],
    )));
    let sub_codec = nullable_string(&first_string(&session, &["subtitleCodec", "SubtitleCodec"]));

    match handler.db() {
        Database::Sqlite(pool) => {
            sqlx::query(
                r#"INSERT INTO "ActiveStream" ("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","clientName","deviceName","ipAddress","country","city","bitrate","positionTicks","videoCodec","audioCodec","audioLanguage","subtitleLanguage","subtitleCodec","playbackRate","transcodeFps")
                   VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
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
                     "lastPingAt"=CURRENT_TIMESTAMP"#,
            )
            .bind(&stream_id)
            .bind(server_id)
            .bind(&session_id)
            .bind(&user_id)
            .bind(&media_id)
            .bind(&playback_id)
            .bind(&method)
            .bind(nullable_string(&client))
            .bind(nullable_string(&device))
            .bind(ip.as_deref())
            .bind(country.as_deref())
            .bind(city.as_deref())
            .bind(nullable_int(bitrate))
            .bind(nullable_int(position))
            .bind(video_codec.as_deref())
            .bind(audio_codec.as_deref())
            .bind(audio_lang.as_deref())
            .bind(sub_lang.as_deref())
            .bind(sub_codec.as_deref())
            .bind(playback_rate)
            .bind(fps)
            .execute(pool)
            .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(
                r#"INSERT INTO "ActiveStream" ("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","clientName","deviceName","ipAddress","country","city","bitrate","positionTicks","videoCodec","audioCodec","audioLanguage","subtitleLanguage","subtitleCodec","playbackRate","transcodeFps")
                   VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21)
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
                     "lastPingAt"=CURRENT_TIMESTAMP"#,
            )
            .bind(&stream_id)
            .bind(server_id)
            .bind(&session_id)
            .bind(&user_id)
            .bind(&media_id)
            .bind(&playback_id)
            .bind(&method)
            .bind(nullable_string(&client))
            .bind(nullable_string(&device))
            .bind(ip.as_deref())
            .bind(country.as_deref())
            .bind(city.as_deref())
            .bind(nullable_int(bitrate).map(to_pg_i32))
            .bind(nullable_int(position))
            .bind(video_codec.as_deref())
            .bind(audio_codec.as_deref())
            .bind(audio_lang.as_deref())
            .bind(sub_lang.as_deref())
            .bind(sub_codec.as_deref())
            .bind(playback_rate)
            .bind(fps)
            .execute(pool)
            .await?;
        }
    }

    let mut seconds: i64 = 0;
    if !paused
        && let Some(prev) = prior_ticks
        && position > prev
    {
        let delta = (position - prev) / 10_000_000;
        if (1..=300).contains(&delta) {
            seconds = delta;
        }
    }
    if !paused
        && seconds == 0
        && let Some(ref ping_raw) = prior_ping
        && let Ok(last) = parse_time(ping_raw)
    {
        let wall = (Utc::now() - last).num_seconds();
        if (1..=60).contains(&wall) {
            seconds = wall;
        }
    }

    let last_state_sql = handler.db().bind(
        r#"SELECT "eventType" FROM "TelemetryEvent" WHERE "playbackId"=? AND "eventType" IN ('pause','resume') ORDER BY "createdAt" DESC LIMIT 1"#,
    );
    let last_state: Option<String> = match handler.db() {
        Database::Sqlite(pool) => sqlx::query_scalar(&last_state_sql)
            .bind(&playback_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_scalar(&last_state_sql)
            .bind(&playback_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    if last_state.as_deref() == Some("pause") {
        seconds = 0;
    }

    let limit_seconds: i64 = if duration > 0 {
        (duration as f64 / 1000.0).ceil() as i64 + 10
    } else {
        86_400
    };

    match handler.db() {
        Database::Sqlite(pool) => {
            sqlx::query(
                r#"UPDATE "PlaybackHistory"
                   SET "durationWatched"=CASE WHEN "durationWatched"+?>? THEN ? ELSE "durationWatched"+? END,
                       "playMethod"=?,
                       "clientName"=COALESCE(?,"clientName"),
                       "deviceName"=COALESCE(?,"deviceName"),
                       "ipAddress"=COALESCE(?,"ipAddress"),
                       "country"=COALESCE(?,"country"),
                       "city"=COALESCE(?,"city"),
                       "audioLanguage"=COALESCE(?,"audioLanguage"),
                       "audioCodec"=COALESCE(?,"audioCodec"),
                       "subtitleLanguage"=COALESCE(?,"subtitleLanguage"),
                       "subtitleCodec"=COALESCE(?,"subtitleCodec"),
                       "endedAt"=NULL,
                       "bitrate"=COALESCE(?,"bitrate")
                   WHERE "id"=?"#,
            )
            .bind(seconds)
            .bind(limit_seconds)
            .bind(limit_seconds)
            .bind(seconds)
            .bind(&method)
            .bind(nullable_string(&client))
            .bind(nullable_string(&device))
            .bind(ip.as_deref())
            .bind(country.as_deref())
            .bind(city.as_deref())
            .bind(audio_lang.as_deref())
            .bind(audio_codec.as_deref())
            .bind(sub_lang.as_deref())
            .bind(sub_codec.as_deref())
            .bind(nullable_int(bitrate))
            .bind(&playback_id)
            .execute(pool)
            .await?;
        }
        Database::Postgres(pool) => {
            let secs_i32 = to_pg_i32(seconds);
            let limit_i32 = to_pg_i32(limit_seconds);
            sqlx::query(
                r#"UPDATE "PlaybackHistory"
                   SET "durationWatched"=CASE WHEN "durationWatched"+$1>$2 THEN $3 ELSE "durationWatched"+$4 END,
                       "playMethod"=$5,
                       "clientName"=COALESCE($6,"clientName"),
                       "deviceName"=COALESCE($7,"deviceName"),
                       "ipAddress"=COALESCE($8,"ipAddress"),
                       "country"=COALESCE($9,"country"),
                       "city"=COALESCE($10,"city"),
                       "audioLanguage"=COALESCE($11,"audioLanguage"),
                       "audioCodec"=COALESCE($12,"audioCodec"),
                       "subtitleLanguage"=COALESCE($13,"subtitleLanguage"),
                       "subtitleCodec"=COALESCE($14,"subtitleCodec"),
                       "endedAt"=NULL,
                       "bitrate"=COALESCE($15,"bitrate")
                   WHERE "id"=$16"#,
            )
            .bind(secs_i32)
            .bind(limit_i32)
            .bind(limit_i32)
            .bind(secs_i32)
            .bind(&method)
            .bind(nullable_string(&client))
            .bind(nullable_string(&device))
            .bind(ip.as_deref())
            .bind(country.as_deref())
            .bind(city.as_deref())
            .bind(audio_lang.as_deref())
            .bind(audio_codec.as_deref())
            .bind(sub_lang.as_deref())
            .bind(sub_codec.as_deref())
            .bind(nullable_int(bitrate).map(to_pg_i32))
            .bind(&playback_id)
            .execute(pool)
            .await?;
        }
    }

    Ok((
        200,
        json!({
            "success": true,
            "message": "PlaybackProgress processed.",
        }),
    ))
}

/// Processes `PlaybackStop` or `SessionEnded`.
#[allow(
    clippy::too_many_lines,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss
)]
pub(crate) async fn handle_playback_end(
    handler: &PluginHandler,
    payload: &Map<String, Value>,
    event: &str,
    server_id: &str,
) -> PluginResult<(u16, Value)> {
    let _guard = handler.session_lock().lock().await;
    let session = object_value(payload, &["session", "Session"]);
    let mut session_id = first_string(payload, &["sessionId", "SessionId"]);
    if session_id.is_empty() {
        session_id = first_string(&session, &["sessionId", "SessionId"]);
    }
    if session_id.is_empty() {
        return Ok((400, json!({ "error": "Missing sessionId." })));
    }

    let mut position = integer_value(payload, &["positionTicks", "PositionTicks"]);
    if position == 0 {
        position = integer_value(&session, &["positionTicks", "PositionTicks"]);
    }

    #[allow(clippy::type_complexity)]
    let row: Option<(
        Option<String>,
        String,
        Option<i64>,
        Option<String>,
        Option<i64>,
        Option<String>,
    )> = match handler.db() {
        Database::Sqlite(pool) => {
            sqlx::query_as(
                r#"SELECT a."playbackId",a."userId",a."positionTicks",a."lastPingAt",m."durationMs",p."endedAt"
                   FROM "ActiveStream" a
                   LEFT JOIN "Media" m ON m."id"=a."mediaId"
                   LEFT JOIN "PlaybackHistory" p ON p."id"=a."playbackId"
                   WHERE a."serverId"=? AND a."sessionId"=?"#,
            )
            .bind(server_id)
            .bind(&session_id)
            .fetch_optional(pool)
            .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(
                r#"SELECT a."playbackId",a."userId",a."positionTicks",a."lastPingAt"::text,m."durationMs",p."endedAt"::text
                   FROM "ActiveStream" a
                   LEFT JOIN "Media" m ON m."id"=a."mediaId"
                   LEFT JOIN "PlaybackHistory" p ON p."id"=a."playbackId"
                   WHERE a."serverId"=$1 AND a."sessionId"=$2"#,
            )
            .bind(server_id)
            .bind(&session_id)
            .fetch_optional(pool)
            .await?
        }
    };

    let Some((playback_opt, _user_id, previous, last_ping, media_duration, already_ended)) = row
    else {
        return Ok((
            200,
            json!({
                "success": true,
                "message": format!("{event} processed."),
                "result": { "closed": false, "reason": "no_active_stream" },
            }),
        ));
    };

    let playback_id = playback_opt.unwrap_or_default();
    if playback_id.is_empty() {
        delete_active_stream(handler.db(), server_id, &session_id).await?;
        return Ok((
            200,
            json!({
                "success": true,
                "message": format!("{event} processed."),
                "result": { "closed": false, "reason": "no_playback" },
            }),
        ));
    }

    if position <= 0
        && let Some(prev) = previous
    {
        position = prev;
    }

    let now = Utc::now();
    let old_duration: i64 = match handler.db() {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(r#"SELECT "durationWatched" FROM "PlaybackHistory" WHERE "id"=?"#)
                .bind(&playback_id)
                .fetch_one(pool)
                .await?
        }
        Database::Postgres(pool) => {
            let val: i32 = sqlx::query_scalar(
                r#"SELECT "durationWatched" FROM "PlaybackHistory" WHERE "id"=$1"#,
            )
            .bind(&playback_id)
            .fetch_one(pool)
            .await?;
            i64::from(val)
        }
    };

    let mut seconds = old_duration;
    if let Some(prev) = previous
        && position > prev
    {
        let delta = (position - prev) / 10_000_000;
        if (1..=300).contains(&delta) {
            seconds += delta;
        }
    }
    if let Some(ref ping_raw) = last_ping
        && let Ok(last) = parse_time(ping_raw)
    {
        let wall = (now - last).num_seconds();
        if (1..=60).contains(&wall) && position <= previous.unwrap_or(0) {
            seconds += wall;
        }
    }
    if seconds < 0 {
        seconds = 0;
    }
    let limit_seconds: i64 = match media_duration {
        Some(dur) if dur > 0 => (dur as f64 / 1000.0).ceil() as i64 + 10,
        _ => 86_400,
    };
    seconds = seconds.min(limit_seconds);

    let was_open = already_ended.is_none();
    if was_open {
        let event_type = if event == "SessionEnded" {
            "session_end"
        } else {
            "stop"
        };
        let telemetry_id = Uuid::new_v4().to_string();
        let metadata = json_text(&json!({
            "source": event.replace("Playback", "playback").to_ascii_lowercase(),
            "clientName": nullable_string(&first_string(&session, &["clientName", "ClientName"])),
            "deviceName": nullable_string(&first_string(&session, &["deviceName", "DeviceName"])),
        }));

        match handler.db() {
            Database::Sqlite(pool) => {
                let now_str = format_utc(now);
                let mut tx = pool.begin().await?;
                let res = sqlx::query(
                    r#"UPDATE "PlaybackHistory" SET "endedAt"=?,"durationWatched"=? WHERE "id"=? AND "endedAt" IS NULL"#,
                )
                .bind(&now_str)
                .bind(seconds)
                .bind(&playback_id)
                .execute(&mut *tx)
                .await?;
                if res.rows_affected() > 0 {
                    sqlx::query(
                        r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES (?,?,?,?,?,?,?)"#,
                    )
                    .bind(&telemetry_id)
                    .bind(server_id)
                    .bind(&playback_id)
                    .bind(event_type)
                    .bind(position / 10_000)
                    .bind(&metadata)
                    .bind(&now_str)
                    .execute(&mut *tx)
                    .await?;
                }
                tx.commit().await?;
            }
            Database::Postgres(pool) => {
                let mut tx = pool.begin().await?;
                let res = sqlx::query(
                    r#"UPDATE "PlaybackHistory" SET "endedAt"=$1,"durationWatched"=$2 WHERE "id"=$3 AND "endedAt" IS NULL"#,
                )
                .bind(now)
                .bind(to_pg_i32(seconds))
                .bind(&playback_id)
                .execute(&mut *tx)
                .await?;
                if res.rows_affected() > 0 {
                    sqlx::query(
                        r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES ($1,$2,$3,$4,$5,$6,$7)"#,
                    )
                    .bind(&telemetry_id)
                    .bind(server_id)
                    .bind(&playback_id)
                    .bind(event_type)
                    .bind(position / 10_000)
                    .bind(&metadata)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
                }
                tx.commit().await?;
            }
        }
    }

    delete_active_stream(handler.db(), server_id, &session_id).await?;

    Ok((
        200,
        json!({
            "success": true,
            "message": format!("{event} processed."),
            "result": {
                "closed": was_open,
                "playbackId": playback_id,
                "durationS": seconds,
            },
        }),
    ))
}

async fn delete_active_stream(
    db: &Database,
    server_id: &str,
    session_id: &str,
) -> PluginResult<()> {
    let sql = db.bind(r#"DELETE FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#);
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(&sql)
                .bind(server_id)
                .bind(session_id)
                .execute(pool)
                .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(&sql)
                .bind(server_id)
                .bind(session_id)
                .execute(pool)
                .await?;
        }
    }
    Ok(())
}

/// Processes a `PlaybackStateChanged` event (`pause`, `resume`, `seek`,
/// `audio_change`, `subtitle_change`, `speed_change`).
#[allow(clippy::too_many_lines)]
pub(crate) async fn handle_state_changed(
    handler: &PluginHandler,
    payload: &Map<String, Value>,
    server_id: &str,
) -> PluginResult<(u16, Value)> {
    let session = object_value(payload, &["session", "Session"]);
    let mut session_id = first_string(payload, &["sessionId", "SessionId"]);
    if session_id.is_empty() {
        session_id = first_string(&session, &["sessionId", "SessionId"]);
    }
    if session_id.is_empty() {
        return Ok((400, json!({ "error": "Missing sessionId." })));
    }

    let change = first_string(
        payload,
        &[
            "changeType",
            "ChangeType",
            "stateChangeType",
            "StateChangeType",
        ],
    )
    .to_ascii_lowercase();

    if !matches!(
        change.as_str(),
        "pause" | "resume" | "seek" | "audio_change" | "subtitle_change" | "speed_change"
    ) {
        return Ok((
            400,
            json!({ "error": format!("Unsupported state change: {change}") }),
        ));
    }

    let mut metadata = object_value(payload, &["metadata", "Metadata"]);
    let rate = parse_rate(payload, &session, Some(&metadata));

    let lookup_sql = handler.db().bind(
        r#"SELECT COALESCE("playbackId",'') FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#,
    );
    let playback_id: String = match handler.db() {
        Database::Sqlite(pool) => sqlx::query_scalar(&lookup_sql)
            .bind(server_id)
            .bind(&session_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_scalar(&lookup_sql)
            .bind(server_id)
            .bind(&session_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or_default(),
    };

    let mut ticks = integer_value(payload, &["positionTicks", "PositionTicks"]);
    if ticks == 0 {
        ticks = integer_value(&session, &["positionTicks", "PositionTicks"]);
    }

    if !playback_id.is_empty() {
        let position_ms = ticks / 10_000;
        let mut typ = change.clone();

        if change == "seek" {
            let mut from = integer_value(&metadata, &["fromMs", "FromMs"]);
            if from == 0 {
                from = integer_value(&metadata, &["fromTicks", "FromTicks"]) / 10_000;
            }
            let mut to = integer_value(&metadata, &["toMs", "ToMs"]);
            if to == 0 {
                to = integer_value(&metadata, &["toTicks", "ToTicks"]) / 10_000;
            }
            if to == 0 {
                to = position_ms;
            }
            let delta = if has_object_key(&metadata, &["deltaMs", "DeltaMs"]) {
                integer_value(&metadata, &["deltaMs", "DeltaMs"])
            } else {
                to - from
            };
            let direction =
                first_string(&metadata, &["direction", "Direction"]).to_ascii_lowercase();
            if delta < 0 || direction == "backward" {
                "replay".clone_into(&mut typ);
            }
            if from != 0 || to != 0 {
                metadata.insert("fromMs".to_owned(), Value::from(from));
                metadata.insert("toMs".to_owned(), Value::from(to));
                metadata.insert("deltaMs".to_owned(), Value::from(delta));
                metadata.insert(
                    "direction".to_owned(),
                    Value::String(if typ == "replay" {
                        "backward".to_owned()
                    } else {
                        "forward".to_owned()
                    }),
                );
                let (low, high) = if from <= to { (from, to) } else { (to, from) };
                metadata.insert("rangeStartMs".to_owned(), Value::from(low));
                metadata.insert("rangeEndMs".to_owned(), Value::from(high));
                metadata.insert("fromLabel".to_owned(), Value::String(position_label(from)));
                metadata.insert("toLabel".to_owned(), Value::String(position_label(to)));
                metadata.insert(
                    "rangeLabel".to_owned(),
                    Value::String(format!(
                        "{} -> {}",
                        position_label(low),
                        position_label(high)
                    )),
                );
            }
        }

        increment_playback_counter(handler.db(), &playback_id, &change, &typ, rate).await?;

        if typ == "speed_change"
            && let Some(r) = rate
        {
            metadata.insert("toRate".to_owned(), Value::from(r));
            metadata.insert("toRateLabel".to_owned(), Value::String(format!("x{r:.2}")));
            metadata.insert("source".to_owned(), Value::String("jellyfin".to_owned()));
            metadata.insert("confidence".to_owned(), Value::from(1));
        }

        let telemetry_id = Uuid::new_v4().to_string();
        let meta_opt = (!metadata.is_empty()).then(|| json_text(&metadata));
        let now = Utc::now();

        match handler.db() {
            Database::Sqlite(pool) => {
                sqlx::query(
                    r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES (?,?,?,?,?,?,?)"#,
                )
                .bind(&telemetry_id)
                .bind(server_id)
                .bind(&playback_id)
                .bind(&typ)
                .bind(position_ms)
                .bind(meta_opt.as_deref())
                .bind(format_utc(now))
                .execute(pool)
                .await?;
            }
            Database::Postgres(pool) => {
                sqlx::query(
                    r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES ($1,$2,$3,$4,$5,$6,$7)"#,
                )
                .bind(&telemetry_id)
                .bind(server_id)
                .bind(&playback_id)
                .bind(&typ)
                .bind(position_ms)
                .bind(meta_opt.as_deref())
                .bind(now)
                .execute(pool)
                .await?;
            }
        }
    }

    let audio_lang = nullable_string(&first_string(&session, &["audioLanguage", "AudioLanguage"]));
    let audio_codec = nullable_string(&first_string(&session, &["audioCodec", "AudioCodec"]));
    let sub_lang = nullable_string(&first_word(&first_string(
        &session,
        &["subtitleLanguage", "SubtitleLanguage"],
    )));
    let sub_codec = nullable_string(&first_string(&session, &["subtitleCodec", "SubtitleCodec"]));

    let update_stream_sql = handler.db().bind(
        r#"UPDATE "ActiveStream"
           SET "lastPingAt"=CURRENT_TIMESTAMP,
               "positionTicks"=CASE WHEN ?>0 THEN ? ELSE "positionTicks" END,
               "playbackRate"=COALESCE(?,"playbackRate"),
               "audioLanguage"=COALESCE(?,"audioLanguage"),
               "audioCodec"=COALESCE(?,"audioCodec"),
               "subtitleLanguage"=COALESCE(?,"subtitleLanguage"),
               "subtitleCodec"=COALESCE(?,"subtitleCodec")
           WHERE "serverId"=? AND "sessionId"=?"#,
    );
    match handler.db() {
        Database::Sqlite(pool) => {
            sqlx::query(&update_stream_sql)
                .bind(ticks)
                .bind(ticks)
                .bind(rate)
                .bind(audio_lang.as_deref())
                .bind(audio_codec.as_deref())
                .bind(sub_lang.as_deref())
                .bind(sub_codec.as_deref())
                .bind(server_id)
                .bind(&session_id)
                .execute(pool)
                .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(&update_stream_sql)
                .bind(ticks)
                .bind(ticks)
                .bind(rate)
                .bind(audio_lang.as_deref())
                .bind(audio_codec.as_deref())
                .bind(sub_lang.as_deref())
                .bind(sub_codec.as_deref())
                .bind(server_id)
                .bind(&session_id)
                .execute(pool)
                .await?;
        }
    }

    Ok((
        200,
        json!({
            "success": true,
            "message": "PlaybackStateChanged processed.",
        }),
    ))
}

async fn increment_playback_counter(
    db: &Database,
    playback_id: &str,
    change: &str,
    typ: &str,
    rate: Option<f64>,
) -> PluginResult<()> {
    if change == "seek" && typ == "replay" {
        let sql = db.bind(
            r#"UPDATE "PlaybackHistory" SET "seekCount"="seekCount"+1,"rewatchCount"="rewatchCount"+1 WHERE "id"=?"#,
        );
        exec_single_id(db, &sql, playback_id).await?;
        return Ok(());
    }
    if typ == "speed_change"
        && let Some(r) = rate
    {
        let sql = db.bind(
            r#"UPDATE "PlaybackHistory" SET "speedChangeCount"="speedChangeCount"+1,"maxPlaybackRate"=CASE WHEN COALESCE("maxPlaybackRate",0)<? THEN ? ELSE "maxPlaybackRate" END WHERE "id"=?"#,
        );
        match db {
            Database::Sqlite(pool) => {
                sqlx::query(&sql)
                    .bind(r)
                    .bind(r)
                    .bind(playback_id)
                    .execute(pool)
                    .await?;
            }
            Database::Postgres(pool) => {
                sqlx::query(&sql)
                    .bind(r)
                    .bind(r)
                    .bind(playback_id)
                    .execute(pool)
                    .await?;
            }
        }
        return Ok(());
    }

    let column = match typ {
        "pause" => Some("pauseCount"),
        "seek" => Some("seekCount"),
        "replay" => Some("rewatchCount"),
        "audio_change" => Some("audioChanges"),
        "subtitle_change" => Some("subtitleChanges"),
        "speed_change" => Some("speedChangeCount"),
        _ => None,
    };
    if let Some(col) = column {
        let sql = db.bind(&format!(
            r#"UPDATE "PlaybackHistory" SET "{col}"="{col}"+1 WHERE "id"=?"#
        ));
        exec_single_id(db, &sql, playback_id).await?;
    }
    Ok(())
}

async fn exec_single_id(db: &Database, sql: &str, id: &str) -> PluginResult<()> {
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(sql).bind(id).execute(pool).await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(sql).bind(id).execute(pool).await?;
        }
    }
    Ok(())
}

/// Reuses the active playback row for `(server_id, session_id)` if the user and
/// media still match, closes the previous row on media switch, or resumes a
/// recently closed row within `mergeWindowSeconds` when position > 0 and client
/// identity matches.
#[allow(clippy::too_many_lines)]
async fn open_session_playback(
    db: &Database,
    server_id: &str,
    user_id: &str,
    media_id: &str,
    session_id: &str,
    payload: &Map<String, Value>,
    session: &Map<String, Value>,
) -> PluginResult<String> {
    let active_sql = db.bind(
        r#"SELECT COALESCE(a."playbackId",''),a."userId",a."mediaId" FROM "ActiveStream" a WHERE a."serverId"=? AND a."sessionId"=?"#,
    );
    let active: Option<(String, String, String)> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(&active_sql)
                .bind(server_id)
                .bind(session_id)
                .fetch_optional(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(&active_sql)
                .bind(server_id)
                .bind(session_id)
                .fetch_optional(pool)
                .await?
        }
    };

    if let Some((current, current_user, current_media)) = active
        && !current.is_empty()
    {
        if current_user == user_id && current_media == media_id {
            return Ok(current);
        }
        let now = Utc::now();
        match db {
            Database::Sqlite(pool) => {
                sqlx::query(
                    r#"UPDATE "PlaybackHistory" SET "endedAt"=? WHERE "id"=? AND "serverId"=? AND "endedAt" IS NULL AND NOT EXISTS(SELECT 1 FROM "ActiveStream" other WHERE other."playbackId"="PlaybackHistory"."id" AND other."serverId"=? AND other."sessionId"<>?)"#,
                )
                .bind(format_utc(now))
                .bind(&current)
                .bind(server_id)
                .bind(server_id)
                .bind(session_id)
                .execute(pool)
                .await?;
            }
            Database::Postgres(pool) => {
                sqlx::query(
                    r#"UPDATE "PlaybackHistory" SET "endedAt"=$1 WHERE "id"=$2 AND "serverId"=$3 AND "endedAt" IS NULL AND NOT EXISTS(SELECT 1 FROM "ActiveStream" other WHERE other."playbackId"="PlaybackHistory"."id" AND other."serverId"=$4 AND other."sessionId"<>$5)"#,
                )
                .bind(now)
                .bind(&current)
                .bind(server_id)
                .bind(server_id)
                .bind(session_id)
                .execute(pool)
                .await?;
            }
        }
    }

    let client = first_string(session, &["clientName", "ClientName"]);
    let device = first_string(session, &["deviceName", "DeviceName"]);
    let ip = normalized_ip(&first_string(session, &["ipAddress", "IpAddress"]));
    let mut position = integer_value(payload, &["positionTicks", "PositionTicks"]);
    if position == 0 {
        position = integer_value(session, &["positionTicks", "PositionTicks"]);
    }

    let raw_telemetry: Option<String> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(
            r#"SELECT "pluginTelemetrySettings" FROM "GlobalSettings" WHERE "id"='global'"#,
        )
        .fetch_optional(pool)
        .await?
        .flatten(),
        Database::Postgres(pool) => sqlx::query_scalar(
            r#"SELECT "pluginTelemetrySettings"::text FROM "GlobalSettings" WHERE "id"='global'"#,
        )
        .fetch_optional(pool)
        .await?
        .flatten(),
    };
    let parsed_telemetry = raw_telemetry
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Map<String, Value>>(raw).ok());
    let window = normalize_telemetry(parsed_telemetry.as_ref())
        .get("mergeWindowSeconds")
        .and_then(Value::as_i64)
        .unwrap_or(1800);

    if window > 0 && position > 0 && !client.is_empty() && !device.is_empty() {
        let candidate_row: Option<(String, Option<String>, String)> = match db {
            Database::Sqlite(pool) => {
                sqlx::query_as(
                    r#"SELECT p."id",p."endedAt",p."startedAt"
                       FROM "PlaybackHistory" p
                       WHERE p."serverId"=? AND p."userId"=? AND p."mediaId"=?
                         AND COALESCE(p."clientName",'')=? AND COALESCE(p."deviceName",'')=?
                         AND COALESCE(p."ipAddress",'')=COALESCE(?,'')
                         AND NOT EXISTS(SELECT 1 FROM "ActiveStream" a WHERE a."playbackId"=p."id")
                       ORDER BY p."startedAt" DESC LIMIT 1"#,
                )
                .bind(server_id)
                .bind(user_id)
                .bind(media_id)
                .bind(&client)
                .bind(&device)
                .bind(ip.as_deref())
                .fetch_optional(pool)
                .await?
            }
            Database::Postgres(pool) => {
                sqlx::query_as(
                    r#"SELECT p."id",p."endedAt"::text,p."startedAt"::text
                       FROM "PlaybackHistory" p
                       WHERE p."serverId"=$1 AND p."userId"=$2 AND p."mediaId"=$3
                         AND COALESCE(p."clientName",'')=$4 AND COALESCE(p."deviceName",'')=$5
                         AND COALESCE(p."ipAddress",'')=COALESCE($6,'')
                         AND NOT EXISTS(SELECT 1 FROM "ActiveStream" a WHERE a."playbackId"=p."id")
                       ORDER BY p."startedAt" DESC LIMIT 1"#,
                )
                .bind(server_id)
                .bind(user_id)
                .bind(media_id)
                .bind(&client)
                .bind(&device)
                .bind(ip.as_deref())
                .fetch_optional(pool)
                .await?
            }
        };

        if let Some((candidate, ended, started)) = candidate_row {
            let last_ref = ended
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(started.as_str());
            if let Ok(at) = parse_time(last_ref) {
                let age_secs = (Utc::now() - at).num_seconds();
                if age_secs >= 0 && age_secs <= window {
                    let reopen_sql =
                        db.bind(r#"UPDATE "PlaybackHistory" SET "endedAt"=NULL WHERE "id"=?"#);
                    exec_single_id(db, &reopen_sql, &candidate).await?;
                    return Ok(candidate);
                }
            }
        }
    }

    create_playback(db, server_id, user_id, media_id).await
}

async fn create_playback(
    db: &Database,
    server_id: &str,
    user_id: &str,
    media_id: &str,
) -> PluginResult<String> {
    let created = Uuid::new_v4().to_string();
    let sql = db.bind(
        r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod") VALUES (?,?,?,?,?)"#,
    );
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(&sql)
                .bind(&created)
                .bind(server_id)
                .bind(user_id)
                .bind(media_id)
                .bind("Unknown")
                .execute(pool)
                .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(&sql)
                .bind(&created)
                .bind(server_id)
                .bind(user_id)
                .bind(media_id)
                .bind("Unknown")
                .execute(pool)
                .await?;
        }
    }
    Ok(created)
}

/// Helper for callers wanting a shared default GeoIP resolver.
pub fn empty_geoip_resolver() -> Arc<GeoIpResolver> {
    Arc::new(GeoIpResolver::empty())
}
