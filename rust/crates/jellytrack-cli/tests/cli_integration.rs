//! End-to-end integration tests for `jellytrack-cli` full router serving and backup transforms.

use std::sync::Arc;

use jellytrack_auth::AuthManager;
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_db::testdb::TestDatabase;
use jellytrack_plugin::PluginHandler;
use jellytrack_web::build_router;
use jellytrack_web::state::AppState;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

#[tokio::test]
async fn full_router_serves_healthcheck_over_loopback() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let auth = Arc::new(AuthManager::with_env(
        test_db.db().clone(),
        Arc::new(|_| None),
    ));
    let plugin = Arc::new(PluginHandler::new(test_db.db().clone()).unwrap());
    let state = AppState::with_components(
        test_db.db().clone(),
        Config::default(),
        auth,
        plugin,
        Arc::new(GeoIpResolver::empty()),
    );
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = oneshot::channel::<()>();

    let server_task = tokio::spawn(async move {
        let _ = jellytrack_web::serve_router_with_shutdown(listener, app, async {
            let _ = rx.await;
        })
        .await;
    });

    let health_url = format!("http://{addr}/api/health");
    jellytrack_cli::check_health_url(&health_url, false)
        .await
        .unwrap();

    let _ = tx.send(());
    server_task.await.unwrap();
}
