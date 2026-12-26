//! System log file inventory, audit log listing, clearing, and downloads.
//!
//! Mirrors Go's `internal/api/logs_recovery.go` and log handlers in `admin_handlers.go`.

use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use axum::Extension;
use axum::extract::State;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, SecondsFormat, Utc};
use jellytrack_auth::Principal;
use jellytrack_core::logging::{LogItem, compact_json_string, normalize_log_pagination};
use jellytrack_db::{Database, api_time};
use serde::Serialize;
use serde_json::{Value, json};

use crate::audit::record_audit;
use crate::responses::{bounded_int, json_error, json_response, query_map};
use crate::state::AppState;

const ACTIVE_LOG_FILE: &str = "jellytrack.log";

type SystemAuditRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LogFileMetadata {
    filename: String,
    name: String,
    size_bytes: u64,
    formatted_size: String,
    updated_at: String,
    modified_at: String,
    is_current: bool,
    file_role: String,
    line_count: u64,
}

fn log_directory() -> PathBuf {
    match std::env::var("LOG_DIR") {
        Ok(val) if !val.trim().is_empty() => PathBuf::from(val),
        _ => PathBuf::from("./logs"),
    }
}

/// `GET /api/logs/system` — returns system log files metadata and paginated DB audit logs.
pub async fn get_system_logs(State(state): State<AppState>, uri: Uri) -> Response {
    let query = query_map(&uri);
    let log_dir = log_directory();

    // Counting lines reads every archive in full.
    let listing = tokio::task::spawn_blocking(move || recovery_log_files(&log_dir)).await;
    let Ok(Ok((files, total_size))) = listing else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de lire les fichiers de journaux.",
        );
    };

    let page_num = bounded_int(query.get("page").map(String::as_str), 1, 1, 1_000);
    let page_size = bounded_int(query.get("pageSize").map(String::as_str), 50, 1, 200);
    let action = query.get("action").map_or("", |s| s.trim());

    let Ok((audit_logs, total_audit)) =
        fetch_system_audit_logs(&state.db, page_num, page_size, action).await
    else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger le journal d'audit.",
        );
    };

    let retention_days = read_log_retention_days(&state.db).await;

    json_response(
        StatusCode::OK,
        &json!({
            "success": true,
            "files": files,
            "totalSizeBytes": total_size,
            "retentionDays": retention_days,
            "logs": audit_logs,
            "total": total_audit,
            "page": page_num,
            "pageSize": page_size,
        }),
    )
}

/// `DELETE /api/logs/system` — deletes a single archived log file (`?file=...`)
/// or truncates/removes all logs and clears `AdminAuditLog`.
pub async fn clear_system_logs(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let log_dir = log_directory();
    let file_param = query.get("file").map_or("", String::as_str);

    if !file_param.is_empty() {
        let Ok(path) = recovery_log_path(&log_dir, file_param) else {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Fichier de journal invalide ou actif.",
            );
        };
        if file_param == ACTIVE_LOG_FILE {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Fichier de journal invalide ou actif.",
            );
        }
        if tokio::fs::remove_file(&path).await.is_err() {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de supprimer le fichier de journal.",
            );
        }
        record_audit(
            &state,
            principal.as_ref().map(|Extension(p)| p),
            "Delete Log File",
            Some(file_param),
            None,
        )
        .await;
        return json_response(
            StatusCode::OK,
            &json!({
                "success": true,
                "message": format!("Fichier {file_param} supprimé."),
            }),
        );
    }

    let cleared = tokio::task::spawn_blocking(move || clear_log_files(&log_dir)).await;
    if !matches!(cleared, Ok(Ok(()))) {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de réinitialiser un fichier de journal.",
        );
    }

    if clear_system_audit_logs(&state.db).await.is_err() {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de réinitialiser le journal d'audit.",
        );
    }

    // Written after the purge: an emptied log must still name who emptied it.
    record_audit(
        &state,
        principal.as_ref().map(|Extension(p)| p),
        "logs.cleared",
        None,
        None,
    )
    .await;

    json_response(
        StatusCode::OK,
        &json!({
            "success": true,
            "message": "Journaux système effacés avec succès.",
        }),
    )
}

/// `GET /api/logs/system/download?file=...` — downloads a validated `.log` file.
pub async fn download_system_logs(uri: Uri) -> Response {
    let query = query_map(&uri);
    let file_param = query
        .get("file")
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(ACTIVE_LOG_FILE);

    let Ok(path) = recovery_log_path(&log_directory(), file_param) else {
        return json_error(StatusCode::NOT_FOUND, "Fichier de journal introuvable.");
    };

    let Ok(contents) = tokio::fs::read(&path).await else {
        return json_error(StatusCode::NOT_FOUND, "Fichier de journal introuvable.");
    };

    let mut response = (StatusCode::OK, contents).into_response();
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!(r#"attachment; filename="{file_param}""#)) {
        headers.insert(CONTENT_DISPOSITION, disp);
    }
    response
}

fn recovery_log_files(directory: &Path) -> io::Result<(Vec<LogFileMetadata>, u64)> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        Err(err) => return Err(err),
    };

    let today = Utc::now().format("%Y-%m-%d").to_string();
    let mut files = Vec::new();
    let mut total: u64 = 0;

    for entry_res in entries {
        let entry = entry_res?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_log_file(Path::new(&name)) {
            continue;
        }
        let meta = entry.metadata()?;
        let path = recovery_log_path(directory, &name)?;
        let line_count = count_log_lines(&path)?;
        let size = meta.len();
        total = total.saturating_add(size);

        let is_current = name == ACTIVE_LOG_FILE;
        let file_role = if is_current {
            "master"
        } else if name.contains(&today) {
            "daily"
        } else {
            "archive"
        };

        let updated = meta
            .modified()
            .map_or_else(|_| Utc::now(), DateTime::<Utc>::from)
            .to_rfc3339_opts(SecondsFormat::Secs, true);

        files.push(LogFileMetadata {
            filename: name.clone(),
            name,
            size_bytes: size,
            formatted_size: format_log_size(size),
            updated_at: updated.clone(),
            modified_at: updated,
            is_current,
            file_role: file_role.to_owned(),
            line_count,
        });
    }

    files.sort_by(|left, right| {
        right
            .is_current
            .cmp(&left.is_current)
            .then_with(|| right.updated_at.cmp(&left.updated_at))
    });

    Ok((files, total))
}

/// Empties the active log file and deletes the archives.
fn clear_log_files(directory: &Path) -> io::Result<()> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_file() || !is_log_file(&path) {
            continue;
        }
        if entry.file_name() == ACTIVE_LOG_FILE {
            std::fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

fn is_log_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
}

fn format_log_size(size: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    if size >= 1024 * 1024 {
        format!("{:.2} Mo", (size as f64) / (1024.0 * 1024.0))
    } else if size >= 1024 {
        format!("{:.1} Ko", (size as f64) / 1024.0)
    } else {
        format!("{size} B")
    }
}

fn recovery_log_path(directory: &Path, filename: &str) -> io::Result<PathBuf> {
    let invalid = filename.is_empty()
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains('\r')
        || filename.contains('\n')
        || filename == "."
        || filename == ".."
        || !is_log_file(Path::new(filename));
    if invalid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid log filename",
        ));
    }

    let path = directory.join(filename);
    let meta = std::fs::symlink_metadata(&path)?;
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid log file",
        ));
    }
    Ok(path)
}

/// Counts lines via streaming 64 KiB buffer (handles arbitrarily long lines).
pub(crate) fn count_log_lines(path: &Path) -> io::Result<u64> {
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut lines: u64 = 0;
    let mut last_byte = b'\n';
    let mut nonempty = false;

    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        nonempty = true;
        last_byte = buf[n - 1];
        for &byte in &buf[..n] {
            if byte == b'\n' {
                lines = lines.saturating_add(1);
            }
        }
    }

    if nonempty && last_byte != b'\n' {
        lines = lines.saturating_add(1);
    }
    Ok(lines)
}

async fn read_log_retention_days(db: &Database) -> i64 {
    let sql =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<Option<String>> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
    };

    let Some(Some(text)) = raw else {
        return 30;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
        return 30;
    };
    let Some(days) = parsed
        .get("schedulerIntervals")
        .and_then(|v| v.get("logRetentionDays"))
        .and_then(Value::as_i64)
    else {
        return 30;
    };
    if (0..=365).contains(&days) { days } else { 30 }
}

async fn fetch_system_audit_logs(
    db: &Database,
    page: i64,
    page_size: i64,
    action_filter: &str,
) -> Result<(Vec<LogItem>, i64), sqlx::Error> {
    let (_, limit, offset) = normalize_log_pagination(page, page_size);
    let has_action = !action_filter.is_empty();

    let count_sql = if has_action {
        db.bind(r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action" = ?"#)
    } else {
        r#"SELECT COUNT(*) FROM "AdminAuditLog""#.into()
    };

    let total: i64 = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(&*count_sql));
            if has_action {
                q = q.bind(action_filter);
            }
            q.fetch_one(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(&*count_sql));
            if has_action {
                q = q.bind(action_filter);
            }
            q.fetch_one(pool).await?
        }
    };

    let list_sql = if has_action {
        db.bind(
            r#"SELECT "id", "action", "actorUsername", "target", "ipAddress", CAST("details" AS TEXT), CAST("createdAt" AS TEXT) FROM "AdminAuditLog" WHERE "action" = ? ORDER BY "createdAt" DESC LIMIT ? OFFSET ?"#,
        )
    } else {
        db.bind(
            r#"SELECT "id", "action", "actorUsername", "target", "ipAddress", CAST("details" AS TEXT), CAST("createdAt" AS TEXT) FROM "AdminAuditLog" ORDER BY "createdAt" DESC LIMIT ? OFFSET ?"#,
        )
    };

    let rows: Vec<SystemAuditRow> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*list_sql));
            if has_action {
                q = q.bind(action_filter);
            }
            q.bind(limit).bind(offset).fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*list_sql));
            if has_action {
                q = q.bind(action_filter);
            }
            q.bind(limit).bind(offset).fetch_all(pool).await?
        }
    };

    let items = rows
        .into_iter()
        .map(
            |(id, action, actor, target, ip, details, created_at)| LogItem {
                id,
                action,
                actor,
                target,
                ip,
                details: details.map(|d| compact_json_string(&d)),
                created_at: api_time(created_at),
            },
        )
        .collect();

    Ok((items, total))
}

async fn clear_system_audit_logs(db: &Database) -> Result<(), sqlx::Error> {
    let sql = r#"DELETE FROM "AdminAuditLog""#;
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(sql).execute(pool).await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(sql).execute(pool).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_logs_empties_the_active_file_and_keeps_other_files() {
        let dir = std::env::temp_dir().join(format!("jellytrack-logs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in [ACTIVE_LOG_FILE, "jellytrack-2026-01-01.log", "notes.txt"] {
            std::fs::write(dir.join(name), "one\ntwo").unwrap();
        }
        let (files, total) = recovery_log_files(&dir).unwrap();
        assert_eq!((files.len(), total, files[0].line_count), (2, 14, 2));

        clear_log_files(&dir).unwrap();

        assert_eq!(std::fs::read(dir.join(ACTIVE_LOG_FILE)).unwrap(), b"");
        assert!(!dir.join("jellytrack-2026-01-01.log").exists());
        assert!(dir.join("notes.txt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
