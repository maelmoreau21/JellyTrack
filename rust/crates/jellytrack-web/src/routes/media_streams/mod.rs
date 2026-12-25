//! Media catalog, streams, remote sessions, and Jellyfin image proxy routes.
//!
//! Ports Go's `internal/api/{media_handlers,media_metrics,media_recovery,catalogue_deep_parity,stream_handlers,stream_recovery,proxy_handlers,multiserver_sessions}.go`.

pub mod catalogue_deep;
pub mod media_base;
pub mod media_collections;
pub mod media_handlers;
pub mod media_metrics;
pub mod proxy;
pub mod sql_rows;
pub mod streams;

use axum::Router;
use axum::routing::{get, post};

use crate::state::{AppState, protect_admin, protect_user};

pub use catalogue_deep::catalogue_deep_stats;

/// Builds the Axum router for all media, streams, remote sessions, and image proxy endpoints.
#[allow(clippy::needless_pass_by_value)]
pub fn router(state: AppState) -> Router<AppState> {
    let user_routes = Router::new()
        .route("/api/media", get(media_handlers::media_list))
        .route("/api/media/popular", get(media_collections::media_popular))
        .route(
            "/api/media/server-options",
            get(media_handlers::media_server_options),
        )
        .route(
            "/api/media/artist/{name}",
            get(media_collections::media_artist),
        )
        .route(
            "/api/media/collections",
            get(media_collections::media_collections),
        )
        .route("/api/media/{id}", get(media_handlers::media_detail))
        .route(
            "/api/media-metadata/{id}",
            get(media_handlers::media_metadata),
        )
        .route("/api/search", get(media_handlers::search))
        .route("/api/jellyfin/sessions", get(streams::jellyfin_sessions))
        .route("/api/jellyfin/image", get(proxy::jellyfin_image_proxy))
        .route(
            "/api/jellyfin/user-image",
            get(proxy::jellyfin_user_image_proxy),
        );

    let admin_routes = Router::new()
        .route(
            "/api/media/analysis",
            get(media_collections::media_analysis),
        )
        .route("/api/streams", get(streams::streams))
        .route("/api/streams/telemetry", get(streams::streams_telemetry))
        .route("/api/jellyfin/kill-stream", post(streams::kill_stream))
        .route("/api/jellyfin/send-message", post(streams::send_message));

    Router::new()
        .merge(protect_user(user_routes, &state))
        .merge(protect_admin(admin_routes, &state))
}
