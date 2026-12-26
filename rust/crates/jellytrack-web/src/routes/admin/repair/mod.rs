//! SQLite library-name & resolution repair (`POST /api/admin/repair-library-names`)
//! and encrypted pre-repair backup download (`GET /api/admin/library-repair-backup/{name}`).
//!
//! Mirrors Go's `internal/api/library_repair.go`.

mod planner;

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::Extension;
use axum::extract::{Path as AxumPath, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{Timelike as _, Utc};
use jellytrack_auth::Principal;
use jellytrack_backup::{
    BackupResult, encrypt_backup_bytes, encryption_available, get_backup_directory,
};
use jellytrack_core::security::sha256_hex;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tracing::{info, warn};

use crate::audit::record_audit;
use crate::responses::{json_error, json_response};
use crate::state::AppState;

use planner::{LibraryRepairPlan, apply_library_repair, plan_library_repair};

const REPAIR_TIMEOUT: Duration = Duration::from_mins(30);

/// Public diagnostic entry returned in repair & unassigned-cleanup samples.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryRepairDiagnostic {
    pub title: String,
    pub remote_id: String,
    pub server_id: String,
    pub reason: String,
    #[serde(skip)]
    pub media_id: String,
}

pub(crate) fn repair_diagnostic_samples(
    mut values: Vec<LibraryRepairDiagnostic>,
) -> Vec<LibraryRepairDiagnostic> {
    values.truncate(20);
    values
}

/// Validates exact `^JellyTrack-library-repair-[0-9]{8}T[0-9]{15}Z\.sqlite\.jtb$`.
pub(crate) fn is_valid_repair_backup_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("JellyTrack-library-repair-") else {
        return false;
    };
    let Some(stamp) = rest.strip_suffix("Z.sqlite.jtb") else {
        return false;
    };
    let bytes = stamp.as_bytes();
    if bytes.len() != 24 || bytes[8] != b'T' {
        return false;
    }
    bytes[..8].iter().all(u8::is_ascii_digit) && bytes[9..].iter().all(u8::is_ascii_digit)
}

/// Verifies `PRAGMA quick_check` and `PRAGMA foreign_key_check` on SQLite.
pub(crate) async fn check_repair_integrity(pool: &SqlitePool) -> Result<(), String> {
    let check: String = sqlx::query_scalar("PRAGMA quick_check")
        .fetch_one(pool)
        .await
        .map_err(|e| e.to_string())?;
    if check != "ok" {
        return Err("intégrité SQLite invalide".to_owned());
    }
    let fk_rows = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?;
    if !fk_rows.is_empty() {
        return Err(
            "relations invalides après import ; réparation des noms interrompue".to_owned(),
        );
    }
    Ok(())
}

/// `POST /api/admin/repair-library-names`
pub async fn repair_library_names(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
) -> Response {
    let Some(pool) = state.db.as_sqlite() else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Cette réparation temporaire concerne les bases SQLite importées.",
        );
    };

    let Ok(_guard) = state.library_repair_lock.try_lock() else {
        return json_error(StatusCode::CONFLICT, "Une réparation est déjà en cours.");
    };

    info!("library repair started");
    let run = run_library_repair(&state, principal.as_ref().map(|Extension(p)| p), pool);
    let run_res = tokio::time::timeout(REPAIR_TIMEOUT, run).await;

    match run_res {
        Ok(Ok(body)) => json_response(StatusCode::OK, &body),
        Ok(Err((status, msg))) => {
            warn!(status = status.as_u16(), error = %msg, "library repair failed");
            json_error(status, msg)
        }
        Err(_) => json_error(
            StatusCode::GATEWAY_TIMEOUT,
            "Réparation expirée après 30 minutes.",
        ),
    }
}

async fn run_library_repair(
    state: &AppState,
    principal: Option<&Principal>,
    pool: &SqlitePool,
) -> Result<Value, (StatusCode, String)> {
    if let Err(err) = check_repair_integrity(pool).await {
        return Err((
            StatusCode::CONFLICT,
            format!("Réparation interrompue : {err}"),
        ));
    }

    let LibraryRepairPlan {
        changes,
        identities,
        unresolved: diagnostics,
    } = plan_library_repair(pool)
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
    let unresolved = diagnostics.len();

    if changes.is_empty() && identities.is_empty() {
        return Ok(json!({
            "success": true,
            "repaired": 0,
            "unresolved": unresolved,
            "unresolvedSamples": repair_diagnostic_samples(diagnostics),
            "message": format!(
                "Aucun nom à corriger. {unresolved} média(s) sans correspondance certaine, conservé(s)."
            ),
        }));
    }

    let (backup_name, checksum) = create_library_repair_backup(pool).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Sauvegarde impossible ; aucune réparation effectuée. {e}"),
        )
    })?;

    let repaired = apply_library_repair(pool, &changes, &identities)
        .await
        .map_err(|e| {
            (
                StatusCode::CONFLICT,
                format!("Réparation annulée ; sauvegarde conservée : {backup_name}. {e}"),
            )
        })?;

    let resolutions_repaired = changes
        .iter()
        .filter(|c| !c.after_resolution.is_empty())
        .count();

    info!(
        media_repaired = repaired,
        resolutions_repaired,
        unresolved_media = unresolved,
        "library repair completed"
    );

    let audit_details = json!({
        "repaired": repaired,
        "serverIdentitiesRepaired": identities.len(),
        "unresolved": unresolved,
        "backup": backup_name,
    });
    record_audit(
        state,
        principal,
        "library_names.repair",
        None,
        Some(&audit_details),
    )
    .await;

    Ok(json!({
        "success": true,
        "repaired": repaired,
        "resolutionsRepaired": resolutions_repaired,
        "serverIdentitiesRepaired": identities.len(),
        "unresolved": unresolved,
        "unresolvedSamples": repair_diagnostic_samples(diagnostics),
        "backup": backup_name,
        "backupSHA256": checksum,
        "backupURL": format!("/api/admin/library-repair-backup/{backup_name}"),
        "message": format!(
            "Réparation terminée : {repaired} média(s) remis à jour, {resolutions_repaired} résolution(s) complétée(s), {} identifiant(s) de serveur importé corrigé(s), {unresolved} média(s) sans correspondance certaine conservé(s). Historique conservé. Sauvegarde : {backup_name}",
            identities.len()
        ),
    }))
}

/// Creates a verified `VACUUM INTO` snapshot encrypted with
/// `BACKUP_ENCRYPTION_KEY`, returning `(filename, sha256_hex)`.
pub(crate) async fn create_library_repair_backup(
    pool: &SqlitePool,
) -> Result<(String, String), String> {
    encryption_available().map_err(|e| e.to_string())?;
    let directory = get_backup_directory().map_err(|e| e.to_string())?;
    write_repair_backup(pool, directory, encrypt_backup_bytes).await
}

/// Deletes the plaintext snapshot, which holds every credential of the database, on
/// every way out: success, error, timeout or cancelled request.
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if let Err(err) = std::fs::remove_file(&self.0) {
            warn!(path = %self.0.display(), error = %err, "plaintext repair snapshot not removed");
        }
    }
}

/// Creates a file that only the JellyTrack account can read.
fn create_private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

async fn write_repair_backup(
    pool: &SqlitePool,
    directory: PathBuf,
    encrypt: fn(&[u8]) -> BackupResult<Vec<u8>>,
) -> Result<(String, String), String> {
    let stamp = Utc::now();
    let base_name = format!(
        "JellyTrack-library-repair-{}{:09}Z.sqlite",
        stamp.format("%Y%m%dT%H%M%S"),
        stamp.nanosecond()
    );
    let plain_path = directory.join(&base_name);
    // VACUUM INTO accepts an existing empty file and keeps its permissions.
    create_private_file(&plain_path).map_err(|e| e.to_string())?;
    let plain = RemoveOnDrop(plain_path);

    sqlx::query("VACUUM INTO ?")
        .bind(plain.0.to_string_lossy().as_ref())
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?;
    verify_snapshot_sqlite(&plain.0).await?;

    let written = tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&plain.0).map_err(|e| e.to_string())?;
        drop(plain);
        let encrypted = encrypt(&bytes).map_err(|e| e.to_string())?;
        let name = format!("{base_name}.jtb");
        let path = directory.join(&name);
        let mut file = create_private_file(&path).map_err(|e| e.to_string())?;
        if let Err(err) = file.write_all(&encrypted).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(err.to_string());
        }
        Ok((name, sha256_hex(&encrypted)))
    });
    written.await.map_err(|e| e.to_string())?
}

async fn verify_snapshot_sqlite(path: &Path) -> Result<(), String> {
    let opts = SqliteConnectOptions::new().filename(path).read_only(true);
    let snapshot_pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .map_err(|e| e.to_string())?;
    let res = check_repair_integrity(&snapshot_pool).await;
    snapshot_pool.close().await;
    res
}

/// `GET /api/admin/library-repair-backup/{name}`
pub async fn download_library_repair_backup(AxumPath(name): AxumPath<String>) -> Response {
    if !is_valid_repair_backup_name(&name) {
        return json_error(StatusCode::NOT_FOUND, "Sauvegarde introuvable.");
    }
    let Ok(directory) = get_backup_directory() else {
        return json_error(StatusCode::NOT_FOUND, "Sauvegarde introuvable.");
    };
    let path = directory.join(&name);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return json_error(StatusCode::NOT_FOUND, "Sauvegarde introuvable.");
    };
    if !meta.file_type().is_file() {
        return json_error(StatusCode::NOT_FOUND, "Sauvegarde introuvable.");
    }

    let Ok(contents) = tokio::fs::read(&path).await else {
        return json_error(StatusCode::NOT_FOUND, "Sauvegarde introuvable.");
    };

    let mut response = (StatusCode::OK, contents).into_response();
    let headers = response.headers_mut();
    if let Ok(disp) = HeaderValue::from_str(&format!(r#"attachment; filename="{name}""#)) {
        headers.insert(CONTENT_DISPOSITION, disp);
    }
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    response
}

#[cfg(test)]
mod tests {
    use jellytrack_db::TestDatabase;

    use super::*;

    #[test]
    fn validates_repair_backup_filename_strictly() {
        assert!(is_valid_repair_backup_name(
            "JellyTrack-library-repair-20260115T123456123456789Z.sqlite.jtb"
        ));
        assert!(!is_valid_repair_backup_name("../escape.sqlite.jtb"));
        assert!(!is_valid_repair_backup_name(
            "JellyTrack-library-repair-20260115T123456Z.sqlite.jtb"
        ));
    }
    #[tokio::test]
    async fn plaintext_snapshot_never_outlives_the_backup() {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        let pool = test_db.as_sqlite().unwrap();
        let directory =
            std::env::temp_dir().join(format!("jellytrack-repair-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let files = || -> Vec<String> {
            std::fs::read_dir(&directory)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        };
        let encrypt = |bytes: &[u8]| Ok(bytes.to_vec());

        // Dropped after its first poll, like a request cancelled during VACUUM.
        let cancelled = tokio::time::timeout(
            Duration::ZERO,
            write_repair_backup(pool, directory.clone(), encrypt),
        )
        .await;
        assert!(cancelled.is_err());
        assert_eq!(files(), Vec::<String>::new());

        let (name, _) = write_repair_backup(pool, directory.clone(), encrypt)
            .await
            .unwrap();
        assert!(is_valid_repair_backup_name(&name));
        assert_eq!(files(), [name]);
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
