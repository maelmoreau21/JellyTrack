//! Database maintenance: orphaned session cleanup, playback history
//! consolidation, telemetry retention, and expired record purging.
//!
//! Mirrors Go's `internal/cleanup/cleanup.go`.

use chrono::{DateTime, Duration, Utc};
use jellytrack_db::{Database, format_utc, parse_time};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::error::{StatsError, StatsResult};

const DEFAULT_HEARTBEAT_TIMEOUT_SEC: i64 = 600;
const DEFAULT_MERGE_WINDOW_MINUTES: i64 = 60;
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

struct GroupKey {
    server: String,
    user: String,
    media: String,
}

struct PlayItem {
    id: String,
    ended_at: Option<String>,
    duration: i64,
    pauses: i32,
    seeks: i32,
    rewatches: i32,
    speed_changes: i32,
    audio_changes: i32,
    sub_changes: i32,
    media_duration_ms: i64,
    parsed_start: DateTime<Utc>,
    parsed_end: Option<DateTime<Utc>>,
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

    // 1. Delete stale ActiveStream entries.
    let del_sql = db.bind(r#"DELETE FROM "ActiveStream" WHERE "lastPingAt" < ?"#);
    let deleted_streams =
        exec_with_timestamp(db, &del_sql, stale_threshold, "delete stale active streams").await?;

    // 2. Find open PlaybackHistory rows (endedAt IS NULL).
    let open_sql = r#"SELECT p."id", p."userId", p."mediaId", CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), COALESCE(m."durationMs", 0) FROM "PlaybackHistory" p JOIN "Media" m ON m."id" = p."mediaId" WHERE p."endedAt" IS NULL"#;
    let open_list = fetch_open_playbacks(db, open_sql).await?;

    let mut closed_sessions: u64 = 0;
    let max_age = Duration::hours(24);

    for item in open_list {
        let Ok(active_exists) =
            has_active_stream(db, item.user_id.as_deref(), &item.media_id).await
        else {
            continue;
        };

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
            if close_playback_row(db, &item.id, ended, capped_duration)
                .await
                .is_ok()
            {
                closed_sessions += 1;
            }
        }
    }

    Ok(OrphanedSessionsCleanup {
        deleted_streams,
        closed_sessions,
    })
}

/// Reports whether the sessions already merged cover the media (>= 90%): what
/// follows is then a new view, not the rest of an interrupted one.
fn watched_again(cluster: &[PlayItem]) -> bool {
    let Some(first) = cluster.first() else {
        return false;
    };
    let watched: i128 = cluster.iter().map(|item| i128::from(item.duration)).sum();
    let runtime = i128::from(first.media_duration_ms);
    runtime > 0 && watched * 1000 * 10 >= runtime * 9
}

/// Merges the fragments of one interrupted view (same user and media within the
/// merge window). Downloads always count as complete views, and a song played
/// several times in a row was heard several times: neither is ever merged.
pub async fn consolidate_playback_history(
    db: &Database,
    merge_window_minutes: i64,
) -> StatsResult<HistoryConsolidation> {
    let window_mins = if merge_window_minutes <= 0 {
        DEFAULT_MERGE_WINDOW_MINUTES
    } else {
        merge_window_minutes
    };
    let merge_window = Duration::minutes(window_mins);

    let candidates_sql = r#"SELECT p."serverId", p."userId", p."mediaId" FROM "PlaybackHistory" p JOIN "Media" m ON m."id" = p."mediaId" WHERE p."userId" IS NOT NULL AND p."eventSource" <> 'download' AND m."type" NOT IN ('Audio', 'Track', 'MusicAlbum') GROUP BY p."serverId", p."userId", p."mediaId" HAVING COUNT(p."id") > 1"#;
    let candidates = fetch_candidate_groups(db, candidates_sql).await?;

    let mut clusters_merged: u64 = 0;
    let mut sessions_pruned: u64 = 0;

    for group in candidates {
        let Ok(sessions) = fetch_group_sessions(db, &group).await else {
            continue;
        };
        if sessions.len() <= 1 {
            continue;
        }

        let mut current_cluster: Vec<PlayItem> = Vec::new();
        for session in sessions {
            if current_cluster.is_empty() {
                current_cluster.push(session);
                continue;
            }
            let Some(last) = current_cluster.last() else {
                current_cluster.push(session);
                continue;
            };
            let reference_time = last.parsed_end.unwrap_or(last.parsed_start);
            let diff = (session.parsed_start - reference_time).abs();

            if diff <= merge_window && !watched_again(&current_cluster) {
                current_cluster.push(session);
            } else {
                if current_cluster.len() > 1 && merge_cluster(db, &current_cluster).await {
                    clusters_merged += 1;
                    sessions_pruned += (current_cluster.len() - 1) as u64;
                }
                current_cluster = vec![session];
            }
        }
        if current_cluster.len() > 1 && merge_cluster(db, &current_cluster).await {
            clusters_merged += 1;
            sessions_pruned += (current_cluster.len() - 1) as u64;
        }
    }

    Ok(HistoryConsolidation {
        clusters_merged,
        sessions_pruned,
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
    let purges: [(&str, DateTime<Utc>, &'static str); 4] = [
        (
            r#"DELETE FROM "AccountLinkProof" WHERE "expiresAt" < ?"#,
            now,
            "purge expired account link proofs",
        ),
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
            let res = sqlx::query(sql)
                .bind(format_utc(ts))
                .execute(pool)
                .await
                .map_err(|e| StatsError::sql(context, e))?;
            Ok(res.rows_affected())
        }
        Database::Postgres(pool) => {
            let res = sqlx::query(sql)
                .bind(ts)
                .execute(pool)
                .await
                .map_err(|e| StatsError::sql(context, e))?;
            Ok(res.rows_affected())
        }
    }
}

async fn fetch_open_playbacks(db: &Database, sql: &str) -> StatsResult<Vec<OpenPlaybackItem>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = sqlx::query(sql)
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
            let rows = sqlx::query(sql)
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

async fn has_active_stream(
    db: &Database,
    user_id: Option<&str>,
    media_id: &str,
) -> StatsResult<bool> {
    let raw_sql = if user_id.is_some() {
        r#"SELECT EXISTS(SELECT 1 FROM "ActiveStream" WHERE "userId" = ? AND "mediaId" = ?)"#
    } else {
        r#"SELECT EXISTS(SELECT 1 FROM "ActiveStream" WHERE "mediaId" = ?)"#
    };
    let sql = db.bind(raw_sql);

    match db {
        Database::Sqlite(pool) => {
            let exists: bool = if let Some(uid) = user_id {
                sqlx::query_scalar(&sql)
                    .bind(uid)
                    .bind(media_id)
                    .fetch_one(pool)
                    .await
                    .map_err(|e| StatsError::sql("check active stream", e))?
            } else {
                sqlx::query_scalar(&sql)
                    .bind(media_id)
                    .fetch_one(pool)
                    .await
                    .map_err(|e| StatsError::sql("check active stream", e))?
            };
            Ok(exists)
        }
        Database::Postgres(pool) => {
            let exists: bool = if let Some(uid) = user_id {
                sqlx::query_scalar(&sql)
                    .bind(uid)
                    .bind(media_id)
                    .fetch_one(pool)
                    .await
                    .map_err(|e| StatsError::sql("check active stream", e))?
            } else {
                sqlx::query_scalar(&sql)
                    .bind(media_id)
                    .fetch_one(pool)
                    .await
                    .map_err(|e| StatsError::sql("check active stream", e))?
            };
            Ok(exists)
        }
    }
}

async fn close_playback_row(
    db: &Database,
    id: &str,
    ended: DateTime<Utc>,
    capped_duration: i64,
) -> StatsResult<()> {
    let sql = db.bind(
        r#"UPDATE "PlaybackHistory" SET "endedAt" = ?, "durationWatched" = ? WHERE "id" = ?"#,
    );
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(&sql)
                .bind(format_utc(ended))
                .bind(capped_duration)
                .bind(id)
                .execute(pool)
                .await
                .map_err(|e| StatsError::sql("close orphaned playback history", e))?;
        }
        Database::Postgres(pool) => {
            let dur_i32 = i32::try_from(capped_duration).unwrap_or(i32::MAX);
            sqlx::query(&sql)
                .bind(ended)
                .bind(dur_i32)
                .bind(id)
                .execute(pool)
                .await
                .map_err(|e| StatsError::sql("close orphaned playback history", e))?;
        }
    }
    Ok(())
}

async fn fetch_candidate_groups(db: &Database, sql: &str) -> StatsResult<Vec<GroupKey>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = sqlx::query(sql)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("find candidate history groups", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(GroupKey {
                        server: r.try_get(0).ok()?,
                        user: r.try_get(1).ok()?,
                        media: r.try_get(2).ok()?,
                    })
                })
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = sqlx::query(sql)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("find candidate history groups", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    Some(GroupKey {
                        server: r.try_get(0).ok()?,
                        user: r.try_get(1).ok()?,
                        media: r.try_get(2).ok()?,
                    })
                })
                .collect())
        }
    }
}

async fn fetch_group_sessions(db: &Database, group: &GroupKey) -> StatsResult<Vec<PlayItem>> {
    let sql = db.bind(
        r#"SELECT p."id", CAST(p."startedAt" AS TEXT), CAST(p."endedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), p."pauseCount", p."seekCount", p."rewatchCount", p."speedChangeCount", p."audioChanges", p."subtitleChanges", COALESCE(m."durationMs", 0) FROM "PlaybackHistory" p JOIN "Media" m ON m."id" = p."mediaId" WHERE p."serverId" = ? AND p."userId" = ? AND p."mediaId" = ? AND p."eventSource" <> 'download' ORDER BY p."startedAt" ASC"#,
    );

    let parse_row = |id: String,
                     started_at: String,
                     ended_at: Option<String>,
                     duration: i64,
                     pauses: i32,
                     seeks: i32,
                     rewatches: i32,
                     speed_changes: i32,
                     audio_changes: i32,
                     sub_changes: i32,
                     media_duration_ms: i64|
     -> Option<PlayItem> {
        let parsed_start = parse_time(&started_at).ok()?;
        let parsed_end = ended_at.as_deref().and_then(|s| parse_time(s).ok());
        Some(PlayItem {
            id,
            ended_at,
            duration,
            pauses,
            seeks,
            rewatches,
            speed_changes,
            audio_changes,
            sub_changes,
            media_duration_ms,
            parsed_start,
            parsed_end,
        })
    };

    match db {
        Database::Sqlite(pool) => {
            let rows = sqlx::query(&sql)
                .bind(&group.server)
                .bind(&group.user)
                .bind(&group.media)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query group sessions", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    parse_row(
                        r.try_get(0).ok()?,
                        r.try_get(1).ok()?,
                        r.try_get(2).ok()?,
                        r.try_get(3).ok()?,
                        r.try_get(4).ok()?,
                        r.try_get(5).ok()?,
                        r.try_get(6).ok()?,
                        r.try_get(7).ok()?,
                        r.try_get(8).ok()?,
                        r.try_get(9).ok()?,
                        r.try_get(10).ok()?,
                    )
                })
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = sqlx::query(&sql)
                .bind(&group.server)
                .bind(&group.user)
                .bind(&group.media)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query group sessions", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    parse_row(
                        r.try_get(0).ok()?,
                        r.try_get(1).ok()?,
                        r.try_get(2).ok()?,
                        r.try_get(3).ok()?,
                        r.try_get(4).ok()?,
                        r.try_get(5).ok()?,
                        r.try_get(6).ok()?,
                        r.try_get(7).ok()?,
                        r.try_get(8).ok()?,
                        r.try_get(9).ok()?,
                        r.try_get(10).ok()?,
                    )
                })
                .collect())
        }
    }
}

struct MergedClusterSummary {
    total_duration: i64,
    total_pauses: i32,
    total_seeks: i32,
    total_rewatches: i32,
    total_speed_changes: i32,
    total_audio_changes: i32,
    total_sub_changes: i32,
    final_ended: Option<DateTime<Utc>>,
}

struct MergeSql {
    tel: String,
    stream: String,
    delete_dup: String,
    update_leader: String,
}

fn summarize_cluster(
    leader: &PlayItem,
    duplicates: &[PlayItem],
    cluster: &[PlayItem],
) -> MergedClusterSummary {
    let mut total_duration: i64 = 0;
    let mut total_pauses: i32 = i32::try_from(duplicates.len()).unwrap_or(i32::MAX);
    let mut total_seeks: i32 = 0;
    let mut total_rewatches: i32 = 0;
    let mut total_speed_changes: i32 = 0;
    let mut total_audio_changes: i32 = 0;
    let mut total_sub_changes: i32 = 0;
    let mut has_open = false;
    let mut max_end: Option<DateTime<Utc>> = None;

    for s in cluster {
        total_duration = total_duration.saturating_add(s.duration);
        total_pauses = total_pauses.saturating_add(s.pauses);
        total_seeks = total_seeks.saturating_add(s.seeks);
        total_rewatches = total_rewatches.saturating_add(s.rewatches);
        total_speed_changes = total_speed_changes.saturating_add(s.speed_changes);
        total_audio_changes = total_audio_changes.saturating_add(s.audio_changes);
        total_sub_changes = total_sub_changes.saturating_add(s.sub_changes);
        if s.ended_at.is_none() {
            has_open = true;
        } else if let Some(end) = s.parsed_end
            && max_end.is_none_or(|cur| end > cur)
        {
            max_end = Some(end);
        }
    }

    if leader.media_duration_ms > 0 {
        let media_sec = leader.media_duration_ms / 1000;
        if total_duration > media_sec {
            total_duration = media_sec;
        }
    }

    MergedClusterSummary {
        total_duration,
        total_pauses,
        total_seeks,
        total_rewatches,
        total_speed_changes,
        total_audio_changes,
        total_sub_changes,
        final_ended: if has_open { None } else { max_end },
    }
}

async fn merge_cluster(db: &Database, cluster: &[PlayItem]) -> bool {
    let Some((leader, duplicates)) = cluster.split_first() else {
        return false;
    };
    let summary = summarize_cluster(leader, duplicates, cluster);
    let sql = MergeSql {
        tel: db.bind(r#"UPDATE "TelemetryEvent" SET "playbackId" = ? WHERE "playbackId" = ?"#),
        stream: db.bind(r#"UPDATE "ActiveStream" SET "playbackId" = ? WHERE "playbackId" = ?"#),
        delete_dup: db.bind(r#"DELETE FROM "PlaybackHistory" WHERE "id" = ?"#),
        update_leader: db.bind(
            r#"UPDATE "PlaybackHistory" SET "durationWatched" = ?, "endedAt" = ?, "pauseCount" = ?, "seekCount" = ?, "rewatchCount" = ?, "speedChangeCount" = ?, "audioChanges" = ?, "subtitleChanges" = ? WHERE "id" = ?"#,
        ),
    };

    match db {
        Database::Sqlite(pool) => {
            apply_merge_sqlite(pool, &sql, &leader.id, duplicates, &summary).await
        }
        Database::Postgres(pool) => {
            apply_merge_postgres(pool, &sql, &leader.id, duplicates, &summary).await
        }
    }
}

async fn apply_merge_sqlite(
    pool: &sqlx::SqlitePool,
    sql: &MergeSql,
    leader_id: &str,
    duplicates: &[PlayItem],
    summary: &MergedClusterSummary,
) -> bool {
    let Ok(mut tx) = pool.begin().await else {
        return false;
    };
    for dup in duplicates {
        if sqlx::query(&sql.tel)
            .bind(leader_id)
            .bind(&dup.id)
            .execute(&mut *tx)
            .await
            .is_err()
            || sqlx::query(&sql.stream)
                .bind(leader_id)
                .bind(&dup.id)
                .execute(&mut *tx)
                .await
                .is_err()
            || sqlx::query(&sql.delete_dup)
                .bind(&dup.id)
                .execute(&mut *tx)
                .await
                .is_err()
        {
            return false;
        }
    }
    if sqlx::query(&sql.update_leader)
        .bind(summary.total_duration)
        .bind(summary.final_ended.map(format_utc))
        .bind(summary.total_pauses)
        .bind(summary.total_seeks)
        .bind(summary.total_rewatches)
        .bind(summary.total_speed_changes)
        .bind(summary.total_audio_changes)
        .bind(summary.total_sub_changes)
        .bind(leader_id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return false;
    }
    tx.commit().await.is_ok()
}

async fn apply_merge_postgres(
    pool: &sqlx::PgPool,
    sql: &MergeSql,
    leader_id: &str,
    duplicates: &[PlayItem],
    summary: &MergedClusterSummary,
) -> bool {
    let Ok(mut tx) = pool.begin().await else {
        return false;
    };
    for dup in duplicates {
        if sqlx::query(&sql.tel)
            .bind(leader_id)
            .bind(&dup.id)
            .execute(&mut *tx)
            .await
            .is_err()
            || sqlx::query(&sql.stream)
                .bind(leader_id)
                .bind(&dup.id)
                .execute(&mut *tx)
                .await
                .is_err()
            || sqlx::query(&sql.delete_dup)
                .bind(&dup.id)
                .execute(&mut *tx)
                .await
                .is_err()
        {
            return false;
        }
    }
    let dur_i32 = i32::try_from(summary.total_duration).unwrap_or(i32::MAX);
    if sqlx::query(&sql.update_leader)
        .bind(dur_i32)
        .bind(summary.final_ended)
        .bind(summary.total_pauses)
        .bind(summary.total_seeks)
        .bind(summary.total_rewatches)
        .bind(summary.total_speed_changes)
        .bind(summary.total_audio_changes)
        .bind(summary.total_sub_changes)
        .bind(leader_id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return false;
    }
    tx.commit().await.is_ok()
}
