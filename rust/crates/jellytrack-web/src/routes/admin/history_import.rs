//! Import of the history recorded by Playback Reporting or Jellystat.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::Principal;
use jellytrack_backup::{
    BackupError, HistoryImportOptions, count_imported_history, import_history, undo_history_import,
};
use jellytrack_stats::filter::configured_timezone;
use serde_json::json;
use tracing::error;

use crate::audit::record_audit;
use crate::responses::{json_error, json_response, query_map};
use crate::state::AppState;

/// `POST /api/backup/import-history?serverId=...&keepMissing=true&dryRun=true` — adds the
/// playbacks of the uploaded file that are not recorded yet, or only counts them.
pub async fn import(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    uri: Uri,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let data = match body {
        Ok(data) => data,
        Err(err) if err.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return json_error(StatusCode::PAYLOAD_TOO_LARGE, "Fichier trop volumineux.");
        }
        Err(_) => return json_error(StatusCode::BAD_REQUEST, "Envoi du fichier interrompu."),
    };
    let query = query_map(&uri);
    let enabled = |name: &str| query.get(name).is_some_and(|value| value == "true");
    let Some(server_id) = query.get("serverId").filter(|id| !id.is_empty()) else {
        return json_error(StatusCode::BAD_REQUEST, "Serveur manquant.");
    };
    let options = HistoryImportOptions {
        server_id: server_id.clone(),
        keep_missing: enabled("keepMissing"),
        dry_run: enabled("dryRun"),
    };

    let report = match import_history(&state.db, data.into(), configured_timezone(), &options).await
    {
        Ok(report) => report,
        Err(BackupError::InvalidFormat(_) | BackupError::Json(_)) => {
            return json_error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Ce fichier n’est pas un historique Playback Reporting ou Jellystat.",
            );
        }
        Err(err) => {
            error!("history import failed: {err}");
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Échec de l’import de l’historique.",
            );
        }
    };

    if !options.dry_run {
        // The dashboard must not go on showing the former figures.
        state.dashboard_cache.clear();
        record_audit(
            &state,
            principal.as_ref().map(|Extension(p)| p),
            "history.import",
            Some(server_id),
            Some(&json!(report)),
        )
        .await;
    }
    json_response(
        StatusCode::OK,
        &json!({ "success": true, "report": report }),
    )
}

/// `GET /api/backup/import-history?serverId=...` — counts the playbacks an undo would remove.
pub async fn count(State(state): State<AppState>, uri: Uri) -> Response {
    let query = query_map(&uri);
    let server_id = query.get("serverId").map_or("", String::as_str);
    match count_imported_history(&state.db, server_id).await {
        Ok(imported) => json_response(StatusCode::OK, &json!({ "imported": imported })),
        Err(err) => {
            error!("imported history cannot be counted: {err}");
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de compter les lectures importées.",
            )
        }
    }
}

/// `DELETE /api/backup/import-history?serverId=...` — removes the imported playbacks.
pub async fn undo(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let Some(server_id) = query.get("serverId").filter(|id| !id.is_empty()) else {
        return json_error(StatusCode::BAD_REQUEST, "Serveur manquant.");
    };
    let removed = match undo_history_import(&state.db, server_id).await {
        Ok(removed) => removed,
        Err(err) => {
            error!("history import cannot be undone: {err}");
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Échec de l’annulation de l’import.",
            );
        }
    };
    state.dashboard_cache.clear();
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        "history.import_undone",
        Some(server_id),
        Some(&json!({ "removed": removed })),
    )
    .await;
    json_response(
        StatusCode::OK,
        &json!({ "success": true, "removed": removed }),
    )
}
