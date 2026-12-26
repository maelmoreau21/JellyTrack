//! Per-user library access enforcement and short-TTL caching.
//!
//! Mirrors Go's `internal/api/library_access.go`: unavailable or ambiguous
//! server permissions fail closed (`1=0`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jellytrack_auth::{
    AccountIdentity, Principal, jellyfin_id_forms, resolve_account, same_jellyfin_id,
};
use jellytrack_core::provider::{
    MediaServerProvider, ProviderCredentials, ProviderKind, ProviderLibrary, ProviderUserAccess,
};
use jellytrack_db::Database;
use jellytrack_jellyfin::ProviderRegistry;
use sha2::{Digest, Sha256};

use crate::responses::first_non_empty;
use crate::state::AppState;

const LIBRARY_CACHE_TTL: Duration = Duration::from_secs(10);
const MAX_LIBRARY_CACHE_ENTRIES: usize = 512;
const PROVIDER_ACCESS_TIMEOUT: Duration = Duration::from_secs(5);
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

/// Server whose permissions decide what an account may see.
struct AccessTarget {
    account: AccountIdentity,
    provider: ProviderKind,
    address: String,
    api_key: String,
    updated_at: String,
}

/// Returns the cached (10s TTL) library access SQL predicate for the active principal.
///
/// Never caches fail-closed (`1=0`) outcomes.
pub async fn library_access_clause(
    state: &AppState,
    principal: Option<&Principal>,
    alias: &str,
) -> SqlFilterClause {
    let Some(p) = principal.filter(|p| !p.is_admin()) else {
        return SqlFilterClause::allow_all();
    };
    let Some(target) = load_access_target(&state.db, p).await else {
        return SqlFilterClause::deny_all();
    };

    let mut hasher = Sha256::new();
    for part in [
        target.account.server_id.as_str(),
        target.account.jellyfin_user_id.as_str(),
        target.address.as_str(),
        target.api_key.as_str(),
        target.updated_at.as_str(),
    ] {
        hasher.update(part.as_bytes());
        hasher.update(b"\0");
    }
    let cache_key = hex::encode(hasher.finalize());

    if let Some(hit) = state.library_cache.get(&cache_key, alias) {
        return hit;
    }

    let fresh = verified_clause(target, MEDIA_ALIAS_PLACEHOLDER)
        .await
        .unwrap_or_else(SqlFilterClause::deny_all);
    if fresh.clause != "1=0" {
        state.library_cache.store(cache_key, &fresh);
    }

    SqlFilterClause {
        clause: fresh.clause.replace(MEDIA_ALIAS_PLACEHOLDER, alias),
        args: fresh.args,
    }
}

/// Evaluates fresh library access permissions without using the cross-request cache.
///
/// Mirrors Go's `Handler.libraryAccessClauseFresh(r, alias)`.
pub async fn library_access_clause_fresh(
    state: &AppState,
    principal: Option<&Principal>,
    alias: &str,
) -> SqlFilterClause {
    let Some(p) = principal.filter(|p| !p.is_admin()) else {
        return SqlFilterClause::allow_all();
    };
    let Some(target) = load_access_target(&state.db, p).await else {
        return SqlFilterClause::deny_all();
    };
    verified_clause(target, alias)
        .await
        .unwrap_or_else(SqlFilterClause::deny_all)
}

/// Finds the account's active server and the key to query it with.
async fn load_access_target(db: &Database, principal: &Principal) -> Option<AccessTarget> {
    if principal.auth_server_id.is_empty() || principal.jellyfin_user_id.is_empty() {
        return None;
    }
    let account = resolve_account(db, principal).await.ok()?;

    let sql = db.bind(
        r#"SELECT "provider", "url", COALESCE("jellyfinApiKey", ''), CAST("updatedAt" AS TEXT) FROM "Server" WHERE "id"=? AND "isActive"=TRUE"#,
    );
    let row: Option<(String, String, String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(&account.server_id)
            .fetch_optional(pool)
            .await
            .ok()?,
        Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(&account.server_id)
            .fetch_optional(pool)
            .await
            .ok()?,
    };
    let (provider, address, mut api_key, updated_at) = row?;

    let env_url = std::env::var("JELLYFIN_URL").unwrap_or_default();
    if address
        .trim_end_matches('/')
        .eq_ignore_ascii_case(env_url.trim_end_matches('/'))
    {
        let env_k1 = std::env::var("JELLYFIN_API_KEY").ok();
        let env_k2 = std::env::var("JELLYTRACK_JELLYFIN_API_KEY").ok();
        api_key = first_non_empty(&[env_k1.as_deref(), env_k2.as_deref(), Some(&api_key)]);
    }

    Some(AccessTarget {
        account,
        provider: provider.parse().ok()?,
        address,
        api_key,
        updated_at,
    })
}

/// Asks the server for the account's permissions; `None` when they cannot be verified.
async fn verified_clause(target: AccessTarget, alias: &str) -> Option<SqlFilterClause> {
    let provider = ProviderRegistry::open(
        target.provider,
        &ProviderCredentials {
            base_url: target.address,
            api_key: target.api_key,
        },
    )
    .ok()?;
    let access = verified_user_access(&*provider, &target.account.jellyfin_user_id).await?;

    let scope = format!(r#"{alias}."serverId"=?"#);
    let mut args = vec![target.account.server_id];
    if access.all_libraries {
        return Some(SqlFilterClause {
            clause: scope,
            args,
        });
    }

    let libraries = tokio::time::timeout(PROVIDER_ACCESS_TIMEOUT, provider.libraries())
        .await
        .ok()?
        .ok()?;
    let names = allowed_library_names(&access.library_ids, libraries);
    if names.is_empty() {
        return None;
    }

    let marks = vec!["?"; names.len()].join(",");
    args.extend(names);
    Some(SqlFilterClause {
        clause: format!(r#"{scope} AND {alias}."libraryName" IN ({marks})"#),
        args,
    })
}

/// Reads the current permissions of `user_id`, or `None` when the server does not
/// answer in time, answers for someone else, or reports a disabled account.
pub(crate) async fn verified_user_access(
    provider: &dyn MediaServerProvider,
    user_id: &str,
) -> Option<ProviderUserAccess> {
    let access = tokio::time::timeout(PROVIDER_ACCESS_TIMEOUT, provider.user_access(user_id))
        .await
        .ok()?
        .ok()?;
    let same_user = !user_id.is_empty() && same_jellyfin_id(user_id, &access.user_id);
    (same_user && !access.disabled).then_some(access)
}

/// Media only store the library name, so a name shared with a forbidden library
/// is refused.
fn allowed_library_names(allowed_ids: &[String], libraries: Vec<ProviderLibrary>) -> Vec<String> {
    let allowed: HashSet<String> = allowed_ids
        .iter()
        .flat_map(|id| jellyfin_id_forms(id))
        .collect();
    let mut names: BTreeMap<String, bool> = BTreeMap::new();
    for library in libraries {
        let permitted = jellyfin_id_forms(&library.id)
            .iter()
            .any(|form| allowed.contains(form));
        names
            .entry(library.name)
            .and_modify(|all| *all &= permitted)
            .or_insert(permitted);
    }
    names
        .into_iter()
        .filter_map(|(name, permitted)| (permitted && !name.is_empty()).then_some(name))
        .collect()
}
