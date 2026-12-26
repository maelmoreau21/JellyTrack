//! Canonical UUID-merging user and media upserts for SQLite and PostgreSQL.

use chrono::Utc;
use jellytrack_core::identity::{compact_uuid, normalize_id};
use jellytrack_db::{Database, format_utc, list_json};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::catalogue::filters::{media_resolution, people_names};
use crate::error::{PluginError, PluginResult};
use crate::payload::{event_date, first_str, integer_value, nullable_string, string_array};

const INSERT_USER: &str = r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username","lastActive") VALUES (?,?,?,?,?)
    ON CONFLICT("jellyfinUserId","serverId") DO UPDATE SET
      "username"=excluded."username",
      "lastActive"=COALESCE(excluded."lastActive","User"."lastActive"),
      "updatedAt"=CURRENT_TIMESTAMP
    RETURNING "id""#;

const UPDATE_USER: &str = r#"UPDATE "User" SET "jellyfinUserId"=?,"username"=?,"lastActive"=COALESCE(?,"lastActive"),"updatedAt"=CURRENT_TIMESTAMP WHERE "id"=?"#;

const INSERT_MEDIA: &str = r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","collectionType","libraryName","genres","resolution","durationMs","size","directors","actors","studios","parentId","artist","dateAdded")
    VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
    ON CONFLICT("jellyfinMediaId","serverId") DO UPDATE SET
      "title"=excluded."title",
      "type"=excluded."type",
      "collectionType"=excluded."collectionType",
      "libraryName"=COALESCE(excluded."libraryName","Media"."libraryName"),
      "genres"=excluded."genres",
      "resolution"=COALESCE(excluded."resolution","Media"."resolution"),
      "durationMs"=COALESCE(excluded."durationMs","Media"."durationMs"),
      "size"=COALESCE(excluded."size","Media"."size"),
      "directors"=excluded."directors",
      "actors"=excluded."actors",
      "studios"=excluded."studios",
      "parentId"=COALESCE(excluded."parentId","Media"."parentId"),
      "artist"=excluded."artist",
      "dateAdded"=COALESCE(excluded."dateAdded","Media"."dateAdded"),
      "updatedAt"=CURRENT_TIMESTAMP
    RETURNING "id""#;

const UPDATE_MEDIA: &str = r#"UPDATE "Media"
    SET "jellyfinMediaId"=?,
        "title"=?,
        "type"=?,
        "collectionType"=?,
        "libraryName"=COALESCE(?,"libraryName"),
        "genres"=?,
        "resolution"=COALESCE(?,"resolution"),
        "durationMs"=COALESCE(?,"durationMs"),
        "size"=COALESCE(?,"size"),
        "directors"=?,
        "actors"=?,
        "studios"=?,
        "parentId"=COALESCE(?,"parentId"),
        "artist"=?,
        "dateAdded"=COALESCE(?,"dateAdded"),
        "updatedAt"=CURRENT_TIMESTAMP
    WHERE "id"=?"#;

const REPARENT_MEDIA: &str =
    r#"UPDATE "Media" SET "parentId"=? WHERE "serverId"=? AND "parentId"=?"#;

/// Moves the playbacks of duplicate `$table` rows onto `$kept`, then deletes the
/// duplicates. A macro because both drivers need it inside their own transaction type.
macro_rules! merge_duplicates {
    ($db:expr, $tx:expr, $table:literal, $reference:literal, $kept:expr, $duplicates:expr) => {
        for (duplicate, _) in $duplicates {
            for child in ["PlaybackHistory", "ActiveStream"] {
                let sql = $db.bind(format!(
                    r#"UPDATE "{child}" SET "{reference}"=? WHERE "{reference}"=?"#,
                    reference = $reference
                ));
                sqlx::query(sqlx::AssertSqlSafe(&*sql))
                    .bind($kept)
                    .bind(duplicate)
                    .execute(&mut *$tx)
                    .await?;
            }
            let sql = $db.bind(concat!(r#"DELETE FROM ""#, $table, r#"" WHERE "id"=?"#));
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(duplicate)
                .execute(&mut *$tx)
                .await?;
        }
    };
}

/// Returns the SQL expression and the value whose equality finds `key` in `column`
/// whatever its UUID spelling.
///
/// A single equality lets both databases seek in the expression index; an `OR`
/// over the possible spellings scanned every row of the server.
pub(crate) fn remote_id_lookup(column: &str, key: &str) -> (String, String) {
    match compact_uuid(key) {
        Some(compact) => (format!(r#"LOWER(REPLACE("{column}",'-',''))"#), compact),
        None => (format!(r#""{column}""#), key.to_owned()),
    }
}

fn find_by_remote_id_sql(table: &str, column: &str, expression: &str) -> String {
    format!(
        r#"SELECT "id","{column}" FROM "{table}" WHERE "serverId"=? AND {expression}=? ORDER BY CASE WHEN "{column}"=? THEN 0 ELSE 1 END,"createdAt""#
    )
}

/// Lists `(id, stored remote id)` of the rows describing `key`, its exact spelling first.
async fn find_by_remote_id(
    db: &Database,
    table: &str,
    column: &str,
    server_id: &str,
    key: &str,
) -> PluginResult<Vec<(String, String)>> {
    let (expression, value) = remote_id_lookup(column, key);
    let sql = db.bind(find_by_remote_id_sql(table, column, &expression));
    let found = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .bind(&value)
                .bind(key)
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .bind(&value)
                .bind(key)
                .fetch_all(pool)
                .await?
        }
    };
    Ok(found)
}

/// Upserts a Jellyfin user, canonically merging compact and dashed UUID duplicates.
pub async fn upsert_user(
    db: &Database,
    server_id: &str,
    raw_key: &str,
    raw_name: &str,
    bump_last_active: bool,
) -> PluginResult<String> {
    let key = normalize_id(raw_key);
    if key.is_empty() {
        return Err(PluginError::InvalidPayload(
            "empty Jellyfin user id".to_owned(),
        ));
    }
    let trimmed_name = raw_name.trim();
    let name = if trimmed_name.is_empty() || trimmed_name == "Unknown" {
        key.as_str()
    } else {
        trimmed_name
    };
    let last_active = bump_last_active.then(Utc::now);
    let found = find_by_remote_id(db, "User", "jellyfinUserId", server_id, &key).await?;

    // Both drivers run the same statements; only the timestamp encoding differs.
    macro_rules! upsert {
        ($pool:expr, $last_active:expr) => {{
            let Some((user_id, _)) = found.first() else {
                let sql = db.bind(INSERT_USER);
                return Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                    .bind(Uuid::new_v4().to_string())
                    .bind(server_id)
                    .bind(&key)
                    .bind(name)
                    .bind($last_active)
                    .fetch_one($pool)
                    .await?);
            };
            let mut tx = $pool.begin().await?;
            let sql = db.bind(UPDATE_USER);
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(&key)
                .bind(name)
                .bind($last_active)
                .bind(user_id)
                .execute(&mut *tx)
                .await?;
            merge_duplicates!(db, tx, "User", "userId", user_id, found.iter().skip(1));
            tx.commit().await?;
            Ok(user_id.clone())
        }};
    }
    match db {
        Database::Sqlite(pool) => upsert!(pool, last_active.map(format_utc)),
        Database::Postgres(pool) => upsert!(pool, last_active),
    }
}

/// Upserts a Jellyfin media item, preserving known metadata (`libraryName`, `parentId`,
/// `resolution`, `durationMs`, `size`, `dateAdded`) when sparse events omit them and
/// merging compact/dashed UUID duplicates transactionally.
///
/// Returns `(media_db_id, duration_ms, size)`.
pub async fn upsert_media(
    db: &Database,
    server_id: &str,
    payload: &Map<String, Value>,
    raw_key: &str,
    title: &str,
    media_type: &str,
    collection: &str,
) -> PluginResult<(String, i64, i64)> {
    let key = normalize_id(raw_key);
    if key.is_empty() {
        return Err(PluginError::InvalidPayload(
            "empty Jellyfin media id".to_owned(),
        ));
    }

    let mut duration = integer_value(payload, &["durationMs", "DurationMs"]);
    if duration <= 0 {
        let ticks = integer_value(payload, &["runTimeTicks", "RunTimeTicks"]);
        if ticks > 0 {
            duration = ticks / 10_000;
        }
    }
    let size = integer_value(payload, &["size", "Size"]);
    let genres = string_array(payload, &["genres", "Genres"]);
    let directors = people_names(payload, "Director");
    let actors = people_names(payload, "Actor");
    let studios = string_array(payload, &["studios", "Studios"]);
    let library = nullable_string(first_str(payload, &["libraryName", "LibraryName"]));
    let resolution = nullable_string(&media_resolution(payload));
    let parent = nullable_string(&normalize_id(first_str(payload, &["parentId", "ParentId"])));
    let artist = nullable_string(first_str(
        payload,
        &["artist", "Artist", "albumArtist", "AlbumArtist"],
    ));
    let date_added = event_date(payload);
    let found = find_by_remote_id(db, "Media", "jellyfinMediaId", server_id, &key).await?;

    // Both drivers bind the same columns; `$list` and `$date` encode the two types
    // that PostgreSQL stores natively and SQLite stores as text.
    macro_rules! bind_columns {
        ($query:expr, $list:expr, $date:expr) => {
            $query
                .bind(&key)
                .bind(title)
                .bind(media_type)
                .bind(nullable_string(collection))
                .bind(library)
                .bind($list(&genres)?)
                .bind(resolution)
                .bind((duration > 0).then_some(duration))
                .bind((size > 0).then_some(size))
                .bind($list(&directors)?)
                .bind($list(&actors)?)
                .bind($list(&studios)?)
                .bind(parent)
                .bind(artist)
                .bind($date)
        };
    }
    macro_rules! upsert {
        ($pool:expr, $list:expr, $date:expr) => {{
            let Some((media_id, _)) = found.first() else {
                let sql = db.bind(INSERT_MEDIA);
                let insert = sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                    .bind(Uuid::new_v4().to_string())
                    .bind(server_id);
                let media_id = bind_columns!(insert, $list, $date).fetch_one($pool).await?;
                return Ok((media_id, duration, size));
            };
            let mut tx = $pool.begin().await?;
            let sql = db.bind(UPDATE_MEDIA);
            bind_columns!(sqlx::query(sqlx::AssertSqlSafe(&*sql)), $list, $date)
                .bind(media_id)
                .execute(&mut *tx)
                .await?;
            for (_, stored_key) in found.iter().filter(|(_, stored)| *stored != key) {
                let sql = db.bind(REPARENT_MEDIA);
                sqlx::query(sqlx::AssertSqlSafe(&*sql))
                    .bind(&key)
                    .bind(server_id)
                    .bind(stored_key)
                    .execute(&mut *tx)
                    .await?;
            }
            merge_duplicates!(db, tx, "Media", "mediaId", media_id, found.iter().skip(1));
            tx.commit().await?;
            Ok((media_id.clone(), duration, size))
        }};
    }
    match db {
        Database::Sqlite(pool) => {
            upsert!(
                pool,
                |list: &[String]| list_json(list),
                date_added.map(format_utc)
            )
        }
        Database::Postgres(pool) => {
            upsert!(
                pool,
                |list: &[String]| PluginResult::Ok(list.to_vec()),
                date_added
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use jellytrack_db::TestDatabase;

    use super::*;

    #[tokio::test]
    async fn media_lookup_seeks_instead_of_scanning_the_server() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        for key in ["aabbccdd-eeff-0011-2233-445566778899", "opaque-id"] {
            let (expression, value) = remote_id_lookup("jellyfinMediaId", key);
            let sql = find_by_remote_id_sql("Media", "jellyfinMediaId", &expression);
            let plan: Vec<(i64, i64, i64, String)> =
                sqlx::query_as(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                    .bind("server")
                    .bind(value)
                    .bind(key)
                    .fetch_all(test_db.as_sqlite().unwrap())
                    .await
                    .unwrap();
            let search = &plan[0].3;
            assert_eq!(search.matches("=?").count(), 2, "{key}: {search}");
        }
    }
}
