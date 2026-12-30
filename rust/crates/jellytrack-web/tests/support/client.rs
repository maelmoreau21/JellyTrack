//! Complete application on an isolated database, called over HTTP as a given person.

#![allow(dead_code, reason = "each test binary uses a part of this fixture")]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::header::{CONTENT_TYPE, COOKIE, HOST, ORIGIN};
use axum::http::{Method, Request, StatusCode};
use axum::response::Response;
use jellytrack_auth::{AuthManager, Principal};
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver;
use jellytrack_core::requestip::PeerInfo;
use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase};
use jellytrack_plugin::PluginHandler;
use jellytrack_web::build_router;
use jellytrack_web::state::AppState;
use serde_json::Value;
use tower::ServiceExt as _;

/// Address every request comes from.
pub const CLIENT_IP: &str = "203.0.113.7";
/// 32 bytes encoded in base64.
pub const BACKUP_KEY: &str = "KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=";

const CHILD_ENV: &str = "JELLYTRACK_TEST_CHILD";
pub struct Client {
    pub tdb: TestDatabase,
    pub state: AppState,
    pub router: Router,
}

impl Client {
    pub async fn sqlite() -> Self {
        Self::on(TestDatabase::sqlite_memory().await.unwrap())
    }

    /// One application on SQLite, and one on PostgreSQL when a test server is configured.
    pub async fn each_database() -> Vec<Self> {
        let mut clients = vec![Self::sqlite().await];
        let postgres = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV).await;
        clients.extend(postgres.unwrap().map(Self::on));
        clients
    }

    pub fn on(tdb: TestDatabase) -> Self {
        let db = tdb.db().clone();
        let auth = Arc::new(AuthManager::with_env(
            db.clone(),
            Arc::new(|key| (key == "JELLYTRACK_SECRET").then(|| "client-secret".repeat(4))),
        ));
        let state = AppState::with_components(
            db.clone(),
            Config::default(),
            auth,
            Arc::new(PluginHandler::new(db).unwrap()),
            Arc::new(Resolver::empty()),
        );
        let router = build_router(state.clone());
        Self { tdb, state, router }
    }

    /// Runs portable statements.
    pub async fn run(&self, statements: &[&str]) {
        for sql in statements {
            let query = sqlx::AssertSqlSafe(*sql);
            let result = match self.tdb.db() {
                Database::Sqlite(pool) => sqlx::query(query).execute(pool).await.map(|_| ()),
                Database::Postgres(pool) => sqlx::query(query).execute(pool).await.map(|_| ()),
            };
            result.unwrap_or_else(|err| panic!("{err}\n{sql}"));
        }
    }

    pub async fn number(&self, sql: &str) -> i64 {
        let query = sqlx::query_scalar;
        let sql = sqlx::AssertSqlSafe(sql);
        match self.tdb.db() {
            Database::Sqlite(pool) => query(sql).fetch_one(pool).await.unwrap(),
            Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_one(pool).await.unwrap(),
        }
    }

    /// Reads one nullable text column of one row.
    pub async fn text(&self, sql: &str) -> String {
        let sql = sqlx::AssertSqlSafe(sql);
        let value: Option<String> = match self.tdb.db() {
            Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_one(pool).await.unwrap(),
            Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_one(pool).await.unwrap(),
        };
        value.unwrap_or_default()
    }

    pub async fn request(
        &self,
        who: &Principal,
        method: Method,
        uri: &str,
        body: Body,
    ) -> Response {
        let (cookie, csrf, _) = self
            .state
            .auth
            .create_session_identity(who.clone(), false, None, CLIENT_IP, false)
            .await
            .unwrap();
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(HOST, "localhost")
            .header(ORIGIN, "http://localhost")
            .header(CONTENT_TYPE, "application/json")
            .header(COOKIE, cookie.split(';').next().unwrap())
            .header("x-csrf-token", csrf)
            .extension(PeerInfo {
                remote_addr: format!("{CLIENT_IP}:4000"),
                ..PeerInfo::default()
            })
            .body(body)
            .unwrap();
        self.router.clone().oneshot(request).await.unwrap()
    }

    pub async fn send(
        &self,
        who: &Principal,
        method: Method,
        uri: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let body = if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };
        let response = self.request(who, method, uri, body).await;
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 64 << 20).await.unwrap();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::String(text)),
        )
    }

    pub async fn get(&self, who: &Principal, uri: &str) -> (StatusCode, Value) {
        self.send(who, Method::GET, uri, Value::Null).await
    }

    pub async fn post(&self, who: &Principal, uri: &str, body: Value) -> (StatusCode, Value) {
        self.send(who, Method::POST, uri, body).await
    }
}

pub fn admin() -> Principal {
    Principal {
        username: "root".to_owned(),
        role: "super_admin".to_owned(),
        jellyfin_user_id: "local-admin".to_owned(),
        auth_method: "local-admin".to_owned(),
        ..Principal::default()
    }
}

/// A standard account signed in through `server_id`.
pub fn viewer(username: &str, server_id: &str, jellyfin_user_id: &str) -> Principal {
    Principal {
        username: username.to_owned(),
        role: "user".to_owned(),
        jellyfin_user_id: jellyfin_user_id.to_owned(),
        auth_server_id: server_id.to_owned(),
        auth_method: "jellyfin".to_owned(),
        ..Principal::default()
    }
}

/// Serves `routes` on a local port and returns its address.
pub async fn serve(routes: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, routes).await });
    format!("http://{address}")
}

/// Lists the sorted `field` of every entry of a JSON array.
pub fn pluck(list: &Value, field: &str) -> Vec<String> {
    let mut values: Vec<String> = list
        .as_array()
        .unwrap_or_else(|| panic!("not a list: {list}"))
        .iter()
        .map(|entry| entry[field].as_str().unwrap_or_default().to_owned())
        .collect();
    values.sort();
    values
}

/// An empty directory that belongs to one test.
pub fn empty_directory(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("jellytrack-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

/// Runs `test` again in a child process that has `variables`, because the environment is
/// shared by every test of this process. Returns `true` inside the child.
pub fn with_environment(test: &str, variables: &[(&str, &str)]) -> bool {
    if std::env::var_os(CHILD_ENV).is_some() {
        return true;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture"])
        .env(CHILD_ENV, "1")
        .envs(variables.iter().copied())
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}
