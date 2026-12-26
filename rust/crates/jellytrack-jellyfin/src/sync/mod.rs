//! Incremental and full Jellyfin catalog synchronization (`Server`, `User`, `Media`).
//!
//! Mirrors Go's `internal/jellyfin/sync.go` across both SQLite and PostgreSQL.

mod persist;
mod server_guard;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, Datelike as _, Duration, Utc};
use jellytrack_core::provider::ProviderKind;
use jellytrack_core::security::sha256_hex;
use jellytrack_db::{Database, format_utc, record_server_connection};
use serde::{Deserialize, Serialize};
use sqlx::Row as _;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::catalog_reconcile::{reconcile_presence, reconcile_replacement_ids};
use crate::client::{Client, Library};
use crate::error::{JellyfinError, JellyfinResult};
use crate::identity::sync_identity;
use crate::item_json::Item;

use persist::{persist_media_item, upsert_user};
use server_guard::verify_and_upsert_server;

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
#[derive(Clone, PartialEq, Eq)]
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

impl std::fmt::Debug for SyncTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncTarget")
            .field("server_id", &self.server_id)
            .field("jellyfin_id", &self.jellyfin_id)
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("has_api_key", &!self.api_key.is_empty())
            .finish()
    }
}

/// Synchronizes one configured Jellyfin server (users, libraries, and media catalog).
pub async fn sync_one(
    db: &Database,
    target: &SyncTarget,
    recent_only: bool,
) -> JellyfinResult<SyncResult> {
    let mut result = SyncResult::default();
    sync_into(db, target, recent_only, &mut result).await?;
    Ok(result)
}

/// Runs one server's synchronization, counting into `result` as rows are saved so
/// that a failure halfway still reports what was stored.
async fn sync_into(
    db: &Database,
    target: &SyncTarget,
    recent_only: bool,
    result: &mut SyncResult,
) -> JellyfinResult<()> {
    ensure_jellyfin_server(db, &target.server_id).await?;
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

    let server_id =
        verify_and_upsert_server(db, target, &info.id, &info.server_name, probe_latency_ms).await?;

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
        upsert_user(db, &server_id, &user_jf_id, &username, last_active).await?;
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
    let all_items: Vec<&Item> = catalog.iter().map(|(item, _)| item).collect();
    if is_authoritative_full_sync {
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
        reconcile_presence(db, &server_id, &all_items).await?;
    }

    if result.media > 0 && (!libraries_ok || libraries.is_empty()) {
        result.warnings.push(MISSING_LIBRARIES_WARNING.to_owned());
    }

    Ok(())
}

/// Synchronizes all active Jellyfin servers configured in `Server` (up to 4 concurrently),
/// falling back to `JELLYFIN_URL` / `JELLYFIN_API_KEY` env vars when none exist,
/// and records the aggregate sync health snapshot in `SystemHealthState`.
pub async fn sync_all_servers(db: &Database, recent_only: bool) -> JellyfinResult<SyncResult> {
    // Scheduled and manual runs may coincide: they wait for each other instead of
    // competing for the same rows and overwriting each other's reported result.
    static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _running = RUNNING.lock().await;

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
                    SyncResult::default(),
                    Err(JellyfinError::Sync("sync semaphore closed".to_owned())),
                );
            };
            let begin = Instant::now();
            let mut result = SyncResult::default();
            let outcome = sync_into(&db_clone, &target, recent_only, &mut result).await;
            let duration_ms = i64::try_from(begin.elapsed().as_millis()).unwrap_or(i64::MAX);
            (target, duration_ms, result, outcome)
        });
    }

    let mut combined = SyncResult::default();
    let mut failures: Vec<String> = Vec::new();
    let mut outcomes: Vec<serde_json::Value> = Vec::with_capacity(target_count);

    while let Some(joined) = join_set.join_next().await {
        match joined {
            Ok((target, duration_ms, result, outcome)) => {
                let finished_at = format_utc(Utc::now());
                let mut entry = serde_json::json!({
                    "serverId": target.server_id,
                    "name": target.name,
                    "durationMs": duration_ms,
                    "users": result.users,
                    "media": result.media,
                    "lastFinishedAt": finished_at,
                    "status": if outcome.is_ok() { "ok" } else { "error" },
                });
                if !result.warnings.is_empty() {
                    entry["warnings"] = serde_json::json!(result.warnings);
                }
                match outcome {
                    Ok(()) => entry["lastSuccessAt"] = serde_json::json!(finished_at),
                    Err(err) => failures.push(format!("server {}: {err}", target.server_id)),
                }
                outcomes.push(entry);
                combined.users += result.users;
                combined.media += result.media;
                combined.warnings.extend(result.warnings);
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
    const HEALTH_UPSERT_SQLITE: &str = r#"INSERT INTO "SystemHealthState" ("id", "sync", "updatedAt") VALUES ('global', ?, ?) ON CONFLICT("id") DO UPDATE SET "sync"=excluded."sync", "updatedAt"=excluded."updatedAt""#;
    const HEALTH_UPSERT_POSTGRES: &str = r#"INSERT INTO "SystemHealthState" ("id", "sync", "updatedAt") VALUES ('global', CAST($1 AS JSONB), $2) ON CONFLICT("id") DO UPDATE SET "sync"=excluded."sync", "updatedAt"=excluded."updatedAt""#;

    let finished_at = Utc::now();
    let finished = format_utc(finished_at);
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
    let recorded = match db {
        Database::Sqlite(pool) => sqlx::query(HEALTH_UPSERT_SQLITE)
            .bind(&sync_json)
            .bind(&finished)
            .execute(pool)
            .await
            .map(|_| ()),
        Database::Postgres(pool) => sqlx::query(HEALTH_UPSERT_POSTGRES)
            .bind(&sync_json)
            .bind(finished_at)
            .execute(pool)
            .await
            .map(|_| ()),
    };
    if let Err(err) = recorded {
        tracing::warn!(error = %err, "record Jellyfin sync state");
    }
}

/// Generates a deterministic `prefix_<32-hex>` identifier from SHA-256(value)[..16].
pub(crate) fn stable_id(prefix: &str, value: &str) -> String {
    let hex = sha256_hex(value.as_bytes());
    format!("{prefix}_{}", &hex[..32])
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

/// Refuses a server registered under another provider before its address and key
/// are used as if it were Jellyfin.
async fn ensure_jellyfin_server(db: &Database, server_id: &str) -> JellyfinResult<()> {
    let sql = db.bind(r#"SELECT "provider" FROM "Server" WHERE "id"=?"#);
    let provider: Option<String> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .fetch_optional(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .fetch_optional(pool)
                .await?
        }
    };
    match provider {
        Some(kind) if kind != ProviderKind::Jellyfin.as_str() => Err(JellyfinError::Sync(format!(
            "server {server_id} uses provider {kind}, not jellyfin"
        ))),
        _ => Ok(()),
    }
}

/// Loads active Jellyfin servers; other providers need their own synchronization.
async fn load_active_targets(db: &Database) -> JellyfinResult<Vec<SyncTarget>> {
    let sql = r#"SELECT "id", "jellyfinServerId", "name", "url", COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "isActive" = TRUE AND "provider" = 'jellyfin'"#;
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

fn parse_user_last_active(last_activity: &str, last_login: &str) -> Option<DateTime<Utc>> {
    for raw in [last_activity, last_login] {
        if raw.is_empty() {
            continue;
        }
        if let Ok(parsed) = DateTime::parse_from_rfc3339(raw)
            && parsed.year() > 2000
        {
            return Some(parsed.with_timezone(&Utc));
        }
    }
    None
}

pub(super) fn first_non_empty(values: &[&str]) -> String {
    for v in values {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    String::new()
}
