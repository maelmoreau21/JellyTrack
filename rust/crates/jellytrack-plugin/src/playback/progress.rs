//! `PlaybackProgress` event handler.

use chrono::Utc;
use jellytrack_db::{Database, parse_time};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::active_stream::{ActiveStreamUpsert, leave_tracked_session, upsert_active_stream};
use super::resume::{PlaybackTarget, open_session_playback};
use super::{resolve_geo, to_pg_i32};
use crate::catalogue::{infer_library, is_library_excluded, upsert_media, upsert_user};
use crate::error::PluginResult;
use crate::events::PluginHandler;
use crate::notifications::transcode_rate;
use crate::payload::{
    bool_value, first_str, first_string, first_word, integer_value, normalized_ip, nullable_int,
    nullable_string, object_value, parse_rate,
};
use crate::settings::EventSettings;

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
    settings: &EventSettings,
) -> PluginResult<(u16, Value)> {
    let _guard = handler.session_lock().lock().await;
    let user = object_value(payload, &["user", "User"]);
    let media = object_value(payload, &["media", "Media"]);
    let session = object_value(payload, &["session", "Session"]);

    let user_key = first_str(&user, &["jellyfinUserId", "JellyfinUserId", "id", "Id"]);
    let media_key = first_str(&media, &["jellyfinMediaId", "JellyfinMediaId", "id", "Id"]);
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

    let library = first_str(&media, &["libraryName", "LibraryName"]);
    if is_library_excluded(
        handler.db(),
        &settings.excluded_libraries,
        server_id,
        media_key,
        library,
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
        user_key,
        first_str(&user, &["username", "Username", "name", "Name"]),
        true,
    )
    .await?;
    let (media_id, duration, size) = upsert_media(
        handler.db(),
        server_id,
        &media,
        media_key,
        &title,
        &type_name,
        &collection,
    )
    .await?;
    let playback_id = open_session_playback(
        handler.db(),
        settings,
        PlaybackTarget {
            server: server_id,
            user: &user_id,
            media: &media_id,
        },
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
    let client_opt = nullable_string(first_str(&session, &["clientName", "ClientName"]));
    let device_opt = nullable_string(first_str(&session, &["deviceName", "DeviceName"]));
    let ip = normalized_ip(first_str(&session, &["ipAddress", "IpAddress"]));
    let (country, city) = resolve_geo(handler.geoip(), ip.as_deref());
    let stream_id = Uuid::new_v4().to_string();

    let mut bitrate = integer_value(&session, &["bitrate", "Bitrate"]);
    if bitrate <= 0 && size > 0 && duration > 0 {
        bitrate = ((size as f64) * 8000.0 / (duration as f64)).round() as i64;
    }
    let playback_rate = parse_rate(payload, &session, None);
    let fps = transcode_rate(&session);

    let video_codec = nullable_string(first_str(&session, &["videoCodec", "VideoCodec"]));
    let audio_codec = nullable_string(first_str(&session, &["audioCodec", "AudioCodec"]));
    let audio_lang = nullable_string(&first_word(first_str(
        &session,
        &["audioLanguage", "AudioLanguage"],
    )));
    let sub_lang = nullable_string(&first_word(first_str(
        &session,
        &["subtitleLanguage", "SubtitleLanguage"],
    )));
    let sub_codec = nullable_string(first_str(&session, &["subtitleCodec", "SubtitleCodec"]));

    upsert_active_stream(
        handler.db(),
        &ActiveStreamUpsert {
            stream_id: &stream_id,
            server_id,
            session_id: &session_id,
            user_id: &user_id,
            media_id: &media_id,
            playback_id: &playback_id,
            play_method: &method,
            client: client_opt.as_deref(),
            device: device_opt.as_deref(),
            ip: ip.as_deref(),
            country: country.as_deref(),
            city: city.as_deref(),
            bitrate: nullable_int(bitrate),
            position: nullable_int(position),
            video_codec: video_codec.as_deref(),
            audio_codec: audio_codec.as_deref(),
            audio_lang: audio_lang.as_deref(),
            sub_lang: sub_lang.as_deref(),
            sub_codec: sub_codec.as_deref(),
            playback_rate,
            fps,
        },
    )
    .await?;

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

    let last_state: Option<String> = match handler.db() {
        Database::Sqlite(pool) => sqlx::query_scalar(
            r#"SELECT "eventType" FROM "TelemetryEvent" WHERE "playbackId"=? AND "eventType" IN ('pause','resume') ORDER BY "createdAt" DESC LIMIT 1"#,
        )
        .bind(&playback_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten(),
        Database::Postgres(pool) => sqlx::query_scalar(
            r#"SELECT "eventType" FROM "TelemetryEvent" WHERE "playbackId"=$1 AND "eventType" IN ('pause','resume') ORDER BY "createdAt" DESC LIMIT 1"#,
        )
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
            .bind(client_opt.as_deref())
            .bind(device_opt.as_deref())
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
            .bind(client_opt.as_deref())
            .bind(device_opt.as_deref())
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
