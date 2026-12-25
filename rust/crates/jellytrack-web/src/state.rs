//! Shared Axum application state and auth/admin middleware helpers.

use std::sync::{Arc, OnceLock};

use axum::Router;
use axum::middleware;
use jellytrack_auth::AuthManager;
use jellytrack_core::config::{Config, DatabaseDriver};
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_db::Database;
use jellytrack_plugin::{PluginError, PluginHandler};
use thiserror::Error;
use tokio::sync::{Mutex, broadcast};
use tracing::warn;

use crate::dashboard_cache::DashboardCache;
use crate::library_access::LibraryAccessCache;

/// Errors occurring during `jellytrack-web` initialization.
#[derive(Debug, Error)]
pub enum WebError {
    /// Failed to initialize the Jellyfin plugin handler.
    #[error("plugin handler initialization failed: {0}")]
    Plugin(#[from] PluginError),
}

/// Shared state passed to every Axum route handler in `jellytrack-web`.
#[derive(Debug, Clone)]
pub struct AppState {
    /// Unified SQLite/PostgreSQL database pool.
    pub db: Database,
    /// Loaded runtime configuration.
    pub config: Config,
    /// Authentication & session manager.
    pub auth: Arc<AuthManager>,
    /// Jellyfin C# plugin event ingestion handler.
    pub plugin: Arc<PluginHandler>,
    /// Optional MaxMind GeoIP country resolver.
    pub geoip: Arc<GeoIpResolver>,
    /// Short-TTL cache for expensive admin dashboard aggregations.
    pub dashboard_cache: DashboardCache,
    /// Short-TTL cache for non-admin Jellyfin library permissions.
    pub library_cache: LibraryAccessCache,
    /// Mutex serializing destructive library-name repair runs.
    pub library_repair_lock: Arc<Mutex<()>>,
    /// Broadcast channel for pushing live event notifications.
    pub live_tx: broadcast::Sender<String>,
    /// Uncompressed internal API router used by `/api/dashboard/live` snapshots.
    pub live_router: Arc<OnceLock<Router>>,
}

impl AppState {
    /// Builds [`AppState`] from a live [`Database`] and runtime [`Config`].
    pub fn new(db: Database, config: Config) -> Result<Self, WebError> {
        let auth = Arc::new(AuthManager::new(db.clone()));
        let plugin = Arc::new(PluginHandler::new(db.clone())?);
        let (geoip_resolver, geoip_err) = GeoIpResolver::open_or_empty(&config.geoip_database_path);
        if let Some(err) = geoip_err {
            warn!(
                path = %config.geoip_database_path,
                error = %err,
                "GeoIP database unavailable; country lookups disabled"
            );
        }
        Ok(Self::with_components(
            db,
            config,
            auth,
            plugin,
            Arc::new(geoip_resolver),
        ))
    }

    /// Builds [`AppState`] from explicitly provided components (ideal for tests).
    pub fn with_components(
        db: Database,
        config: Config,
        auth: Arc<AuthManager>,
        plugin: Arc<PluginHandler>,
        geoip: Arc<GeoIpResolver>,
    ) -> Self {
        let (live_tx, _) = broadcast::channel(64);
        Self {
            db,
            config,
            auth,
            plugin,
            geoip,
            dashboard_cache: DashboardCache::default(),
            library_cache: LibraryAccessCache::default(),
            library_repair_lock: Arc::new(Mutex::new(())),
            live_tx,
            live_router: Arc::new(OnceLock::new()),
        }
    }

    /// Returns the active [`DatabaseDriver`] (`Sqlite` or `Postgres`).
    pub fn driver(&self) -> DatabaseDriver {
        self.db.driver()
    }

    /// Invalidates both the library-access cache and dashboard response cache.
    ///
    /// Mirrors Go's `Handler.clearLibraryAccessCache()`.
    pub fn clear_library_access_cache(&self) {
        self.library_cache.clear();
        self.dashboard_cache.clear();
    }
}

/// Wraps a sub-router with JellyTrack user-session authentication (`require_auth`).
pub fn protect_user(router: Router<AppState>, state: &AppState) -> Router<AppState> {
    router.layer(middleware::from_fn_with_state(
        Arc::clone(&state.auth),
        jellytrack_auth::require_auth,
    ))
}

/// Wraps a sub-router with JellyTrack admin authentication (`require_admin`).
pub fn protect_admin(router: Router<AppState>, state: &AppState) -> Router<AppState> {
    router.layer(middleware::from_fn_with_state(
        Arc::clone(&state.auth),
        jellytrack_auth::require_admin,
    ))
}
