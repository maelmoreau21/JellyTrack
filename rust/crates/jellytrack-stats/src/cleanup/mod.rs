//! Database maintenance: orphaned session cleanup, playback history
//! consolidation, telemetry retention, and expired record purging.
//!
//! Mirrors Go's `internal/cleanup/cleanup.go`.

mod consolidate;

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use jellytrack_db::{Database, format_utc, parse_time};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::error::{StatsError, StatsResult};
use crate::parity::date_comparison_clause;

pub use consolidate::consolidate_playback_history;

const DEFAULT_HEARTBEAT_TIMEOUT_SEC: i64 = 600;
const DEFAULT_TELEMETRY_RETENTION_DAYS: i64 = 90;
const AUDIT_RETENTION_DAYS: i64 = 365;
const HEALTH_RETENTION_DAYS: i64 = 90;

/// Result counts returned by [`cleanup_orphaned_sessions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrphanedSessionsCleanup {
    /// Stale `ActiveStream` rows deleted.
    pub deleted_streams: u64,
    /// Open `PlaybackHistory` rows closed.
    pub closed_sessions: u64,
}

/// Result counts returned by [`consolidate_playback_history`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryConsolidation {
    /// Number of fragmented playback clusters merged.
    pub clusters_merged: u64,
    /// Number of duplicate `PlaybackHistory` rows pruned.
    pub sessions_pruned: u64,
}

struct OpenPlaybackItem {
    id: String,
    user_id: Option<String>,
    media_id: String,
    started_at: String,
    duration: i64,
    media_duration_ms: i64,
}

struct ActiveStreamIndex {
    by_user_media: HashSet<(String, String)>,
    by_media: HashSet<String>,
}

impl ActiveStreamIndex {
    fn contains(&self, user_id: Option<&str>, media_id: &str) -> bool {
        match user_id {
            Some(uid) => self
                .by_user_media
                .contains(&(uid.to_owned(), media_id.to_owned())),
            None => self.by_media.contains(media_id),
        }
    }
}

/// Closes open playback histories that have no active stream or exceed 24 hours,
/// and deletes ghost `ActiveStream` entries with stale `lastPingAt`.
pub async fn cleanup_orphaned_sessions(
    db: &Database,
    heartbeat_timeout_sec: i64,
) -> StatsResult<OrphanedSessionsCleanup> {
    let timeout = if heartbeat_timeout_sec <= 0 {
        DEFAULT_HEARTBEAT_TIMEOUT_SEC
    } else {
        heartbeat_timeout_sec
    };
    let now = Utc::now();
    let stale_threshold = now - Duration::seconds(timeout);

    // 1. Delete stale ActiveStream entries first so the active index reflects live streams only.
    // Pings written by CURRENT_TIMESTAMP use a space where the bound uses `T`, so
    // comparing them as text would delete every stream pinged the same day.
    let del_sql = db.bind(format!(
        r#"DELETE FROM "ActiveStream" WHERE {}"#,
        date_comparison_clause(db.driver(), r#""lastPingAt""#, "<")
    ));
    let deleted_streams =
        exec_with_timestamp(db, &del_sql, stale_threshold, "delete stale active streams").await?;

    // 2. Open playbacks first, then live streams: a playback starting in between
    // then has its stream in the index and is not closed by mistake.
    let open_sql = r#"SELECT p."id", p."userId", p."mediaId", CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), COALESCE(m."durationMs", 0) FROM "PlaybackHistory" p JOIN "Media" m ON m."id" = p."mediaId" WHERE p."endedAt" IS NULL"#;
    let open_list = fetch_open_playbacks(db, open_sql).await?;
    let active_index = fetch_active_stream_index(db).await?;

    let mut closed_sessions: u64 = 0;
    let max_age = Duration::hours(24);

    for item in open_list {
        let active_exists = active_index.contains(item.user_id.as_deref(), &item.media_id);
        let parsed_start = parse_time(&item.started_at).ok();
        let age = parsed_start.map_or(Duration::MAX, |s| now - s);

        if !active_exists || age > max_age {
            let ended = match parsed_start {
                Some(started) if age > max_age => started + max_age,
                _ => now,
            };
            let mut capped_duration = item.duration;
            if item.media_duration_ms > 0 {
                let media_duration_sec = item.media_duration_ms / 1000;
                if capped_duration > media_duration_sec {
                    capped_duration = media_duration_sec;
                }
            }
            closed_sessions += close_playback_row(db, &item.id, ended, capped_duration)
                .await
                .unwrap_or(0);
        }
    }

    Ok(OrphanedSessionsCleanup {
        deleted_streams,
        closed_sessions,
    })
}

/// Removes `TelemetryEvent` rows older than `retention_days` (default `90`).
pub async fn telemetry_retention(db: &Database, retention_days: i64) -> StatsResult<u64> {
    let days = if retention_days <= 0 {
        DEFAULT_TELEMETRY_RETENTION_DAYS
    } else {
        retention_days
    };
    let cutoff = Utc::now() - Duration::days(days);
    let sql = db.bind(r#"DELETE FROM "TelemetryEvent" WHERE "createdAt" < ?"#);
    exec_with_timestamp(db, &sql, cutoff, "telemetry retention cleanup").await
}

/// Removes sessions and link proofs past their expiry, plus audit and health
/// records past their retention windows (365 days and 90 days respectively).
pub async fn purge_expired(db: &Database) -> StatsResult<u64> {
    let now = Utc::now();
    // This table stores its expiry as text, which PostgreSQL refuses to compare
    // with a timestamp.
    let purge_proofs = match db {
        Database::Sqlite(_) => r#"DELETE FROM "AccountLinkProof" WHERE "expiresAt" < ?"#,
        Database::Postgres(_) => {
            r#"DELETE FROM "AccountLinkProof" WHERE CAST("expiresAt" AS TIMESTAMPTZ) < ?"#
        }
    };
    let purges: [(&str, DateTime<Utc>, &'static str); 4] = [
        (purge_proofs, now, "purge expired account link proofs"),
        (
            r#"DELETE FROM "AuthSession" WHERE "expiresAt" < ?"#,
            now,
            "purge expired auth sessions",
        ),
        (
            r#"DELETE FROM "AdminAuditLog" WHERE "createdAt" < ?"#,
            now - Duration::days(AUDIT_RETENTION_DAYS),
            "purge expired admin audit logs",
        ),
        (
            r#"DELETE FROM "SystemHealthEvent" WHERE "createdAt" < ?"#,
            now - Duration::days(HEALTH_RETENTION_DAYS),
            "purge expired system health events",
        ),
    ];

    let mut total: u64 = 0;
    for (raw_sql, before, ctx_label) in purges {
        let sql = db.bind(raw_sql);
        total += exec_with_timestamp(db, &sql, before, ctx_label).await?;
    }
    Ok(total)
}

async fn exec_with_timestamp(
    db: &Database,
    sql: &str,
    ts: DateTime<Utc>,
    context: &'static str,
) -> StatsResult<u64> {
    match db {
        Database::Sqlite(pool) => {
            let res = sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(format_utc(ts))
                .execute(pool)
                .await
                .map_err(|e| StatsError::sql(context, e))?;
            Ok(res.rows_affected())
        }
        Database::Postgres(pool) => {
            let res = sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(ts)
                .execute(pool)
                .await
                .map_err(|e| StatsError::sql(context, e))?;
            Ok(res.rows_affected())
        }
    }
}

async fn fetch_active_stream_index(db: &Database) -> StatsResult<ActiveStreamIndex> {
    let sql = r#"SELECT "userId", "mediaId" FROM "ActiveStream""#;
    let rows: Vec<(Option<String>, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql)
            .fetch_all(pool)
            .await
            .map_err(|e| StatsError::sql("query active streams", e))?,
        Database::Postgres(pool) => sqlx::query_as(sql)
            .fetch_all(pool)
            .await
            .map_err(|e| StatsError::sql("query active streams", e))?,
    };

    let mut by_user_media = HashSet::with_capacity(rows.len());
    let mut by_media = HashSet::with_capacity(rows.len());
    for (uid, mid) in rows {
        if let Some(u) = uid {
            by_user_media.insert((u, mid.clone()));
        }
        by_media.insert(mid);
    }
    Ok(ActiveStreamIndex {
        by_user_media,
        by_media,
    })
}

async fn fetch_open_playbacks(db: &Database, sql: &str) -> StatsResult<Vec<OpenPlaybackItem>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query open playback history", e))?;
            rows.into_iter()
                .map(|r| {
                    Ok(OpenPlaybackItem {
                        id: r
                            .try_get(0)
                            .map_err(|e| StatsError::sql("scan open playback id", e))?,
                        user_id: r
                            .try_get(1)
                            .map_err(|e| StatsError::sql("scan open playback userId", e))?,
                        media_id: r
                            .try_get(2)
                            .map_err(|e| StatsError::sql("scan open playback mediaId", e))?,
                        started_at: r
                            .try_get(3)
                            .map_err(|e| StatsError::sql("scan open playback startedAt", e))?,
                        duration: r
                            .try_get(4)
                            .map_err(|e| StatsError::sql("scan open playback duration", e))?,
                        media_duration_ms: r
                            .try_get(5)
                            .map_err(|e| StatsError::sql("scan open playback mediaDuration", e))?,
                    })
                })
                .collect()
        }
        Database::Postgres(pool) => {
            let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query open playback history", e))?;
            rows.into_iter()
                .map(|r| {
                    Ok(OpenPlaybackItem {
                        id: r
                            .try_get(0)
                            .map_err(|e| StatsError::sql("scan open playback id", e))?,
                        user_id: r
                            .try_get(1)
                            .map_err(|e| StatsError::sql("scan open playback userId", e))?,
                        media_id: r
                            .try_get(2)
                            .map_err(|e| StatsError::sql("scan open playback mediaId", e))?,
                        started_at: r
                            .try_get(3)
                            .map_err(|e| StatsError::sql("scan open playback startedAt", e))?,
                        duration: r
                            .try_get(4)
                            .map_err(|e| StatsError::sql("scan open playback duration", e))?,
                        media_duration_ms: r
                            .try_get(5)
                            .map_err(|e| StatsError::sql("scan open playback mediaDuration", e))?,
                    })
                })
                .collect()
        }
    }
}

/// Closes one playback and returns the number of rows changed: `0` when a stop
/// event closed it first, so its real end is kept.
async fn close_playback_row(
    db: &Database,
    id: &str,
    ended: DateTime<Utc>,
    capped_duration: i64,
) -> StatsResult<u64> {
    let sql = db.bind(
        r#"UPDATE "PlaybackHistory" SET "endedAt" = ?, "durationWatched" = ? WHERE "id" = ? AND "endedAt" IS NULL"#,
    );
    let changed = match db {
        Database::Sqlite(pool) => sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(format_utc(ended))
            .bind(capped_duration)
            .bind(id)
            .execute(pool)
            .await
            .map(|done| done.rows_affected()),
        Database::Postgres(pool) => {
            let dur_i32 = i32::try_from(capped_duration).unwrap_or(i32::MAX);
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(ended)
                .bind(dur_i32)
                .bind(id)
                .execute(pool)
                .await
                .map(|done| done.rows_affected())
        }
    };
    changed.map_err(|e| StatsError::sql("close orphaned playback history", e))
}
