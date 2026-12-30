#![allow(clippy::unwrap_used)]

//! End-to-end integration tests for `jellytrack-cli`: the full router behind the real
//! accept loop, on a loopback socket.

use std::net::SocketAddr;
use std::sync::Arc;

use jellytrack_auth::{AuthManager, EnvLookup};
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_db::testdb::TestDatabase;
use jellytrack_plugin::PluginHandler;
use jellytrack_web::build_router;
use jellytrack_web::state::AppState;
use reqwest::{StatusCode, header};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const ADMIN_PASSWORD: &str = "A-strong-passphrase-2026!";

struct Server {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
    _database: TestDatabase,
}

impl Server {
    async fn start(env: EnvLookup) -> Self {
        let database = TestDatabase::sqlite_memory().await.unwrap();
        let db = database.db().clone();
        let app = build_router(AppState::with_components(
            db.clone(),
            Config::default(),
            Arc::new(AuthManager::with_env(db.clone(), env)),
            Arc::new(PluginHandler::new(db).unwrap()),
            Arc::new(GeoIpResolver::empty()),
        ));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            jellytrack_cli::server::serve(listener, None, app, async {
                let _ = stopped.await;
            })
            .await;
        });
        Self {
            address,
            stop,
            task,
            _database: database,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    async fn login(
        &self,
        client: &reqwest::Client,
        forwarded_for: &str,
        password: &str,
    ) -> reqwest::Response {
        client
            .post(self.url("/api/auth/login"))
            .header(header::ORIGIN, self.url(""))
            .header("x-forwarded-for", forwarded_for)
            .json(&json!({"username": "admin", "password": password}))
            .send()
            .await
            .unwrap()
    }

    async fn stop(self) {
        let _ = self.stop.send(());
        self.task.await.unwrap();
    }
}

fn behind_trusted_proxy(key: &str) -> Option<String> {
    let value = match key {
        "JELLYTRACK_SECRET" => "0123456789abcdef0123456789abcdef",
        "JELLYTRACK_LOCAL_ADMIN_PASSWORD" => ADMIN_PASSWORD,
        "TRUST_PROXY_HEADERS" => "true",
        "TRUSTED_PROXY_CIDRS" => "127.0.0.1/32",
        _ => return None,
    };
    Some(value.to_owned())
}

#[tokio::test]
async fn full_router_serves_healthcheck_over_loopback() {
    let server = Server::start(Arc::new(|_| None)).await;
    jellytrack_cli::check_health_url(&server.url("/api/health"), false)
        .await
        .unwrap();
    server.stop().await;
}

#[tokio::test]
async fn failed_logins_behind_a_trusted_proxy_lock_only_their_client() {
    let server = Server::start(Arc::new(behind_trusted_proxy)).await;
    let client = reqwest::Client::new();

    for _ in 0..5 {
        let refused = server.login(&client, "203.0.113.10", "wrong").await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    }
    let locked = server.login(&client, "203.0.113.10", ADMIN_PASSWORD).await;
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
    let other = server.login(&client, "203.0.113.20", ADMIN_PASSWORD).await;
    assert_eq!(other.status(), StatusCode::OK);

    server.stop().await;
}

#[tokio::test]
async fn backup_import_accepts_a_body_over_two_mebibytes() {
    let server = Server::start(Arc::new(behind_trusted_proxy)).await;
    let client = reqwest::Client::new();
    let login = server.login(&client, "203.0.113.30", ADMIN_PASSWORD).await;
    let cookie = login.headers()[header::SET_COOKIE].to_str().unwrap();
    let cookie = cookie.split(';').next().unwrap().to_owned();
    let session: Value = login.json().await.unwrap();

    let backup = json!({
        "settings": {"defaultLocale": "en"},
        "padding": "x".repeat(3 * 1024 * 1024),
    });
    let imported = client
        .post(server.url("/api/backup/import"))
        .header(header::ORIGIN, server.url(""))
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", session["csrfToken"].as_str().unwrap())
        .json(&backup)
        .send()
        .await
        .unwrap();
    assert_eq!(imported.status(), StatusCode::OK);

    server.stop().await;
}

/// The release workflow and the image tags read `VERSION`; the server reports the Cargo version.
#[test]
fn version_file_matches_the_package_version() {
    let file = include_str!("../../../../VERSION");
    assert_eq!(file.trim(), env!("CARGO_PKG_VERSION"));
}
