//! Poster rotator proxy endpoint (`POST /api/media/{id}/poster-rotator/rotate`).

use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use jellytrack_db::Database;
use jellytrack_jellyfin::http::{read_bounded_body, upstream_client};
use serde::Deserialize;
use serde_json::json;

use crate::multiserver::server_endpoint;
use crate::responses::{first_non_empty, json_error, json_response, query_map};
use crate::state::AppState;

const MAX_SMALL_BODY: usize = 4_096;
const POSTER_ROTATOR_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_POSTER_RESPONSE_BYTES: usize = 65_536;

type PosterLookupRow = (String, Option<String>, String);

#[derive(Deserialize, Default)]
struct RotatorResp {
    message: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PosterRotateBody {
    server_id: Option<String>,
}

/// `POST /api/media/{id}/poster-rotator/rotate`
pub async fn poster_rotator_rotate(
    State(state): State<AppState>,
    AxumPath(media_id): AxumPath<String>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let id = media_id.trim();
    if id.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "media id requis.");
    }

    let parsed: PosterRotateBody = if body.len() <= MAX_SMALL_BODY {
        serde_json::from_slice(&body).unwrap_or_default()
    } else {
        PosterRotateBody::default()
    };
    let query = query_map(&uri);
    let server_id = first_non_empty(&[
        parsed.server_id.as_deref(),
        query.get("serverId").map(String::as_str),
    ]);

    let Ok(row) = find_poster_media(&state.db, id, &server_id).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de rechercher le média.",
        );
    };
    let Some((server_url, api_key, remote_id)) = row.filter(|(url, ..)| !url.trim().is_empty())
    else {
        return json_response(
            StatusCode::NOT_FOUND,
            &json!({ "success": false, "code": "media_not_found" }),
        );
    };

    let path = ["PosterRotator", "Pools", &remote_id, "RotateNow"];
    let Some(target) = server_endpoint(&server_url, &path) else {
        return rotator_error("Server URL invalid");
    };
    let Ok(client) = upstream_client(&target) else {
        return rotator_error("Server URL invalid");
    };
    let mut request = client.post(target).timeout(POSTER_ROTATOR_TIMEOUT);
    if let Some(key) = api_key.filter(|key| !key.is_empty()) {
        request = request.header("X-Emby-Token", key);
    }
    let Ok(response) = request.send().await else {
        return rotator_error("Jellyfin unreachable");
    };
    let status = response.status().as_u16();
    let body = read_bounded_body(response, MAX_POSTER_RESPONSE_BYTES)
        .await
        .unwrap_or_default();
    rotation_result(status, &body, &remote_id)
}

/// Finds the server address, API key and remote ID of a media item.
async fn find_poster_media(
    db: &Database,
    id: &str,
    server_id: &str,
) -> Result<Option<PosterLookupRow>, sqlx::Error> {
    let compact = id.replace('-', "").to_ascii_lowercase();
    let server_clause = if server_id.is_empty() {
        ""
    } else {
        r#" AND m."serverId" = ?"#
    };
    let sql = db.bind(format!(
        r#"SELECT s."url", s."jellyfinApiKey", m."jellyfinMediaId"
           FROM "Media" m
           JOIN "Server" s ON s."id" = m."serverId"
           WHERE (m."id" = ? OR m."jellyfinMediaId" = ? OR LOWER(REPLACE(m."jellyfinMediaId",'-','')) = ?){server_clause}
           ORDER BY CASE WHEN m."id"=? THEN 0 ELSE 1 END, m."createdAt" ASC, m."id" ASC LIMIT 1"#
    ));
    let mut args = vec![id, id, &compact];
    if !server_id.is_empty() {
        args.push(server_id);
    }
    args.push(id);

    match db {
        Database::Sqlite(pool) => {
            let mut query = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for arg in args {
                query = query.bind(arg);
            }
            query.fetch_optional(pool).await
        }
        Database::Postgres(pool) => {
            let mut query = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for arg in args {
                query = query.bind(arg);
            }
            query.fetch_optional(pool).await
        }
    }
}

fn rotator_error(message: &str) -> Response {
    json_response(
        StatusCode::BAD_GATEWAY,
        &json!({ "success": false, "code": "poster_rotator_error", "message": message }),
    )
}

/// Translates the plugin's answer, whose wording is the only hint that a pool is missing.
fn rotation_result(status: u16, body: &[u8], remote_id: &str) -> Response {
    let parsed: RotatorResp = serde_json::from_slice(body).unwrap_or_default();
    let message = first_non_empty(&[
        parsed.message.as_deref(),
        parsed.error.as_deref(),
        Some(&String::from_utf8_lossy(body)),
    ]);

    if (200..300).contains(&status) {
        return json_response(
            StatusCode::OK,
            &json!({
                "success": true,
                "code": "poster_rotated",
                "mediaId": remote_id,
                "message": message,
            }),
        );
    }

    let haystack = message.to_ascii_lowercase();
    if status == 404
        || ["pool", "missing", "empty", "not found"]
            .iter()
            .any(|hint| haystack.contains(hint))
    {
        return json_response(
            StatusCode::NOT_FOUND,
            &json!({ "success": false, "code": "pool_missing", "message": message }),
        );
    }

    json_response(
        StatusCode::BAD_GATEWAY,
        &json!({
            "success": false,
            "code": "poster_rotator_error",
            "status": status,
            "message": message,
        }),
    )
}
