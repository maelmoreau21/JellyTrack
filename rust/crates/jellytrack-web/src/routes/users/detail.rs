//! HTTP handlers for `/api/users/{id}`, `/api/users/{id}/active-stream`,
//! and `/api/wrapped/{id}`.
//!
//! Mirrors Go's `internal/api/user_handlers.go` and delegates Wrapped
//! computation to canonical `crate::routes::analytics_history::wrapped`.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use chrono::NaiveDate;
use jellytrack_auth::{AuthenticatedPrincipal, Principal, resolve_account};
use jellytrack_db::{Database, api_time};
use serde_json::{Map, Value, json};

use crate::enrichment::{MediaLineage, MediaRef};
use crate::filters::get_server_scope;
use crate::library_access::library_access_clause_fresh;
use crate::multiserver::resolve_profile_account;
use crate::responses::{json_error, json_response, query_map};
use crate::routes::analytics_history::wrapped::{
    WrappedTarget, parse_wrapped_year, personal_wrapped_available, recovered_wrapped,
};
use crate::routes::users::profile::{profile_library_scope, user_profile_data};
use crate::state::AppState;

type UsersBasicRow = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
);

type RecentActivityRow = (String, String, i64, String, String, String, Option<String>);

type ActiveStreamRow = (
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// `GET /api/users/{id}` (user-protected): full user profile, stats, 30d activity,
/// charts, paginated/filterable history, and recent activity.
pub async fn user_detail(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    Path(raw_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let requested_id = raw_id.trim();
    if requested_id.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    }

    let query = query_map(&uri);
    let (lookup_id, lookup_server_id) = match resolve_detail_target(
        &state.db,
        &principal,
        requested_id,
        query.get("serverId").map(String::as_str),
    )
    .await
    {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };

    let Some((db_uid, username, jid, last_active, server, account_server_id)) =
        fetch_user_basic(&state.db, &lookup_id, &lookup_server_id).await
    else {
        return json_error(StatusCode::NOT_FOUND, "Utilisateur introuvable.");
    };

    for key in ["dateFrom", "dateTo"] {
        if let Some(raw) = query.get(key)
            && !raw.is_empty()
            && NaiveDate::parse_from_str(raw, "%Y-%m-%d").is_err()
        {
            return json_error(StatusCode::BAD_REQUEST, "Date invalide.");
        }
    }

    // One fresh library policy per request across all profile queries
    let access = library_access_clause_fresh(&state, Some(&principal), "m").await;
    let (profile_clause, profile_args) =
        profile_library_scope(&db_uid, &account_server_id, &access);
    let server_scope = get_server_scope(&headers, &query);

    let (recent_rows, profile_res) = tokio::join!(
        fetch_recent_activity(&state.db, &profile_clause, &profile_args),
        user_profile_data(
            &state,
            &db_uid,
            &account_server_id,
            &access,
            &query,
            &server_scope,
        ),
    );

    let Ok(mut profile) = profile_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger le profil.",
        );
    };

    let recent: Vec<Value> = recent_rows
        .into_iter()
        .map(|(pid, started, dur, method, title, kind, lib)| {
            json!({
                "id": pid,
                "startedAt": api_time(started),
                "durationMs": dur * 1000,
                "playMethod": method,
                "title": title,
                "type": kind,
                "library": lib,
            })
        })
        .collect();

    let stats_val = profile.get("stats").cloned().unwrap_or(Value::Null);
    profile.insert("id".to_owned(), Value::String(db_uid));
    profile.insert("username".to_owned(), Value::String(username));
    profile.insert("jellyfinUserId".to_owned(), Value::String(jid));
    profile.insert(
        "server".to_owned(),
        server.clone().map_or(Value::Null, Value::String),
    );
    profile.insert(
        "lastActive".to_owned(),
        last_active.map_or(Value::Null, |at| Value::String(api_time(at))),
    );
    profile.insert(
        "serverId".to_owned(),
        Value::String(account_server_id.clone()),
    );
    profile.insert("recentActivity".to_owned(), Value::Array(recent));
    profile.insert(
        "serverActivity".to_owned(),
        json!([{
            "serverId": account_server_id,
            "name": server,
            "stats": stats_val,
        }]),
    );

    json_response(StatusCode::OK, &Value::Object(profile))
}

async fn resolve_detail_target(
    db: &Database,
    principal: &Principal,
    requested_id: &str,
    server_id_param: Option<&str>,
) -> Result<(String, String), Response> {
    let is_self = !principal.is_admin() || requested_id == "me" || requested_id == "@me";
    if is_self {
        let Ok(identity) = resolve_account(db, principal).await else {
            return Err(if principal.is_admin() {
                json_error(
                    StatusCode::NOT_FOUND,
                    "Aucun compte Jellyfin lié à cette connexion.",
                )
            } else {
                json_error(StatusCode::FORBIDDEN, "Accès refusé.")
            });
        };
        if !identity.matches(requested_id) {
            return Err(json_error(StatusCode::FORBIDDEN, "Accès refusé."));
        }
        return Ok((identity.id, identity.server_id));
    }

    resolve_profile_account(db, requested_id, server_id_param)
        .await
        .map(|resolved| (resolved.id, resolved.server_id))
        .map_err(|_| {
            json_error(
                StatusCode::CONFLICT,
                "Identifiant ambigu ou introuvable. Sélectionnez un serveur.",
            )
        })
}

async fn fetch_user_basic(db: &Database, uid: &str, server_id: &str) -> Option<UsersBasicRow> {
    let sql = db.bind(
        r#"SELECT u."id", u."username", u."jellyfinUserId", CAST(u."lastActive" AS TEXT), s."name", u."serverId" FROM "User" u LEFT JOIN "Server" s ON s."id"=u."serverId" WHERE u."id"=? AND u."serverId"=?"#,
    );
    match db {
        Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(uid)
            .bind(server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(uid)
            .bind(server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    }
}

async fn fetch_recent_activity(
    db: &Database,
    profile_clause: &str,
    profile_args: &[String],
) -> Vec<RecentActivityRow> {
    let sql = db.bind(format!(
        r#"SELECT p."id", CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), p."playMethod", m."title", m."type", m."libraryName" FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {profile_clause} ORDER BY p."startedAt" DESC LIMIT 20"#
    ));
    match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for arg in profile_args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await.unwrap_or_default()
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for arg in profile_args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await.unwrap_or_default()
        }
    }
}

/// `GET /api/users/{id}/active-stream` (user-protected): returns the user's current
/// active playback stream if any.
pub async fn user_active_stream(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    Path(raw_id): Path<String>,
    uri: Uri,
) -> Response {
    let trimmed = raw_id.trim();
    if trimmed.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    }

    let query = query_map(&uri);
    let id = resolve_me_alias(trimmed, &principal);

    let (target_uid, target_server_id) = if principal.is_admin() {
        match resolve_profile_account(&state.db, &id, query.get("serverId").map(String::as_str))
            .await
        {
            Ok(account) => (account.id, account.server_id),
            Err(_) => {
                return json_error(
                    StatusCode::CONFLICT,
                    "Identifiant ambigu ou introuvable. Sélectionnez un serveur.",
                );
            }
        }
    } else {
        let Ok(account) = resolve_account(&state.db, &principal).await else {
            return json_error(StatusCode::FORBIDDEN, "Forbidden");
        };
        if !account.matches(trimmed) {
            return json_error(StatusCode::FORBIDDEN, "Forbidden");
        }
        (account.id, account.server_id)
    };

    let row = fetch_active_stream(&state.db, &target_uid, &target_server_id).await;
    let stream = match row {
        Some(active_row) => format_active_stream(&state, &principal, active_row).await,
        None => Value::Null,
    };

    json_response(
        StatusCode::OK,
        &json!({
            "stream": stream,
            "activeStream": stream,
        }),
    )
}

async fn fetch_active_stream(db: &Database, uid: &str, server_id: &str) -> Option<ActiveStreamRow> {
    let sql = db.bind(
        r#"SELECT s."sessionId", s."playMethod", CAST(s."startedAt" AS TEXT), CAST(s."positionTicks" AS BIGINT), m."title", m."type", s."clientName", s."deviceName", m."jellyfinMediaId", CAST(m."durationMs" AS BIGINT), m."parentId", m."artist", s."serverId",
 (SELECT t."eventType" FROM "TelemetryEvent" t WHERE t."playbackId"=s."playbackId" AND t."serverId"=s."serverId" AND LOWER(t."eventType") IN ('pause','resume') ORDER BY t."createdAt" DESC, t."id" DESC LIMIT 1)
 FROM "ActiveStream" s LEFT JOIN "Media" m ON m."id"=s."mediaId"
 WHERE s."userId"=? AND s."serverId"=?
 ORDER BY s."startedAt" DESC LIMIT 1"#,
    );

    match db {
        Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(uid)
            .bind(server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(uid)
            .bind(server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    }
}

async fn format_active_stream(
    state: &AppState,
    principal: &Principal,
    row: ActiveStreamRow,
) -> Value {
    let (
        sid,
        play_method,
        started,
        pos_ticks,
        title,
        kind,
        client,
        device,
        item_id,
        runtime,
        parent_id,
        artist,
        stream_server,
        pause_state,
    ) = row;
    let pos = pos_ticks.unwrap_or(0);
    let rt = runtime.unwrap_or(0);
    let progress = if rt > 0 {
        (to_f64(pos) / 10_000.0 / to_f64(rt) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let access = library_access_clause_fresh(state, Some(principal), "m").await;
    let srv_str = stream_server.unwrap_or_default();
    let kind_str = kind.unwrap_or_default();
    let media = MediaRef {
        server_id: &srv_str,
        kind: &kind_str,
        parent_id: parent_id.as_deref().unwrap_or_default(),
    };
    let subtitle = MediaLineage::load(&state.db, &access, std::iter::once(media))
        .await
        .subtitle(&media, artist.as_deref().unwrap_or_default());

    let mut obj = Map::new();
    obj.insert("sessionId".to_owned(), Value::String(sid));
    obj.insert("serverId".to_owned(), Value::String(srv_str));
    obj.insert("playMethod".to_owned(), Value::String(play_method));
    obj.insert("startedAt".to_owned(), Value::String(api_time(started)));
    obj.insert(
        "mediaTitle".to_owned(),
        Value::String(title.unwrap_or_default()),
    );
    obj.insert("mediaType".to_owned(), Value::String(kind_str));
    obj.insert("positionTicks".to_owned(), json!(pos));
    obj.insert(
        "clientName".to_owned(),
        Value::String(client.unwrap_or_default()),
    );
    obj.insert(
        "deviceName".to_owned(),
        Value::String(device.unwrap_or_default()),
    );
    obj.insert(
        "itemId".to_owned(),
        Value::String(item_id.unwrap_or_default()),
    );
    obj.insert("progressPercent".to_owned(), json!(progress));
    obj.insert(
        "isPaused".to_owned(),
        Value::Bool(
            pause_state
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case("pause")),
        ),
    );
    obj.insert("mediaSubtitle".to_owned(), Value::String(subtitle));
    Value::Object(obj)
}

/// `GET /api/wrapped/{id}` (user-protected): annual Wrapped statistics for one account.
pub async fn user_wrapped(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    Path(raw_id): Path<String>,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    if parse_wrapped_year(&query).is_err() {
        return json_error(StatusCode::BAD_REQUEST, "Année invalide.");
    }
    let trimmed = raw_id.trim();
    if trimmed.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    }

    let id = resolve_me_alias(trimmed, &principal);
    let (lookup_uid, lookup_server): (String, Option<String>) = if principal.is_admin() {
        match resolve_profile_account(&state.db, &id, query.get("serverId").map(String::as_str))
            .await
        {
            Ok(account) => (account.id, Some(account.server_id)),
            Err(_) => {
                return json_error(StatusCode::CONFLICT, "Select a server for this account");
            }
        }
    } else {
        let Ok(identity) = resolve_account(&state.db, &principal).await else {
            return json_error(StatusCode::FORBIDDEN, "Accès refusé.");
        };
        if !identity.matches(trimmed) {
            return json_error(StatusCode::FORBIDDEN, "Accès refusé.");
        }
        if let Err(resp) = personal_wrapped_available(&state, &query, &principal).await {
            return resp;
        }
        (identity.id, None)
    };

    let Some((uid, uname, jid, account_server_id)) =
        fetch_wrapped_user(&state.db, &lookup_uid, lookup_server.as_deref()).await
    else {
        return json_error(StatusCode::NOT_FOUND, "Utilisateur introuvable.");
    };

    recovered_wrapped(
        &state,
        Some(&principal),
        &query,
        WrappedTarget {
            uid: &uid,
            username: &uname,
            jellyfin_user_id: &jid,
            server_id: &account_server_id,
        },
    )
    .await
}

async fn fetch_wrapped_user(
    db: &Database,
    uid: &str,
    server: Option<&str>,
) -> Option<(String, String, String, String)> {
    if let Some(srv) = server {
        let sql = db.bind(
            r#"SELECT "id", "username", "jellyfinUserId", "serverId" FROM "User" WHERE "id"=? AND "serverId"=?"#,
        );
        match db {
            Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(uid)
                .bind(srv)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(uid)
                .bind(srv)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        }
    } else {
        let sql = db.bind(
            r#"SELECT "id", "username", "jellyfinUserId", "serverId" FROM "User" WHERE "id"=?"#,
        );
        match db {
            Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(uid)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
                .bind(uid)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        }
    }
}

fn resolve_me_alias(trimmed: &str, principal: &Principal) -> String {
    if trimmed == "me" || trimmed == "@me" {
        if principal.jellyfin_user_id.is_empty() {
            return principal.username.clone();
        }
        return principal.jellyfin_user_id.clone();
    }
    trimmed.to_owned()
}

#[allow(clippy::cast_precision_loss)]
fn to_f64(value: i64) -> f64 {
    value as f64
}
