//! Session playback creation and merge-window reopening.

use chrono::Utc;
use jellytrack_db::{Database, format_utc, parse_time};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::PluginResult;
use crate::payload::{first_str, integer_value, normalized_ip};
use crate::settings::EventSettings;

/// Internal identifiers of what is being played, and by whom.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PlaybackTarget<'a> {
    pub server: &'a str,
    pub user: &'a str,
    pub media: &'a str,
}

/// Reuses the active playback row for `(server_id, session_id)` if the user and
/// media still match, closes the previous row on media switch, or resumes a
/// recently closed row within `mergeWindowSeconds` when position > 0 and client
/// identity matches.
#[allow(clippy::too_many_lines)]
pub(crate) async fn open_session_playback(
    db: &Database,
    settings: &EventSettings,
    target: PlaybackTarget<'_>,
    session_id: &str,
    payload: &Map<String, Value>,
    session: &Map<String, Value>,
) -> PluginResult<String> {
    let PlaybackTarget {
        server: server_id,
        user: user_id,
        media: media_id,
    } = target;
    let active: Option<(String, String, String)> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(
                r#"SELECT COALESCE(a."playbackId",''),a."userId",a."mediaId" FROM "ActiveStream" a WHERE a."serverId"=? AND a."sessionId"=?"#,
            )
            .bind(server_id)
            .bind(session_id)
            .fetch_optional(pool)
            .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(
                r#"SELECT COALESCE(a."playbackId",''),a."userId",a."mediaId" FROM "ActiveStream" a WHERE a."serverId"=$1 AND a."sessionId"=$2"#,
            )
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

    let client = first_str(session, &["clientName", "ClientName"]);
    let device = first_str(session, &["deviceName", "DeviceName"]);
    let ip = normalized_ip(first_str(session, &["ipAddress", "IpAddress"]));
    let mut position = integer_value(payload, &["positionTicks", "PositionTicks"]);
    if position == 0 {
        position = integer_value(session, &["positionTicks", "PositionTicks"]);
    }

    let window = settings.merge_window_seconds;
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
                .bind(client)
                .bind(device)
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
                .bind(client)
                .bind(device)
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
                    match db {
                        Database::Sqlite(pool) => {
                            sqlx::query(
                                r#"UPDATE "PlaybackHistory" SET "endedAt"=NULL WHERE "id"=?"#,
                            )
                            .bind(&candidate)
                            .execute(pool)
                            .await?;
                        }
                        Database::Postgres(pool) => {
                            sqlx::query(
                                r#"UPDATE "PlaybackHistory" SET "endedAt"=NULL WHERE "id"=$1"#,
                            )
                            .bind(&candidate)
                            .execute(pool)
                            .await?;
                        }
                    }
                    return Ok(candidate);
                }
            }
        }
    }

    create_playback(db, target).await
}

async fn create_playback(db: &Database, target: PlaybackTarget<'_>) -> PluginResult<String> {
    let created = Uuid::new_v4().to_string();
    let now = Utc::now();
    // Date filters compare the SQLite column as text: the default, CURRENT_TIMESTAMP,
    // uses a format that sorts differently from their RFC 3339 bounds.
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(
                r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","startedAt") VALUES (?,?,?,?,?,?)"#,
            )
            .bind(&created)
            .bind(target.server)
            .bind(target.user)
            .bind(target.media)
            .bind("Unknown")
            .bind(format_utc(now))
            .execute(pool)
            .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(
                r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","startedAt") VALUES ($1,$2,$3,$4,$5,$6)"#,
            )
            .bind(&created)
            .bind(target.server)
            .bind(target.user)
            .bind(target.media)
            .bind("Unknown")
            .bind(now)
            .execute(pool)
            .await?;
        }
    }
    Ok(created)
}
