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
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use jellytrack_auth::{
    Principal, UserError, delete_user as repo_delete_user, detect_duplicates,
    merge_users as repo_merge_users,
};
use jellytrack_core::security::validate_safe_server_url;
use jellytrack_db::Database;
use serde::Deserialize;
use serde_json::json;
use tracing::error;

use crate::audit::record_audit;
use crate::responses::{json_error, json_response};
use crate::state::AppState;

const MAX_SMALL_BODY: usize = 4_096;
const USER_SYNC_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_JELLYFIN_USERS_BODY: usize = 16 << 20;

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
    headers: HeaderMap,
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
        &headers,
        None,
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

#[derive(Deserialize)]
struct JellyfinRemoteUser {
    #[serde(rename = "Id")]
    id: String,
}

/// `POST /api/admin/users/sync-deleted` — prunes local users that no longer
/// exist on their active Jellyfin servers.
#[allow(clippy::too_many_lines)]
pub async fn sync_deleted_users(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
) -> Response {
    let sql = r#"SELECT "id", "url", "jellyfinApiKey" FROM "Server" WHERE "isActive" = TRUE"#;
    let targets: Vec<(String, String, Option<String>)> = match &state.db {
        Database::Sqlite(pool) => match sqlx::query_as(sql).fetch_all(pool).await {
            Ok(rows) => rows,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les serveurs.",
                );
            }
        },
        Database::Postgres(pool) => match sqlx::query_as(sql).fetch_all(pool).await {
            Ok(rows) => rows,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Impossible de lire les serveurs.",
                );
            }
        },
    };

    let Ok(client) = reqwest::Client::builder()
        .timeout(USER_SYNC_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
    else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de contacter Jellyfin.",
        );
    };

    let mut total_pruned: usize = 0;
    let mut pruned_usernames: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();

    for (srv_id, srv_url, api_key) in targets {
        let Some(key) = api_key.as_deref().filter(|k| !k.is_empty()) else {
            continue;
        };
        let Ok(safe_url) = validate_safe_server_url(&srv_url) else {
            continue;
        };
        let endpoint = format!("{}/Users", safe_url.as_str().trim_end_matches('/'));
        let resp = match client
            .get(&endpoint)
            .header("X-Emby-Token", key)
            .send()
            .await
        {
            Ok(resp) if resp.status() == reqwest::StatusCode::OK => resp,
            _ => {
                skipped.push(srv_id);
                continue;
            }
        };

        let Ok(bytes) = resp.bytes().await else {
            skipped.push(srv_id);
            continue;
        };
        if bytes.len() > MAX_JELLYFIN_USERS_BODY {
            skipped.push(srv_id);
            continue;
        }
        let Ok(j_users) = serde_json::from_slice::<Vec<JellyfinRemoteUser>>(&bytes) else {
            skipped.push(srv_id);
            continue;
        };

        let valid_ids: HashSet<String> = j_users
            .into_iter()
            .map(|u| u.id.replace('-', "").to_ascii_lowercase())
            .filter(|id| !id.is_empty())
            .collect();

        // Jellyfin always has at least one account. Never wipe on an empty answer.
        if valid_ids.is_empty() {
            skipped.push(srv_id);
            continue;
        }

        let local_sql = state.db.bind(
            r#"SELECT "id", "jellyfinUserId", "username" FROM "User" WHERE "serverId"=? AND NOT "jellyfinUserId" LIKE 'oidc-%'"#,
        );
        let local_users: Vec<(String, String, String)> = match &state.db {
            Database::Sqlite(pool) => sqlx::query_as(&local_sql)
                .bind(&srv_id)
                .fetch_all(pool)
                .await
                .unwrap_or_default(),
            Database::Postgres(pool) => sqlx::query_as(&local_sql)
                .bind(&srv_id)
                .fetch_all(pool)
                .await
                .unwrap_or_default(),
        };

        let mut to_delete = Vec::new();
        let mut names = Vec::new();
        for (uid, juid, uname) in local_users {
            let norm = juid.replace('-', "").to_ascii_lowercase();
            if !valid_ids.contains(&norm) {
                to_delete.push(uid);
                names.push(uname);
            }
        }

        if let Err(err) = delete_users_atomic(&state.db, &to_delete).await {
            error!(server = %srv_id, error = %err, "prune deleted Jellyfin users failed");
            skipped.push(srv_id);
            continue;
        }
        total_pruned += to_delete.len();
        pruned_usernames.extend(names);
    }

    let result = json!({
        "totalPruned": total_pruned,
        "prunedUsers": pruned_usernames,
        "skippedServers": skipped,
    });
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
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
                    sqlx::query(q).bind(id).execute(&mut *tx).await?;
                }
            }
            tx.commit().await?;
        }
        Database::Postgres(pool) => {
            let mut tx = pool.begin().await?;
            for id in ids {
                for q in &queries {
                    sqlx::query(q).bind(id).execute(&mut *tx).await?;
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
    headers: HeaderMap,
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
        &headers,
        None,
        "USER_DELETE",
        Some(&user_id),
        None,
    )
    .await;

    json_response(StatusCode::OK, &json!({ "success": true }))
}
