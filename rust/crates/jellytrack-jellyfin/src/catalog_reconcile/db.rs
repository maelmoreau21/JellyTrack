//! SQLite and PostgreSQL transactional replacement-ID reconciliation queries.

use std::collections::{HashMap, HashSet};

use jellytrack_core::identity::compact_uuid;

use crate::error::{JellyfinError, JellyfinResult};
use crate::identity::catalog_key;

use super::ReplacementCandidate;

pub(super) async fn reconcile_replacements_sqlite(
    pool: &sqlx::SqlitePool,
    server_id: &str,
    existing: &HashSet<String>,
    match_counts: &HashMap<String, usize>,
    candidates: &[ReplacementCandidate],
) -> JellyfinResult<()> {
    let mut tx = pool.begin().await?;
    for cand in candidates {
        let target_key = catalog_key(&cand.new_remote_id);
        if match_counts.get(&target_key).copied().unwrap_or(0) != 1 {
            continue;
        }
        let active: i64 =
            sqlx::query_scalar(r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "mediaId"=?"#)
                .bind(&cand.id)
                .fetch_one(&mut *tx)
                .await?;
        if active > 0 {
            continue;
        }

        if existing.contains(&target_key) {
            let target =
                resolve_existing_media_id_sqlite(&mut tx, server_id, &cand.new_remote_id).await?;
            let target_active: i64 =
                sqlx::query_scalar(r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "mediaId"=?"#)
                    .bind(&target)
                    .fetch_one(&mut *tx)
                    .await?;
            if target_active > 0 {
                continue;
            }
            let cross_server: i64 = sqlx::query_scalar(
                r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "mediaId" IN (?,?) AND "serverId"<>?"#,
            )
            .bind(&target)
            .bind(&cand.id)
            .bind(server_id)
            .fetch_one(&mut *tx)
            .await?;
            if cross_server > 0 {
                continue;
            }
            sqlx::query(
                r#"UPDATE "PlaybackHistory" SET "mediaId"=? WHERE "mediaId"=? AND "serverId"=?"#,
            )
            .bind(&cand.id)
            .bind(&target)
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(r#"UPDATE "Media" SET "parentId"=? WHERE "parentId"=? AND "serverId"=?"#)
                .bind(&cand.id)
                .bind(&target)
                .bind(server_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                r#"DELETE FROM "Media" WHERE "id"=? AND "serverId"=? AND NOT EXISTS(SELECT 1 FROM "PlaybackHistory" WHERE "mediaId"=?) AND NOT EXISTS(SELECT 1 FROM "ActiveStream" WHERE "mediaId"=?)"#,
            )
            .bind(&target)
            .bind(server_id)
            .bind(&target)
            .bind(&target)
            .execute(&mut *tx)
            .await?;
        }

        let updated = sqlx::query(
            r#"UPDATE "Media" SET "jellyfinMediaId"=? WHERE "id"=? AND "serverId"=? AND "jellyfinMediaId"=?"#,
        )
        .bind(&cand.new_remote_id)
        .bind(&cand.id)
        .bind(server_id)
        .bind(&cand.old_remote_id)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(JellyfinError::Sync(
                "media changed during replacement reconciliation; retry full synchronization"
                    .to_owned(),
            ));
        }

        sqlx::query(r#"UPDATE "Media" SET "parentId"=? WHERE "serverId"=? AND "parentId"=?"#)
            .bind(&cand.new_remote_id)
            .bind(server_id)
            .bind(&cand.old_remote_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn resolve_existing_media_id_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    server_id: &str,
    remote_id: &str,
) -> JellyfinResult<String> {
    if let Some(found) = sqlx::query_scalar::<_, String>(
        r#"SELECT "id" FROM "Media" WHERE "serverId"=? AND "jellyfinMediaId"=?"#,
    )
    .bind(server_id)
    .bind(remote_id)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(found);
    }
    let Some(compact) = compact_uuid(remote_id.trim()) else {
        return Err(JellyfinError::Sqlx(sqlx::Error::RowNotFound));
    };
    let found = sqlx::query_scalar::<_, String>(
        r#"SELECT "id" FROM "Media" WHERE "serverId"=? AND LOWER(REPLACE("jellyfinMediaId",'-',''))=?"#,
    )
    .bind(server_id)
    .bind(&compact)
    .fetch_one(&mut **tx)
    .await?;
    Ok(found)
}

pub(super) async fn reconcile_replacements_postgres(
    pool: &sqlx::PgPool,
    server_id: &str,
    existing: &HashSet<String>,
    match_counts: &HashMap<String, usize>,
    candidates: &[ReplacementCandidate],
) -> JellyfinResult<()> {
    let mut tx = pool.begin().await?;
    for cand in candidates {
        let target_key = catalog_key(&cand.new_remote_id);
        if match_counts.get(&target_key).copied().unwrap_or(0) != 1 {
            continue;
        }
        let active: i64 =
            sqlx::query_scalar(r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "mediaId"=$1"#)
                .bind(&cand.id)
                .fetch_one(&mut *tx)
                .await?;
        if active > 0 {
            continue;
        }

        if existing.contains(&target_key) {
            let target =
                resolve_existing_media_id_postgres(&mut tx, server_id, &cand.new_remote_id).await?;
            // Lock both rows in deterministic order to avoid deadlocks under concurrent syncs.
            let _ = sqlx::query(
                r#"SELECT "id" FROM "Media" WHERE "id" IN ($1,$2) ORDER BY "id" FOR UPDATE"#,
            )
            .bind(&cand.id)
            .bind(&target)
            .fetch_all(&mut *tx)
            .await?;

            let target_active: i64 =
                sqlx::query_scalar(r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "mediaId"=$1"#)
                    .bind(&target)
                    .fetch_one(&mut *tx)
                    .await?;
            if target_active > 0 {
                continue;
            }
            let cross_server: i64 = sqlx::query_scalar(
                r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "mediaId" IN ($1,$2) AND "serverId"<>$3"#,
            )
            .bind(&target)
            .bind(&cand.id)
            .bind(server_id)
            .fetch_one(&mut *tx)
            .await?;
            if cross_server > 0 {
                continue;
            }
            sqlx::query(
                r#"UPDATE "PlaybackHistory" SET "mediaId"=$1 WHERE "mediaId"=$2 AND "serverId"=$3"#,
            )
            .bind(&cand.id)
            .bind(&target)
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                r#"UPDATE "Media" SET "parentId"=$1 WHERE "parentId"=$2 AND "serverId"=$3"#,
            )
            .bind(&cand.id)
            .bind(&target)
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                r#"DELETE FROM "Media" WHERE "id"=$1 AND "serverId"=$2 AND NOT EXISTS(SELECT 1 FROM "PlaybackHistory" WHERE "mediaId"=$3) AND NOT EXISTS(SELECT 1 FROM "ActiveStream" WHERE "mediaId"=$4)"#,
            )
            .bind(&target)
            .bind(server_id)
            .bind(&target)
            .bind(&target)
            .execute(&mut *tx)
            .await?;
        }

        let updated = sqlx::query(
            r#"UPDATE "Media" SET "jellyfinMediaId"=$1 WHERE "id"=$2 AND "serverId"=$3 AND "jellyfinMediaId"=$4"#,
        )
        .bind(&cand.new_remote_id)
        .bind(&cand.id)
        .bind(server_id)
        .bind(&cand.old_remote_id)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(JellyfinError::Sync(
                "media changed during replacement reconciliation; retry full synchronization"
                    .to_owned(),
            ));
        }

        sqlx::query(r#"UPDATE "Media" SET "parentId"=$1 WHERE "serverId"=$2 AND "parentId"=$3"#)
            .bind(&cand.new_remote_id)
            .bind(server_id)
            .bind(&cand.old_remote_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn resolve_existing_media_id_postgres(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    server_id: &str,
    remote_id: &str,
) -> JellyfinResult<String> {
    if let Some(found) = sqlx::query_scalar::<_, String>(
        r#"SELECT "id" FROM "Media" WHERE "serverId"=$1 AND "jellyfinMediaId"=$2"#,
    )
    .bind(server_id)
    .bind(remote_id)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(found);
    }
    let Some(compact) = compact_uuid(remote_id.trim()) else {
        return Err(JellyfinError::Sqlx(sqlx::Error::RowNotFound));
    };
    let found = sqlx::query_scalar::<_, String>(
        r#"SELECT "id" FROM "Media" WHERE "serverId"=$1 AND LOWER(REPLACE("jellyfinMediaId",'-',''))=$2"#,
    )
    .bind(server_id)
    .bind(&compact)
    .fetch_one(&mut **tx)
    .await?;
    Ok(found)
}
