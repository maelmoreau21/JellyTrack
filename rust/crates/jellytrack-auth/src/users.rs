//! User directory helpers, duplicate detection, transactional account merging,
//! and unambiguous user deletion.
//!
//! Mirrors Go's `internal/users/users.go` with full SQLite and PostgreSQL parity.

use std::collections::HashMap;

use chrono::Utc;
use jellytrack_db::{Database, format_utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::audit::log_audit;
use crate::error::UserError;

/// Individual user entry inside a [`DuplicateGroup`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateUser {
    /// Internal JellyTrack user ID.
    pub id: String,
    /// Owning JellyTrack server ID.
    pub server_id: String,
    /// Owning server display name.
    pub server_name: String,
    /// Jellyfin user ID on that server.
    pub jellyfin_user_id: String,
    /// Display username.
    pub username: String,
    /// Whether the user record is active.
    pub is_active: bool,
}

/// Same-name duplicate user candidates within a single server.
///
/// Independent accounts sharing a username on different servers are never grouped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroup {
    /// Duplicated username.
    pub username: String,
    /// Number of candidate accounts in this group.
    pub count: usize,
    /// Candidate accounts on the same server.
    pub users: Vec<DuplicateUser>,
}

/// Summary of a user record returned by listing and lookup helpers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserSummary {
    /// Internal JellyTrack user ID.
    pub id: String,
    /// Owning JellyTrack server ID.
    pub server_id: String,
    /// Owning server display name.
    pub server_name: String,
    /// External Jellyfin user ID.
    pub jellyfin_user_id: String,
    /// Display username.
    pub username: String,
    /// Whether the user record is active.
    pub is_active: bool,
    /// Optional last activity timestamp (RFC 3339 string).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active: Option<String>,
}

/// Summary returned by [`merge_users`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeResult {
    /// Deleted source user ID.
    pub source_user_id: String,
    /// Surviving target user ID.
    pub target_user_id: String,
    /// Number of `"PlaybackHistory"` rows reassigned.
    pub sessions_moved: u64,
    /// Number of `"ActiveStream"` rows reassigned.
    pub streams_moved: u64,
    /// Number of `"DailyStats"` rows merged or reassigned.
    pub daily_stats_updated: usize,
}

type UserSummaryRow = (String, String, String, String, String, bool, Option<String>);
type DailyStatTuple = (String, String, String, String, i64, i64, i64, i64, i64);

/// Lists JellyTrack users, optionally filtered by server and active status.
pub async fn list_users(
    db: &Database,
    server_id: Option<&str>,
    active_only: bool,
) -> Result<Vec<UserSummary>, UserError> {
    let mut sql = String::from(
        r#"SELECT u."id", u."serverId", COALESCE(s."name", ''), u."jellyfinUserId", u."username", u."isActive", CAST(u."lastActive" AS TEXT)
 FROM "User" u
 LEFT JOIN "Server" s ON s."id" = u."serverId"
 WHERE 1=1"#,
    );
    if server_id.is_some() {
        sql.push_str(r#" AND u."serverId" = ?"#);
    }
    if active_only {
        sql.push_str(r#" AND u."isActive" = TRUE"#);
    }
    sql.push_str(r#" ORDER BY u."username", u."serverId", u."id""#);
    let bound = db.bind(&sql);

    let rows: Vec<UserSummaryRow> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&bound);
            if let Some(sid) = server_id {
                q = q.bind(sid);
            }
            q.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&bound);
            if let Some(sid) = server_id {
                q = q.bind(sid);
            }
            q.fetch_all(pool).await?
        }
    };

    Ok(rows
        .into_iter()
        .map(
            |(id, server_id, server_name, jellyfin_user_id, username, is_active, last_active)| {
                UserSummary {
                    id,
                    server_id,
                    server_name,
                    jellyfin_user_id,
                    username,
                    is_active,
                    last_active,
                }
            },
        )
        .collect())
}

/// Looks up a single user by internal JellyTrack `"User"."id"`.
pub async fn find_user_by_id(
    db: &Database,
    user_id: &str,
) -> Result<Option<UserSummary>, UserError> {
    let sql = db.bind(
        r#"SELECT u."id", u."serverId", COALESCE(s."name", ''), u."jellyfinUserId", u."username", u."isActive", CAST(u."lastActive" AS TEXT)
 FROM "User" u
 LEFT JOIN "Server" s ON s."id" = u."serverId"
 WHERE u."id" = ?"#,
    );

    let row: Option<UserSummaryRow> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(&sql)
                .bind(user_id)
                .fetch_optional(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(&sql)
                .bind(user_id)
                .fetch_optional(pool)
                .await?
        }
    };

    Ok(row.map(
        |(id, server_id, server_name, jellyfin_user_id, username, is_active, last_active)| {
            UserSummary {
                id,
                server_id,
                server_name,
                jellyfin_user_id,
                username,
                is_active,
                last_active,
            }
        },
    ))
}

/// Detects duplicate same-username accounts within the same server.
///
/// Mirrors Go's `users.DetectDuplicates`.
pub async fn detect_duplicates(db: &Database) -> Result<Vec<DuplicateGroup>, UserError> {
    let query = r#"
		SELECT u."id", u."serverId", u."jellyfinUserId", u."username", u."isActive", s."name" AS "serverName"
		FROM "User" u
		JOIN "Server" s ON s."id" = u."serverId"
		WHERE EXISTS (SELECT 1 FROM "User" duplicate WHERE duplicate."serverId"=u."serverId" AND duplicate."username"=u."username" AND duplicate."id"<>u."id")
		ORDER BY u."username", u."serverId", u."createdAt", u."id"
	"#;

    let rows: Vec<(String, String, String, String, bool, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(query).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(query).fetch_all(pool).await?,
    };

    let mut result: Vec<DuplicateGroup> = Vec::new();
    let mut positions: HashMap<(String, String), usize> = HashMap::new();

    for (id, server_id, jellyfin_user_id, username, is_active, server_name) in rows {
        let key = (server_id.clone(), username.clone());
        let pos = if let Some(&existing) = positions.get(&key) {
            existing
        } else {
            let idx = result.len();
            positions.insert(key, idx);
            result.push(DuplicateGroup {
                username: username.clone(),
                count: 0,
                users: Vec::new(),
            });
            idx
        };

        let group = &mut result[pos];
        group.count += 1;
        group.users.push(DuplicateUser {
            id,
            server_id,
            server_name,
            jellyfin_user_id,
            username,
            is_active,
        });
    }

    Ok(result)
}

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
            let mut tx = pool.begin().await?;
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

#[allow(clippy::too_many_lines)]
async fn merge_users_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    db: &Database,
    source_user_id: &str,
    target_user_id: &str,
    now: chrono::DateTime<Utc>,
) -> Result<(String, String, u64, u64, usize), UserError> {
    let lookup_sql = db.bind(r#"SELECT "username", "serverId" FROM "User" WHERE "id"=?"#);
    let (src_name, src_server): (String, String) = sqlx::query_as(&lookup_sql)
        .bind(source_user_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| UserError::SourceNotFound(source_user_id.to_owned()))?;
    let (tgt_name, tgt_server): (String, String) = sqlx::query_as(&lookup_sql)
        .bind(target_user_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| UserError::TargetNotFound(target_user_id.to_owned()))?;

    if src_server != tgt_server {
        return Err(UserError::CrossServerMerge);
    }

    let hist_sql = db.bind(r#"UPDATE "PlaybackHistory" SET "userId"=? WHERE "userId"=?"#);
    let sessions_moved = sqlx::query(&hist_sql)
        .bind(target_user_id)
        .bind(source_user_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();

    let stream_sql = db.bind(r#"UPDATE "ActiveStream" SET "userId"=? WHERE "userId"=?"#);
    let streams_moved = sqlx::query(&stream_sql)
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
    let raw_stats: Vec<DailyStatTuple> = sqlx::query_as(&daily_sql)
        .bind(source_user_id)
        .fetch_all(&mut **tx)
        .await?;

    let src_stats: Vec<DailyStatRow> = raw_stats
        .into_iter()
        .map(
            |(
                id,
                date,
                library_name,
                media_type,
                plays,
                duration,
                direct_plays,
                transcodes,
                unique_media,
            )| DailyStatRow {
                id,
                date,
                library_name,
                media_type,
                plays,
                duration,
                direct_plays,
                transcodes,
                unique_media,
            },
        )
        .collect();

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
    let now_str = format_utc(now);

    let mut daily_stats_updated = 0;
    for stat in src_stats {
        let existing: Option<(String, i64, i64, i64, i64, i64)> = sqlx::query_as(&find_sql)
            .bind(&stat.date)
            .bind(target_user_id)
            .bind(&stat.library_name)
            .bind(&stat.media_type)
            .fetch_optional(&mut **tx)
            .await?;

        if let Some((existing_id, e_plays, e_dur, e_dp, e_tc, e_uniq)) = existing {
            let max_uniq = e_uniq.max(stat.unique_media);
            sqlx::query(&update_sql)
                .bind(e_plays + stat.plays)
                .bind(e_dur + stat.duration)
                .bind(e_dp + stat.direct_plays)
                .bind(e_tc + stat.transcodes)
                .bind(max_uniq)
                .bind(&now_str)
                .bind(&existing_id)
                .execute(&mut **tx)
                .await?;
            sqlx::query(&delete_daily_sql)
                .bind(&stat.id)
                .execute(&mut **tx)
                .await?;
        } else {
            sqlx::query(&reassign_daily_sql)
                .bind(target_user_id)
                .bind(&stat.id)
                .execute(&mut **tx)
                .await?;
        }
        daily_stats_updated += 1;
    }

    let delete_user_sql = db.bind(r#"DELETE FROM "User" WHERE "id"=?"#);
    sqlx::query(&delete_user_sql)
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

#[allow(clippy::too_many_lines)]
async fn merge_users_postgres(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    db: &Database,
    source_user_id: &str,
    target_user_id: &str,
    now: chrono::DateTime<Utc>,
) -> Result<(String, String, u64, u64, usize), UserError> {
    let lookup_sql = db.bind(r#"SELECT "username", "serverId" FROM "User" WHERE "id"=?"#);
    let (src_name, src_server): (String, String) = sqlx::query_as(&lookup_sql)
        .bind(source_user_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| UserError::SourceNotFound(source_user_id.to_owned()))?;
    let (tgt_name, tgt_server): (String, String) = sqlx::query_as(&lookup_sql)
        .bind(target_user_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| UserError::TargetNotFound(target_user_id.to_owned()))?;

    if src_server != tgt_server {
        return Err(UserError::CrossServerMerge);
    }

    let hist_sql = db.bind(r#"UPDATE "PlaybackHistory" SET "userId"=? WHERE "userId"=?"#);
    let sessions_moved = sqlx::query(&hist_sql)
        .bind(target_user_id)
        .bind(source_user_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();

    let stream_sql = db.bind(r#"UPDATE "ActiveStream" SET "userId"=? WHERE "userId"=?"#);
    let streams_moved = sqlx::query(&stream_sql)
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
    let raw_stats: Vec<DailyStatTuple> = sqlx::query_as(&daily_sql)
        .bind(source_user_id)
        .fetch_all(&mut **tx)
        .await?;

    let src_stats: Vec<DailyStatRow> = raw_stats
        .into_iter()
        .map(
            |(
                id,
                date,
                library_name,
                media_type,
                plays,
                duration,
                direct_plays,
                transcodes,
                unique_media,
            )| DailyStatRow {
                id,
                date,
                library_name,
                media_type,
                plays,
                duration,
                direct_plays,
                transcodes,
                unique_media,
            },
        )
        .collect();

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

    let mut daily_stats_updated = 0;
    for stat in src_stats {
        let existing: Option<(String, i64, i64, i64, i64, i64)> = sqlx::query_as(&find_sql)
            .bind(&stat.date)
            .bind(target_user_id)
            .bind(&stat.library_name)
            .bind(&stat.media_type)
            .fetch_optional(&mut **tx)
            .await?;

        if let Some((existing_id, e_plays, e_dur, e_dp, e_tc, e_uniq)) = existing {
            let max_uniq = e_uniq.max(stat.unique_media);
            sqlx::query(&update_sql)
                .bind(e_plays + stat.plays)
                .bind(e_dur + stat.duration)
                .bind(e_dp + stat.direct_plays)
                .bind(e_tc + stat.transcodes)
                .bind(max_uniq)
                .bind(now)
                .bind(&existing_id)
                .execute(&mut **tx)
                .await?;
            sqlx::query(&delete_daily_sql)
                .bind(&stat.id)
                .execute(&mut **tx)
                .await?;
        } else {
            sqlx::query(&reassign_daily_sql)
                .bind(target_user_id)
                .bind(&stat.id)
                .execute(&mut **tx)
                .await?;
        }
        daily_stats_updated += 1;
    }

    let delete_user_sql = db.bind(r#"DELETE FROM "User" WHERE "id"=?"#);
    sqlx::query(&delete_user_sql)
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

/// Removes one user account and its cascaded history.
///
/// Accepts either internal `"User"."id"` (exact match takes precedence) or an
/// unambiguous `"User"."jellyfinUserId"`. If the Jellyfin user ID exists on
/// multiple servers, returns [`UserError::Ambiguous`].
///
/// Mirrors Go's `users.DeleteUser`.
pub async fn delete_user(db: &Database, user_id: &str) -> Result<(), UserError> {
    let find_sql = db.bind(r#"SELECT "id" FROM "User" WHERE "id"=? OR "jellyfinUserId"=?"#);
    let rows: Vec<String> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(&find_sql)
                .bind(user_id)
                .bind(user_id)
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(&find_sql)
                .bind(user_id)
                .bind(user_id)
                .fetch_all(pool)
                .await?
        }
    };

    let target = if rows.iter().any(|id| id == user_id) {
        user_id.to_owned()
    } else {
        match rows.len() {
            0 => return Err(UserError::NotFound),
            1 => rows.into_iter().next().ok_or(UserError::NotFound)?,
            _ => return Err(UserError::Ambiguous),
        }
    };

    let delete_sql = db.bind(r#"DELETE FROM "User" WHERE "id"=?"#);
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(&delete_sql).bind(&target).execute(pool).await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(&delete_sql).bind(&target).execute(pool).await?;
        }
    }

    Ok(())
}
