//! Server, user, media, and library snapshot ingestion from Jellyfin plugin events.
//!
//! Mirrors Go's `internal/plugin/catalogue.go`.

use std::sync::LazyLock;

use chrono::Utc;
use jellytrack_core::security::validate_safe_server_url;
use jellytrack_db::{Database, format_utc, list_json, list_text};
use regex::Regex;
use serde_json::{Map, Value, json};
use tracing::warn;
use url::Url;
use uuid::Uuid;

use crate::error::{PluginError, PluginResult};
use crate::payload::{
    array_value, event_date, first_string, integer_value, is_dashed_jellyfin_uuid,
    jellyfin_id_forms, normalize_id, nullable_string, object_value, string_array,
};

/// Resolved Jellyfin server identity from a plugin event payload or database row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    /// Jellyfin server identifier (UUID or legacy alias such as `"master"`).
    pub id: String,
    /// Human-readable server name.
    pub name: String,
    /// Base URL without trailing slashes.
    pub url: String,
}

static RESOLUTION_4K: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(4k|2160|3840|ultra[-\s]?hd|uhd)").ok());
static RESOLUTION_1080: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(1080p|1080|full[-\s]?hd|fhd)").ok());
static RESOLUTION_1440: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(1440p|2560x1440|qhd|2k)").ok());
static RESOLUTION_720: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(720p|720|\bhd\b)").ok());
static RESOLUTION_SD: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(480p|480|\bsd\b)").ok());

/// Resolves server identity from `payload` with environment fallbacks matching Go.
pub fn server_identity(payload: &Map<String, Value>) -> ServerInfo {
    server_identity_with_env(payload, |key| std::env::var(key).ok())
}

/// Deterministic environment-reader variant of [`server_identity`].
pub fn server_identity_with_env<F>(payload: &Map<String, Value>, get_env: F) -> ServerInfo
where
    F: Fn(&str) -> Option<String>,
{
    let node = object_value(payload, &["server", "Server"]);

    let mut server_id = first_string(
        &node,
        &[
            "serverId",
            "ServerId",
            "jellyfinServerId",
            "JellyfinServerId",
        ],
    );
    if server_id.is_empty() {
        server_id = first_string(
            payload,
            &[
                "serverId",
                "ServerId",
                "jellyfinServerId",
                "JellyfinServerId",
                "serverUniqueId",
                "ServerUniqueId",
            ],
        );
    }

    let mut server_url = first_string(&node, &["serverUrl", "ServerUrl", "url", "Url"]);
    if server_url.is_empty() {
        server_url = first_string(payload, &["serverUrl", "ServerUrl", "url", "Url"]);
    }
    if server_id.is_empty() {
        server_id = trimmed_env(&get_env, "JELLYFIN_SERVER_ID");
    }
    if server_url.is_empty() {
        server_url = trimmed_env(&get_env, "JELLYFIN_URL");
    }
    if server_url.is_empty() {
        "http://localhost".clone_into(&mut server_url);
    }

    let parsed = Url::parse(&server_url).ok();
    if server_id.is_empty() {
        if let Some(host_port) = parsed.as_ref().and_then(url_host_with_port) {
            let sanitized: String = host_port
                .to_ascii_lowercase()
                .chars()
                .map(|ch| {
                    if ch.is_ascii_lowercase()
                        || ch.is_ascii_digit()
                        || matches!(ch, '.' | '_' | '-')
                    {
                        ch
                    } else {
                        '_'
                    }
                })
                .collect();
            server_id = format!("srv:{sanitized}");
        } else {
            "master".clone_into(&mut server_id);
        }
    }

    let mut name = first_string(&node, &["serverName", "ServerName", "name", "Name"]);
    if name.is_empty() {
        name = first_string(
            payload,
            &[
                "serverName",
                "ServerName",
                "pluginServerName",
                "PluginServerName",
                "server",
                "Server",
            ],
        );
    }
    if name.is_empty()
        && let Some(host) = parsed.as_ref().and_then(Url::host_str)
    {
        host.trim_matches(['[', ']']).clone_into(&mut name);
    }
    if name.is_empty() {
        name = trimmed_env(&get_env, "JELLYFIN_SERVER_NAME");
    }
    if name.is_empty() {
        "Master Jellyfin".clone_into(&mut name);
    }

    ServerInfo {
        id: server_id,
        name,
        url: server_url.trim_end_matches('/').to_owned(),
    }
}

fn trimmed_env<F>(get_env: &F, key: &str) -> String
where
    F: Fn(&str) -> Option<String>,
{
    get_env(key).map_or_default(|s| s.trim().to_owned())
}

fn url_host_with_port(parsed: &Url) -> Option<String> {
    let host = parsed.host_str()?;
    if host.is_empty() {
        return None;
    }
    match parsed.port() {
        Some(port) => Some(format!("{host}:{port}")),
        None => Some(host.to_owned()),
    }
}

/// Inserts or updates a Jellyfin server row without ever redirecting a configured
/// server URL or reactivating an administrator-disabled server.
pub async fn upsert_server(db: &Database, server: &ServerInfo) -> PluginResult<String> {
    const SQL: &str = r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url","isActive") VALUES (?,?,?,?,?)
        ON CONFLICT("jellyfinServerId") DO UPDATE SET "name"=excluded."name","updatedAt"=CURRENT_TIMESTAMP,
        "url"=CASE WHEN "Server"."url"='' OR ("Server"."url"='http://localhost' AND COALESCE("Server"."jellyfinApiKey",'')='') THEN excluded."url" ELSE "Server"."url" END
        RETURNING "id""#;
    let id = Uuid::new_v4().to_string();
    let trimmed_url = server.url.trim().trim_end_matches('/');
    let reported = if trimmed_url.is_empty() {
        String::new()
    } else if let Err(err) = validate_safe_server_url(trimmed_url) {
        warn!(
            server_id = %server.id,
            error = %err,
            "ignored unsafe server URL reported by the plugin"
        );
        String::new()
    } else {
        trimmed_url.to_owned()
    };

    let query = db.bind(SQL);

    let db_id: String = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(&query)
                .bind(&id)
                .bind(&server.id)
                .bind(&server.name)
                .bind(&reported)
                .bind(true)
                .fetch_one(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(&query)
                .bind(&id)
                .bind(&server.id)
                .bind(&server.name)
                .bind(&reported)
                .bind(true)
                .fetch_one(pool)
                .await?
        }
    };

    Ok(db_id)
}

/// Processes a `LibraryChanged` event batch, skipping excluded libraries.
pub async fn handle_library_changed(
    db: &Database,
    payload: &Map<String, Value>,
    server_id: &str,
) -> PluginResult<(u16, Value)> {
    let items = array_value(payload, &["items", "Items"]);
    let mut synced = 0usize;

    for raw in items {
        let Some(item) = raw.as_object() else {
            continue;
        };
        let media_key = first_string(item, &["jellyfinMediaId", "JellyfinMediaId", "id", "Id"]);
        if media_key.is_empty() {
            continue;
        }
        let mut title = first_string(item, &["title", "Title", "name", "Name"]);
        if title.is_empty() {
            "Unknown".clone_into(&mut title);
        }
        let mut media_type = first_string(item, &["type", "Type"]);
        if media_type.is_empty() {
            "Unknown".clone_into(&mut media_type);
        }
        let mut collection = first_string(item, &["collectionType", "CollectionType"]);
        if collection.is_empty() {
            collection = infer_library(&media_type);
        }
        let library = first_string(item, &["libraryName", "LibraryName"]);
        if is_library_excluded(
            db,
            server_id,
            &media_key,
            &library,
            &collection,
            &media_type,
        )
        .await
        {
            continue;
        }
        upsert_media(
            db,
            server_id,
            item,
            &media_key,
            &title,
            &media_type,
            &collection,
        )
        .await?;
        synced += 1;
    }

    Ok((
        200,
        json!({
            "success": true,
            "message": format!("{synced} items synced."),
        }),
    ))
}

/// Upserts a Jellyfin user, canonically merging compact and dashed UUID duplicates.
#[allow(clippy::too_many_lines)]
pub async fn upsert_user(
    db: &Database,
    server_id: &str,
    raw_key: &str,
    raw_name: &str,
    bump_last_active: bool,
) -> PluginResult<String> {
    const SELECT_SQL: &str = r#"SELECT "id","jellyfinUserId" FROM "User" WHERE "serverId"=? AND ("jellyfinUserId" IN (?,?) OR (?<>'' AND LOWER(REPLACE("jellyfinUserId",'-',''))=?)) ORDER BY CASE WHEN "jellyfinUserId"=? THEN 0 ELSE 1 END,"createdAt""#;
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

    let new_id = Uuid::new_v4().to_string();
    let now = Utc::now();
    let ids = jellyfin_id_forms(&key);
    let uuid_key = if is_dashed_jellyfin_uuid(&key) {
        key.replace('-', "")
    } else {
        String::new()
    };

    let select_query = db.bind(SELECT_SQL);

    match db {
        Database::Sqlite(pool) => {
            let last_active = bump_last_active.then(|| format_utc(now));
            let found: Vec<(String, String)> = sqlx::query_as(&select_query)
                .bind(server_id)
                .bind(&ids[0])
                .bind(&ids[1])
                .bind(&uuid_key)
                .bind(&uuid_key)
                .bind(&key)
                .fetch_all(pool)
                .await?;

            if found.is_empty() {
                let user_id: String = sqlx::query_scalar(
                    r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username","lastActive") VALUES (?,?,?,?,?)
                       ON CONFLICT("jellyfinUserId","serverId") DO UPDATE SET "username"=excluded."username","lastActive"=CASE WHEN excluded."lastActive" IS NULL THEN "User"."lastActive" ELSE excluded."lastActive" END,"updatedAt"=CURRENT_TIMESTAMP
                       RETURNING "id""#,
                )
                .bind(&new_id)
                .bind(server_id)
                .bind(&key)
                .bind(name)
                .bind(last_active.as_deref())
                .fetch_one(pool)
                .await?;
                return Ok(user_id);
            }

            let user_id = found[0].0.clone();
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"UPDATE "User" SET "jellyfinUserId"=?,"username"=?,"lastActive"=COALESCE(?,"lastActive"),"updatedAt"=CURRENT_TIMESTAMP WHERE "id"=?"#,
            )
            .bind(&key)
            .bind(name)
            .bind(last_active.as_deref())
            .bind(&user_id)
            .execute(&mut *tx)
            .await?;

            for (dup_id, _) in found.iter().skip(1) {
                sqlx::query(r#"UPDATE "PlaybackHistory" SET "userId"=? WHERE "userId"=?"#)
                    .bind(&user_id)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(r#"UPDATE "ActiveStream" SET "userId"=? WHERE "userId"=?"#)
                    .bind(&user_id)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(r#"DELETE FROM "User" WHERE "id"=?"#)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            Ok(user_id)
        }
        Database::Postgres(pool) => {
            let last_active = bump_last_active.then_some(now);
            let found: Vec<(String, String)> = sqlx::query_as(&select_query)
                .bind(server_id)
                .bind(&ids[0])
                .bind(&ids[1])
                .bind(&uuid_key)
                .bind(&uuid_key)
                .bind(&key)
                .fetch_all(pool)
                .await?;

            if found.is_empty() {
                let user_id: String = sqlx::query_scalar(
                    r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username","lastActive") VALUES ($1,$2,$3,$4,$5)
                       ON CONFLICT("jellyfinUserId","serverId") DO UPDATE SET "username"=excluded."username","lastActive"=CASE WHEN excluded."lastActive" IS NULL THEN "User"."lastActive" ELSE excluded."lastActive" END,"updatedAt"=CURRENT_TIMESTAMP
                       RETURNING "id""#,
                )
                .bind(&new_id)
                .bind(server_id)
                .bind(&key)
                .bind(name)
                .bind(last_active)
                .fetch_one(pool)
                .await?;
                return Ok(user_id);
            }

            let user_id = found[0].0.clone();
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"UPDATE "User" SET "jellyfinUserId"=$1,"username"=$2,"lastActive"=COALESCE($3,"lastActive"),"updatedAt"=CURRENT_TIMESTAMP WHERE "id"=$4"#,
            )
            .bind(&key)
            .bind(name)
            .bind(last_active)
            .bind(&user_id)
            .execute(&mut *tx)
            .await?;

            for (dup_id, _) in found.iter().skip(1) {
                sqlx::query(r#"UPDATE "PlaybackHistory" SET "userId"=$1 WHERE "userId"=$2"#)
                    .bind(&user_id)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(r#"UPDATE "ActiveStream" SET "userId"=$1 WHERE "userId"=$2"#)
                    .bind(&user_id)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(r#"DELETE FROM "User" WHERE "id"=$1"#)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            Ok(user_id)
        }
    }
}

/// Upserts a Jellyfin media item, preserving known metadata (`libraryName`, `parentId`,
/// `resolution`, `durationMs`, `size`, `dateAdded`) when sparse events omit them and
/// merging compact/dashed UUID duplicates transactionally.
///
/// Returns `(media_db_id, duration_ms, size)`.
#[allow(clippy::too_many_lines)]
pub async fn upsert_media(
    db: &Database,
    server_id: &str,
    payload: &Map<String, Value>,
    raw_key: &str,
    title: &str,
    media_type: &str,
    collection: &str,
) -> PluginResult<(String, i64, i64)> {
    const SELECT_SQL: &str = r#"SELECT "id","jellyfinMediaId" FROM "Media" WHERE "serverId"=? AND ("jellyfinMediaId" IN (?,?) OR (?<>'' AND LOWER(REPLACE("jellyfinMediaId",'-',''))=?)) ORDER BY CASE WHEN "jellyfinMediaId"=? THEN 0 ELSE 1 END,"createdAt""#;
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
    let new_id = Uuid::new_v4().to_string();

    let dur_opt = (duration > 0).then_some(duration);
    let size_opt = (size > 0).then_some(size);
    let collection_opt = nullable_string(collection);
    let library_opt = nullable_string(&first_string(payload, &["libraryName", "LibraryName"]));
    let resolution_opt = nullable_string(&media_resolution(payload));
    let parent_opt = nullable_string(&normalize_id(&first_string(
        payload,
        &["parentId", "ParentId"],
    )));
    let artist_opt = nullable_string(&first_string(
        payload,
        &["artist", "Artist", "albumArtist", "AlbumArtist"],
    ));
    let date_added = event_date(payload);

    let ids = jellyfin_id_forms(&key);
    let uuid_key = if is_dashed_jellyfin_uuid(&key) {
        key.replace('-', "")
    } else {
        String::new()
    };

    let select_query = db.bind(SELECT_SQL);

    match db {
        Database::Sqlite(pool) => {
            let genres_json = list_json(&genres)?;
            let directors_json = list_json(&directors)?;
            let actors_json = list_json(&actors)?;
            let studios_json = list_json(&studios)?;
            let date_added_str = date_added.map(format_utc);

            let found: Vec<(String, String)> = sqlx::query_as(&select_query)
                .bind(server_id)
                .bind(&ids[0])
                .bind(&ids[1])
                .bind(&uuid_key)
                .bind(&uuid_key)
                .bind(&key)
                .fetch_all(pool)
                .await?;

            if found.is_empty() {
                let media_id: String = sqlx::query_scalar(
                    r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","collectionType","libraryName","genres","resolution","durationMs","size","directors","actors","studios","parentId","artist","dateAdded")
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
                       RETURNING "id""#,
                )
                .bind(&new_id)
                .bind(server_id)
                .bind(&key)
                .bind(title)
                .bind(media_type)
                .bind(collection_opt.as_deref())
                .bind(library_opt.as_deref())
                .bind(&genres_json)
                .bind(resolution_opt.as_deref())
                .bind(dur_opt)
                .bind(size_opt)
                .bind(&directors_json)
                .bind(&actors_json)
                .bind(&studios_json)
                .bind(parent_opt.as_deref())
                .bind(artist_opt.as_deref())
                .bind(date_added_str.as_deref())
                .fetch_one(pool)
                .await?;
                return Ok((media_id, duration, size));
            }

            let media_id = found[0].0.clone();
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"UPDATE "Media"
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
                   WHERE "id"=?"#,
            )
            .bind(&key)
            .bind(title)
            .bind(media_type)
            .bind(collection_opt.as_deref())
            .bind(library_opt.as_deref())
            .bind(&genres_json)
            .bind(resolution_opt.as_deref())
            .bind(dur_opt)
            .bind(size_opt)
            .bind(&directors_json)
            .bind(&actors_json)
            .bind(&studios_json)
            .bind(parent_opt.as_deref())
            .bind(artist_opt.as_deref())
            .bind(date_added_str.as_deref())
            .bind(&media_id)
            .execute(&mut *tx)
            .await?;

            for (_, original_jf_id) in &found {
                if original_jf_id != &key {
                    sqlx::query(
                        r#"UPDATE "Media" SET "parentId"=? WHERE "serverId"=? AND "parentId"=?"#,
                    )
                    .bind(&key)
                    .bind(server_id)
                    .bind(original_jf_id)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            for (dup_id, _) in found.iter().skip(1) {
                sqlx::query(r#"UPDATE "PlaybackHistory" SET "mediaId"=? WHERE "mediaId"=?"#)
                    .bind(&media_id)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(r#"UPDATE "ActiveStream" SET "mediaId"=? WHERE "mediaId"=?"#)
                    .bind(&media_id)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(r#"DELETE FROM "Media" WHERE "id"=?"#)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            Ok((media_id, duration, size))
        }
        Database::Postgres(pool) => {
            let found: Vec<(String, String)> = sqlx::query_as(&select_query)
                .bind(server_id)
                .bind(&ids[0])
                .bind(&ids[1])
                .bind(&uuid_key)
                .bind(&uuid_key)
                .bind(&key)
                .fetch_all(pool)
                .await?;

            if found.is_empty() {
                let media_id: String = sqlx::query_scalar(
                    r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","collectionType","libraryName","genres","resolution","durationMs","size","directors","actors","studios","parentId","artist","dateAdded")
                       VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)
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
                       RETURNING "id""#,
                )
                .bind(&new_id)
                .bind(server_id)
                .bind(&key)
                .bind(title)
                .bind(media_type)
                .bind(collection_opt.as_deref())
                .bind(library_opt.as_deref())
                .bind(&genres)
                .bind(resolution_opt.as_deref())
                .bind(dur_opt)
                .bind(size_opt)
                .bind(&directors)
                .bind(&actors)
                .bind(&studios)
                .bind(parent_opt.as_deref())
                .bind(artist_opt.as_deref())
                .bind(date_added)
                .fetch_one(pool)
                .await?;
                return Ok((media_id, duration, size));
            }

            let media_id = found[0].0.clone();
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"UPDATE "Media"
                   SET "jellyfinMediaId"=$1,
                       "title"=$2,
                       "type"=$3,
                       "collectionType"=$4,
                       "libraryName"=COALESCE($5,"libraryName"),
                       "genres"=$6,
                       "resolution"=COALESCE($7,"resolution"),
                       "durationMs"=COALESCE($8,"durationMs"),
                       "size"=COALESCE($9,"size"),
                       "directors"=$10,
                       "actors"=$11,
                       "studios"=$12,
                       "parentId"=COALESCE($13,"parentId"),
                       "artist"=$14,
                       "dateAdded"=COALESCE($15,"dateAdded"),
                       "updatedAt"=CURRENT_TIMESTAMP
                   WHERE "id"=$16"#,
            )
            .bind(&key)
            .bind(title)
            .bind(media_type)
            .bind(collection_opt.as_deref())
            .bind(library_opt.as_deref())
            .bind(&genres)
            .bind(resolution_opt.as_deref())
            .bind(dur_opt)
            .bind(size_opt)
            .bind(&directors)
            .bind(&actors)
            .bind(&studios)
            .bind(parent_opt.as_deref())
            .bind(artist_opt.as_deref())
            .bind(date_added)
            .bind(&media_id)
            .execute(&mut *tx)
            .await?;

            for (_, original_jf_id) in &found {
                if original_jf_id != &key {
                    sqlx::query(
                        r#"UPDATE "Media" SET "parentId"=$1 WHERE "serverId"=$2 AND "parentId"=$3"#,
                    )
                    .bind(&key)
                    .bind(server_id)
                    .bind(original_jf_id)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            for (dup_id, _) in found.iter().skip(1) {
                sqlx::query(r#"UPDATE "PlaybackHistory" SET "mediaId"=$1 WHERE "mediaId"=$2"#)
                    .bind(&media_id)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(r#"UPDATE "ActiveStream" SET "mediaId"=$1 WHERE "mediaId"=$2"#)
                    .bind(&media_id)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(r#"DELETE FROM "Media" WHERE "id"=$1"#)
                    .bind(dup_id)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            Ok((media_id, duration, size))
        }
    }
}

/// Standard HTTP 200 payload returned when an event targets an excluded library.
pub fn ignored_library_response() -> (u16, Value) {
    (
        200,
        json!({
            "success": true,
            "ignored": true,
            "message": "Library excluded.",
        }),
    )
}

/// Reports whether a media item belongs to a globally or server-scoped excluded library.
pub async fn is_library_excluded(
    db: &Database,
    server_id: &str,
    media_key: &str,
    library: &str,
    collection: &str,
    media_type: &str,
) -> bool {
    let expr = list_text(db.driver(), r#""excludedLibraries""#);
    let query = format!(r#"SELECT {expr} FROM "GlobalSettings" WHERE "id"='global'"#);
    let raw: Option<String> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(&query)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_scalar(&query)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let Some(raw_json) = raw else {
        return false;
    };
    let excluded: Vec<String> = serde_json::from_str(&raw_json).unwrap_or_default();
    if excluded.is_empty() {
        return false;
    }

    let mut effective_library = library.to_owned();
    if effective_library.is_empty() {
        let forms = jellyfin_id_forms(&normalize_id(media_key));
        let lookup_sql = db.bind(
            r#"SELECT COALESCE("libraryName",'') FROM "Media" WHERE "serverId"=? AND "jellyfinMediaId" IN (?,?) LIMIT 1"#,
        );
        let found: Option<String> = match db {
            Database::Sqlite(pool) => sqlx::query_scalar(&lookup_sql)
                .bind(server_id)
                .bind(&forms[0])
                .bind(&forms[1])
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_scalar(&lookup_sql)
                .bind(server_id)
                .bind(&forms[0])
                .bind(&forms[1])
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        };
        if let Some(name) = found {
            effective_library = name;
        }
    }

    let normalized_library = normalize_library_identity(&effective_library);
    let normalized_collection = normalize_library_key(collection);
    let inferred = normalize_library_key(&infer_library(media_type));
    let normalized_type = normalize_library_key(media_type);

    for item in excluded {
        if let Some(rest) = item.strip_prefix("srvlib|") {
            if let Some((scope_server, encoded_name)) = rest.split_once('|')
                && !scope_server.trim().is_empty()
                && !encoded_name.is_empty()
                && let Some(decoded) = query_unescape(encoded_name)
                && scope_server.trim().eq_ignore_ascii_case(server_id)
                && !normalized_library.is_empty()
                && normalize_library_identity(&decoded) == normalized_library
            {
                return true;
            }
            continue;
        }
        let key = normalize_library_key(&item);
        if !normalized_library.is_empty() && normalized_library == normalize_library_identity(&item)
        {
            return true;
        }
        if !key.is_empty()
            && (key == normalized_collection || key == inferred || key == normalized_type)
        {
            return true;
        }
    }

    false
}

/// Decodes URL query-escaped text (`+` -> space, `%XX` -> byte), mirroring Go's `url.QueryUnescape`.
fn query_unescape(input: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(input.len());
    let raw = input.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'+' => {
                bytes.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= raw.len() {
                    return None;
                }
                let hi = hex_digit(raw[i + 1])?;
                let lo = hex_digit(raw[i + 2])?;
                bytes.push((hi << 4) | lo);
                i += 3;
            }
            byte => {
                bytes.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(bytes).ok()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Infers a canonical collection key from a Jellyfin item type.
pub fn infer_library(media_type: &str) -> String {
    let key = normalize_library_key(media_type);
    match key.as_str() {
        "movie" | "film" | "films" | "movies" => "movies".to_owned(),
        "episode" | "season" | "series" | "tv" | "tvshows" | "tvshow" => "tvshows".to_owned(),
        "audio" | "track" | "musicalbum" | "music" => "music".to_owned(),
        "book" | "audiobook" | "comic" | "comicbook" => "books".to_owned(),
        "photo" | "photos" => "photos".to_owned(),
        "video" | "homevideo" | "homevideos" => "homevideos".to_owned(),
        _ => key,
    }
}

/// Normalizes a library display name by lowercasing and collapsing internal whitespace.
pub fn normalize_library_identity(value: &str) -> String {
    value
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Normalizes a video resolution label into canonical buckets (`4K`, `1440p`, `1080p`, `720p`, `SD`, `Unknown`).
pub fn normalize_resolution(value: &str) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty()
        || matches!(
            lower.as_str(),
            "directplay" | "transcode" | "remux" | "unknown"
        )
    {
        return "Unknown".to_owned();
    }
    if RESOLUTION_4K.as_ref().is_some_and(|re| re.is_match(&lower)) {
        return "4K".to_owned();
    }
    if RESOLUTION_1080
        .as_ref()
        .is_some_and(|re| re.is_match(&lower))
    {
        return "1080p".to_owned();
    }
    if RESOLUTION_1440
        .as_ref()
        .is_some_and(|re| re.is_match(&lower))
    {
        return "1440p".to_owned();
    }
    if RESOLUTION_720
        .as_ref()
        .is_some_and(|re| re.is_match(&lower))
    {
        return "720p".to_owned();
    }
    if RESOLUTION_SD.as_ref().is_some_and(|re| re.is_match(&lower)) {
        return "SD".to_owned();
    }
    trimmed.to_owned()
}

/// Normalizes a library or collection key with alias canonicalization matching Go.
pub fn normalize_library_key(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .filter_map(|r| {
            let lower = r.to_ascii_lowercase();
            if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
                Some(lower)
            } else {
                None
            }
        })
        .collect();
    match cleaned.as_str() {
        "movie" | "film" | "films" => "movies".to_owned(),
        "filmsuhd" | "moviesuhd" | "film4k" | "movie4k" => "filmsuhd".to_owned(),
        "tv" | "tvshow" | "tvshows" | "series" | "show" | "shows" | "seriestv" => {
            "tvshows".to_owned()
        }
        "seriesuhd" | "tvshowsuhd" | "series4k" | "tv4k" => "seriesuhd".to_owned(),
        "music" | "musics" | "musique" | "musiques" | "album" | "albums" => "music".to_owned(),
        "book" | "books" | "audiobook" | "audiobooks" | "comic" | "comics" | "comicbook"
        | "comicbooks" => "books".to_owned(),
        "photo" | "photos" => "photos".to_owned(),
        "homevideo" | "homevideos" => "homevideos".to_owned(),
        "livetv" => "livetv".to_owned(),
        _ => cleaned,
    }
}

/// Extracts people names matching `role` (case-insensitive) from `people`/`People`.
pub fn people_names(payload: &Map<String, Value>, role: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in array_value(payload, &["people", "People"]) {
        let Some(person) = raw.as_object() else {
            continue;
        };
        let person_type = first_string(person, &["type", "Type"]);
        if person_type.eq_ignore_ascii_case(role) {
            let name = first_string(person, &["name", "Name"]);
            if !name.is_empty() {
                out.push(name);
            }
        }
    }
    out
}

/// Extracts and normalizes media resolution, returning `""` for `"Unknown"` so
/// SQL `COALESCE` preserves previously known resolutions.
pub fn media_resolution(payload: &Map<String, Value>) -> String {
    let value = normalize_resolution(&first_string(payload, &["resolution", "Resolution"]));
    if value == "Unknown" {
        String::new()
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_resolutions_and_library_keys() {
        assert_eq!(normalize_resolution("2160p"), "4K");
        assert_eq!(normalize_resolution("Ultra HD"), "4K");
        assert_eq!(normalize_resolution("1080p"), "1080p");
        assert_eq!(normalize_resolution("1440p"), "1440p");
        assert_eq!(normalize_resolution("720p"), "720p");
        assert_eq!(normalize_resolution("SD"), "SD");
        assert_eq!(normalize_resolution("DirectPlay"), "Unknown");
        assert_eq!(normalize_resolution(""), "Unknown");

        assert_eq!(normalize_library_key("Films"), "movies");
        assert_eq!(normalize_library_key("Séries TV"), "sriestv");
        assert_eq!(normalize_library_key("Series TV"), "tvshows");
        assert_eq!(infer_library("Episode"), "tvshows");
        assert_eq!(infer_library("Movie"), "movies");
    }

    #[test]
    fn query_unescape_handles_encoded_and_spaces() {
        assert_eq!(
            query_unescape("My+Library%201").as_deref(),
            Some("My Library 1")
        );
        assert_eq!(query_unescape("S%C3%A9ries").as_deref(), Some("Séries"));
        assert!(query_unescape("%ZZ").is_none());
    }
}
