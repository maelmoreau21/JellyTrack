//! Personal multi-account Wrapped (`/api/me/wrapped`) and server-admin own-server
//! endpoints (`/api/me/server`, `/api/me/server/sync`).
//!
//! Mirrors Go's `internal/api/personal_accounts.go`.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::{AuthenticatedPrincipal, Principal, linked_accounts};
use jellytrack_core::provider::ProviderCredentials;
use jellytrack_db::Database;
use jellytrack_jellyfin::{ProviderRegistry, SyncTarget, sync_one};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::library_access::{SqlFilterClause, library_access_clause_fresh, verified_user_access};
use crate::responses::{json_error, json_response, query_map};
use crate::routes::analytics_history::wrapped::{
    WrappedTarget, personal_wrapped_available, private_no_store, wrapped_accounts,
};
use crate::state::AppState;

const LINKED_ACCOUNTS_POLICY_TIMEOUT: Duration = Duration::from_secs(12);
const LINKED_ACCOUNTS_MAX_CONCURRENCY: usize = 4;
const MAX_LINKED_ACCOUNTS: usize = 8;

/// `GET /api/me/wrapped` (user-protected): aggregates Wrapped across the user's
/// explicitly linked accounts after freshly verifying each account's Jellyfin library policy.
pub async fn personal_wrapped(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    if let Err(resp) = personal_wrapped_available(&state, &query, &principal).await {
        return resp;
    }

    let Ok(accounts) = linked_accounts(&state.db, &principal).await else {
        return json_error(StatusCode::FORBIDDEN, "Compte Jellyfin vérifiable requis.");
    };
    if accounts.is_empty() {
        return json_error(StatusCode::FORBIDDEN, "Compte Jellyfin vérifiable requis.");
    }
    if accounts.len() > MAX_LINKED_ACCOUNTS {
        return json_error(
            StatusCode::CONFLICT,
            "Dissociez des comptes pour respecter la limite de huit.",
        );
    }

    let semaphore = Arc::new(Semaphore::new(LINKED_ACCOUNTS_MAX_CONCURRENCY));
    let mut join_set = JoinSet::new();

    for (idx, account) in accounts.iter().cloned().enumerate() {
        let sem = Arc::clone(&semaphore);
        let st = state.clone();
        join_set.spawn(async move {
            let fut = async {
                let Ok(_permit) = sem.acquire_owned().await else {
                    return SqlFilterClause::deny_all();
                };
                let identity = Principal {
                    role: "user".to_owned(),
                    username: account.username,
                    auth_server_id: account.server_id,
                    jellyfin_user_id: account.jellyfin_user_id,
                    identity_version: 2,
                    ..Principal::default()
                };
                library_access_clause_fresh(&st, Some(&identity), "m").await
            };
            let policy = tokio::time::timeout(LINKED_ACCOUNTS_POLICY_TIMEOUT, fut)
                .await
                .unwrap_or_else(|_| SqlFilterClause::deny_all());
            (idx, policy)
        });
    }

    let mut policies = vec![SqlFilterClause::deny_all(); accounts.len()];
    while let Some(res) = join_set.join_next().await {
        if let Ok((idx, policy)) = res
            && idx < policies.len()
        {
            policies[idx] = policy;
        }
    }

    let mut clauses = Vec::with_capacity(accounts.len());
    let mut args = Vec::new();
    let mut included: Vec<Value> = Vec::with_capacity(accounts.len());

    for (idx, account) in accounts.iter().enumerate() {
        let access = &policies[idx];
        if access.clause == "1=0" {
            return json_error(
                StatusCode::FORBIDDEN,
                "Les droits d’un compte associé ne sont pas vérifiables. Dissociez-le ou rétablissez sa connexion.",
            );
        }
        clauses.push(format!(
            r#"(p."userId"=? AND p."serverId"=? AND ({}))"#,
            access.clause
        ));
        args.push(account.id.clone());
        args.push(account.server_id.clone());
        args.extend(access.args.iter().cloned());
        included.push(json!({
            "serverId": account.server_id,
            "serverName": account.server_name,
            "username": account.username,
        }));
    }

    let combined_scope = SqlFilterClause {
        clause: clauses.join(" OR "),
        args,
    };
    private_no_store(
        wrapped_accounts(
            &state,
            &query,
            WrappedTarget {
                uid: "me",
                username: &principal.username,
                jellyfin_user_id: "",
                server_id: "",
            },
            &combined_scope,
            Some(Value::Array(included)),
        )
        .await,
    )
}

type OwnServerStatsRow = (String, String, i64, i64, i64);

/// `GET /api/me/server` (user-protected): returns stats for the server administered by
/// this server-admin principal.
pub async fn own_server(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
) -> Response {
    let target = match verify_own_server_admin(&state, &principal).await {
        Ok(t) => t,
        Err(resp) => return resp,
    };

    let sql = state.db.bind(
        r#"SELECT s."id", s."name",
 CAST((SELECT COUNT(*) FROM "User" u WHERE u."serverId"=s."id") AS BIGINT) AS "users",
 CAST((SELECT COUNT(*) FROM "Media" m WHERE m."serverId"=s."id") AS BIGINT) AS "media",
 CAST((SELECT COUNT(*) FROM "PlaybackHistory" p WHERE p."serverId"=s."id") AS BIGINT) AS "plays"
 FROM "Server" s WHERE s."id"=?"#,
    );

    let rows_res: Result<Vec<OwnServerStatsRow>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(&target.server_id)
                .fetch_all(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(&target.server_id)
                .fetch_all(pool)
                .await
        }
    };

    let Ok(rows) = rows_res else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Lecture impossible.");
    };

    let servers: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, users, media, plays)| {
            json!({
                "id": id,
                "name": name,
                "users": users,
                "media": media,
                "plays": plays,
            })
        })
        .collect();

    json_response(StatusCode::OK, &json!({ "servers": servers }))
}

/// `POST /api/me/server/sync` (user-protected): triggers a Jellyfin catalog sync for the
/// server administered by this server-admin principal.
pub async fn own_server_sync(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
) -> Response {
    let target = match verify_own_server_admin(&state, &principal).await {
        Ok(t) => t,
        Err(resp) => return resp,
    };

    let sync_res = sync_one(&state.db, &target, false).await;
    state.clear_library_access_cache();

    match sync_res {
        Ok(result) => json_response(StatusCode::OK, &result),
        Err(_) => json_error(
            StatusCode::BAD_GATEWAY,
            "Synchronisation du serveur échouée.",
        ),
    }
}

async fn verify_own_server_admin(
    state: &AppState,
    principal: &Principal,
) -> Result<SyncTarget, Response> {
    if principal.auth_server_id.is_empty() || !principal.can_admin_server(&principal.auth_server_id)
    {
        return Err(json_error(
            StatusCode::FORBIDDEN,
            "Droits administrateur du serveur requis.",
        ));
    }

    let sql = state.db.bind(
        r#"SELECT "provider", "id", "jellyfinServerId", "name", "url", COALESCE("jellyfinApiKey", '') FROM "Server" WHERE "id"=? AND "isActive"=TRUE"#,
    );
    let row: Option<(String, String, String, String, String, String)> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(&principal.auth_server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(&principal.auth_server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };

    let Some((kind, id, jid, name, address, key)) = row else {
        return Err(json_error(StatusCode::NOT_FOUND, "Serveur indisponible."));
    };

    let credentials = ProviderCredentials {
        base_url: address.clone(),
        api_key: key.clone(),
    };
    let Some(provider) = kind
        .parse()
        .ok()
        .and_then(|kind| ProviderRegistry::open(kind, &credentials).ok())
    else {
        return Err(json_error(StatusCode::FORBIDDEN, "Droits invérifiables."));
    };

    let access = verified_user_access(&*provider, &principal.jellyfin_user_id).await;
    if !access.is_some_and(|access| access.administrator) {
        return Err(json_error(
            StatusCode::FORBIDDEN,
            "Droits administrateur révoqués ou invérifiables.",
        ));
    }

    Ok(SyncTarget {
        server_id: id,
        jellyfin_id: jid,
        name,
        base_url: address,
        api_key: key,
    })
}
