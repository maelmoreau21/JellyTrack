//! Administrative user duplicate detection, orphan SSO cleanup, merging,
//! deleted-user pruning against Jellyfin, and single-user deletion routes.
//!
//! Mirrors Go's `adminUserDuplicates`, `adminUserMerge`, `adminUserSyncDeleted`,
//! and `adminDeleteUser` in `internal/api/admin_handlers.go`.

use std::collections::HashSet;
use std::time::Duration;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::Response;
use jellytrack_auth::{
    Principal, UserError, delete_user as repo_delete_user, detect_duplicates,
    merge_users as repo_merge_users,
};
use jellytrack_db::Database;
use jellytrack_jellyfin::Client as JellyfinClient;
use serde::Deserialize;
use serde_json::json;
use tracing::error;

use crate::audit::record_audit;
use crate::responses::{json_error, json_response, server_error};
use crate::state::AppState;

const MAX_SMALL_BODY: usize = 4_096;
const USER_SYNC_TIMEOUT: Duration = Duration::from_secs(10);

/// `GET /api/admin/users/duplicates` — detects same-server duplicate accounts.
pub async fn get_user_duplicates(State(state): State<AppState>) -> Response {
    match detect_duplicates(&state.db).await {
        Ok(dups) => {
            let count = dups.len();
            json_response(
                StatusCode::OK,
                &json!({ "duplicates": dups, "count": count }),
            )
        }
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de détecter les doublons.",
        ),
    }
}

/// `POST /api/admin/users/duplicates` — deletes orphan `oidc-*` user accounts
/// with zero playback history and zero active streams.
pub async fn cleanup_orphan_sso_users(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
) -> Response {
    let sql = r#"DELETE FROM "User"
                 WHERE "jellyfinUserId" LIKE 'oidc-%'
                   AND NOT EXISTS (SELECT 1 FROM "PlaybackHistory" p WHERE p."userId"="User"."id")
                   AND NOT EXISTS (SELECT 1 FROM "ActiveStream" a WHERE a."userId"="User"."id")"#;

    let deleted: u64 = match &state.db {
        Database::Sqlite(pool) => match sqlx::query(sql).execute(pool).await {
            Ok(res) => res.rows_affected(),
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de nettoyer les comptes SSO orphelins.",
                );
            }
        },
        Database::Postgres(pool) => match sqlx::query(sql).execute(pool).await {
            Ok(res) => res.rows_affected(),
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de nettoyer les comptes SSO orphelins.",
                );
            }
        },
    };

    let details = json!({ "deletedCount": deleted });
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        "admin.users.cleanup_orphan_sso",
        None,
        Some(&details),
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({ "success": true, "deletedCount": deleted }),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergeBody {
    source_user_id: String,
    target_user_id: String,
}

/// `POST /api/admin/users/merge` — atomically merges two same-server accounts.
pub async fn merge_users(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    body: Bytes,
) -> Response {
    if body.len() > MAX_SMALL_BODY {
        return json_error(
            StatusCode::BAD_REQUEST,
            "sourceUserId et targetUserId requis.",
        );
    }
    let Ok(parsed) = serde_json::from_slice::<MergeBody>(&body) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "sourceUserId et targetUserId requis.",
        );
    };
    if parsed.source_user_id.trim().is_empty() || parsed.target_user_id.trim().is_empty() {
        return json_error(
            StatusCode::BAD_REQUEST,
            "sourceUserId et targetUserId requis.",
        );
    }

    let actor_id = principal
        .as_ref()
        .map(|Extension(p)| p.jellyfin_user_id.as_str());
    let actor_name = principal.as_ref().map(|Extension(p)| p.username.as_str());

    match repo_merge_users(
        &state.db,
        &parsed.source_user_id,
        &parsed.target_user_id,
        actor_id,
        actor_name,
    )
    .await
    {
        Ok(res) => json_response(StatusCode::OK, &json!({ "success": true, "result": res })),
        Err(err) => json_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    }
}

/// `POST /api/admin/users/sync-deleted` — prunes local users that no longer
/// exist on their active Jellyfin servers.
pub async fn sync_deleted_users(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
) -> Response {
    let sql = r#"SELECT "id", "url", COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "isActive" = TRUE"#;
    let targets: Result<Vec<(String, String, String)>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await,
    };
    let Ok(targets) = targets else {
        return server_error("Impossible de lire les serveurs.");
    };

    let mut pruned: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for (server_id, url, api_key) in targets {
        // Servers without a key or with a forbidden address are not synchronized at all.
        let Ok(client) = JellyfinClient::new(&url, &api_key) else {
            continue;
        };
        let Some(remote_ids) = fetch_remote_user_ids(&client).await else {
            skipped.push(server_id);
            continue;
        };
        match prune_server_users(&state.db, &server_id, &remote_ids).await {
            Ok(names) => pruned.extend(names),
            Err(err) => {
                error!(server = %server_id, error = %err, "prune deleted Jellyfin users failed");
                skipped.push(server_id);
            }
        }
    }

    let total_pruned = pruned.len();
    let result = json!({
        "totalPruned": total_pruned,
        "prunedUsers": pruned,
        "skippedServers": skipped,
    });
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        "USER_PRUNE_SYNC",
        None,
        Some(&result),
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({
            "success": true,
            "message": format!(
                "Pruning complete. Removed {total_pruned} user(s) not found in Jellyfin."
            ),
            "result": result,
        }),
    )
}

/// Lists the account IDs of a server, or `None` when the answer cannot be trusted:
/// Jellyfin always has an account, so an empty list must never delete anyone.
async fn fetch_remote_user_ids(client: &JellyfinClient) -> Option<HashSet<String>> {
    let users = tokio::time::timeout(USER_SYNC_TIMEOUT, client.authentication_users())
        .await
        .ok()?
        .ok()?;
    let ids: HashSet<String> = users
        .iter()
        .map(|user| compact_id(&user.id))
        .filter(|id| !id.is_empty())
        .collect();
    (!ids.is_empty()).then_some(ids)
}

fn compact_id(id: &str) -> String {
    id.replace('-', "").to_ascii_lowercase()
}

/// Deletes the accounts of `server_id` missing from `remote_ids` and returns their names.
async fn prune_server_users(
    db: &Database,
    server_id: &str,
    remote_ids: &HashSet<String>,
) -> Result<Vec<String>, sqlx::Error> {
    let sql = db.bind(
        r#"SELECT "id", "jellyfinUserId", "username" FROM "User" WHERE "serverId"=? AND NOT "jellyfinUserId" LIKE 'oidc-%'"#,
    );
    let local_users: Vec<(String, String, String)> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .fetch_all(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(server_id)
                .fetch_all(pool)
                .await?
        }
    };
    let (ids, names): (Vec<String>, Vec<String>) = local_users
        .into_iter()
        .filter(|(_, remote_id, _)| !remote_ids.contains(&compact_id(remote_id)))
        .map(|(id, _, name)| (id, name))
        .unzip();
    delete_users_atomic(db, &ids).await?;
    Ok(names)
}

async fn delete_users_atomic(db: &Database, ids: &[String]) -> Result<(), sqlx::Error> {
    if ids.is_empty() {
        return Ok(());
    }
    let queries = [
        db.bind(r#"DELETE FROM "ActiveStream" WHERE "userId"=?"#),
        db.bind(r#"DELETE FROM "PlaybackHistory" WHERE "userId"=?"#),
        db.bind(r#"DELETE FROM "User" WHERE "id"=?"#),
    ];

    match db {
        Database::Sqlite(pool) => {
            let mut tx = pool.begin().await?;
            for id in ids {
                for q in &queries {
                    sqlx::query(sqlx::AssertSqlSafe(&**q))
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            tx.commit().await?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await?;
            for id in ids {
                for q in &queries {
                    sqlx::query(sqlx::AssertSqlSafe(&**q))
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            tx.commit().await?;
        }
    }
    Ok(())
}

/// `DELETE /api/admin/users/{id}` — deletes an unambiguous user account.
pub async fn delete_user(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    AxumPath(user_id): AxumPath<String>,
) -> Response {
    if user_id.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "id utilisateur requis.");
    }

    match repo_delete_user(&state.db, &user_id).await {
        Ok(()) => {}
        Err(UserError::NotFound) => {
            return json_error(StatusCode::NOT_FOUND, "Utilisateur introuvable.");
        }
        Err(UserError::Ambiguous) => {
            return json_error(
                StatusCode::CONFLICT,
                "Ce compte existe sur plusieurs serveurs. Sélectionnez-le depuis la liste des utilisateurs.",
            );
        }
        Err(_) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de supprimer l'utilisateur.",
            );
        }
    }

    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        "USER_DELETE",
        Some(&user_id),
        None,
    )
    .await;

    json_response(StatusCode::OK, &json!({ "success": true }))
}
