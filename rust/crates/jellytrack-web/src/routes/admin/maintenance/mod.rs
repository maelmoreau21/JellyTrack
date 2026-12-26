//! Maintenance, predictions, metadata audit, and poster rotator endpoints.
//!
//! Mirrors Go's `internal/api/maintenance_handlers.go` plus `predictions`,
//! `metadataAudit`, and `posterRotatorRotate` from `admin_handlers.go`.

mod poster_rotator;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{Duration as ChronoDuration, Utc};
use jellytrack_auth::Principal;
use jellytrack_db::{Database, format_utc};
use jellytrack_stats::{
    cleanup_orphaned_sessions, consolidate_playback_history, get_metadata_audit,
    get_peak_predictions, get_predictions,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::audit::record_audit;
use crate::enrichment::format_media_subtitle;
use crate::responses::{excluded_libraries_clause, json_error, json_response};
use crate::state::AppState;

pub use poster_rotator::poster_rotator_rotate;

const MAX_SMALL_BODY: usize = 4_096;

type TrendingRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    i64,
);

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ConsolidateBody {
    merge_window_minutes: Option<i64>,
}

/// `POST /api/admin/consolidate-history`
pub async fn consolidate_history(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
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
    let (base_res, trending, peaks_res) = tokio::join!(
        get_predictions(&state.db),
        fetch_trending_media(&state.db),
        get_peak_predictions(&state.db),
    );

    let Ok(base) = base_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Erreur de calcul des prédictions.",
        );
    };

    let mut payload = serde_json::to_value(&base)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    let peaks = peaks_res.unwrap_or_default();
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
        r#"WITH trending AS (
               SELECT m."id", m."title", m."jellyfinMediaId", m."type", m."serverId", m."parentId", COALESCE(m."artist",'') AS "artist",
                      CAST(COUNT(CASE WHEN p."startedAt" >= ? THEN 1 END) AS BIGINT) AS "currentPlays",
                      CAST(COUNT(CASE WHEN p."startedAt" >= ? AND p."startedAt" < ? THEN 1 END) AS BIGINT) AS "prevPlays"
               FROM "PlaybackHistory" p
               JOIN "Media" m ON m."id" = p."mediaId"
               WHERE p."startedAt" >= ? AND p."durationWatched" >= 60 AND {excluded}
               GROUP BY m."id", m."title", m."jellyfinMediaId", m."type", m."serverId", m."parentId", m."artist"
               ORDER BY "currentPlays" DESC, m."title", m."id"
               LIMIT 10
           )
           SELECT t."title", t."jellyfinMediaId", t."type", t."serverId", COALESCE(NULLIF(t."artist",''),parent."artist",''), COALESCE(parent."title",''), COALESCE(series."title",''), t."currentPlays", t."prevPlays"
           FROM trending t
           LEFT JOIN "Media" parent ON parent."id" = (
               SELECT x."id" FROM "Media" x WHERE x."serverId"=t."serverId" AND (x."jellyfinMediaId"=t."parentId" OR x."id"=t."parentId") LIMIT 1)
           LEFT JOIN "Media" series ON t."type"='Episode' AND series."id" = (
               SELECT x."id" FROM "Media" x WHERE x."serverId"=t."serverId" AND (x."jellyfinMediaId"=parent."parentId" OR x."id"=parent."parentId") LIMIT 1)
           ORDER BY t."currentPlays" DESC, t."title", t."id""#
    );
    let bound = db.bind(&raw_sql);

    let rows: Vec<TrendingRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*bound))
            .bind(&week1_str)
            .bind(&week2_str)
            .bind(&week1_str)
            .bind(&week2_str)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*bound))
            .bind(week1_dt)
            .bind(week2_dt)
            .bind(week1_dt)
            .bind(week2_dt)
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
    };

    rows.into_iter()
        .map(
            |(title, jid, mtype, server_id, artist, parent, series, cur, prev)| {
                #[allow(clippy::cast_precision_loss)]
                let growth = if prev > 0 {
                    ((cur - prev) as f64) / (prev as f64) * 100.0
                } else {
                    0.0
                };
                let subtitle = format_media_subtitle(&mtype, &parent, &series, &artist, "");
                json!({
                    "title": title,
                    "jellyfinMediaId": jid,
                    "mediaType": mtype,
                    "serverId": server_id,
                    "currentWeekPlays": cur,
                    "previousWeekPlays": prev,
                    "growthPercent": growth,
                    "trendScore": cur * 2 + (cur - prev),
                    "mediaSubtitle": subtitle,
                })
            },
        )
        .collect()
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
    let (audit_res, no_res, no_dur) = tokio::join!(
        get_metadata_audit(&state.db),
        fetch_audit_examples(
            &state.db,
            r#"SELECT "id", "jellyfinMediaId", "title" FROM "Media" WHERE "type" IN ('Movie','Episode') AND ("resolution" IS NULL OR "resolution" = '') LIMIT 10"#,
        ),
        fetch_audit_examples(
            &state.db,
            r#"SELECT "id", "jellyfinMediaId", "title" FROM "Media" WHERE "durationMs" IS NULL OR "durationMs" <= 0 LIMIT 10"#,
        ),
    );

    let Ok(audit) = audit_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Erreur lors de l'audit de métadonnées.",
        );
    };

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
        Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .fetch_all(pool)
            .await
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(sql))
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
