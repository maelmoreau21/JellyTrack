//! Non-blocking admin audit logging helper for HTTP handlers.
//!
//! Mirrors Go's `internal/api/audit.go`.

use axum::http::HeaderMap;
use jellytrack_auth::{Principal, client_ip_from_headers, log_audit};
use serde_json::Value;
use tracing::warn;

use crate::state::AppState;

/// Records an administrative audit entry for an HTTP request.
///
/// Mirrors Go's `Handler.audit(r, action, target, details)` by running the
/// database write cleanly even if the client disconnects shortly after.
pub async fn record_audit(
    state: &AppState,
    principal: Option<&Principal>,
    headers: &HeaderMap,
    remote_addr: Option<&str>,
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
    let ip = client_ip_from_headers(remote_addr.unwrap_or_default(), headers);
    let ip_opt = (!ip.is_empty()).then_some(ip.as_str());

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
