//! Security audit logging and per-address throttling for plugin events.
//!
//! Mirrors Go's `internal/plugin/audit.go` and `internal/security/security.go`'s `LogAudit`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::Utc;
use jellytrack_core::security::generate_audit_id;
use jellytrack_db::{Database, format_utc};
use serde_json::Value;
use tracing::warn;

use crate::error::PluginResult;

/// Cooldown per `(action, ip)` before emitting another audit row.
pub const AUDIT_INTERVAL: Duration = Duration::from_secs(600);

/// Maximum distinct `(action, ip)` keys tracked simultaneously.
pub const AUDIT_MAX_KEYS: usize = 100;

/// Inserts a security/administrative audit record into `"AdminAuditLog"`.
pub async fn log_audit(
    db: &Database,
    action: &str,
    actor_user_id: Option<&str>,
    actor_username: Option<&str>,
    target: Option<&str>,
    ip_address: Option<&str>,
    details: Option<&Value>,
) -> PluginResult<()> {
    let id = generate_audit_id();
    let details_json = details.and_then(|v| serde_json::to_string(v).ok());
    let now = Utc::now();

    match db {
        Database::Sqlite(pool) => {
            sqlx::query(
                r#"INSERT INTO "AdminAuditLog" ("id", "action", "actorUserId", "actorUsername", "target", "ipAddress", "details", "createdAt")
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?)"#,
            )
            .bind(&id)
            .bind(action)
            .bind(actor_user_id)
            .bind(actor_username)
            .bind(target)
            .bind(ip_address)
            .bind(details_json.as_deref())
            .bind(format_utc(now))
            .execute(pool)
            .await?;
        }
        Database::Postgres(pool) => {
            sqlx::query(
                r#"INSERT INTO "AdminAuditLog" ("id", "action", "actorUserId", "actorUsername", "target", "ipAddress", "details", "createdAt")
                   VALUES ($1, $2, $3, $4, $5, $6, CAST($7 AS JSONB), $8)"#,
            )
            .bind(&id)
            .bind(action)
            .bind(actor_user_id)
            .bind(actor_username)
            .bind(target)
            .bind(ip_address)
            .bind(details_json.as_deref())
            .bind(now)
            .execute(pool)
            .await?;
        }
    }

    Ok(())
}

/// Bounded per-`(action, ip)` audit throttle preventing unauthenticated flood writes.
#[derive(Debug, Default)]
pub struct AuditThrottle {
    entries: Mutex<HashMap<String, Instant>>,
}

impl AuditThrottle {
    /// Creates an empty audit throttle table.
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Returns `true` if `(action, ip)` should be audited now and records its cooldown.
    pub fn should_record(&self, action: &str, ip: &str) -> bool {
        let now = Instant::now();
        let key = format!("{action}\0{ip}");
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|_, until| now < *until);
        if guard.contains_key(&key) || guard.len() >= AUDIT_MAX_KEYS {
            return false;
        }
        guard.insert(key, now + AUDIT_INTERVAL);
        true
    }

    /// Records a throttled security audit event into `"AdminAuditLog"`.
    pub async fn record(&self, db: &Database, action: &str, ip: &str, details: Option<&Value>) {
        if !self.should_record(action, ip) {
            return;
        }
        if let Err(err) = log_audit(db, action, None, None, None, Some(ip), details).await {
            warn!(action, error = %err, "record plugin security event");
        }
    }
}
