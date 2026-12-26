//! User and media catalog item upsert helpers for Jellyfin synchronization.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use jellytrack_db::{Database, ListParam, bind_query, format_utc, list_value};

use crate::client::{Library, resolution_label};
use crate::error::{JellyfinError, JellyfinResult};
use crate::identity::{provider_json, sync_identity};
use crate::item_json::Item;

use super::{first_non_empty, stable_id};

pub(super) async fn upsert_user(
    db: &Database,
    server_id: &str,
    jellyfin_user_id: &str,
    username: &str,
    last_active: Option<DateTime<Utc>>,
) -> JellyfinResult<()> {
    let sql = bind_query(
        r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username","lastActive") VALUES (?,?,?,?,?) ON CONFLICT("jellyfinUserId","serverId") DO UPDATE SET "username"=excluded."username","lastActive"=COALESCE(excluded."lastActive","User"."lastActive"),"isActive"=TRUE,"updatedAt"=CURRENT_TIMESTAMP"#,
        db.driver(),
    );
    let id = stable_id("usr", &format!("{server_id}:{jellyfin_user_id}"));
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(&id)
                .bind(server_id)
                .bind(jellyfin_user_id)
                .bind(username)
                .bind(last_active.map(format_utc))
                .execute(pool)
                .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(&id)
                .bind(server_id)
                .bind(jellyfin_user_id)
                .bind(username)
                .bind(last_active)
                .execute(pool)
                .await?;
        }
    }
    Ok(())
}

pub(super) async fn persist_media_item(
    db: &Database,
    server_id: &str,
    item: &Item,
    current_library: Option<&Library>,
    by_library: &HashMap<String, Library>,
    seen_libraries: &mut HashMap<String, String>,
) -> JellyfinResult<bool> {
    if item.id.is_empty() || item.item_type.is_empty() {
        return Ok(false);
    }

    let item_id = sync_identity(db, "Media", "jellyfinMediaId", server_id, &item.id).await?;
    let raw_parent = first_non_empty(&[
        &item.album_id,
        &item.season_id,
        &item.series_id,
        &item.parent_id,
    ]);
    let parent_id = if raw_parent.is_empty() {
        None
    } else {
        Some(sync_identity(db, "Media", "jellyfinMediaId", server_id, &raw_parent).await?)
    };

    let (mut library_name, mut collection) = (String::new(), String::new());
    if let Some(lib) = current_library {
        library_name.clone_from(&lib.name);
        collection.clone_from(&lib.collection_type);
        if let Some(previous) = seen_libraries.get(&item_id)
            && previous != &library_name
        {
            return Err(JellyfinError::Sync(format!(
                "media {item_id} belongs to multiple library names; refusing to overwrite its library"
            )));
        }
        seen_libraries.insert(item_id.clone(), library_name.clone());
    } else if let Some(lib) = by_library.get(&item.parent_id) {
        library_name.clone_from(&lib.name);
        collection.clone_from(&lib.collection_type);
    }

    if collection.is_empty() {
        collection = default_collection_for_type(&item.item_type).to_owned();
    }

    let mut size: Option<i64> = None;
    let mut resolution: Option<&'static str> = None;
    for source in &item.media_sources {
        if source.size > 0 {
            size = Some(source.size);
        }
        for stream in &source.media_streams {
            if stream.stream_type == "Video" {
                resolution = resolution_label(stream.width, stream.height);
            }
        }
    }

    let date_added = parse_rfc3339_utc(&item.date_created);
    let duration_ms = (item.runtime_ticks > 0).then_some(item.runtime_ticks / 10_000);
    let col_opt = (!collection.is_empty()).then_some(collection.as_str());
    let lib_opt = (!library_name.is_empty()).then_some(library_name.as_str());
    let artist_opt = (!item.album_artist.is_empty()).then_some(item.album_artist.as_str());
    let title = first_non_empty(&[&item.name, "Unknown"]);
    let provider_ids_json = provider_json(&item.provider_ids);
    let media_pk = stable_id("med", &format!("{server_id}:{item_id}"));

    let row = MediaUpsertRow {
        media_pk: &media_pk,
        server_id,
        item_id: &item_id,
        title: &title,
        item_type: &item.item_type,
        collection: col_opt,
        library_name: lib_opt,
        duration_ms,
        size,
        parent_id: parent_id.as_deref(),
        artist: artist_opt,
        date_added,
        resolution,
        provider_ids_json: &provider_ids_json,
    };
    execute_media_upsert(db, &row, item).await?;

    Ok(true)
}

struct MediaUpsertRow<'a> {
    media_pk: &'a str,
    server_id: &'a str,
    item_id: &'a str,
    title: &'a str,
    item_type: &'a str,
    collection: Option<&'a str>,
    library_name: Option<&'a str>,
    duration_ms: Option<i64>,
    size: Option<i64>,
    parent_id: Option<&'a str>,
    artist: Option<&'a str>,
    date_added: Option<DateTime<Utc>>,
    resolution: Option<&'a str>,
    provider_ids_json: &'a str,
}

async fn execute_media_upsert(
    db: &Database,
    row: &MediaUpsertRow<'_>,
    item: &Item,
) -> JellyfinResult<()> {
    let driver = db.driver();
    let genres = list_value(driver, &item.genres)?;
    let directors = list_value(driver, &item.directors)?;
    let actors = list_value(driver, &item.actors)?;
    let studios = list_value(driver, &item.studios)?;

    let sql = bind_query(
        r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","collectionType","libraryName","genres","durationMs","size","directors","actors","studios","parentId","artist","dateAdded","resolution","providerIds") VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT("jellyfinMediaId","serverId") DO UPDATE SET "isAvailable"=1,"providerIds"=CASE WHEN excluded."providerIds"='{}' THEN "Media"."providerIds" ELSE excluded."providerIds" END,"title"=excluded."title","type"=excluded."type","collectionType"=COALESCE(excluded."collectionType","Media"."collectionType"),"libraryName"=COALESCE(excluded."libraryName","Media"."libraryName"),"genres"=excluded."genres","durationMs"=COALESCE(excluded."durationMs","Media"."durationMs"),"size"=COALESCE(excluded."size","Media"."size"),"directors"=excluded."directors","actors"=excluded."actors","studios"=excluded."studios","parentId"=COALESCE(excluded."parentId","Media"."parentId"),"artist"=COALESCE(excluded."artist","Media"."artist"),"dateAdded"=COALESCE(excluded."dateAdded","Media"."dateAdded"),"resolution"=COALESCE(excluded."resolution","Media"."resolution"),"updatedAt"=CURRENT_TIMESTAMP"#,
        driver,
    );

    match (db, genres, directors, actors, studios) {
        (
            Database::Sqlite(pool),
            ListParam::Sqlite(g),
            ListParam::Sqlite(d),
            ListParam::Sqlite(a),
            ListParam::Sqlite(s),
        ) => {
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(row.media_pk)
                .bind(row.server_id)
                .bind(row.item_id)
                .bind(row.title)
                .bind(row.item_type)
                .bind(row.collection)
                .bind(row.library_name)
                .bind(g)
                .bind(row.duration_ms)
                .bind(row.size)
                .bind(d)
                .bind(a)
                .bind(s)
                .bind(row.parent_id)
                .bind(row.artist)
                .bind(row.date_added.map(format_utc))
                .bind(row.resolution)
                .bind(row.provider_ids_json)
                .execute(pool)
                .await?;
        }
        (
            Database::Postgres(pool),
            ListParam::Postgres(g),
            ListParam::Postgres(d),
            ListParam::Postgres(a),
            ListParam::Postgres(s),
        ) => {
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(row.media_pk)
                .bind(row.server_id)
                .bind(row.item_id)
                .bind(row.title)
                .bind(row.item_type)
                .bind(row.collection)
                .bind(row.library_name)
                .bind(g)
                .bind(row.duration_ms)
                .bind(row.size)
                .bind(d)
                .bind(a)
                .bind(s)
                .bind(row.parent_id)
                .bind(row.artist)
                .bind(row.date_added)
                .bind(row.resolution)
                .bind(row.provider_ids_json)
                .execute(pool)
                .await?;
        }
        _ => {
            return Err(JellyfinError::Sync(
                "mismatched database driver list parameter encoding".to_owned(),
            ));
        }
    }
    Ok(())
}

fn parse_rfc3339_utc(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

fn default_collection_for_type(item_type: &str) -> &'static str {
    match item_type {
        "Movie" | "BoxSet" => "movies",
        "Series" | "Season" | "Episode" => "tvshows",
        "Audio" | "MusicAlbum" => "music",
        "Book" | "AudioBook" | "Comic" => "books",
        _ => "",
    }
}
