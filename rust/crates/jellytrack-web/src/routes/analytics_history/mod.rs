//! Dashboard, analytics, heatmap, geo, navigation, newsletter, and history routes.
//!
//! Mirrors Go's `internal/api/{analysis_handlers,analytics_recovery,heatmap_handlers,geo_recovery,history_handlers,history_recovery,history_chart_filters,history_export,navigation,navigation_cleanup}.go`.

pub mod analysis;
pub mod geo;
pub mod heatmap;
pub mod history;
pub mod navigation;
pub mod wrapped;

use axum::Router;
use axum::routing::get;

use crate::state::{AppState, protect_admin, protect_user};

pub use analysis::{
    analysis_stats_handler, catalogue_deep_stats, dashboard_handler, deep_stats_handler,
    granular_stats_handler, network_stats_handler,
};
pub use geo::geo_stats_handler;
pub use heatmap::heatmap_detail_handler;
pub use history::{
    enrich_history, history_export_handler, history_handler, history_library_category,
    history_track_filter, mark_profile_reconnections, profile_media_subtitle,
    recorded_history_audio_bitrate,
};
pub use navigation::{
    CleanupNavigationMedia, cleanup_abandoned, cleanup_categories, historical_wrapped_visible,
    navigation_handler,
};
pub use wrapped::{
    WrappedRank, WrappedTarget, newsletter_handler, recovered_wrapped, wrapped_accounts,
};

/// Registers all user- and admin-protected analytics, dashboard, heatmap, geo,
/// navigation, newsletter, and history routes.
#[allow(clippy::needless_pass_by_value)]
pub fn router(state: AppState) -> Router<AppState> {
    let user_routes = protect_user(
        Router::new()
            .route("/api/navigation", get(navigation::navigation_handler))
            .route("/api/history", get(history::history_handler)),
        &state,
    );

    let admin_routes = protect_admin(
        Router::new()
            .route("/api/dashboard", get(analysis::dashboard_handler))
            .route("/api/newsletter", get(wrapped::newsletter_handler))
            .route("/api/stats/deep", get(analysis::deep_stats_handler))
            .route("/api/stats/granular", get(analysis::granular_stats_handler))
            .route("/api/stats/analysis", get(analysis::analysis_stats_handler))
            .route("/api/stats/network", get(analysis::network_stats_handler))
            .route("/api/geo-stats", get(geo::geo_stats_handler))
            .route("/api/heatmap-detail", get(heatmap::heatmap_detail_handler))
            .route("/api/logs/export", get(history::history_export_handler)),
        &state,
    );

    Router::new().merge(user_routes).merge(admin_routes)
}
