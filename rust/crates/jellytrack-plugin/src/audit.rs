//! Per-address throttling of plugin security audit entries.
//!
//! Unauthenticated callers can trigger these entries, so each action is written at
//! most once per address every ten minutes, for a bounded number of addresses.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use jellytrack_db::{Database, log_audit};
use serde_json::Value;
use tracing::warn;

/// Cooldown per `(action, ip)` before emitting another audit row.
pub const AUDIT_INTERVAL: Duration = Duration::from_secs(600);

/// Maximum distinct `(action, ip)` keys tracked simultaneously.
pub const AUDIT_MAX_KEYS: usize = 100;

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
