//! `PlaybackStop` and `SessionEnded` event handlers.

use chrono::Utc;
use jellytrack_db::{Timestamp, on_pool, parse_time};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::active_stream::{DELETE_ACTIVE_STREAM, delete_active_stream};
use super::is_paused;
use crate::error::PluginResult;
use crate::events::PluginHandler;
use crate::payload::{
    first_str, first_string, integer_value, json_text, nullable_string, object_value,
};

type EndStreamRow = (
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<i64>,
);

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

    let row_sql = handler.db().bind(
        r#"SELECT a."playbackId",a."positionTicks",CAST(a."lastPingAt" AS TEXT),m."durationMs",CAST(p."endedAt" AS TEXT),CAST(p."durationWatched" AS BIGINT)
           FROM "ActiveStream" a
           LEFT JOIN "Media" m ON m."id"=a."mediaId"
           LEFT JOIN "PlaybackHistory" p ON p."id"=a."playbackId"
           WHERE a."serverId"=? AND a."sessionId"=?"#,
    );
    let row: Option<EndStreamRow> = on_pool!(handler.db(), pool => {
        sqlx::query_as(sqlx::AssertSqlSafe(&*row_sql))
            .bind(server_id)
            .bind(&session_id)
            .fetch_optional(pool)
            .await?
    });

    let Some((playback_opt, previous, last_ping, media_duration, already_ended, watched)) = row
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

    // A client that gives its position has said how far it got; the clock only stands in
    // for one that does not, and never while it is paused.
    let guess = position <= 0 && !is_paused(handler.db(), &playback_id).await?;
    if position <= 0
        && let Some(prev) = previous
    {
        position = prev;
    }

    let now = Utc::now();
    let mut seconds = watched.unwrap_or_default();
    if let Some(prev) = previous
        && position > prev
    {
        let delta = (position - prev) / 10_000_000;
        if (1..=300).contains(&delta) {
            seconds += delta;
        }
    }
    if guess
        && let Some(ref ping_raw) = last_ping
        && let Ok(last) = parse_time(ping_raw)
    {
        let wall = (now - last).num_seconds();
        if (1..=60).contains(&wall) {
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
    let event_type = if event == "SessionEnded" {
        "session_end"
    } else {
        "stop"
    };
    let telemetry_id = Uuid::new_v4().to_string();
    let metadata = json_text(&json!({
        "source": event.replace("Playback", "playback").to_ascii_lowercase(),
        "clientName": nullable_string(first_str(&session, &["clientName", "ClientName"])),
        "deviceName": nullable_string(first_str(&session, &["deviceName", "DeviceName"])),
    }));

    let position_ms = position / 10_000;
    let close_sql = handler.db().bind(
        r#"UPDATE "PlaybackHistory" SET "endedAt"=?,"durationWatched"=?,"maxPositionMs"=CASE WHEN ?>COALESCE("maxPositionMs",0) THEN ? ELSE "maxPositionMs" END WHERE "id"=? AND "endedAt" IS NULL"#,
    );
    let telemetry_sql = handler.db().bind(
        r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES (?,?,?,?,?,?,?)"#,
    );
    let forget_sql = handler.db().bind(DELETE_ACTIVE_STREAM);
    on_pool!(handler.db(), pool => {
        let mut tx = pool.begin().await?;
        if was_open {
            let closed = sqlx::query(sqlx::AssertSqlSafe(&*close_sql))
                .bind(Timestamp(now))
                .bind(seconds)
                .bind(position_ms)
                .bind(position_ms)
                .bind(&playback_id)
                .execute(&mut *tx)
                .await?;
            if closed.rows_affected() > 0 {
                sqlx::query(sqlx::AssertSqlSafe(&*telemetry_sql))
                    .bind(&telemetry_id)
                    .bind(server_id)
                    .bind(&playback_id)
                    .bind(event_type)
                    .bind(position_ms)
                    .bind(&metadata)
                    .bind(Timestamp(now))
                    .execute(&mut *tx)
                    .await?;
            }
        }
        sqlx::query(sqlx::AssertSqlSafe(&*forget_sql))
            .bind(server_id)
            .bind(&session_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    });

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
