//! Maintenance, predictions, metadata audit, and poster rotator endpoints.
//!
//! Mirrors Go's `internal/api/maintenance_handlers.go` plus `predictions`,
//! `metadataAudit`, and `posterRotatorRotate` from `admin_handlers.go`.

use std::time::Duration;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use chrono::{Duration as ChronoDuration, Utc};
use jellytrack_auth::Principal;
use jellytrack_core::security::validate_safe_server_url;
use jellytrack_db::{Database, format_utc};
use jellytrack_stats::{
    cleanup_orphaned_sessions, consolidate_playback_history, get_metadata_audit,
    get_peak_predictions, get_predictions,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::audit::record_audit;
use crate::responses::{
    excluded_libraries_clause, first_non_empty, json_error, json_response, query_map,
};
use crate::state::AppState;

const MAX_SMALL_BODY: usize = 4_096;
const POSTER_ROTATOR_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_POSTER_RESPONSE_BYTES: usize = 65_536;

type TrendingRow = (String, String, String, String, String, String, i64, i64);
type PosterLookupRow = (Option<String>, Option<String>, Option<String>);

#[derive(Deserialize, Default)]
struct RotatorResp {
    message: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ConsolidateBody {
    merge_window_minutes: Option<i64>,
}

/// `POST /api/admin/consolidate-history`
pub async fn consolidate_history(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let parsed: ConsolidateBody = if body.len() <= MAX_SMALL_BODY {
        serde_json::from_slice(&body).unwrap_or_default()
    } else {
        ConsolidateBody::default()
    };
    let merge_window = parsed.merge_window_minutes.filter(|&v| v > 0).unwrap_or(60);

    let Ok(res) = consolidate_playback_history(&state.db, merge_window).await else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Échec de consolidation.");
    };

    let details = json!({
        "clustersMerged": res.clusters_merged,
        "sessionsPruned": res.sessions_pruned,
    });
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        "history.consolidated",
        None,
        Some(&details),
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({
            "success": true,
            "message": format!(
                "Consolidation terminée : {} groupe(s) fusionné(s), {} micro-coupure(s) supprimée(s).",
                res.clusters_merged, res.sessions_pruned
            ),
            "result": details,
            "clustersMerged": res.clusters_merged,
            "sessionsPruned": res.sessions_pruned,
        }),
    )
}

/// `POST /api/admin/integrity-cleanup`
pub async fn integrity_cleanup(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
) -> Response {
    let Ok(orphan) = cleanup_orphaned_sessions(&state.db, 600).await else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Échec du nettoyage.");
    };

    let consolidated = consolidate_playback_history(&state.db, 60).await.unwrap_or(
        jellytrack_stats::HistoryConsolidation {
            clusters_merged: 0,
            sessions_pruned: 0,
        },
    );

    let details = json!({
        "staleStreamsDeleted": orphan.deleted_streams,
        "sessionsClosed": orphan.closed_sessions,
        "clustersMerged": consolidated.clusters_merged,
        "sessionsPruned": consolidated.sessions_pruned,
    });
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        "history.integrity_cleanup",
        None,
        Some(&details),
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({
            "success": true,
            "message": "Integrity check, stale sessions cleanup, and playback history consolidation completed successfully.",
            "staleStreamsDeleted": orphan.deleted_streams,
            "sessionsClosed": orphan.closed_sessions,
            "consolidation": {
                "clustersMerged": consolidated.clusters_merged,
                "sessionsPruned": consolidated.sessions_pruned,
            },
            "clustersMerged": consolidated.clusters_merged,
            "sessionsPruned": consolidated.sessions_pruned,
        }),
    )
}

/// `GET /api/predictions`
pub async fn predictions(State(state): State<AppState>) -> Response {
    let Ok(base) = get_predictions(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Erreur de calcul des prédictions.",
        );
    };

    let mut payload = serde_json::to_value(&base)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    let trending = fetch_trending_media(&state.db).await;
    let peaks = get_peak_predictions(&state.db).await.unwrap_or_default();

    payload.insert("trendingMedia".to_owned(), Value::Array(trending));
    payload.insert(
        "peakPredictions".to_owned(),
        serde_json::to_value(&peaks).unwrap_or_else(|_| Value::Array(Vec::new())),
    );

    json_response(StatusCode::OK, &Value::Object(payload))
}

async fn fetch_trending_media(db: &Database) -> Vec<Value> {
    let now = Utc::now();
    let week1_dt = now - ChronoDuration::days(7);
    let week2_dt = now - ChronoDuration::days(14);
    let week1_str = format_utc(week1_dt);
    let week2_str = format_utc(week2_dt);

    let excluded = excluded_libraries_clause(db.driver(), "m");
    let raw_sql = format!(
        r#"SELECT m."title", m."jellyfinMediaId", m."type", m."serverId", COALESCE(m."parentId",''), COALESCE(m."artist",''),
                  CAST(COUNT(CASE WHEN p."startedAt" >= ? THEN 1 END) AS BIGINT) AS "currentPlays",
                  CAST(COUNT(CASE WHEN p."startedAt" >= ? AND p."startedAt" < ? THEN 1 END) AS BIGINT) AS "prevPlays"
           FROM "PlaybackHistory" p
           JOIN "Media" m ON m."id" = p."mediaId"
           WHERE p."startedAt" >= ? AND p."durationWatched" >= 60 AND {excluded}
           GROUP BY m."id", m."title", m."jellyfinMediaId", m."type", m."serverId", m."parentId", m."artist"
           ORDER BY "currentPlays" DESC, m."title", m."id"
           LIMIT 10"#
    );
    let bound = db.bind(&raw_sql);

    let rows: Vec<TrendingRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(&bound)
            .bind(&week1_str)
            .bind(&week2_str)
            .bind(&week1_str)
            .bind(&week2_str)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(&bound)
            .bind(week1_dt)
            .bind(week2_dt)
            .bind(week1_dt)
            .bind(week2_dt)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
    };

    let mut out = Vec::with_capacity(rows.len());
    for (title, jid, mtype, server_id, parent_id, artist, cur, prev) in rows {
        #[allow(clippy::cast_precision_loss)]
        let growth = if prev > 0 {
            ((cur - prev) as f64) / (prev as f64) * 100.0
        } else {
            0.0
        };
        let subtitle = resolve_media_subtitle(db, &server_id, &mtype, &parent_id, &artist).await;
        out.push(json!({
            "title": title,
            "jellyfinMediaId": jid,
            "mediaType": mtype,
            "serverId": server_id,
            "currentWeekPlays": cur,
            "previousWeekPlays": prev,
            "growthPercent": growth,
            "trendScore": cur * 2 + (cur - prev),
            "mediaSubtitle": subtitle,
        }));
    }
    out
}

async fn resolve_media_subtitle(
    db: &Database,
    server_id: &str,
    media_type: &str,
    parent_id: &str,
    artist: &str,
) -> String {
    if !artist.trim().is_empty() {
        return artist.trim().to_owned();
    }
    if parent_id.trim().is_empty() {
        return String::new();
    }
    let sql = db.bind(
        r#"SELECT "title", COALESCE("parentId",'') FROM "Media" WHERE "serverId"=? AND ("jellyfinMediaId"=? OR "id"=?) LIMIT 1"#,
    );
    let parent: Option<(String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(&sql)
            .bind(server_id)
            .bind(parent_id)
            .bind(parent_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(&sql)
            .bind(server_id)
            .bind(parent_id)
            .bind(parent_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };

    let Some((parent_title, grandparent_id)) = parent else {
        return String::new();
    };
    if media_type == "Episode" && !grandparent_id.trim().is_empty() {
        let gp: Option<(String, String)> = match db {
            Database::Sqlite(pool) => sqlx::query_as(&sql)
                .bind(server_id)
                .bind(&grandparent_id)
                .bind(&grandparent_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(&sql)
                .bind(server_id)
                .bind(&grandparent_id)
                .bind(&grandparent_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        };
        if let Some((series_title, _)) = gp {
            return format!("{series_title} — {parent_title}");
        }
    }
    parent_title
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuditExampleItem {
    id: String,
    jellyfin_media_id: String,
    title: String,
}

/// `GET /api/metadata-audit`
pub async fn metadata_audit(State(state): State<AppState>) -> Response {
    let Ok(audit) = get_metadata_audit(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Erreur lors de l'audit de métadonnées.",
        );
    };

    let no_res = fetch_audit_examples(
        &state.db,
        r#"SELECT "id", "jellyfinMediaId", "title" FROM "Media" WHERE "type" IN ('Movie','Episode') AND ("resolution" IS NULL OR "resolution" = '') LIMIT 10"#,
    )
    .await;
    let no_dur = fetch_audit_examples(
        &state.db,
        r#"SELECT "id", "jellyfinMediaId", "title" FROM "Media" WHERE "durationMs" IS NULL OR "durationMs" <= 0 LIMIT 10"#,
    )
    .await;

    let mut payload = serde_json::to_value(&audit)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    let missing_res = payload
        .get("missingResolution")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let missing_dur = payload
        .get("missingDuration")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let missing_gen = payload
        .get("missingGenres")
        .and_then(Value::as_i64)
        .unwrap_or(0);

    payload.insert(
        "issues".to_owned(),
        json!({
            "missingResolution": { "count": missing_res, "examples": no_res },
            "missingDuration": { "count": missing_dur, "examples": no_dur },
            "missingGenres": { "count": missing_gen, "examples": Vec::<AuditExampleItem>::new() },
        }),
    );

    json_response(StatusCode::OK, &Value::Object(payload))
}

async fn fetch_audit_examples(db: &Database, sql: &str) -> Vec<AuditExampleItem> {
    let rows: Vec<(String, String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sql)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(sql)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
    };
    rows.into_iter()
        .map(|(id, jellyfin_media_id, title)| AuditExampleItem {
            id,
            jellyfin_media_id,
            title,
        })
        .collect()
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PosterRotateBody {
    server_id: Option<String>,
}

/// `POST /api/media/{id}/poster-rotator/rotate`
#[allow(clippy::too_many_lines)]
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

    let compact = id.replace('-', "").to_ascii_lowercase();
    let mut raw_sql = String::from(
        r#"SELECT s."url", s."jellyfinApiKey", m."jellyfinMediaId"
           FROM "Media" m
           JOIN "Server" s ON s."id" = m."serverId"
           WHERE (m."id" = ? OR m."jellyfinMediaId" = ? OR LOWER(REPLACE(m."jellyfinMediaId",'-','')) = ?)"#,
    );
    if !server_id.is_empty() {
        raw_sql.push_str(r#" AND m."serverId" = ?"#);
    }
    raw_sql.push_str(
        r#" ORDER BY CASE WHEN m."id"=? THEN 0 ELSE 1 END, m."createdAt" ASC, m."id" ASC LIMIT 1"#,
    );
    let bound = state.db.bind(&raw_sql);

    let found: Result<Option<PosterLookupRow>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&bound).bind(id).bind(id).bind(&compact);
            if !server_id.is_empty() {
                q = q.bind(&server_id);
            }
            q.bind(id).fetch_optional(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&bound).bind(id).bind(id).bind(&compact);
            if !server_id.is_empty() {
                q = q.bind(&server_id);
            }
            q.bind(id).fetch_optional(pool).await
        }
    };

    let Ok(row) = found else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de rechercher le média.",
        );
    };

    let Some((Some(srv_url), api_key, Some(jmid))) = row else {
        return json_response(
            StatusCode::NOT_FOUND,
            &json!({ "success": false, "code": "media_not_found" }),
        );
    };
    if srv_url.trim().is_empty() {
        return json_response(
            StatusCode::NOT_FOUND,
            &json!({ "success": false, "code": "media_not_found" }),
        );
    }

    let Ok(safe_url) = validate_safe_server_url(&srv_url) else {
        return json_response(
            StatusCode::BAD_GATEWAY,
            &json!({ "success": false, "code": "poster_rotator_error", "message": "Server URL invalid" }),
        );
    };

    let escaped_jmid: String = url::form_urlencoded::byte_serialize(jmid.as_bytes()).collect();
    let target_url = format!(
        "{}/PosterRotator/Pools/{escaped_jmid}/RotateNow",
        safe_url.as_str().trim_end_matches('/')
    );

    let Ok(client) = reqwest::Client::builder()
        .timeout(POSTER_ROTATOR_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
    else {
        return json_response(
            StatusCode::BAD_GATEWAY,
            &json!({ "success": false, "code": "poster_rotator_error" }),
        );
    };

    let mut req = client.post(&target_url);
    if let Some(key) = api_key.as_deref().filter(|k| !k.is_empty()) {
        req = req.header("X-Emby-Token", key);
    }

    let Ok(resp) = req.send().await else {
        return json_response(
            StatusCode::BAD_GATEWAY,
            &json!({ "success": false, "code": "poster_rotator_error", "message": "Jellyfin unreachable" }),
        );
    };

    let status_code = resp.status().as_u16();
    let raw_bytes = resp.bytes().await.unwrap_or_default();
    let capped = &raw_bytes[..raw_bytes.len().min(MAX_POSTER_RESPONSE_BYTES)];
    let body_text = String::from_utf8_lossy(capped).into_owned();

    let parsed_resp: RotatorResp = serde_json::from_slice(capped).unwrap_or_default();
    let message = first_non_empty(&[
        parsed_resp.message.as_deref(),
        parsed_resp.error.as_deref(),
        Some(body_text.as_str()),
    ]);

    if (200..300).contains(&status_code) {
        return json_response(
            StatusCode::OK,
            &json!({
                "success": true,
                "code": "poster_rotated",
                "mediaId": jmid,
                "message": message,
            }),
        );
    }

    let haystack = message.to_ascii_lowercase();
    if status_code == 404
        || haystack.contains("pool")
        || haystack.contains("missing")
        || haystack.contains("empty")
        || haystack.contains("not found")
    {
        return json_response(
            StatusCode::NOT_FOUND,
            &json!({
                "success": false,
                "code": "pool_missing",
                "message": message,
            }),
        );
    }

    json_response(
        StatusCode::BAD_GATEWAY,
        &json!({
            "success": false,
            "code": "poster_rotator_error",
            "status": status_code,
            "message": message,
        }),
    )
}
