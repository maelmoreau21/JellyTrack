//! Incremental and full Jellyfin catalog synchronization (`Server`, `User`, `Media`).
//!
//! Mirrors Go's `internal/jellyfin/sync.go` across both SQLite and PostgreSQL.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, Datelike as _, Duration, Utc};
use jellytrack_core::security::sha256_hex;
use jellytrack_db::{
    Database, ListParam, bind_query, format_utc, list_value, record_server_connection,
};
use serde::{Deserialize, Serialize};
use sqlx::Row as _;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::catalog_reconcile::{reconcile_presence, reconcile_replacement_ids};
use crate::client::{Client, Library, resolution_label};
use crate::error::{JellyfinError, JellyfinResult};
use crate::identity::{
    is_legacy_server_alias, provider_json, same_jellyfin_server_id, sync_identity,
};
use crate::item_json::Item;

const MAX_CONCURRENT_SERVER_SYNCS: usize = 4;
const MISSING_LIBRARIES_WARNING: &str = "Les bibliothèques Jellyfin ne sont pas accessibles : les médias ont été synchronisés mais leur bibliothèque n'a pas pu être vérifiée.";

/// Summary of a single-server or multi-server Jellyfin synchronization run.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SyncResult {
    /// Number of Jellyfin users synchronized.
    pub users: usize,
    /// Number of Jellyfin media items synchronized.
    pub media: usize,
    /// Non-fatal warnings surfaced during synchronization.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Configuration for synchronizing a single Jellyfin server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncTarget {
    /// Existing internal `Server.id`, or empty string to derive a deterministic ID.
    pub server_id: String,
    /// Configured or provisional `Server.jellyfinServerId`.
    pub jellyfin_id: String,
    /// Display name fallback.
    pub name: String,
    /// Jellyfin base URL.
    pub base_url: String,
    /// Jellyfin API key.
    pub api_key: String,
}

/// Synchronizes one configured Jellyfin server (users, libraries, and media catalog).
pub async fn sync_one(
    db: &Database,
    target: &SyncTarget,
    recent_only: bool,
) -> JellyfinResult<SyncResult> {
    let client = Client::new(&target.base_url, &target.api_key)?;
    let probe_started = Instant::now();
    let info = match client.system_info().await {
        Ok(info) => info,
        Err(err) => {
            if !target.server_id.is_empty() {
                let _ = record_server_connection(db, &target.server_id, false, None).await;
            }
            return Err(JellyfinError::Sync(format!(
                "read Jellyfin system info: {err}"
            )));
        }
    };
    let probe_latency_ms = i64::try_from(probe_started.elapsed().as_millis()).unwrap_or(i64::MAX);

    let (server_id, jellyfin_id, name) =
        verify_and_upsert_server(db, target, &info.id, &info.server_name, probe_latency_ms).await?;

    let mut result = SyncResult::default();
    let users = client
        .users()
        .await
        .map_err(|err| JellyfinError::Sync(format!("fetch Jellyfin users: {err}")))?;

    for user in users {
        if user.id.is_empty() {
            continue;
        }
        let user_jf_id = sync_identity(db, "User", "jellyfinUserId", &server_id, &user.id).await?;
        let username = {
            let trimmed = user.name.trim();
            if trimmed.is_empty() {
                user_jf_id.clone()
            } else {
                trimmed.to_owned()
            }
        };
        let last_active = parse_user_last_active(&user.last_activity_date, &user.last_login_date);
        upsert_user(
            db,
            &server_id,
            &user_jf_id,
            &username,
            last_active.as_deref(),
        )
        .await?;
        result.users += 1;
    }

    let libraries_res = client.libraries().await;
    let libraries_ok = libraries_res.is_ok();
    let libraries = libraries_res.unwrap_or_default();
    let by_library: HashMap<String, Library> = libraries
        .iter()
        .map(|lib| (lib.id.clone(), lib.clone()))
        .collect();

    let since = if recent_only {
        Some(format_utc(Utc::now() - Duration::days(7)))
    } else {
        None
    };

    let catalog = fetch_catalog(&client, &libraries, since.as_deref()).await?;

    let is_authoritative_full_sync = since.is_none() && libraries_ok && !libraries.is_empty();
    if is_authoritative_full_sync {
        let all_items: Vec<Item> = catalog.iter().map(|(item, _)| item.clone()).collect();
        reconcile_replacement_ids(db, &server_id, &all_items).await?;
    }

    let mut seen_libraries: HashMap<String, String> = HashMap::new();
    for (item, library) in &catalog {
        if persist_media_item(
            db,
            &server_id,
            item,
            library.as_ref(),
            &by_library,
            &mut seen_libraries,
        )
        .await?
        {
            result.media += 1;
        }
    }

    if is_authoritative_full_sync {
        let all_items: Vec<Item> = catalog.into_iter().map(|(item, _)| item).collect();
        reconcile_presence(db, &server_id, &all_items).await?;
    }

    if result.media > 0 && (!libraries_ok || libraries.is_empty()) {
        result.warnings.push(MISSING_LIBRARIES_WARNING.to_owned());
    }

    let _ = (jellyfin_id, name);
    Ok(result)
}

/// Synchronizes all active servers configured in `Server` (up to 4 concurrently),
/// falling back to `JELLYFIN_URL` / `JELLYFIN_API_KEY` env vars when none exist,
/// and records the aggregate sync health snapshot in `SystemHealthState`.
pub async fn sync_all_servers(db: &Database, recent_only: bool) -> JellyfinResult<SyncResult> {
    let mut targets = load_active_targets(db).await?;
    if targets.is_empty()
        && let Some(env_target) = env_fallback_target(|key| std::env::var(key).ok())
    {
        targets.push(env_target);
    }
    if targets.is_empty() {
        return Err(JellyfinError::Sync(
            "no configured Jellyfin servers found".to_owned(),
        ));
    }

    let started = format_utc(Utc::now());
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_SERVER_SYNCS));
    let mut join_set = JoinSet::new();
    let target_count = targets.len();

    for target in targets {
        let permit_sem = Arc::clone(&semaphore);
        let db_clone = db.clone();
        join_set.spawn(async move {
            let Ok(_permit) = permit_sem.acquire_owned().await else {
                return (
                    target,
                    0_i64,
                    Err(JellyfinError::Sync("sync semaphore closed".to_owned())),
                );
            };
            let begin = Instant::now();
            let outcome = sync_one(&db_clone, &target, recent_only).await;
            let duration_ms = i64::try_from(begin.elapsed().as_millis()).unwrap_or(i64::MAX);
            (target, duration_ms, outcome)
        });
    }

    let mut combined = SyncResult::default();
    let mut failures: Vec<String> = Vec::new();
    let mut outcomes: Vec<serde_json::Value> = Vec::with_capacity(target_count);

    while let Some(joined) = join_set.join_next().await {
        match joined {
            Ok((target, duration_ms, outcome)) => {
                let finished_at = format_utc(Utc::now());
                match outcome {
                    Ok(res) => {
                        combined.users += res.users;
                        combined.media += res.media;
                        combined.warnings.extend(res.warnings.iter().cloned());
                        let mut entry = serde_json::json!({
                            "serverId": target.server_id,
                            "name": target.name,
                            "durationMs": duration_ms,
                            "users": res.users,
                            "media": res.media,
                            "lastFinishedAt": finished_at,
                            "lastSuccessAt": finished_at,
                            "status": "ok",
                        });
                        if !res.warnings.is_empty() {
                            entry["warnings"] = serde_json::json!(res.warnings);
                        }
                        outcomes.push(entry);
                    }
                    Err(err) => {
                        failures.push(format!("server {}: {err}", target.server_id));
                        outcomes.push(serde_json::json!({
                            "serverId": target.server_id,
                            "name": target.name,
                            "durationMs": duration_ms,
                            "users": 0,
                            "media": 0,
                            "lastFinishedAt": finished_at,
                            "status": "error",
                        }));
                    }
                }
            }
            Err(join_err) => {
                failures.push(format!("sync task failed: {join_err}"));
            }
        }
    }

    record_sync_health_state(db, &started, target_count, &combined, &outcomes, &failures).await;

    if !failures.is_empty() {
        return Err(JellyfinError::Sync(failures.join("; ")));
    }
    Ok(combined)
}

async fn record_sync_health_state(
    db: &Database,
    started: &str,
    target_count: usize,
    combined: &SyncResult,
    outcomes: &[serde_json::Value],
    failures: &[String],
) {
    let finished = format_utc(Utc::now());
    let sync_status = if failures.is_empty() {
        "ok"
    } else if failures.len() == target_count {
        "error"
    } else {
        "partial"
    };
    let mut sync_state = serde_json::json!({
        "status": sync_status,
        "servers": outcomes,
        "lastStartedAt": started,
        "lastFinishedAt": finished,
        "lastUsers": combined.users,
        "lastMedia": combined.media,
    });
    if sync_status == "ok" {
        sync_state["lastSuccessAt"] = serde_json::json!(finished);
    }
    if !failures.is_empty() {
        sync_state["lastError"] = serde_json::json!(failures.join("; "));
    }

    let sync_json = serde_json::to_string(&sync_state).unwrap_or_else(|_| "{}".to_owned());
    let health_sql = bind_query(
        r#"INSERT INTO "SystemHealthState" ("id", "sync", "updatedAt") VALUES ('global', ?, ?) ON CONFLICT("id") DO UPDATE SET "sync"=excluded."sync", "updatedAt"=excluded."updatedAt""#,
        db.driver(),
    );
    match db {
        Database::Sqlite(pool) => {
            let _ = sqlx::query(&health_sql)
                .bind(&sync_json)
                .bind(&finished)
                .execute(pool)
                .await;
        }
        Database::Postgres(pool) => {
            let _ = sqlx::query(&health_sql)
                .bind(&sync_json)
                .bind(&finished)
                .execute(pool)
                .await;
        }
    }
}

/// Generates a deterministic `prefix_<32-hex>` identifier from SHA-256(value)[..16].
pub(crate) fn stable_id(prefix: &str, value: &str) -> String {
    let hex = sha256_hex(value.as_bytes());
    format!("{prefix}_{}", &hex[..32])
}

async fn verify_and_upsert_server(
    db: &Database,
    target: &SyncTarget,
    info_id: &str,
    info_server_name: &str,
    probe_latency_ms: i64,
) -> JellyfinResult<(String, String, String)> {
    let trimmed_url = target.base_url.trim().trim_end_matches('/');
    let retain_alias = check_legacy_alias_guard(db, target, trimmed_url, info_id).await?;

    if !retain_alias {
        check_identity_change_guard(db, target, info_id).await?;
    }

    let jellyfin_id = if !retain_alias
        && !info_id.is_empty()
        && !same_jellyfin_server_id(&target.jellyfin_id, info_id)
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
    Ok((resolved_server_id, jellyfin_id, name))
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
        || same_jellyfin_server_id(&target.jellyfin_id, info_id)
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
            let row = sqlx::query(&verify_sql)
                .bind(&target.server_id)
                .fetch_one(pool)
                .await?;
            (row.get(0), row.get(1))
        }
        Database::Postgres(pool) => {
            let row = sqlx::query(&verify_sql)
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
            sqlx::query_scalar(&others_sql)
                .bind(&target.server_id)
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(&others_sql)
                .bind(&target.server_id)
                .fetch_all(pool)
                .await?
        }
    };
    if other_ids
        .iter()
        .any(|id| same_jellyfin_server_id(id, info_id))
    {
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
        || same_jellyfin_server_id(&target.jellyfin_id, info_id)
    {
        return Ok(());
    }

    let children_sql = bind_query(
        r#"SELECT (SELECT COUNT(*) FROM "User" WHERE "serverId"=?)+(SELECT COUNT(*) FROM "Media" WHERE "serverId"=?)+(SELECT COUNT(*) FROM "PlaybackHistory" WHERE "serverId"=?)"#,
        db.driver(),
    );
    let children: i64 = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(&children_sql)
                .bind(&target.server_id)
                .bind(&target.server_id)
                .bind(&target.server_id)
                .fetch_one(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(&children_sql)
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
            let changed = sqlx::query(&update_sql)
                .bind(jellyfin_id)
                .bind(name)
                .bind(trimmed_url)
                .bind(api_key)
                .bind(initial_server_id)
                .execute(pool)
                .await?
                .rows_affected();
            if changed == 0 {
                sqlx::query(&insert_sql)
                    .bind(initial_server_id)
                    .bind(jellyfin_id)
                    .bind(name)
                    .bind(trimmed_url)
                    .bind(api_key)
                    .execute(pool)
                    .await?;
            }
            sqlx::query_scalar(&select_id_sql)
                .bind(jellyfin_id)
                .fetch_one(pool)
                .await?
        }
        Database::Postgres(pool) => {
            let changed = sqlx::query(&update_sql)
                .bind(jellyfin_id)
                .bind(name)
                .bind(trimmed_url)
                .bind(api_key)
                .bind(initial_server_id)
                .execute(pool)
                .await?
                .rows_affected();
            if changed == 0 {
                sqlx::query(&insert_sql)
                    .bind(initial_server_id)
                    .bind(jellyfin_id)
                    .bind(name)
                    .bind(trimmed_url)
                    .bind(api_key)
                    .execute(pool)
                    .await?;
            }
            sqlx::query_scalar(&select_id_sql)
                .bind(jellyfin_id)
                .fetch_one(pool)
                .await?
        }
    };
    Ok(resolved)
}

async fn upsert_user(
    db: &Database,
    server_id: &str,
    jellyfin_user_id: &str,
    username: &str,
    last_active: Option<&str>,
) -> JellyfinResult<()> {
    let sql = bind_query(
        r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username","lastActive") VALUES (?,?,?,?,?) ON CONFLICT("jellyfinUserId","serverId") DO UPDATE SET "username"=excluded."username","lastActive"=COALESCE(excluded."lastActive","User"."lastActive"),"isActive"=TRUE,"updatedAt"=CURRENT_TIMESTAMP"#,
        db.driver(),
    );
    let id = stable_id("usr", &format!("{server_id}:{jellyfin_user_id}"));
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(&sql)
                .bind(&id)
                .bind(server_id)
                .bind(jellyfin_user_id)
                .bind(username)
                .bind(last_active)
                .execute(pool)
                .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(&sql)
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

async fn fetch_catalog(
    client: &Client,
    libraries: &[Library],
    since: Option<&str>,
) -> JellyfinResult<Vec<(Item, Option<Library>)>> {
    let mut catalog = Vec::new();
    if libraries.is_empty() {
        let items = client
            .items_since(since)
            .await
            .map_err(|err| JellyfinError::Sync(format!("fetch Jellyfin media: {err}")))?;
        for item in items {
            catalog.push((item, None));
        }
    } else {
        for library in libraries {
            if library.id.is_empty() || library.name.trim().is_empty() {
                return Err(JellyfinError::Sync(
                    "Jellyfin returned an incomplete library".to_owned(),
                ));
            }
            let items = client
                .items_since_in_library(since, Some(&library.id))
                .await
                .map_err(|err| JellyfinError::Sync(format!("fetch Jellyfin media: {err}")))?;
            for item in items {
                catalog.push((item, Some(library.clone())));
            }
        }
    }
    Ok(catalog)
}

async fn persist_media_item(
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
        date_added: date_added.as_deref(),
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
    date_added: Option<&'a str>,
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
            sqlx::query(&sql)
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
        (
            Database::Postgres(pool),
            ListParam::Postgres(g),
            ListParam::Postgres(d),
            ListParam::Postgres(a),
            ListParam::Postgres(s),
        ) => {
            sqlx::query(&sql)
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

async fn load_active_targets(db: &Database) -> JellyfinResult<Vec<SyncTarget>> {
    let sql = r#"SELECT "id", "jellyfinServerId", "name", "url", COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "isActive" = TRUE"#;
    let rows: Vec<(String, String, String, String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query(sql)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4)))
            .collect(),
        Database::Postgres(pool) => sqlx::query(sql)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4)))
            .collect(),
    };
    Ok(rows
        .into_iter()
        .filter(|(_, _, _, url, key)| !url.is_empty() && !key.is_empty())
        .map(
            |(server_id, jellyfin_id, name, base_url, api_key)| SyncTarget {
                server_id,
                jellyfin_id,
                name,
                base_url,
                api_key,
            },
        )
        .collect())
}

fn env_fallback_target<F>(get: F) -> Option<SyncTarget>
where
    F: Fn(&str) -> Option<String>,
{
    let env_url = get("JELLYFIN_URL").map_or_default(|s| s.trim().trim_end_matches('/').to_owned());
    let key1 = get("JELLYFIN_API_KEY").unwrap_or_default();
    let key2 = get("JELLYTRACK_JELLYFIN_API_KEY").unwrap_or_default();
    let env_key = first_non_empty(&[&key1, &key2]);
    if env_url.is_empty() || env_key.is_empty() {
        return None;
    }
    let name_raw = get("JELLYFIN_SERVER_NAME").unwrap_or_default();
    Some(SyncTarget {
        server_id: String::new(),
        jellyfin_id: get("JELLYFIN_SERVER_ID").unwrap_or_default(),
        name: first_non_empty(&[&name_raw, "Jellyfin"]),
        base_url: env_url,
        api_key: env_key,
    })
}

fn parse_user_last_active(last_activity: &str, last_login: &str) -> Option<String> {
    for raw in [last_activity, last_login] {
        if raw.is_empty() {
            continue;
        }
        if let Ok(parsed) = DateTime::parse_from_rfc3339(raw)
            && parsed.year() > 2000
        {
            return Some(format_utc(parsed.with_timezone(&Utc)));
        }
    }
    None
}

fn parse_rfc3339_utc(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| format_utc(dt.with_timezone(&Utc)))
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

fn first_non_empty(values: &[&str]) -> String {
    for v in values {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    String::new()
}
