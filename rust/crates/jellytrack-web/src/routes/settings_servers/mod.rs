//! Settings, Jellyfin servers, plugin keys, sync, newsletter Discord, and webhook routes
//! (owned by `@plugin-dev`).
//!
//! Note: `any /api/plugin/events` is already mounted in `jellytrack-web/src/lib.rs` via
//! `state.plugin.clone().axum_router()` and is intentionally not duplicated here.

pub mod plugin_keys;
pub mod servers;
mod servers_write;
pub mod settings;
pub(crate) mod settings_tx;
mod settings_update;
pub mod webhook_discord;

use axum::Router;
use axum::routing::{delete, get, post};

use crate::state::{AppState, protect_admin, protect_user};

/// Registers all settings, server management, plugin API key, sync, Discord newsletter,
/// and Jellyfin webhook routes.
#[allow(clippy::needless_pass_by_value)]
pub fn router(state: AppState) -> Router<AppState> {
    let admin_routes = protect_admin(
        Router::new()
            .route(
                "/api/settings",
                get(settings::get_settings).post(settings::update_settings),
            )
            .route(
                "/api/settings/sso",
                get(settings::get_sso).put(settings::update_sso),
            )
            .route(
                "/api/settings/jellyfin-servers",
                get(servers::list_servers)
                    .post(servers::save_server)
                    .patch(servers::update_server)
                    .delete(servers::delete_server_body),
            )
            .route(
                "/api/settings/jellyfin-servers/{id}",
                delete(servers::delete_server_by_id),
            )
            .route(
                "/api/settings/jellyfin-servers/plugin-key",
                post(plugin_keys::issue_server_plugin_key),
            )
            .route(
                "/api/plugin/api-key",
                get(plugin_keys::get_plugin_api_key)
                    .post(plugin_keys::rotate_plugin_api_key)
                    .delete(plugin_keys::revoke_plugin_api_key),
            )
            .route("/api/sync", post(servers::trigger_sync)),
        &state,
    );
    // Open to standard users only when the `newsletterAccess` setting allows it.
    let user_routes = protect_user(
        Router::new().route(
            "/api/newsletter/discord-post",
            post(webhook_discord::discord_post),
        ),
        &state,
    );

    let webhook_routes = Router::new().route(
        "/api/webhook/jellyfin",
        post(webhook_discord::jellyfin_webhook_post)
            .get(webhook_discord::jellyfin_webhook_get)
            .options(webhook_discord::jellyfin_webhook_options),
    );

    Router::new()
        .merge(admin_routes)
        .merge(user_routes)
        .merge(webhook_routes)
}
