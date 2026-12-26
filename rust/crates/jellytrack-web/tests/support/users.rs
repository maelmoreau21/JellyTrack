//! Shared fixtures of the user route tests.

use std::sync::Arc;

use axum::Router;
use jellytrack_auth::{AuthManager, Principal};
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_db::testdb::TestDatabase;
use jellytrack_plugin::PluginHandler;
use jellytrack_web::build_router;
use jellytrack_web::state::AppState;
use serde_json::Value;
use tokio::net::TcpListener;

pub async fn make_app() -> (Router, AppState, TestDatabase) {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let env = Arc::new(|key: &str| match key {
        "JELLYTRACK_SECRET" => Some("0123456789abcdef0123456789abcdef".to_owned()),
        _ => None,
    });
    let auth = Arc::new(AuthManager::with_env(tdb.db().clone(), env));
    let plugin = Arc::new(PluginHandler::new(tdb.db().clone()).unwrap());
    let state = AppState::with_components(
        tdb.db().clone(),
        Config::default(),
        auth,
        plugin,
        Arc::new(GeoIpResolver::empty()),
    );
    let app = build_router(state.clone());
    (app, state, tdb)
}

pub async fn session_cookie(state: &AppState, principal: Principal) -> (String, String) {
    let (set_cookie, csrf, _) = state
        .auth
        .create_session_identity(principal, false, None, "", false)
        .await
        .unwrap();
    let cookie_pair = set_cookie
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    (cookie_pair, csrf)
}

pub async fn spawn_mock_jellyfin(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    format!("http://{addr}")
}

pub async fn body_json(resp: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}
