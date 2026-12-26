//! Transactional same-server user merging (`PlaybackHistory`, `ActiveStream`, `DailyStats`).

use chrono::{DateTime, Utc};
use jellytrack_db::{Database, format_utc, log_audit};
use serde_json::json;

use crate::error::UserError;
use crate::users::MergeResult;

type DailyStatTuple = (String, String, String, String, i64, i64, i64, i64, i64);

#[derive(Debug)]
struct DailyStatRow {
    id: String,
    date: String,
    library_name: String,
    media_type: String,
    plays: i64,
    duration: i64,
    direct_plays: i64,
    transcodes: i64,
    unique_media: i64,
}

impl From<DailyStatTuple> for DailyStatRow {
    fn from(
        (
            id,
            date,
            library_name,
            media_type,
            plays,
            duration,
            direct_plays,
            transcodes,
            unique_media,
        ): DailyStatTuple,
    ) -> Self {
        Self {
            id,
            date,
            library_name,
            media_type,
            plays,
            duration,
            direct_plays,
            transcodes,
            unique_media,
        }
    }
}

/// Atomically merges `source_user_id` into `target_user_id` within the same server:
/// 1. Reassigns `"PlaybackHistory"` rows.
/// 2. Reassigns `"ActiveStream"` rows.
/// 3. Merges `"DailyStats"` rows safely without unique-key collision.
/// 4. Deletes the source user.
/// 5. Records an `"admin.users.merge"` entry in `"AdminAuditLog"`.
///
/// Mirrors Go's `users.MergeUsers`.
pub async fn merge_users(
    db: &Database,
    source_user_id: &str,
    target_user_id: &str,
    actor_username: Option<&str>,
    actor_user_id: Option<&str>,
) -> Result<MergeResult, UserError> {
    if source_user_id == target_user_id {
        return Err(UserError::SelfMerge);
    }

    let now = Utc::now();
    let (src_name, tgt_name, sessions_moved, streams_moved, daily_stats_updated) = match db {
        Database::Sqlite(pool) => {
            // The write lock is taken up front: upgrading a read transaction fails at
            // once, without the busy timeout, when another writer commits in between.
            let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
            let out = merge_users_sqlite(&mut tx, db, source_user_id, target_user_id, now).await?;
            tx.commit().await?;
            out
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await?;
            let out =
                merge_users_postgres(&mut tx, db, source_user_id, target_user_id, now).await?;
            tx.commit().await?;
            out
        }
    };

    let details = json!({
        "sourceUserId": source_user_id,
        "sourceUsername": src_name,
        "targetUserId": target_user_id,
        "targetUsername": tgt_name,
        "sessionsMoved": sessions_moved,
        "streamsMoved": streams_moved,
        "dailyStatsUpdated": daily_stats_updated,
    });
    let _ = log_audit(
        db,
        "admin.users.merge",
        actor_user_id,
        actor_username,
        Some(target_user_id),
        None,
        Some(&details),
    )
    .await;

    Ok(MergeResult {
        source_user_id: source_user_id.to_owned(),
        target_user_id: target_user_id.to_owned(),
        sessions_moved,
        streams_moved,
        daily_stats_updated,
    })
}

async fn merge_users_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    db: &Database,
    source_user_id: &str,
    target_user_id: &str,
    now: DateTime<Utc>,
) -> Result<(String, String, u64, u64, usize), UserError> {
    let lookup_sql = db.bind(r#"SELECT "username", "serverId" FROM "User" WHERE "id"=?"#);
    let (src_name, src_server): (String, String) =
        sqlx::query_as(sqlx::AssertSqlSafe(&*lookup_sql))
            .bind(source_user_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| UserError::SourceNotFound(source_user_id.to_owned()))?;
    let (tgt_name, tgt_server): (String, String) =
        sqlx::query_as(sqlx::AssertSqlSafe(&*lookup_sql))
            .bind(target_user_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| UserError::TargetNotFound(target_user_id.to_owned()))?;

    if src_server != tgt_server {
        return Err(UserError::CrossServerMerge);
    }

    let hist_sql = db.bind(r#"UPDATE "PlaybackHistory" SET "userId"=? WHERE "userId"=?"#);
    let sessions_moved = sqlx::query(sqlx::AssertSqlSafe(&*hist_sql))
        .bind(target_user_id)
        .bind(source_user_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();

    let stream_sql = db.bind(r#"UPDATE "ActiveStream" SET "userId"=? WHERE "userId"=?"#);
    let streams_moved = sqlx::query(sqlx::AssertSqlSafe(&*stream_sql))
        .bind(target_user_id)
        .bind(source_user_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();

    let daily_sql = db.bind(
        r#"SELECT "id", CAST("date" AS TEXT), COALESCE("libraryName", ''), COALESCE("mediaType", ''), "totalPlays", "totalDuration", "directPlays", "transcodes", "uniqueMedia"
 FROM "DailyStats"
 WHERE "userId"=?"#,
    );
    let raw_stats: Vec<DailyStatTuple> = sqlx::query_as(sqlx::AssertSqlSafe(&*daily_sql))
        .bind(source_user_id)
        .fetch_all(&mut **tx)
        .await?;
    let src_stats: Vec<DailyStatRow> = raw_stats.into_iter().map(DailyStatRow::from).collect();

    let daily_stats_updated =
        merge_daily_stats_sqlite(tx, db, target_user_id, &src_stats, &format_utc(now)).await?;

    let delete_user_sql = db.bind(r#"DELETE FROM "User" WHERE "id"=?"#);
    sqlx::query(sqlx::AssertSqlSafe(&*delete_user_sql))
        .bind(source_user_id)
        .execute(&mut **tx)
        .await?;

    Ok((
        src_name,
        tgt_name,
        sessions_moved,
        streams_moved,
        daily_stats_updated,
    ))
}

async fn merge_daily_stats_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    db: &Database,
    target_user_id: &str,
    src_stats: &[DailyStatRow],
    now_str: &str,
) -> Result<usize, UserError> {
    let find_sql = db.bind(
        r#"SELECT "id", "totalPlays", "totalDuration", "directPlays", "transcodes", "uniqueMedia"
 FROM "DailyStats"
 WHERE CAST("date" AS TEXT)=? AND "userId"=? AND COALESCE("libraryName", '')=? AND COALESCE("mediaType", '')=?"#,
    );
    let update_sql = db.bind(
        r#"UPDATE "DailyStats"
 SET "totalPlays"=?, "totalDuration"=?, "directPlays"=?, "transcodes"=?, "uniqueMedia"=?, "updatedAt"=?
 WHERE "id"=?"#,
    );
    let delete_daily_sql = db.bind(r#"DELETE FROM "DailyStats" WHERE "id"=?"#);
    let reassign_daily_sql = db.bind(r#"UPDATE "DailyStats" SET "userId"=? WHERE "id"=?"#);

    let mut updated = 0;
    for stat in src_stats {
        let existing: Option<(String, i64, i64, i64, i64, i64)> =
            sqlx::query_as(sqlx::AssertSqlSafe(&*find_sql))
                .bind(&stat.date)
                .bind(target_user_id)
                .bind(&stat.library_name)
                .bind(&stat.media_type)
                .fetch_optional(&mut **tx)
                .await?;

        if let Some((existing_id, e_plays, e_dur, e_dp, e_tc, e_uniq)) = existing {
            sqlx::query(sqlx::AssertSqlSafe(&*update_sql))
                .bind(e_plays + stat.plays)
                .bind(e_dur + stat.duration)
                .bind(e_dp + stat.direct_plays)
                .bind(e_tc + stat.transcodes)
                .bind(e_uniq.max(stat.unique_media))
                .bind(now_str)
                .bind(&existing_id)
                .execute(&mut **tx)
                .await?;
            sqlx::query(sqlx::AssertSqlSafe(&*delete_daily_sql))
                .bind(&stat.id)
                .execute(&mut **tx)
                .await?;
        } else {
            sqlx::query(sqlx::AssertSqlSafe(&*reassign_daily_sql))
                .bind(target_user_id)
                .bind(&stat.id)
                .execute(&mut **tx)
                .await?;
        }
        updated += 1;
    }
    Ok(updated)
}

async fn merge_users_postgres(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    db: &Database,
    source_user_id: &str,
    target_user_id: &str,
    now: DateTime<Utc>,
) -> Result<(String, String, u64, u64, usize), UserError> {
    let lookup_sql = db.bind(r#"SELECT "username", "serverId" FROM "User" WHERE "id"=?"#);
    let (src_name, src_server): (String, String) =
        sqlx::query_as(sqlx::AssertSqlSafe(&*lookup_sql))
            .bind(source_user_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| UserError::SourceNotFound(source_user_id.to_owned()))?;
    let (tgt_name, tgt_server): (String, String) =
        sqlx::query_as(sqlx::AssertSqlSafe(&*lookup_sql))
            .bind(target_user_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| UserError::TargetNotFound(target_user_id.to_owned()))?;

    if src_server != tgt_server {
        return Err(UserError::CrossServerMerge);
    }

    let hist_sql = db.bind(r#"UPDATE "PlaybackHistory" SET "userId"=? WHERE "userId"=?"#);
    let sessions_moved = sqlx::query(sqlx::AssertSqlSafe(&*hist_sql))
        .bind(target_user_id)
        .bind(source_user_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();

    let stream_sql = db.bind(r#"UPDATE "ActiveStream" SET "userId"=? WHERE "userId"=?"#);
    let streams_moved = sqlx::query(sqlx::AssertSqlSafe(&*stream_sql))
        .bind(target_user_id)
        .bind(source_user_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();

    let daily_sql = db.bind(
        r#"SELECT "id", CAST("date" AS TEXT), COALESCE("libraryName", ''), COALESCE("mediaType", ''), CAST("totalPlays" AS BIGINT), CAST("totalDuration" AS BIGINT), CAST("directPlays" AS BIGINT), CAST("transcodes" AS BIGINT), CAST("uniqueMedia" AS BIGINT)
 FROM "DailyStats"
 WHERE "userId"=?"#,
    );
    let raw_stats: Vec<DailyStatTuple> = sqlx::query_as(sqlx::AssertSqlSafe(&*daily_sql))
        .bind(source_user_id)
        .fetch_all(&mut **tx)
        .await?;
    let src_stats: Vec<DailyStatRow> = raw_stats.into_iter().map(DailyStatRow::from).collect();

    let daily_stats_updated =
        merge_daily_stats_postgres(tx, db, target_user_id, &src_stats, now).await?;

    let delete_user_sql = db.bind(r#"DELETE FROM "User" WHERE "id"=?"#);
    sqlx::query(sqlx::AssertSqlSafe(&*delete_user_sql))
        .bind(source_user_id)
        .execute(&mut **tx)
        .await?;

    Ok((
        src_name,
        tgt_name,
        sessions_moved,
        streams_moved,
        daily_stats_updated,
    ))
}

async fn merge_daily_stats_postgres(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    db: &Database,
    target_user_id: &str,
    src_stats: &[DailyStatRow],
    now: DateTime<Utc>,
) -> Result<usize, UserError> {
    let find_sql = db.bind(
        r#"SELECT "id", CAST("totalPlays" AS BIGINT), CAST("totalDuration" AS BIGINT), CAST("directPlays" AS BIGINT), CAST("transcodes" AS BIGINT), CAST("uniqueMedia" AS BIGINT)
 FROM "DailyStats"
 WHERE CAST("date" AS TEXT)=? AND "userId"=? AND COALESCE("libraryName", '')=? AND COALESCE("mediaType", '')=?"#,
    );
    let update_sql = db.bind(
        r#"UPDATE "DailyStats"
 SET "totalPlays"=CAST(? AS INTEGER), "totalDuration"=CAST(? AS INTEGER), "directPlays"=CAST(? AS INTEGER), "transcodes"=CAST(? AS INTEGER), "uniqueMedia"=CAST(? AS INTEGER), "updatedAt"=?
 WHERE "id"=?"#,
    );
    let delete_daily_sql = db.bind(r#"DELETE FROM "DailyStats" WHERE "id"=?"#);
    let reassign_daily_sql = db.bind(r#"UPDATE "DailyStats" SET "userId"=? WHERE "id"=?"#);

    let mut updated = 0;
    for stat in src_stats {
        let existing: Option<(String, i64, i64, i64, i64, i64)> =
            sqlx::query_as(sqlx::AssertSqlSafe(&*find_sql))
                .bind(&stat.date)
                .bind(target_user_id)
                .bind(&stat.library_name)
                .bind(&stat.media_type)
                .fetch_optional(&mut **tx)
                .await?;

        if let Some((existing_id, e_plays, e_dur, e_dp, e_tc, e_uniq)) = existing {
            sqlx::query(sqlx::AssertSqlSafe(&*update_sql))
                .bind(e_plays + stat.plays)
                .bind(e_dur + stat.duration)
                .bind(e_dp + stat.direct_plays)
                .bind(e_tc + stat.transcodes)
                .bind(e_uniq.max(stat.unique_media))
                .bind(now)
                .bind(&existing_id)
                .execute(&mut **tx)
                .await?;
            sqlx::query(sqlx::AssertSqlSafe(&*delete_daily_sql))
                .bind(&stat.id)
                .execute(&mut **tx)
                .await?;
        } else {
            sqlx::query(sqlx::AssertSqlSafe(&*reassign_daily_sql))
                .bind(target_user_id)
                .bind(&stat.id)
                .execute(&mut **tx)
                .await?;
        }
        updated += 1;
    }
    Ok(updated)
}
