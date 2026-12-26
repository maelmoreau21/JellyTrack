//! Server identity verification guards and `Server` row upsert during sync.

use jellytrack_core::identity::same_jellyfin_id;
use jellytrack_db::{Database, bind_query, record_server_connection};
use sqlx::Row as _;

use crate::error::{JellyfinError, JellyfinResult};
use crate::identity::is_legacy_server_alias;

use super::{SyncTarget, stable_id};

pub(super) async fn verify_and_upsert_server(
    db: &Database,
    target: &SyncTarget,
    info_id: &str,
    info_server_name: &str,
    probe_latency_ms: i64,
) -> JellyfinResult<String> {
    let trimmed_url = target.base_url.trim().trim_end_matches('/');
    let retain_alias = check_legacy_alias_guard(db, target, trimmed_url, info_id).await?;

    if !retain_alias {
        check_identity_change_guard(db, target, info_id).await?;
    }

    let jellyfin_id = if !retain_alias
        && !info_id.is_empty()
        && !same_jellyfin_id(&target.jellyfin_id, info_id)
    {
        info_id.to_owned()
    } else {
        target.jellyfin_id.clone()
    };
    if jellyfin_id.is_empty() {
        return Err(JellyfinError::Sync(
            "Jellyfin server did not return an identifier".to_owned(),
        ));
    }

    let name = if info_server_name.is_empty() {
        target.name.clone()
    } else {
        info_server_name.to_owned()
    };
    let initial_server_id = if target.server_id.is_empty() {
        stable_id("srv", &jellyfin_id)
    } else {
        target.server_id.clone()
    };

    let resolved_server_id = upsert_server_row(
        db,
        &initial_server_id,
        &jellyfin_id,
        &name,
        trimmed_url,
        &target.api_key,
    )
    .await?;

    record_server_connection(db, &resolved_server_id, true, Some(probe_latency_ms)).await?;
    Ok(resolved_server_id)
}

async fn check_legacy_alias_guard(
    db: &Database,
    target: &SyncTarget,
    trimmed_url: &str,
    info_id: &str,
) -> JellyfinResult<bool> {
    if target.server_id.is_empty()
        || !is_legacy_server_alias(&target.jellyfin_id)
        || info_id.is_empty()
        || same_jellyfin_id(&target.jellyfin_id, info_id)
    {
        return Ok(false);
    }

    let driver = db.driver();
    let verify_sql = bind_query(
        r#"SELECT "jellyfinServerId","url" FROM "Server" WHERE "id"=?"#,
        driver,
    );
    let (stored_id, stored_url): (String, String) = match db {
        Database::Sqlite(pool) => {
            let row = sqlx::query(sqlx::AssertSqlSafe(&*verify_sql))
                .bind(&target.server_id)
                .fetch_one(pool)
                .await?;
            (row.get(0), row.get(1))
        }
        Database::Postgres(pool) => {
            let row = sqlx::query(sqlx::AssertSqlSafe(&*verify_sql))
                .bind(&target.server_id)
                .fetch_one(pool)
                .await?;
            (row.get(0), row.get(1))
        }
    };
    if stored_id != target.jellyfin_id || stored_url.trim_end_matches('/') != trimmed_url {
        return Err(JellyfinError::Sync(
            "legacy server alias must be verified at its configured URL".to_owned(),
        ));
    }

    let others_sql = bind_query(
        r#"SELECT "jellyfinServerId" FROM "Server" WHERE "id"<>?"#,
        driver,
    );
    let other_ids: Vec<String> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*others_sql))
                .bind(&target.server_id)
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*others_sql))
                .bind(&target.server_id)
                .fetch_all(pool)
                .await?
        }
    };
    if other_ids.iter().any(|id| same_jellyfin_id(id, info_id)) {
        return Err(JellyfinError::Sync(
            "Jellyfin identity is already configured on another server; refusing to merge legacy alias"
                .to_owned(),
        ));
    }
    Ok(true)
}

async fn check_identity_change_guard(
    db: &Database,
    target: &SyncTarget,
    info_id: &str,
) -> JellyfinResult<()> {
    if target.server_id.is_empty()
        || target.jellyfin_id.is_empty()
        || info_id.is_empty()
        || same_jellyfin_id(&target.jellyfin_id, info_id)
    {
        return Ok(());
    }

    let children_sql = bind_query(
        r#"SELECT (SELECT COUNT(*) FROM "User" WHERE "serverId"=?)+(SELECT COUNT(*) FROM "Media" WHERE "serverId"=?)+(SELECT COUNT(*) FROM "PlaybackHistory" WHERE "serverId"=?)"#,
        db.driver(),
    );
    let children: i64 = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*children_sql))
                .bind(&target.server_id)
                .bind(&target.server_id)
                .bind(&target.server_id)
                .fetch_one(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*children_sql))
                .bind(&target.server_id)
                .bind(&target.server_id)
                .bind(&target.server_id)
                .fetch_one(pool)
                .await?
        }
    };
    if children > 0 {
        return Err(JellyfinError::Sync(format!(
            "configured server {} changed its Jellyfin identity (stored={:?}, received={:?}); refusing to mix existing data",
            target.server_id, target.jellyfin_id, info_id
        )));
    }
    Ok(())
}

async fn upsert_server_row(
    db: &Database,
    initial_server_id: &str,
    jellyfin_id: &str,
    name: &str,
    trimmed_url: &str,
    api_key: &str,
) -> JellyfinResult<String> {
    let driver = db.driver();
    let update_sql = bind_query(
        r#"UPDATE "Server" SET "jellyfinServerId"=?,"name"=?,"url"=?,"jellyfinApiKey"=?,"isActive"=TRUE,"updatedAt"=CURRENT_TIMESTAMP WHERE "id"=?"#,
        driver,
    );
    let insert_sql = bind_query(
        r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url","jellyfinApiKey","isActive") VALUES (?,?,?,?,?,TRUE) ON CONFLICT("jellyfinServerId") DO UPDATE SET "name"=excluded."name","url"=excluded."url","jellyfinApiKey"=excluded."jellyfinApiKey","isActive"=TRUE,"updatedAt"=CURRENT_TIMESTAMP"#,
        driver,
    );
    let select_id_sql = bind_query(
        r#"SELECT "id" FROM "Server" WHERE "jellyfinServerId"=?"#,
        driver,
    );

    let resolved: String = match db {
        Database::Sqlite(pool) => {
            let changed = sqlx::query(sqlx::AssertSqlSafe(&*update_sql))
                .bind(jellyfin_id)
                .bind(name)
                .bind(trimmed_url)
                .bind(api_key)
                .bind(initial_server_id)
                .execute(pool)
                .await?
                .rows_affected();
            if changed == 0 {
                sqlx::query(sqlx::AssertSqlSafe(&*insert_sql))
                    .bind(initial_server_id)
                    .bind(jellyfin_id)
                    .bind(name)
                    .bind(trimmed_url)
                    .bind(api_key)
                    .execute(pool)
                    .await?;
            }
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*select_id_sql))
                .bind(jellyfin_id)
                .fetch_one(pool)
                .await?
        }
        Database::Postgres(pool) => {
            let changed = sqlx::query(sqlx::AssertSqlSafe(&*update_sql))
                .bind(jellyfin_id)
                .bind(name)
                .bind(trimmed_url)
                .bind(api_key)
                .bind(initial_server_id)
                .execute(pool)
                .await?
                .rows_affected();
            if changed == 0 {
                sqlx::query(sqlx::AssertSqlSafe(&*insert_sql))
                    .bind(initial_server_id)
                    .bind(jellyfin_id)
                    .bind(name)
                    .bind(trimmed_url)
                    .bind(api_key)
                    .execute(pool)
                    .await?;
            }
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*select_id_sql))
                .bind(jellyfin_id)
                .fetch_one(pool)
                .await?
        }
    };
    Ok(resolved)
}
