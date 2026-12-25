//! SQLite library-name & resolution repair (`POST /api/admin/repair-library-names`)
//! and encrypted pre-repair backup download (`GET /api/admin/library-repair-backup/{name}`).
//!
//! Mirrors Go's `internal/api/library_repair.go`.

use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

use axum::Extension;
use axum::extract::{Path as AxumPath, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, HOST};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{Timelike as _, Utc};
use jellytrack_auth::{Principal, same_origin};
use jellytrack_backup::{encrypt_backup_bytes, encryption_available, get_backup_directory};
use jellytrack_core::security::{sha256_hex, validate_safe_server_url};
use jellytrack_jellyfin::{
    Client as JellyfinClient, Item, ProviderIndex, is_legacy_server_alias, item_resolution,
};
use jellytrack_stats::normalize_resolution;
use serde::Serialize;
use serde_json::json;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tracing::{info, warn};

use crate::audit::record_audit;
use crate::responses::{json_error, json_response};
use crate::state::AppState;

const REPAIR_TIMEOUT: Duration = Duration::from_mins(30);

type RepairMediaRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    String,
    String,
);

struct LibraryRepairChange {
    id: String,
    server: String,
    remote: String,
    before: Option<String>,
    after: String,
    before_resolution: Option<String>,
    after_resolution: String,
}

struct LibraryRepairServerChange {
    id: String,
    before: String,
    after: String,
}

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

fn is_imported_repair_identity(stored: &str) -> bool {
    let Some(num) = stored.strip_prefix("imported-server-") else {
        return false;
    };
    let bytes = num.as_bytes();
    !bytes.is_empty()
        && matches!(bytes[0], b'1'..=b'9')
        && bytes[1..].iter().all(u8::is_ascii_digit)
}

fn provisional_repair_identity(id: &str, stored: &str) -> bool {
    let trimmed = stored.trim();
    trimmed.is_empty()
        || is_legacy_server_alias(trimmed)
        || repair_remote_id(trimmed) == repair_remote_id(id)
        || is_imported_repair_identity(trimmed)
}

/// Normalizes 32-hex UUIDs to compact lowercase, preserving arbitrary remote IDs.
fn repair_remote_id(id: &str) -> String {
    let trimmed = id.trim();
    let compact = trimmed.replace('-', "");
    if compact.len() == 32 && compact.bytes().all(|b| b.is_ascii_hexdigit()) {
        return compact.to_ascii_lowercase();
    }
    trimmed.to_owned()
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
#[allow(clippy::too_many_lines)]
pub async fn repair_library_names(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    headers: HeaderMap,
) -> Response {
    let host = headers
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !same_origin(&headers, host, "") {
        warn!(status = 403, "library repair failed: origin rejected");
        return json_error(StatusCode::FORBIDDEN, "Origine refusée.");
    }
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
    let run_res = tokio::time::timeout(REPAIR_TIMEOUT, async {
        if let Err(err) = check_repair_integrity(pool).await {
            return Err((
                StatusCode::CONFLICT,
                format!("Réparation interrompue : {err}"),
            ));
        }

        let (changes, identities, unresolved, diagnostics) = plan_library_repair(pool)
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;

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
            &state,
            principal.as_ref().map(|Extension(p)| p),
            &headers,
            None,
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
    })
    .await;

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

#[allow(clippy::too_many_lines)]
async fn plan_library_repair(
    pool: &SqlitePool,
) -> Result<
    (
        Vec<LibraryRepairChange>,
        Vec<LibraryRepairServerChange>,
        usize,
        Vec<LibraryRepairDiagnostic>,
    ),
    String,
> {
    let servers: Vec<(String, String, String, String)> = sqlx::query_as(
        r#"SELECT "id","jellyfinServerId","url",COALESCE("jellyfinApiKey",'')
           FROM "Server"
           WHERE EXISTS(SELECT 1 FROM "Media" WHERE "serverId"="Server"."id")"#,
    )
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    let mut changes = Vec::new();
    let mut identities = Vec::new();
    let mut unresolved: usize = 0;
    let mut diagnostics = Vec::new();

    for (srv_id, jid, url, api_key) in servers {
        if validate_safe_server_url(&url).is_err() {
            return Err(format!(
                "URL Jellyfin invalide pour le serveur {srv_id} ; aucune réparation effectuée"
            ));
        }
        let client = JellyfinClient::new(&url, &api_key).map_err(|_| {
            format!("Configurer la clé API Jellyfin du serveur {srv_id} avant la réparation")
        })?;
        let info = client.system_info().await.map_err(|_| {
            format!("Jellyfin inaccessible pour le serveur {srv_id} ; aucune réparation effectuée")
        })?;

        let identity_mismatch = repair_remote_id(&info.id) != repair_remote_id(&jid);
        let provisional = provisional_repair_identity(&srv_id, &jid);
        if info.id.trim().is_empty() || (identity_mismatch && !provisional) {
            if info.id.trim().is_empty() {
                return Err(format!(
                    "Jellyfin ne renvoie aucun identifiant pour le serveur {srv_id} ; aucune réparation effectuée"
                ));
            }
            return Err(format!(
                "Identité Jellyfin différente pour le serveur {srv_id} : enregistré dans la base = {:?} ; renvoyé par Jellyfin = {:?}. Vérifier l'identifiant importé et le serveur configuré. Aucune réparation effectuée.",
                jid, info.id
            ));
        }

        if identity_mismatch {
            let others: Vec<String> =
                sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server" WHERE "id" <> ?"#)
                    .bind(&srv_id)
                    .fetch_all(pool)
                    .await
                    .map_err(|e| e.to_string())?;
            if others
                .iter()
                .any(|other| repair_remote_id(other) == repair_remote_id(&info.id))
            {
                return Err(
                    "Cet identifiant Jellyfin est déjà lié à un autre serveur ; aucune fusion automatique."
                        .to_owned(),
                );
            }
        }

        let libs = client.libraries().await.map_err(|_| {
            format!("Bibliothèques Jellyfin indisponibles pour le serveur {srv_id} ; aucune réparation effectuée")
        })?;
        if libs.is_empty() {
            return Err(format!(
                "Bibliothèques Jellyfin indisponibles pour le serveur {srv_id} ; aucune réparation effectuée"
            ));
        }

        let mut catalog: Vec<Item> = Vec::new();
        let mut membership: HashMap<String, String> = HashMap::new();
        let mut resolutions: HashMap<String, String> = HashMap::new();
        let mut ambiguous: HashSet<String> = HashSet::new();

        for lib in libs {
            if lib.id.is_empty() || lib.name.trim().is_empty() {
                return Err(format!(
                    "Bibliothèque Jellyfin incomplète pour le serveur {srv_id}"
                ));
            }
            let lib_items = client.library_items(&lib.id).await.map_err(|_| {
                format!("Lecture des bibliothèques Jellyfin échouée pour le serveur {srv_id} ; aucune réparation effectuée")
            })?;
            for item in lib_items {
                let key = repair_remote_id(&item.id);
                if let Some(res) = item_resolution(&item) {
                    resolutions.insert(key.clone(), res.to_owned());
                }
                if let Some(old) = membership.get(&key)
                    && old != &lib.name
                {
                    ambiguous.insert(key.clone());
                }
                membership.insert(key, lib.name.clone());
                catalog.push(item);
            }
        }

        let provider_index = ProviderIndex::new(&catalog);
        let media_rows: Vec<RepairMediaRow> = sqlx::query_as(
            r#"SELECT "id","jellyfinMediaId","libraryName","resolution","title","type",COALESCE("providerIds",'{}')
               FROM "Media" WHERE "serverId"=?"#,
        )
        .bind(&srv_id)
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?;

        let mut matched: usize = 0;
        for (mid, remote, before_lib, before_res, title, kind, raw_providers) in media_rows {
            let key = repair_remote_id(&remote);
            let mut found_name = membership.get(&key).cloned();
            let mut provider_recovered = false;

            if found_name.is_none()
                && let Ok(ids) = serde_json::from_str::<HashMap<String, String>>(&raw_providers)
                && let Some(item) = provider_index.match_item(&kind, &ids)
            {
                let item_key = repair_remote_id(&item.id);
                if !ambiguous.contains(&item_key)
                    && let Some(name) = membership.get(&item_key)
                {
                    found_name = Some(name.clone());
                    provider_recovered = true;
                }
            }

            let Some(after_name) = found_name.filter(|_| !ambiguous.contains(&key)) else {
                unresolved += 1;
                let reason = if ambiguous.contains(&key) {
                    "Présence dans plusieurs bibliothèques de noms différents"
                } else if key.starts_with("imported-media-") || key.is_empty() {
                    "Identifiant Jellyfin manquant dans l’ancien import"
                } else {
                    "Identifiant absent du catalogue Jellyfin accessible"
                };
                diagnostics.push(LibraryRepairDiagnostic {
                    title,
                    remote_id: remote,
                    server_id: srv_id.clone(),
                    reason: reason.to_owned(),
                    media_id: mid,
                });
                continue;
            };

            matched += 1;
            let after_resolution = if !provider_recovered
                && normalize_resolution(before_res.as_deref().unwrap_or("")) == "Unknown"
            {
                resolutions.get(&key).cloned().unwrap_or_default()
            } else {
                String::new()
            };

            if before_lib.as_deref() != Some(after_name.as_str()) || !after_resolution.is_empty() {
                changes.push(LibraryRepairChange {
                    id: mid,
                    server: srv_id.clone(),
                    remote,
                    before: before_lib,
                    after: after_name,
                    before_resolution: before_res,
                    after_resolution,
                });
            }
        }

        if identity_mismatch {
            if matched == 0 {
                return Err(format!(
                    "Identifiant importé provisoire pour le serveur {srv_id}, mais aucun média existant confirmé par Jellyfin ; aucune réparation effectuée"
                ));
            }
            if !is_legacy_server_alias(&jid) {
                identities.push(LibraryRepairServerChange {
                    id: srv_id,
                    before: jid,
                    after: info.id,
                });
            }
        }
    }

    Ok((changes, identities, unresolved, diagnostics))
}

async fn apply_library_repair(
    pool: &SqlitePool,
    changes: &[LibraryRepairChange],
    identities: &[LibraryRepairServerChange],
) -> Result<usize, String> {
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;

    for identity in identities {
        let rows: Vec<(String, String)> =
            sqlx::query_as(r#"SELECT "id","jellyfinServerId" FROM "Server""#)
                .fetch_all(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        let conflict = rows.iter().any(|(id, jid)| {
            id != &identity.id && repair_remote_id(jid) == repair_remote_id(&identity.after)
        });
        if conflict {
            return Err(
                "Cet identifiant Jellyfin est déjà lié à un autre serveur ; aucune fusion automatique."
                    .to_owned(),
            );
        }

        let res = sqlx::query(
            r#"UPDATE "Server" SET "jellyfinServerId"=?, "updatedAt"=CURRENT_TIMESTAMP WHERE "id"=? AND "jellyfinServerId"=?"#,
        )
        .bind(&identity.after)
        .bind(&identity.id)
        .bind(&identity.before)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        if res.rows_affected() != 1 {
            return Err(
                "Configuration du serveur modifiée pendant la préparation. Relancer la tâche."
                    .to_owned(),
            );
        }

        let actual: String =
            sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server" WHERE "id"=?"#)
                .bind(&identity.id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        if actual != identity.after {
            return Err("Vérification de l'identifiant du serveur échouée".to_owned());
        }
    }

    for c in changes {
        let res = sqlx::query(
            r#"UPDATE "Media"
               SET "libraryName"=?,
                   "resolution"=CASE WHEN ?<>'' THEN ? ELSE "resolution" END,
                   "updatedAt"=CURRENT_TIMESTAMP
               WHERE "id"=? AND "serverId"=? AND "jellyfinMediaId"=?
                 AND "libraryName" IS ?
                 AND (?='' OR "resolution" IS ?)"#,
        )
        .bind(&c.after)
        .bind(&c.after_resolution)
        .bind(&c.after_resolution)
        .bind(&c.id)
        .bind(&c.server)
        .bind(&c.remote)
        .bind(&c.before)
        .bind(&c.after_resolution)
        .bind(&c.before_resolution)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        if res.rows_affected() != 1 {
            return Err(
                "Les données ont changé pendant la préparation. Relancer la tâche.".to_owned(),
            );
        }

        let actual: String = sqlx::query_scalar(
            r#"SELECT "libraryName" FROM "Media" WHERE "id"=? AND "serverId"=?"#,
        )
        .bind(&c.id)
        .bind(&c.server)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        if actual != c.after {
            return Err("Vérification de la réparation échouée".to_owned());
        }

        if !c.after_resolution.is_empty() {
            let actual_res: String =
                sqlx::query_scalar(r#"SELECT "resolution" FROM "Media" WHERE "id"=?"#)
                    .bind(&c.id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            if actual_res != c.after_resolution {
                return Err("Vérification de résolution échouée".to_owned());
            }
        }
    }

    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(changes.len())
}

/// Creates a verified `VACUUM INTO` snapshot encrypted with
/// `BACKUP_ENCRYPTION_KEY`, returning `(filename, sha256_hex)`.
pub(crate) async fn create_library_repair_backup(
    pool: &SqlitePool,
) -> Result<(String, String), String> {
    encryption_available().map_err(|e| e.to_string())?;
    let directory = get_backup_directory().map_err(|e| e.to_string())?;

    let stamp = Utc::now();
    let base_name = format!(
        "JellyTrack-library-repair-{}{:09}Z.sqlite",
        stamp.format("%Y%m%dT%H%M%S"),
        stamp.nanosecond()
    );
    let plain_path = directory.join(&base_name);

    // Ensure target does not already exist; SQLite VACUUM INTO requires the file
    // not to exist beforehand.
    if plain_path.exists() {
        return Err("fichier temporaire déjà existant".to_owned());
    }

    let vacuum_res = sqlx::query("VACUUM INTO ?")
        .bind(plain_path.to_string_lossy().as_ref())
        .execute(pool)
        .await;
    if let Err(err) = vacuum_res {
        let _ = std::fs::remove_file(&plain_path);
        return Err(err.to_string());
    }

    let verify_res = verify_snapshot_sqlite(&plain_path).await;
    if let Err(err) = verify_res {
        let _ = std::fs::remove_file(&plain_path);
        return Err(err);
    }

    let plain_bytes = std::fs::read(&plain_path).map_err(|e| {
        let _ = std::fs::remove_file(&plain_path);
        e.to_string()
    })?;
    let _ = std::fs::remove_file(&plain_path);

    let encrypted = encrypt_backup_bytes(&plain_bytes).map_err(|e| e.to_string())?;
    let encrypted_name = format!("{base_name}.jtb");
    let encrypted_path = directory.join(&encrypted_name);

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&encrypted_path)
        .map_err(|e| e.to_string())?;
    if let Err(err) = file.write_all(&encrypted).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&encrypted_path);
        return Err(err.to_string());
    }

    let checksum = sha256_hex(&encrypted);
    Ok((encrypted_name, checksum))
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
}
