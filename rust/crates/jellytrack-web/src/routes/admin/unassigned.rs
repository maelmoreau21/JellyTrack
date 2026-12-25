//! SQLite unassigned media/history cleanup (`POST /api/admin/cleanup-unassigned-history`).
//!
//! Mirrors Go's `internal/api/unassigned_cleanup.go`: preview returns a SHA-256
//! fingerprint token covering all eligible media, history, and telemetry rows;
//! apply verifies the token inside a transaction, takes an encrypted `VACUUM INTO`
//! backup, and deletes descendants before parents.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::HOST;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use jellytrack_auth::{Principal, same_origin};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_jellyfin::media::{library_name_sql, parent_match_sql};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use sqlx::{SqliteConnection, SqlitePool};

use crate::audit::record_audit;
use crate::responses::{json_error, json_response};
use crate::routes::admin::repair::{
    LibraryRepairDiagnostic, check_repair_integrity, create_library_repair_backup,
    repair_diagnostic_samples,
};
use crate::state::AppState;

const MAX_INPUT_BODY: usize = 4_096;
const CLEANUP_TIMEOUT: Duration = Duration::from_mins(30);

type UnassignedPlanRow = (String, String, String, String, String);
type FingerprintMediaRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
);
type FingerprintHistRow = (String, String, String, String, i64);
type FingerprintTelRow = (String, String, String);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UnassignedCleanupPlan {
    media: usize,
    history: usize,
    telemetry: usize,
    token: String,
    samples: Vec<LibraryRepairDiagnostic>,
    #[serde(skip)]
    ids: Vec<String>,
}

#[derive(Deserialize)]
struct CleanupInput {
    #[serde(default)]
    apply: bool,
    #[serde(default)]
    token: String,
}

fn cleanup_eligible_sql() -> String {
    let lib_sql = library_name_sql("m", DatabaseDriver::Sqlite);
    format!(
        r#"SELECT m."id" FROM "Media" m
           WHERE m."id"=?
             AND ({lib_sql}='Unknown'
               OR (LOWER(m."type") IN ('movie','episode','video','musicvideo','trailer')
                   AND LOWER(TRIM(COALESCE(m."resolution",''))) IN ('','unknown','undefined','null','n/a','na','-','?','directplay','transcode','remux')))
             AND NOT EXISTS(SELECT 1 FROM "ActiveStream" a WHERE a."mediaId"=m."id")
             AND NOT EXISTS(SELECT 1 FROM "PlaybackHistory" p WHERE p."mediaId"=m."id" AND p."serverId"<>m."serverId")"#
    )
}

/// `POST /api/admin/cleanup-unassigned-history`
#[allow(clippy::too_many_lines)]
pub async fn cleanup_unassigned_history(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let host = headers
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !same_origin(&headers, host, "") {
        return json_error(StatusCode::FORBIDDEN, "Origine refusée.");
    }
    let Some(pool) = state.db.as_sqlite() else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Ce nettoyage temporaire concerne SQLite.",
        );
    };

    let Ok(_guard) = state.library_repair_lock.try_lock() else {
        return json_error(
            StatusCode::CONFLICT,
            "Une réparation ou un nettoyage est déjà en cours.",
        );
    };

    if body.len() > MAX_INPUT_BODY {
        return json_error(StatusCode::BAD_REQUEST, "Demande invalide.");
    }
    let Ok(input) = serde_json::from_slice::<CleanupInput>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Demande invalide.");
    };

    let outcome = tokio::time::timeout(CLEANUP_TIMEOUT, async {
        if let Err(err) = check_repair_integrity(pool).await {
            return Err((StatusCode::CONFLICT, err));
        }

        let plan = plan_unassigned_cleanup(pool)
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;

        if !input.apply {
            return Ok(json!({
                "success": true,
                "preview": plan,
                "message": format!(
                    "Nettoyage proposé : {} médias, {} lectures et {} événements associés. Les médias identifiables, les parents et les lectures actives sont conservés.",
                    plan.media, plan.history, plan.telemetry
                ),
            }));
        }

        if input.token.is_empty() || input.token != plan.token {
            return Err((
                StatusCode::CONFLICT,
                "Les données ont changé. Relancer l'aperçu avant suppression.".to_owned(),
            ));
        }

        if plan.media == 0 {
            return Ok(json!({
                "success": true,
                "message": "Aucun enregistrement à supprimer.",
            }));
        }

        let (backup_name, checksum) = create_library_repair_backup(pool).await.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Sauvegarde impossible ; aucune suppression effectuée. {e}"),
            )
        })?;

        let deleted = apply_unassigned_cleanup(pool, &plan).await.map_err(|e| {
            (
                StatusCode::CONFLICT,
                format!("Nettoyage annulé ; sauvegarde conservée : {backup_name}. {e}"),
            )
        })?;

        let audit_details = json!({
            "media": deleted.media,
            "history": deleted.history,
            "telemetry": deleted.telemetry,
            "backup": backup_name,
        });
        record_audit(
            &state,
            principal.as_ref().map(|Extension(p)| p),
            &headers,
            None,
            "history.unassigned_cleanup",
            None,
            Some(&audit_details),
        )
        .await;

        Ok(json!({
            "success": true,
            "deleted": deleted,
            "backup": backup_name,
            "backupSHA256": checksum,
            "backupURL": format!("/api/admin/library-repair-backup/{backup_name}"),
            "message": format!(
                "Nettoyage terminé : {} médias, {} lectures et {} événements associés supprimés. Sauvegarde : {backup_name}",
                deleted.media, deleted.history, deleted.telemetry
            ),
        }))
    })
    .await;

    match outcome {
        Ok(Ok(val)) => json_response(StatusCode::OK, &val),
        Ok(Err((status, msg))) => json_error(status, msg),
        Err(_) => json_error(
            StatusCode::GATEWAY_TIMEOUT,
            "Nettoyage expiré après 30 minutes.",
        ),
    }
}

async fn plan_unassigned_cleanup(pool: &SqlitePool) -> Result<UnassignedCleanupPlan, String> {
    let eligible = cleanup_eligible_sql().replacen(r#"m."id"=?"#, "1=1", 1);
    let lib_sql = library_name_sql("m", DatabaseDriver::Sqlite);
    let query = format!(
        r#"SELECT m."id", m."serverId", m."jellyfinMediaId", m."title", {lib_sql}
           FROM "Media" m
           WHERE m."id" IN ({eligible})
           ORDER BY m."id""#
    );

    let rows: Vec<UnassignedPlanRow> = sqlx::query_as(&query)
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?;

    let mut ids = Vec::with_capacity(rows.len());
    let mut all_samples = Vec::with_capacity(rows.len());

    for (media_id, server_id, remote_id, title, library) in rows {
        let reason = if library == "Unknown" {
            "Bibliothèque non renseignée"
        } else {
            "Résolution vidéo non renseignée"
        };
        ids.push(media_id.clone());
        all_samples.push(LibraryRepairDiagnostic {
            title,
            remote_id,
            server_id,
            reason: reason.to_owned(),
            media_id,
        });
    }

    let mut conn = pool.acquire().await.map_err(|e| e.to_string())?;
    let ordered_ids = cleanup_deletion_order(&mut conn, &ids).await?;
    let kept: HashSet<&str> = ordered_ids.iter().map(String::as_str).collect();
    let filtered_samples: Vec<LibraryRepairDiagnostic> = all_samples
        .into_iter()
        .filter(|item| kept.contains(item.media_id.as_str()))
        .collect();

    let (token, history, telemetry) = cleanup_fingerprint(&mut conn, &ordered_ids).await?;

    Ok(UnassignedCleanupPlan {
        media: ordered_ids.len(),
        history,
        telemetry,
        token,
        samples: repair_diagnostic_samples(filtered_samples),
        ids: ordered_ids,
    })
}

async fn apply_unassigned_cleanup(
    pool: &SqlitePool,
    plan: &UnassignedCleanupPlan,
) -> Result<UnassignedCleanupPlan, String> {
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let eligible_sql = cleanup_eligible_sql();

    for id in &plan.ids {
        let found: Option<String> = sqlx::query_scalar(&eligible_sql)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        if found.is_none() {
            return Err("Un média a changé ou est utilisé. Relancer l'aperçu.".to_owned());
        }
    }

    let (token, history, telemetry) = cleanup_fingerprint(&mut tx, &plan.ids).await?;
    if token != plan.token || history != plan.history || telemetry != plan.telemetry {
        return Err("Les historiques ont changé. Relancer l'aperçu.".to_owned());
    }

    let order = cleanup_deletion_order(&mut tx, &plan.ids).await?;
    if order.len() != plan.ids.len() {
        return Err("Les liens des médias ont changé. Relancer l'aperçu.".to_owned());
    }

    for id in &order {
        sqlx::query(
            r#"DELETE FROM "TelemetryEvent" WHERE "playbackId" IN (SELECT "id" FROM "PlaybackHistory" WHERE "mediaId"=?)"#,
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        sqlx::query(r#"DELETE FROM "PlaybackHistory" WHERE "mediaId"=?"#)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;

        let res = sqlx::query(r#"DELETE FROM "Media" WHERE "id"=?"#)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        if res.rows_affected() != 1 {
            return Err("Suppression non confirmée".to_owned());
        }

        let remaining: i64 =
            sqlx::query_scalar(r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "mediaId"=?"#)
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        if remaining != 0 {
            return Err("Vérification de suppression échouée".to_owned());
        }
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(plan.clone())
}

async fn cleanup_deletion_order(
    conn: &mut SqliteConnection,
    ids: &[String],
) -> Result<Vec<String>, String> {
    let candidates: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    let match_sql = parent_match_sql("parent", "child", DatabaseDriver::Sqlite);

    for chunk in ids.chunks(400) {
        let marks = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            r#"SELECT parent."id", child."id"
               FROM "Media" parent
               JOIN "Media" child ON parent."serverId"=child."serverId" AND {match_sql}
               WHERE parent."id" IN ({marks})"#
        );
        let mut q = sqlx::query_as::<_, (String, String)>(&sql);
        for id in chunk {
            q = q.bind(id);
        }
        let rows = q.fetch_all(&mut *conn).await.map_err(|e| e.to_string())?;
        for (parent, child) in rows {
            if candidates.contains(parent.as_str()) {
                children.entry(parent).or_default().push(child);
            }
        }
    }

    let mut sorted = ids.to_vec();
    sorted.sort();
    let mut order = Vec::with_capacity(sorted.len());
    let mut removed: HashSet<String> = HashSet::with_capacity(sorted.len());

    loop {
        let mut progress = false;
        for id in &sorted {
            if removed.contains(id) {
                continue;
            }
            let ready = children
                .get(id)
                .is_none_or(|kids| kids.iter().all(|c| removed.contains(c)));
            if ready {
                order.push(id.clone());
                removed.insert(id.clone());
                progress = true;
            }
        }
        if !progress {
            break;
        }
    }

    Ok(order)
}

async fn cleanup_fingerprint(
    conn: &mut SqliteConnection,
    ids: &[String],
) -> Result<(String, usize, usize), String> {
    let mut hasher = Sha256::new();
    let mut history_count: usize = 0;
    let mut telemetry_count: usize = 0;

    for id in ids {
        let media_rows: Vec<FingerprintMediaRow> = sqlx::query_as(
            r#"SELECT "id","serverId","jellyfinMediaId",COALESCE("libraryName",''),COALESCE("parentId",''),"title",COALESCE("resolution",''),"type"
               FROM "Media" WHERE "id"=?"#,
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;
        for (a, b, c, d, e, f, res, kind) in media_rows {
            if let Ok(bytes) = serde_json::to_vec(&[a, b, c, d, e, f, res, kind]) {
                hasher.update(bytes);
            }
        }

        let hist_rows: Vec<FingerprintHistRow> = sqlx::query_as(
            r#"SELECT "id","serverId",CAST("startedAt" AS TEXT),COALESCE(CAST("endedAt" AS TEXT),''),CAST("durationWatched" AS BIGINT)
               FROM "PlaybackHistory" WHERE "mediaId"=? ORDER BY "id""#,
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;
        for (a, b, c, d, watched) in hist_rows {
            if let Ok(bytes) = serde_json::to_vec(&json!([a, b, c, d, watched])) {
                hasher.update(bytes);
            }
            history_count += 1;
        }

        let tel_rows: Vec<FingerprintTelRow> = sqlx::query_as(
            r#"SELECT t."id", t."serverId", p."serverId"
               FROM "TelemetryEvent" t
               JOIN "PlaybackHistory" p ON p."id"=t."playbackId"
               WHERE p."mediaId"=?
               ORDER BY t."id""#,
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;
        for (a, b, c) in tel_rows {
            if b != c {
                return Err(
                    "Événement associé à un autre serveur ; nettoyage interrompu".to_owned(),
                );
            }
            if let Ok(bytes) = serde_json::to_vec(&[a, b, c]) {
                hasher.update(bytes);
            }
            telemetry_count += 1;
        }
    }

    Ok((
        hex::encode(hasher.finalize()),
        history_count,
        telemetry_count,
    ))
}
