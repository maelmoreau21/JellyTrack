//! `PlaybackStart` event handler.

use jellytrack_db::Database;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::active_stream::{
    ActiveStreamUpsert, count_active_stream, leave_tracked_session, upsert_active_stream,
};
use super::resume::{PlaybackTarget, open_session_playback};
use super::{resolve_geo, to_pg_i32};
use crate::catalogue::{infer_library, is_library_excluded, upsert_media, upsert_user};
use crate::error::PluginResult;
use crate::events::PluginHandler;
use crate::notifications::{PlaybackStartNotification, notify_playback_start, transcode_rate};
use crate::payload::{
    first_str, first_string, first_word, integer_value, normalized_ip, nullable_int,
    nullable_string, object_value, parse_rate,
};
use crate::settings::EventSettings;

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
    settings: &EventSettings,
) -> PluginResult<(u16, Value)> {
    let notification_info = {
        let _guard = handler.session_lock().lock().await;
        let user = object_value(payload, &["user", "User"]);
        let media = object_value(payload, &["media", "Media"]);
        let session = object_value(payload, &["session", "Session"]);

        let user_key = first_str(&user, &["jellyfinUserId", "JellyfinUserId", "id", "Id"]);
        let media_key = first_str(&media, &["jellyfinMediaId", "JellyfinMediaId", "id", "Id"]);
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

        let existing_stream = count_active_stream(handler.db(), server_id, &session_id).await?;
        handler.mark_monitor_poll(1).await?;

        let user_id = upsert_user(
            handler.db(),
            server_id,
            user_key,
            first_str(&user, &["username", "Username", "name", "Name"]),
            true,
        )
        .await?;
        let (media_id, media_duration, size) = upsert_media(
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
        let client_opt = nullable_string(&client);
        let device_opt = nullable_string(&device);
        let ip = normalized_ip(first_str(&session, &["ipAddress", "IpAddress"]));
        let (country, city) = resolve_geo(handler.geoip(), ip.as_deref());

        let mut bitrate = integer_value(&session, &["bitrate", "Bitrate"]);
        if bitrate <= 0 && size > 0 && media_duration > 0 {
            bitrate = ((size as f64) * 8000.0 / (media_duration as f64)).round() as i64;
        }

        let audio_lang = nullable_string(&first_word(first_str(
            &session,
            &["audioLanguage", "AudioLanguage"],
        )));
        let audio_codec = nullable_string(first_str(&session, &["audioCodec", "AudioCodec"]));
        let sub_lang = nullable_string(&first_word(first_str(
            &session,
            &["subtitleLanguage", "SubtitleLanguage"],
        )));
        let sub_codec = nullable_string(first_str(&session, &["subtitleCodec", "SubtitleCodec"]));
        let video_codec = nullable_string(first_str(&session, &["videoCodec", "VideoCodec"]));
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
                .bind(client_opt.as_deref())
                .bind(device_opt.as_deref())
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
                .bind(client_opt.as_deref())
                .bind(device_opt.as_deref())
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
            }
        }

        upsert_active_stream(
            handler.db(),
            &ActiveStreamUpsert {
                stream_id: &stream_id,
                server_id,
                session_id: &session_id,
                user_id: &user_id,
                media_id: &media_id,
                playback_id: &playback_id,
                play_method: &play_method,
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

        (
            existing_stream == 0,
            user_id,
            playback_id,
            media_key.to_owned(),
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
