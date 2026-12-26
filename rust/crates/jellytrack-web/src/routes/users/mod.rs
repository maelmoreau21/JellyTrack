//! User listing, profile, active stream, wrapped, and personal server routes.
//!
//! Ports Go's `internal/api/user_handlers.go`, `users_profile.go`, and
//! `personal_accounts.go`. Auth routes (`/api/auth/*`, `/api/me/accounts*`) are
//! mounted directly in `jellytrack_web::build_router`, and Wrapped aggregation
//! delegates to canonical `crate::routes::analytics_history::wrapped`.

pub mod detail;
pub mod list;
pub mod personal;
pub mod profile;

use axum::Router;
use axum::routing::{get, post};

use crate::state::{AppState, protect_admin, protect_user};

/// Registers all user, profile, wrapped, and personal server endpoints.
#[allow(clippy::needless_pass_by_value)]
pub fn router(state: AppState) -> Router<AppState> {
    let user_routes = protect_user(
        Router::new()
            .route("/api/me/wrapped", get(personal::personal_wrapped))
            .route("/api/me/server", get(personal::own_server))
            .route("/api/me/server/sync", post(personal::own_server_sync))
            .route("/api/users/{id}", get(detail::user_detail))
            .route(
                "/api/users/{id}/active-stream",
                get(detail::user_active_stream),
            )
            .route("/api/wrapped/{id}", get(detail::user_wrapped)),
        &state,
    );

    let admin_routes = protect_admin(
        Router::new().route("/api/users", get(list::list_users)),
        &state,
    );

    Router::new().merge(user_routes).merge(admin_routes)
}
