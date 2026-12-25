//! Per-user Jellyfin library access enforcement and short-TTL caching.
//!
//! Mirrors Go's `internal/api/library_access.go`: unavailable or ambiguous
//! Jellyfin permissions fail closed (`1=0`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jellytrack_auth::{Principal, jellyfin_id_forms, resolve_account};
use jellytrack_db::Database;
use jellytrack_jellyfin::Client as JellyfinClient;
use sha2::{Digest, Sha256};

use crate::responses::first_non_empty;
use crate::state::AppState;

const LIBRARY_CACHE_TTL: Duration = Duration::from_secs(10);
const MAX_LIBRARY_CACHE_ENTRIES: usize = 512;
const JELLYFIN_ACCESS_TIMEOUT: Duration = Duration::from_secs(5);
const MEDIA_ALIAS_PLACEHOLDER: &str = "__library_media__";

/// Parameterized SQL predicate restricting queries to authorized server/libraries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlFilterClause {
    /// SQL boolean expression using positional `?` placeholders.
    pub clause: String,
    /// Positional string arguments matching the `?` placeholders in `clause`.
    pub args: Vec<String>,
}

impl SqlFilterClause {
    /// Allows all rows (`1=1`).
    pub fn allow_all() -> Self {
        Self {
            clause: "1=1".to_owned(),
            args: Vec::new(),
        }
    }

    /// Denies all rows (`1=0`).
    pub fn deny_all() -> Self {
        Self {
            clause: "1=0".to_owned(),
            args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
struct LibraryCacheEntry {
    clause: String,
    args: Vec<String>,
    expires: Instant,
}

/// Thread-safe bounded TTL cache for non-admin library access predicates.
#[derive(Debug, Clone, Default)]
pub struct LibraryAccessCache {
    inner: Arc<Mutex<HashMap<String, LibraryCacheEntry>>>,
}

impl LibraryAccessCache {
    fn get(&self, key: &str, alias: &str) -> Option<SqlFilterClause> {
        let guard = self.inner.lock().ok()?;
        let entry = guard.get(key)?;
        if Instant::now() < entry.expires {
            Some(SqlFilterClause {
                clause: entry.clause.replace(MEDIA_ALIAS_PLACEHOLDER, alias),
                args: entry.args.clone(),
            })
        } else {
            None
        }
    }

    fn store(&self, key: String, filter: &SqlFilterClause) {
        if let Ok(mut guard) = self.inner.lock() {
            if guard.len() > MAX_LIBRARY_CACHE_ENTRIES {
                guard.clear();
            }
            guard.insert(
                key,
                LibraryCacheEntry {
                    clause: filter.clause.clone(),
                    args: filter.args.clone(),
                    expires: Instant::now() + LIBRARY_CACHE_TTL,
                },
            );
        }
    }

    /// Clears all cached library access entries.
    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.clear();
        }
    }
}

/// Returns the cached (10s TTL) library access SQL predicate for the active principal.
///
/// Never caches fail-closed (`1=0`) outcomes.
pub async fn library_access_clause(
    state: &AppState,
    principal: Option<&Principal>,
    alias: &str,
) -> SqlFilterClause {
    let Some(p) = principal else {
        return SqlFilterClause::allow_all();
    };
    if p.is_admin() {
        return SqlFilterClause::allow_all();
    }

    let Ok(identity) = resolve_account(&state.db, p).await else {
        return SqlFilterClause::deny_all();
    };

    let server_sql = state.db.bind(
        r#"SELECT "url", COALESCE("jellyfinApiKey", ''), CAST("updatedAt" AS TEXT) FROM "Server" WHERE "id"=? AND "isActive"=TRUE"#,
    );
    let server_row: Option<(String, String, String)> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(&server_sql)
            .bind(&identity.server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(&server_sql)
            .bind(&identity.server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let Some((address, key, updated)) = server_row else {
        return SqlFilterClause::deny_all();
    };

    let env_key = std::env::var("JELLYFIN_API_KEY").unwrap_or_default();
    let legacy_key = std::env::var("JELLYTRACK_JELLYFIN_API_KEY").unwrap_or_default();
    let mut hasher = Sha256::new();
    for part in [
        identity.server_id.as_str(),
        identity.jellyfin_user_id.as_str(),
        address.as_str(),
        key.as_str(),
        updated.as_str(),
        env_key.as_str(),
        legacy_key.as_str(),
    ] {
        hasher.update(part.as_bytes());
        hasher.update(b"\0");
    }
    let cache_key = hex::encode(hasher.finalize());

    if let Some(hit) = state.library_cache.get(&cache_key, alias) {
        return hit;
    }

    let fresh = library_access_clause_fresh(state, Some(p), MEDIA_ALIAS_PLACEHOLDER).await;
    if fresh.clause != "1=0" {
        state.library_cache.store(cache_key, &fresh);
    }

    SqlFilterClause {
        clause: fresh.clause.replace(MEDIA_ALIAS_PLACEHOLDER, alias),
        args: fresh.args,
    }
}

/// Evaluates fresh Jellyfin library access permissions without using the cross-request cache.
///
/// Mirrors Go's `Handler.libraryAccessClauseFresh(r, alias)`.
#[allow(clippy::too_many_lines)]
pub async fn library_access_clause_fresh(
    state: &AppState,
    principal: Option<&Principal>,
    alias: &str,
) -> SqlFilterClause {
    let Some(p) = principal else {
        return SqlFilterClause::allow_all();
    };
    if p.is_admin() {
        return SqlFilterClause::allow_all();
    }
    if p.auth_server_id.is_empty() || p.jellyfin_user_id.is_empty() {
        return SqlFilterClause::deny_all();
    }

    let Ok(identity) = resolve_account(&state.db, p).await else {
        return SqlFilterClause::deny_all();
    };

    let server_sql = state.db.bind(
        r#"SELECT "url", COALESCE("jellyfinApiKey", '') FROM "Server" WHERE "id"=? AND "isActive"=TRUE"#,
    );
    let server_row: Option<(String, String)> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(&server_sql)
            .bind(&identity.server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(&server_sql)
            .bind(&identity.server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let Some((address, mut key)) = server_row else {
        return SqlFilterClause::deny_all();
    };

    let env_url = std::env::var("JELLYFIN_URL").unwrap_or_default();
    if address
        .trim_end_matches('/')
        .eq_ignore_ascii_case(env_url.trim_end_matches('/'))
    {
        let env_k1 = std::env::var("JELLYFIN_API_KEY").ok();
        let env_k2 = std::env::var("JELLYTRACK_JELLYFIN_API_KEY").ok();
        let resolved = first_non_empty(&[env_k1.as_deref(), env_k2.as_deref(), Some(key.as_str())]);
        if !resolved.is_empty() {
            key = resolved;
        }
    }

    let Ok(client) = JellyfinClient::new(&address, &key) else {
        return SqlFilterClause::deny_all();
    };

    let user_res = tokio::time::timeout(
        JELLYFIN_ACCESS_TIMEOUT,
        client.authentication_user(&identity.jellyfin_user_id),
    )
    .await;
    let Ok(Ok(user)) = user_res else {
        return SqlFilterClause::deny_all();
    };
    if user.policy.is_disabled || !same_library_id(&identity.jellyfin_user_id, &user.id) {
        return SqlFilterClause::deny_all();
    }

    let mut args = vec![identity.server_id];
    let scope = format!(r#"{alias}."serverId"=?"#);
    if user.policy.enable_all_folders {
        return SqlFilterClause {
            clause: scope,
            args,
        };
    }

    let libs_res = tokio::time::timeout(JELLYFIN_ACCESS_TIMEOUT, client.libraries()).await;
    let Ok(Ok(libraries)) = libs_res else {
        return SqlFilterClause::deny_all();
    };

    let mut allowed: HashSet<String> = HashSet::new();
    for folder_id in &user.policy.enabled_folders {
        for form in jellyfin_id_forms(folder_id) {
            allowed.insert(form);
        }
    }

    let mut names: HashMap<String, bool> = HashMap::new();
    for lib in libraries {
        let mut permitted = false;
        for form in jellyfin_id_forms(&lib.id) {
            if allowed.contains(&form) {
                permitted = true;
            }
        }
        names
            .entry(lib.name)
            .and_modify(|prev| *prev = *prev && permitted)
            .or_insert(permitted);
    }

    let mut allowed_names: Vec<String> = names
        .into_iter()
        .filter_map(|(name, ok)| (ok && !name.is_empty()).then_some(name))
        .collect();
    allowed_names.sort();

    if allowed_names.is_empty() {
        return SqlFilterClause::deny_all();
    }

    let marks = vec!["?"; allowed_names.len()].join(",");
    args.extend(allowed_names);
    SqlFilterClause {
        clause: format!(r#"{scope} AND {alias}."libraryName" IN ({marks})"#),
        args,
    }
}

fn same_library_id(left: &str, right: &str) -> bool {
    let left_forms = jellyfin_id_forms(left);
    let right_forms = jellyfin_id_forms(right);
    for a in &left_forms {
        if !a.is_empty() && right_forms.iter().any(|b| a == b) {
            return true;
        }
    }
    false
}
