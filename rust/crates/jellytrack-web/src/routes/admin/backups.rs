//! Backup export, import, encrypted full export, and auto-backup management routes.
//!
//! Mirrors Go's `internal/api/backup_handlers.go` and `internal/api/backup_encryption.go`.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use jellytrack_auth::Principal;
use jellytrack_backup::{
    BackupError, DEFAULT_MAX_BACKUP_IMPORT_BYTES, MAX_BACKUP_UPLOAD_BYTES, create_encrypted_backup,
    create_zip_backup, get_backup_directory, list_auto_backups, resolve_auto_backup_file,
    restore_backup_buffer, trigger_auto_backup,
};
use serde::Deserialize;
use serde_json::json;

use crate::audit::record_audit;
use crate::responses::{json_error, json_response, query_map};
use crate::state::AppState;

const MAX_SMALL_BODY_BYTES: usize = 4_096;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileNameBody {
    file_name: String,
}

/// `GET /api/backup/export` — exports a secret-redacted ZIP backup.
pub async fn backup_export(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
) -> Response {
    let Ok(zip_data) = create_zip_backup(&state.db).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Échec de génération de la sauvegarde.",
        );
    };

    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        "backup.export",
        None,
        None,
    )
    .await;

    let file_name = format!("JellyTrack-backup-{}.zip", Utc::now().format("%Y-%m-%d"));
    let mut response = (StatusCode::OK, zip_data).into_response();
    let res_headers = response.headers_mut();
    res_headers.insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    res_headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/zip"));
    if let Ok(disp) = HeaderValue::from_str(&format!(r#"attachment; filename="{file_name}""#)) {
        res_headers.insert(CONTENT_DISPOSITION, disp);
    }
    response
}

/// `POST /api/backup/export/full` — exports an AES-256-GCM v2 encrypted backup
/// containing credentials.
pub async fn backup_export_full(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
) -> Response {
    let Ok(data) = create_encrypted_backup(&state.db).await else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Configurez BACKUP_ENCRYPTION_KEY (32 octets aléatoires encodés en base64) avant l’export complet.",
        );
    };

    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        "backup.export_full",
        None,
        None,
    )
    .await;

    let mut response = (StatusCode::OK, data).into_response();
    let res_headers = response.headers_mut();
    res_headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res_headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    res_headers.insert(
        CONTENT_DISPOSITION,
        HeaderValue::from_static(r#"attachment; filename="JellyTrack-complete.jtb""#),
    );
    response
}

/// `POST /api/backup/import` — restores a plain or encrypted ZIP/JSON backup.
pub async fn backup_import(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_BACKUP_UPLOAD_BYTES {
        return json_error(StatusCode::PAYLOAD_TOO_LARGE, "Fichier trop volumineux.");
    }

    let result = restore_backup_buffer(&state.db, &body, DEFAULT_MAX_BACKUP_IMPORT_BYTES).await;
    state.clear_library_access_cache();

    let mode = match result {
        Ok(mode) => mode,
        Err(err) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                format!("Restauration échouée: {err}"),
            );
        }
    };

    let details = json!({ "mode": mode.as_str() });
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        "backup.import",
        None,
        Some(&details),
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({ "success": true, "mode": mode.as_str() }),
    )
}

/// `GET /api/backup/auto` — lists automatic and manual backup archives.
pub async fn backup_auto_list() -> Response {
    let Ok(backup_dir) = get_backup_directory() else {
        return json_response(StatusCode::OK, &json!({ "backups": [] }));
    };

    match list_auto_backups(&backup_dir) {
        Ok(items) => json_response(StatusCode::OK, &json!({ "backups": items })),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lister les sauvegardes.",
        ),
    }
}

/// `POST /api/backup/auto/trigger` — triggers an immediate manual backup.
pub async fn backup_auto_trigger(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
) -> Response {
    let Ok(backup_dir) = get_backup_directory() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Dossier de sauvegarde inaccessible.",
        );
    };

    let file_name = match trigger_auto_backup(&state.db, &backup_dir, "manuelle").await {
        Ok(name) => name,
        Err(BackupError::TooLarge) => {
            return json_error(
                StatusCode::INSUFFICIENT_STORAGE,
                "La sauvegarde dépasse la taille restaurable. Réduisez la rétention de la télémétrie ou sauvegardez directement la base de données.",
            );
        }
        Err(_) => {
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Échec de la sauvegarde.");
        }
    };

    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        "backup.created",
        Some(&file_name),
        None,
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({ "success": true, "fileName": file_name }),
    )
}

/// `GET /api/backup/auto/download?fileName=...` — downloads a stored backup file.
pub async fn backup_auto_download(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let file_name = query.get("fileName").map_or("", String::as_str);

    let Ok(backup_dir) = get_backup_directory() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Dossier de sauvegarde inaccessible.",
        );
    };

    let Ok(safe_path) = resolve_auto_backup_file(&backup_dir, file_name) else {
        return json_error(StatusCode::BAD_REQUEST, "Nom de fichier invalide.");
    };

    let Ok(file_bytes) = tokio::fs::read(&safe_path).await else {
        return json_error(StatusCode::NOT_FOUND, "Fichier introuvable.");
    };

    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        "backup.download",
        Some(file_name),
        None,
    )
    .await;

    let is_encrypted = safe_path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jtb"));
    let content_type = if is_encrypted {
        "application/octet-stream"
    } else {
        "application/zip"
    };

    let mut response = (StatusCode::OK, file_bytes).into_response();
    let res_headers = response.headers_mut();
    res_headers.insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    res_headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(disp) = HeaderValue::from_str(&format!(r#"attachment; filename="{file_name}""#)) {
        res_headers.insert(CONTENT_DISPOSITION, disp);
    }
    response
}

/// `POST /api/backup/auto/restore` — restores a stored backup file by filename.
pub async fn backup_auto_restore(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_SMALL_BODY_BYTES {
        return json_error(StatusCode::BAD_REQUEST, "fileName requis.");
    }
    let Ok(parsed) = serde_json::from_slice::<FileNameBody>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "fileName requis.");
    };
    if parsed.file_name.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "fileName requis.");
    }

    let Ok(backup_dir) = get_backup_directory() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Dossier de sauvegarde inaccessible.",
        );
    };

    let Ok(safe_path) = resolve_auto_backup_file(&backup_dir, &parsed.file_name) else {
        return json_error(StatusCode::BAD_REQUEST, "Nom de fichier invalide.");
    };

    let Ok(file_bytes) = tokio::fs::read(&safe_path).await else {
        return json_error(StatusCode::NOT_FOUND, "Fichier introuvable.");
    };

    let result =
        restore_backup_buffer(&state.db, &file_bytes, DEFAULT_MAX_BACKUP_IMPORT_BYTES).await;
    state.clear_library_access_cache();

    let mode = match result {
        Ok(mode) => mode,
        Err(err) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Restauration échouée: {err}"),
            );
        }
    };

    let details = json!({ "mode": mode.as_str() });
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        "backup.restore",
        Some(&parsed.file_name),
        Some(&details),
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({ "success": true, "mode": mode.as_str() }),
    )
}

/// `POST /api/backup/auto/delete` — deletes a stored backup file by filename.
pub async fn backup_auto_delete(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_SMALL_BODY_BYTES {
        return json_error(StatusCode::BAD_REQUEST, "fileName requis.");
    }
    let Ok(parsed) = serde_json::from_slice::<FileNameBody>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "fileName requis.");
    };
    if parsed.file_name.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "fileName requis.");
    }

    let Ok(backup_dir) = get_backup_directory() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Dossier de sauvegarde inaccessible.",
        );
    };

    let Ok(safe_path) = resolve_auto_backup_file(&backup_dir, &parsed.file_name) else {
        return json_error(StatusCode::BAD_REQUEST, "Nom de fichier invalide.");
    };

    if let Err(err) = tokio::fs::remove_file(&safe_path).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de supprimer la sauvegarde.",
        );
    }

    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        &headers,
        None,
        "backup.delete",
        Some(&parsed.file_name),
        None,
    )
    .await;

    json_response(StatusCode::OK, &json!({ "ok": true }))
}
