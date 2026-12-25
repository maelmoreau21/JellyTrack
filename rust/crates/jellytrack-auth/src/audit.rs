//! Database-backed administrative and authentication audit logging.
//!
//! Mirrors Go's `security.LogAudit` writing to the `"AdminAuditLog"` table on
//! both SQLite and PostgreSQL.

use chrono::Utc;
use jellytrack_core::security::generate_audit_id;
use jellytrack_db::{Database, format_utc};
use serde_json::Value;

use crate::error::AuthError;

/// Persists an administrative or authentication audit event into `"AdminAuditLog"`.
pub async fn log_audit(
    db: &Database,
    action: &str,
    actor_user_id: Option<&str>,
    actor_username: Option<&str>,
    target: Option<&str>,
    ip_address: Option<&str>,
    details: Option<&Value>,
) -> Result<(), AuthError> {
    let id = generate_audit_id();
    let details_json = details.and_then(|v| serde_json::to_string(v).ok());
    let now = Utc::now();

    match db {
        Database::Sqlite(pool) => {
            let query = db.bind(
                r#"INSERT INTO "AdminAuditLog" ("id", "action", "actorUserId", "actorUsername", "target", "ipAddress", "details", "createdAt") VALUES (?, ?, ?, ?, ?, ?, ?, ?)"#,
            );
            sqlx::query(&query)
                .bind(id)
                .bind(action)
                .bind(actor_user_id)
                .bind(actor_username)
                .bind(target)
                .bind(ip_address)
                .bind(details_json)
                .bind(format_utc(now))
                .execute(pool)
                .await?;
        }
        Database::Postgres(pool) => {
            let query = db.bind(
                r#"INSERT INTO "AdminAuditLog" ("id", "action", "actorUserId", "actorUsername", "target", "ipAddress", "details", "createdAt") VALUES (?, ?, ?, ?, ?, ?, CAST(? AS JSONB), ?)"#,
            );
            sqlx::query(&query)
                .bind(id)
                .bind(action)
                .bind(actor_user_id)
                .bind(actor_username)
                .bind(target)
                .bind(ip_address)
                .bind(details_json)
                .bind(now)
                .execute(pool)
                .await?;
        }
    }

    Ok(())
}
