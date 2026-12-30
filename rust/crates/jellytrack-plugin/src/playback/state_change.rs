//! `PlaybackStateChanged` event handler (`pause`, `resume`, `seek`, `audio_change`,
//! `subtitle_change`, `speed_change`).

use chrono::Utc;
use jellytrack_db::{Database, Timestamp, on_pool};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::PluginResult;
use crate::events::PluginHandler;
use crate::payload::{
    first_str, first_string, first_word, has_object_key, integer_value, json_text, nullable_string,
    object_value, parse_rate, position_label,
};

/// Processes a `PlaybackStateChanged` event.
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

    let change = first_str(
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

    let playback_sql = handler.db().bind(
        r#"SELECT COALESCE("playbackId",'') FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#,
    );
    let playback_id: String = on_pool!(handler.db(), pool => {
        sqlx::query_scalar(sqlx::AssertSqlSafe(&*playback_sql))
            .bind(server_id)
            .bind(&session_id)
            .fetch_optional(pool)
            .await?
    })
    .unwrap_or_default();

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
            let direction = first_str(&metadata, &["direction", "Direction"]).to_ascii_lowercase();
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

        increment_playback_counter(handler.db(), &playback_id, &typ, rate).await?;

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
        let sql = handler.db().bind(
            r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES (?,?,?,?,?,?,?)"#,
        );
        on_pool!(handler.db(), pool => {
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(&telemetry_id)
                .bind(server_id)
                .bind(&playback_id)
                .bind(&typ)
                .bind(position_ms)
                .bind(meta_opt.as_deref())
                .bind(Timestamp(Utc::now()))
                .execute(pool)
                .await?;
        });
    }

    let audio_lang = nullable_string(first_str(&session, &["audioLanguage", "AudioLanguage"]));
    let audio_codec = nullable_string(first_str(&session, &["audioCodec", "AudioCodec"]));
    let sub_lang = nullable_string(&first_word(first_str(
        &session,
        &["subtitleLanguage", "SubtitleLanguage"],
    )));
    let sub_codec = nullable_string(first_str(&session, &["subtitleCodec", "SubtitleCodec"]));

    let stream_sql = handler.db().bind(
        r#"UPDATE "ActiveStream"
           SET "lastPingAt"=?,
               "positionTicks"=CASE WHEN ?>0 THEN ? ELSE "positionTicks" END,
               "playbackRate"=COALESCE(?,"playbackRate"),
               "audioLanguage"=COALESCE(?,"audioLanguage"),
               "audioCodec"=COALESCE(?,"audioCodec"),
               "subtitleLanguage"=COALESCE(?,"subtitleLanguage"),
               "subtitleCodec"=COALESCE(?,"subtitleCodec")
           WHERE "serverId"=? AND "sessionId"=?"#,
    );
    on_pool!(handler.db(), pool => {
        sqlx::query(sqlx::AssertSqlSafe(&*stream_sql))
            .bind(Timestamp(Utc::now()))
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
    });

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
    typ: &str,
    rate: Option<f64>,
) -> PluginResult<()> {
    if typ == "speed_change"
        && let Some(rate) = rate
    {
        let sql = db.bind(
            r#"UPDATE "PlaybackHistory" SET "speedChangeCount"="speedChangeCount"+1,"maxPlaybackRate"=CASE WHEN COALESCE("maxPlaybackRate",0)<? THEN ? ELSE "maxPlaybackRate" END WHERE "id"=?"#,
        );
        on_pool!(db, pool => {
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(rate)
                .bind(rate)
                .bind(playback_id)
                .execute(pool)
                .await?;
        });
        return Ok(());
    }

    let counters: &[&str] = match typ {
        "pause" => &["pauseCount"],
        "seek" => &["seekCount"],
        "replay" => &["seekCount", "rewatchCount"],
        "audio_change" => &["audioChanges"],
        "subtitle_change" => &["subtitleChanges"],
        "speed_change" => &["speedChangeCount"],
        _ => return Ok(()),
    };
    let added = counters
        .iter()
        .map(|column| format!(r#""{column}"="{column}"+1"#))
        .collect::<Vec<_>>()
        .join(",");
    let sql = db.bind(format!(
        r#"UPDATE "PlaybackHistory" SET {added} WHERE "id"=?"#
    ));
    on_pool!(db, pool => {
        sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(playback_id)
            .execute(pool)
            .await?;
    });
    Ok(())
}
