//! HTTP handlers for `/api/users`, `/api/users/{id}`, `/api/users/{id}/active-stream`,
//! and `/api/wrapped/{id}`.
//!
//! Mirrors Go's `internal/api/user_handlers.go`.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use chrono::NaiveDate;
use jellytrack_auth::{AuthenticatedPrincipal, resolve_account};
use jellytrack_db::Database;
use serde_json::{Map, Value, json};

use crate::filters::get_server_scope;
use crate::library_access::library_access_clause_fresh;
use crate::multiserver::resolve_profile_account;
use crate::responses::{json_error, json_response, page, query_map};
use crate::routes::users::profile::{
    profile_library_scope, profile_media_subtitle, user_profile_data,
};
use crate::routes::users::wrapped::{personal_wrapped_available, recovered_wrapped, wrapped_year};
use crate::state::AppState;

type UsersAggregateRow = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    i64,
    i64,
    i64,
    i64,
    Option<String>,
    Option<String>,
);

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

/// `GET /api/users` (admin-only): paginated list of users with aggregated viewing stats.
#[allow(clippy::too_many_lines)]
pub async fn list_users(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let query = query_map(&uri);
    let (mut limit, offset) = page(&query);
    if limit > 200 {
        limit = 200;
    }

    let servers = get_server_scope(&headers, &query);
    let where_clause = if servers.is_empty() {
        String::new()
    } else {
        let marks = vec!["?"; servers.len()].join(",");
        format!(r#" WHERE u."serverId" IN ({marks})"#)
    };

    let count_sql = state
        .db
        .bind(&format!(r#"SELECT COUNT(*) FROM "User" u{where_clause}"#));
    let total_res: Result<i64, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_scalar(&count_sql);
            for sid in &servers {
                q = q.bind(sid);
            }
            q.fetch_one(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_scalar(&count_sql);
            for sid in &servers {
                q = q.bind(sid);
            }
            q.fetch_one(pool).await
        }
    };
    let Ok(total) = total_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les utilisateurs.",
        );
    };

    let agg_raw = format!(
        r#"
		SELECT x."id", x."username", x."jellyfinUserId", CAST(x."lastActive" AS TEXT), x."server", x."serverId",
		       CAST(x."totalSeconds" AS BIGINT), CAST(x."sessionsCount" AS BIGINT), CAST(x."transcodes" AS BIGINT), CAST(x."directPlays" AS BIGINT),
		       (SELECT p2."clientName" FROM "PlaybackHistory" p2 WHERE p2."userId"=x."id" AND p2."durationWatched">=60 AND p2."clientName" IS NOT NULL AND p2."clientName"<>'' GROUP BY p2."clientName" ORDER BY COUNT(*) DESC, LOWER(p2."clientName") ASC LIMIT 1) AS "favoriteClient",
		       CAST((SELECT MAX(CASE WHEN p3."endedAt">p3."startedAt" THEN p3."endedAt" ELSE p3."startedAt" END) FROM "PlaybackHistory" p3 WHERE p3."userId"=x."id") AS TEXT) AS "latestHistoryDate"
		FROM (
		SELECT u."id", u."username", u."jellyfinUserId", u."lastActive", s."name" AS "server", u."serverId",
		       COALESCE(a."totalSeconds", 0) AS "totalSeconds",
		       COALESCE(a."sessionsCount", 0) AS "sessionsCount",
		       COALESCE(a."transcodes", 0) AS "transcodes",
		       COALESCE(a."directPlays", 0) AS "directPlays"
		FROM "User" u
		LEFT JOIN "Server" s ON s."id"=u."serverId"
		LEFT JOIN (
		SELECT p."userId", p."serverId", SUM(p."durationWatched") AS "totalSeconds", COUNT(*) AS "sessionsCount",
		       SUM(CASE WHEN LOWER(COALESCE(p."playMethod",'')) LIKE '%transcode%' THEN 1 ELSE 0 END) AS "transcodes",
		       SUM(CASE WHEN LOWER(COALESCE(p."playMethod",'')) NOT LIKE '%transcode%' THEN 1 ELSE 0 END) AS "directPlays"
		FROM "PlaybackHistory" p WHERE p."durationWatched">=60
		GROUP BY p."userId", p."serverId"
		) a ON a."userId"=u."id" AND a."serverId"=u."serverId"{where_clause}
		ORDER BY "totalSeconds" DESC, LOWER(u."username") ASC
		LIMIT ? OFFSET ?
		) x
		ORDER BY x."totalSeconds" DESC, LOWER(x."username") ASC
	"#
    );
    let agg_sql = state.db.bind(&agg_raw);

    let rows_res: Result<Vec<UsersAggregateRow>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&agg_sql);
            for sid in &servers {
                q = q.bind(sid);
            }
            q.bind(limit).bind(offset).fetch_all(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&agg_sql);
            for sid in &servers {
                q = q.bind(sid);
            }
            q.bind(limit).bind(offset).fetch_all(pool).await
        }
    };

    let Ok(rows) = rows_res else {
        // Fallback basic listing matching Go's degraded path
        let basic_raw = format!(
            r#"SELECT u."id", u."username", u."jellyfinUserId", CAST(u."lastActive" AS TEXT), s."name", u."serverId" FROM "User" u LEFT JOIN "Server" s ON s."id"=u."serverId"{where_clause} ORDER BY LOWER(u."username") LIMIT ? OFFSET ?"#
        );
        let basic_sql = state.db.bind(&basic_raw);
        let basic_res: Result<Vec<UsersBasicRow>, sqlx::Error> = match &state.db {
            Database::Sqlite(pool) => {
                let mut q = sqlx::query_as(&basic_sql);
                for sid in &servers {
                    q = q.bind(sid);
                }
                q.bind(limit).bind(offset).fetch_all(pool).await
            }
            Database::Postgres(pool) => {
                let mut q = sqlx::query_as(&basic_sql);
                for sid in &servers {
                    q = q.bind(sid);
                }
                q.bind(limit).bind(offset).fetch_all(pool).await
            }
        };
        let Ok(basic_rows) = basic_res else {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de charger les utilisateurs.",
            );
        };
        let out: Vec<Value> = basic_rows
            .into_iter()
            .map(|(id, name, jid, _active, server, server_id)| {
                json!({
                    "id": id,
                    "username": name,
                    "jellyfinUserId": jid,
                    "lastActive": Value::Null,
                    "server": server,
                    "serverId": server_id,
                    "totalHours": 0.0,
                    "sessionsCount": 0,
                    "favoriteClient": "Inconnu",
                    "transcodeCount": 0,
                    "directPlayCount": 0,
                    "transcodeRatio": 0,
                })
            })
            .collect();
        return json_response(
            StatusCode::OK,
            &json!({
                "items": out,
                "users": out,
                "total": total,
                "limit": limit,
                "offset": offset,
            }),
        );
    };

    let out: Vec<Value> = rows
        .into_iter()
        .map(
            |(
                id,
                name,
                jid,
                active,
                server,
                server_id,
                total_sec,
                sess_count,
                tc_count,
                dp_count,
                fav_client,
                latest_history,
            )| {
                let total_streams = tc_count + dp_count;
                let ratio = if total_streams > 0 {
                    round_i64(to_f64(tc_count) * 100.0 / to_f64(total_streams))
                } else {
                    0
                };

                let mut eff_last_active = String::new();
                if sess_count > 0
                    && let Some(a) = active
                {
                    eff_last_active = a;
                }
                if sess_count > 0
                    && let Some(lh) = latest_history
                    && !lh.is_empty()
                {
                    eff_last_active = lh;
                }

                let client_name = fav_client
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Inconnu".to_owned());

                let last_active_val = if eff_last_active.is_empty() {
                    Value::Null
                } else {
                    Value::String(eff_last_active)
                };

                let total_hours = ((to_f64(total_sec) / 3600.0) * 10.0).round() / 10.0;

                json!({
                    "id": id,
                    "username": name,
                    "jellyfinUserId": jid,
                    "totalHours": total_hours,
                    "sessionsCount": sess_count,
                    "lastActive": last_active_val,
                    "favoriteClient": client_name,
                    "transcodeCount": tc_count,
                    "directPlayCount": dp_count,
                    "transcodeRatio": ratio,
                    "server": server,
                    "serverId": server_id,
                })
            },
        )
        .collect();

    json_response(
        StatusCode::OK,
        &json!({
            "items": out,
            "users": out,
            "total": total,
            "limit": limit,
            "offset": offset,
        }),
    )
}

/// `GET /api/users/{id}` (user-protected): full user profile, stats, 30d activity,
/// charts, paginated/filterable history, and recent activity.
#[allow(clippy::too_many_lines)]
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
    let is_self = !principal.is_admin() || requested_id == "me" || requested_id == "@me";

    let (lookup_id, lookup_server_id) = if is_self {
        let Ok(identity) = resolve_account(&state.db, &principal).await else {
            return if principal.is_admin() {
                json_error(
                    StatusCode::NOT_FOUND,
                    "Aucun compte Jellyfin lié à cette connexion.",
                )
            } else {
                json_error(StatusCode::FORBIDDEN, "Accès refusé.")
            };
        };
        if !identity.matches(requested_id) {
            return json_error(StatusCode::FORBIDDEN, "Accès refusé.");
        }
        (identity.id, identity.server_id)
    } else {
        match resolve_profile_account(
            &state.db,
            requested_id,
            query.get("serverId").map(String::as_str),
        )
        .await
        {
            Ok(resolved) => (resolved.id, resolved.server_id),
            Err(_) => {
                return json_error(
                    StatusCode::CONFLICT,
                    "Identifiant ambigu ou introuvable. Sélectionnez un serveur.",
                );
            }
        }
    };

    let user_sql = state.db.bind(
        r#"SELECT u."id", u."username", u."jellyfinUserId", CAST(u."lastActive" AS TEXT), s."name", u."serverId" FROM "User" u LEFT JOIN "Server" s ON s."id"=u."serverId" WHERE u."id"=? AND u."serverId"=?"#,
    );
    let user_row: Option<UsersBasicRow> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(&user_sql)
            .bind(&lookup_id)
            .bind(&lookup_server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(&user_sql)
            .bind(&lookup_id)
            .bind(&lookup_server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let Some((db_uid, username, jid, last_active, server, account_server_id)) = user_row else {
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

    let recent_sql = state.db.bind(&format!(
        r#"SELECT p."id", CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), p."playMethod", m."title", m."type", m."libraryName" FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {profile_clause} ORDER BY p."startedAt" DESC LIMIT 20"#
    ));
    let recent_rows: Vec<RecentActivityRow> = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&recent_sql);
            for arg in &profile_args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await.unwrap_or_default()
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&recent_sql);
            for arg in &profile_args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await.unwrap_or_default()
        }
    };
    let recent: Vec<Value> = recent_rows
        .into_iter()
        .map(|(pid, started, dur, method, title, kind, lib)| {
            json!({
                "id": pid,
                "startedAt": started,
                "durationMs": dur * 1000,
                "playMethod": method,
                "title": title,
                "type": kind,
                "library": lib,
            })
        })
        .collect();

    let server_scope = get_server_scope(&headers, &query);
    let Ok(mut profile) = user_profile_data(
        &state,
        &db_uid,
        &account_server_id,
        &access,
        &query,
        &server_scope,
    )
    .await
    else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger le profil.",
        );
    };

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
        last_active.map_or(Value::Null, Value::String),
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

/// `GET /api/users/{id}/active-stream` (user-protected): returns the user's current
/// active playback stream if any.
#[allow(clippy::too_many_lines)]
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
    let mut id = trimmed.to_owned();
    if id == "me" || id == "@me" {
        if principal.jellyfin_user_id.is_empty() {
            id.clone_from(&principal.username);
        } else {
            id.clone_from(&principal.jellyfin_user_id);
        }
    }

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

    let sql = state.db.bind(
        r#"SELECT s."sessionId", s."playMethod", CAST(s."startedAt" AS TEXT), CAST(s."positionTicks" AS BIGINT), m."title", m."type", s."clientName", s."deviceName", m."jellyfinMediaId", CAST(m."durationMs" AS BIGINT), m."parentId", m."artist", s."serverId",
 (SELECT t."eventType" FROM "TelemetryEvent" t WHERE t."playbackId"=s."playbackId" AND t."serverId"=s."serverId" AND LOWER(t."eventType") IN ('pause','resume') ORDER BY t."createdAt" DESC, t."id" DESC LIMIT 1)
 FROM "ActiveStream" s LEFT JOIN "Media" m ON m."id"=s."mediaId"
 WHERE s."userId"=? AND s."serverId"=?
 ORDER BY s."startedAt" DESC LIMIT 1"#,
    );

    let row: Option<ActiveStreamRow> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(&sql)
            .bind(&target_uid)
            .bind(&target_server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(&sql)
            .bind(&target_uid)
            .bind(&target_server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };

    let stream = if let Some((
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
    )) = row
    {
        let pos = pos_ticks.unwrap_or(0);
        let rt = runtime.unwrap_or(0);
        let progress = if rt > 0 {
            (to_f64(pos) / 10_000.0 / to_f64(rt) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        let access = library_access_clause_fresh(&state, Some(&principal), "m").await;
        let srv_str = stream_server.unwrap_or_default();
        let kind_str = kind.unwrap_or_default();
        let subtitle = profile_media_subtitle(
            &state.db,
            &srv_str,
            &kind_str,
            parent_id.as_deref().unwrap_or_default(),
            artist.as_deref().unwrap_or_default(),
            &access,
        )
        .await;

        let mut obj = Map::new();
        obj.insert("sessionId".to_owned(), Value::String(sid));
        obj.insert("serverId".to_owned(), Value::String(srv_str));
        obj.insert("playMethod".to_owned(), Value::String(play_method));
        obj.insert("startedAt".to_owned(), Value::String(started));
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
    } else {
        Value::Null
    };

    json_response(
        StatusCode::OK,
        &json!({
            "stream": stream,
            "activeStream": stream,
        }),
    )
}

/// `GET /api/wrapped/{id}` (user-protected): annual Wrapped statistics for one account.
pub async fn user_wrapped(
    State(state): State<AppState>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    Path(raw_id): Path<String>,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    if wrapped_year(&query).is_err() {
        return json_error(StatusCode::BAD_REQUEST, "Année invalide.");
    }
    let trimmed = raw_id.trim();
    if trimmed.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Identifiant requis.");
    }

    let mut id = trimmed.to_owned();
    if id == "me" || id == "@me" {
        if principal.jellyfin_user_id.is_empty() {
            id.clone_from(&principal.username);
        } else {
            id.clone_from(&principal.jellyfin_user_id);
        }
    }

    let is_admin = principal.is_admin();
    let (lookup_uid, lookup_server): (String, Option<String>) = if is_admin {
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

    let row: Option<(String, String, String, String)> = if let Some(ref srv) = lookup_server {
        let sql = state.db.bind(
            r#"SELECT "id", "username", "jellyfinUserId", "serverId" FROM "User" WHERE "id"=? AND "serverId"=?"#,
        );
        match &state.db {
            Database::Sqlite(pool) => sqlx::query_as(&sql)
                .bind(&lookup_uid)
                .bind(srv)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(&sql)
                .bind(&lookup_uid)
                .bind(srv)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        }
    } else {
        let sql = state.db.bind(
            r#"SELECT "id", "username", "jellyfinUserId", "serverId" FROM "User" WHERE "id"=?"#,
        );
        match &state.db {
            Database::Sqlite(pool) => sqlx::query_as(&sql)
                .bind(&lookup_uid)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(&sql)
                .bind(&lookup_uid)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        }
    };

    let Some((uid, uname, jid, account_server_id)) = row else {
        return json_error(StatusCode::NOT_FOUND, "Utilisateur introuvable.");
    };

    recovered_wrapped(
        &state,
        &principal,
        &query,
        &uid,
        &uname,
        &jid,
        &account_server_id,
    )
    .await
}

#[allow(clippy::cast_precision_loss)]
fn to_f64(value: i64) -> f64 {
    value as f64
}

#[allow(clippy::cast_possible_truncation)]
fn round_i64(value: f64) -> i64 {
    value.round() as i64
}
