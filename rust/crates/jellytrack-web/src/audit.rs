//! Non-blocking admin audit logging helper for HTTP handlers.
//!
//! Mirrors Go's `internal/api/audit.go`.

use jellytrack_auth::{Principal, log_audit};
use serde_json::Value;
use tracing::warn;

use crate::state::AppState;

/// Records an administrative audit entry for an HTTP request.
///
/// Mirrors Go's `Handler.audit(r, action, target, details)`. A failed write is
/// logged and never fails the action itself.
pub async fn record_audit(
    state: &AppState,
    principal: Option<&Principal>,
    action: &str,
    target: Option<&str>,
    details: Option<&Value>,
) {
    let actor_user_id = principal
        .map(|p| p.jellyfin_user_id.as_str())
        .filter(|s| !s.is_empty());
    let actor_username = principal
        .map(|p| p.username.as_str())
        .filter(|s| !s.is_empty());
    let target_opt = target.filter(|s| !s.is_empty());
    let ip_opt = principal
        .map(|p| p.client_ip.as_str())
        .filter(|s| !s.is_empty());

    if let Err(err) = log_audit(
        &state.db,
        action,
        actor_user_id,
        actor_username,
        target_opt,
        ip_opt,
        details,
    )
    .await
    {
        warn!(action, error = %err, "record audit event failed");
    }
}
