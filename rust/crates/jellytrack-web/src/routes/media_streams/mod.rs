//! Media catalog, streams, remote sessions, and Jellyfin image proxy routes.
//!
//! Ports Go's `internal/api/{media_handlers,media_metrics,media_recovery,stream_handlers,stream_recovery,proxy_handlers,multiserver_sessions}.go`.

pub mod live_metadata;
pub mod media_analysis;
pub mod media_base;
pub mod media_behavior;
pub mod media_collections;
pub mod media_detail;
pub mod media_list;
pub mod media_metrics;
pub mod media_popular_artist;
pub mod proxy;
pub mod sql_rows;
pub mod stream_commands;
pub mod stream_telemetry;
pub mod streams;

use axum::Router;
use axum::routing::{get, post};

use crate::state::{AppState, protect_admin, protect_user};

/// Builds the Axum router for all media, streams, remote sessions, and image proxy endpoints.
#[allow(clippy::needless_pass_by_value)]
pub fn router(state: AppState) -> Router<AppState> {
    let user_routes = Router::new()
        .route("/api/media", get(media_list::media_list))
        .route(
            "/api/media/popular",
            get(media_popular_artist::media_popular),
        )
        .route(
            "/api/media/server-options",
            get(media_list::media_server_options),
        )
        .route(
            "/api/media/artist/{name}",
            get(media_popular_artist::media_artist),
        )
        .route(
            "/api/media/collections",
            get(media_collections::media_collections),
        )
        .route("/api/media/{id}", get(media_detail::media_detail))
        .route(
            "/api/media-metadata/{id}",
            get(media_detail::media_metadata),
        )
        .route("/api/search", get(media_list::search))
        .route("/api/jellyfin/sessions", get(streams::jellyfin_sessions))
        .route("/api/jellyfin/image", get(proxy::jellyfin_image_proxy))
        .route(
            "/api/jellyfin/user-image",
            get(proxy::jellyfin_user_image_proxy),
        );

    let admin_routes = Router::new()
        .route("/api/media/analysis", get(media_analysis::media_analysis))
        .route("/api/streams", get(streams::streams))
        .route(
            "/api/streams/telemetry",
            get(stream_telemetry::streams_telemetry),
        )
        .route(
            "/api/jellyfin/kill-stream",
            post(stream_commands::kill_stream),
        )
        .route(
            "/api/jellyfin/send-message",
            post(stream_commands::send_message),
        );

    Router::new()
        .merge(protect_user(user_routes, &state))
        .merge(protect_admin(admin_routes, &state))
}
