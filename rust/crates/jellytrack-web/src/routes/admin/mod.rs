//! Admin health, security, backups, logs, maintenance, library repair, and
//! unassigned cleanup routes (owned by `@db-dev`).

pub mod backups;
pub mod cleanup;
pub mod health;
pub mod history_import;
pub mod logs;
pub mod maintenance;
pub mod repair;
pub mod security;
pub mod unassigned;
pub mod users_admin;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, post};

use jellytrack_backup::MAX_BACKUP_UPLOAD_BYTES;

use crate::state::{AppState, protect_admin};

/// Registers all admin-protected management, backup, log, maintenance, and
/// repair endpoints.
#[allow(clippy::needless_pass_by_value)]
pub fn router(state: AppState) -> Router<AppState> {
    let admin_routes = Router::new()
        // Health, plugin diagnostics, and multi-server comparison
        .route("/api/admin/health", get(health::admin_health))
        .route(
            "/api/admin/plugin/health",
            get(health::get_plugin_health).post(health::post_plugin_health),
        )
        .route("/api/admin/server-compare", get(health::server_compare))
        // Security overview, audit log, smart thresholds, and session policy
        .route(
            "/api/admin/security/overview",
            get(security::security_overview),
        )
        .route("/api/admin/security/audit", get(security::security_audit))
        .route(
            "/api/admin/security/smart-settings",
            get(security::get_smart_settings).patch(security::update_smart_settings),
        )
        .route(
            "/api/admin/auth/session-policy",
            get(security::get_session_policy)
                .patch(security::update_session_policy)
                .post(security::update_session_policy),
        )
        // Admin user management
        .route(
            "/api/admin/users/duplicates",
            get(users_admin::get_user_duplicates).post(users_admin::cleanup_orphan_sso_users),
        )
        .route("/api/admin/users/merge", post(users_admin::merge_users))
        .route(
            "/api/admin/users/sync-deleted",
            post(users_admin::sync_deleted_users),
        )
        .route("/api/admin/users/{id}", delete(users_admin::delete_user))
        // Cleanup overview & stale movie deletion
        .route("/api/admin/cleanup", get(cleanup::admin_cleanup))
        .route(
            "/api/admin/cleanup/delete-stale-movies",
            post(cleanup::delete_stale_movies),
        )
        // Maintenance, predictions, metadata audit, and poster rotator
        .route("/api/predictions", get(maintenance::predictions))
        .route("/api/metadata-audit", get(maintenance::metadata_audit))
        .route(
            "/api/admin/consolidate-history",
            post(maintenance::consolidate_history),
        )
        .route(
            "/api/admin/integrity-cleanup",
            post(maintenance::integrity_cleanup),
        )
        .route(
            "/api/media/{id}/poster-rotator/rotate",
            post(maintenance::poster_rotator_rotate),
        )
        // System logs
        .route(
            "/api/logs/system",
            get(logs::get_system_logs).delete(logs::clear_system_logs),
        )
        .route("/api/logs/system/download", get(logs::download_system_logs))
        // Backups (export, encrypted full export, import, auto-backup lifecycle)
        .route("/api/backup/export", get(backups::backup_export))
        .route("/api/backup/export/full", post(backups::backup_export_full))
        .route(
            "/api/backup/import",
            post(backups::backup_import).layer(DefaultBodyLimit::max(MAX_BACKUP_UPLOAD_BYTES)),
        )
        .route(
            "/api/backup/import-history",
            post(history_import::import)
                .get(history_import::count)
                .delete(history_import::undo)
                .layer(DefaultBodyLimit::max(MAX_BACKUP_UPLOAD_BYTES)),
        )
        .route("/api/backup/auto", get(backups::backup_auto_list))
        .route(
            "/api/backup/auto/trigger",
            post(backups::backup_auto_trigger),
        )
        .route(
            "/api/backup/auto/download",
            get(backups::backup_auto_download),
        )
        .route(
            "/api/backup/auto/restore",
            post(backups::backup_auto_restore),
        )
        .route("/api/backup/auto/delete", post(backups::backup_auto_delete))
        // SQLite library-name repair & unassigned history cleanup
        .route(
            "/api/admin/repair-library-names",
            post(repair::repair_library_names),
        )
        .route(
            "/api/admin/library-repair-backup/{name}",
            get(repair::download_library_repair_backup),
        )
        .route(
            "/api/admin/cleanup-unassigned-history",
            post(unassigned::cleanup_unassigned_history),
        );

    protect_admin(admin_routes, &state)
}
