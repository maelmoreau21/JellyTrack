//! Administrative and authentication audit entries (`"AdminAuditLog"`).
//!
//! Mirrors Go's `security.LogAudit`.

use chrono::Utc;
use jellytrack_core::security::generate_audit_id;
use serde_json::Value;

use crate::error::DbResult;
use crate::pool::Database;
use crate::time::format_utc;

/// Persists an administrative or authentication audit event into `"AdminAuditLog"`.
pub async fn log_audit(
    db: &Database,
    action: &str,
    actor_user_id: Option<&str>,
    actor_username: Option<&str>,
    target: Option<&str>,
    ip_address: Option<&str>,
    details: Option<&Value>,
) -> DbResult<()> {
    let id = generate_audit_id();
    let details_json = details.map(Value::to_string);
    let now = Utc::now();

    match db {
        Database::Sqlite(pool) => {
            sqlx::query(
                r#"INSERT INTO "AdminAuditLog" ("id", "action", "actorUserId", "actorUsername", "target", "ipAddress", "details", "createdAt") VALUES (?, ?, ?, ?, ?, ?, ?, ?)"#,
            )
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
            sqlx::query(
                r#"INSERT INTO "AdminAuditLog" ("id", "action", "actorUserId", "actorUsername", "target", "ipAddress", "details", "createdAt") VALUES ($1, $2, $3, $4, $5, $6, CAST($7 AS JSONB), $8)"#,
            )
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
