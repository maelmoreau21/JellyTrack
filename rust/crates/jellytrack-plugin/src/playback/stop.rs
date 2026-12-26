//! `PlaybackStop` and `SessionEnded` event handlers.

use chrono::Utc;
use jellytrack_db::{Database, format_utc, parse_time};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::active_stream::delete_active_stream;
use super::to_pg_i32;
use crate::error::PluginResult;
use crate::events::PluginHandler;
use crate::payload::{
    first_str, first_string, integer_value, json_text, nullable_string, object_value,
};

type EndStreamRow = (
    Option<String>,
    String,
    Option<i64>,
    Option<String>,
    Option<i64>,
    Option<String>,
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

    let row: Option<EndStreamRow> = match handler.db() {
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

    match handler.db() {
        Database::Sqlite(pool) => {
            let now_str = format_utc(now);
            let mut tx = pool.begin().await?;
            if was_open {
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
            }
            sqlx::query(r#"DELETE FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?"#)
                .bind(server_id)
                .bind(&session_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await?;
            if was_open {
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
            }
            sqlx::query(r#"DELETE FROM "ActiveStream" WHERE "serverId"=$1 AND "sessionId"=$2"#)
                .bind(server_id)
                .bind(&session_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
    }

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
