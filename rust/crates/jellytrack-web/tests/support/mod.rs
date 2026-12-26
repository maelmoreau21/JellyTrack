//! Shared fixture: a complete application on an isolated database.

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::header::COOKIE;
use axum::http::{Method, Request, StatusCode};
use jellytrack_auth::{AuthManager, Principal};
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_db::TestDatabase;
use jellytrack_plugin::PluginHandler;
use jellytrack_web::build_router;
use jellytrack_web::state::AppState;
use serde_json::Value;
use tower::ServiceExt;

pub type TestResult = Result<(), Box<dyn std::error::Error>>;

const TEST_SESSION_SECRET: &str = "test-session-secret-with-at-least-32-characters-0123456789";

pub struct TestApp {
    pub tdb: TestDatabase,
    pub state: AppState,
    pub router: Router,
}

impl TestApp {
    pub async fn new() -> Result<Self, Box<dyn std::error::Error>> {
        Self::on(TestDatabase::sqlite_memory().await?)
    }

    pub fn on(tdb: TestDatabase) -> Result<Self, Box<dyn std::error::Error>> {
        let env: jellytrack_auth::EnvLookup = Arc::new(|key| match key {
            "JELLYTRACK_SECRET" | "AUTH_SECRET" => Some(TEST_SESSION_SECRET.to_owned()),
            _ => None,
        });
        let auth = Arc::new(AuthManager::with_env(tdb.db().clone(), env));
        let plugin = Arc::new(PluginHandler::new(tdb.db().clone())?);
        let cfg = Config {
            geoip_database_path: "/nonexistent/jellytrack-test-absent.mmdb".to_owned(),
            ..Config::default()
        };
        let state = AppState::with_components(
            tdb.db().clone(),
            cfg,
            auth,
            plugin,
            Arc::new(GeoIpResolver::empty()),
        );
        let router = build_router(state.clone());
        Ok(Self { tdb, state, router })
    }

    pub async fn create_session_cookie(
        &self,
        username: &str,
        role: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let principal = Principal {
            username: username.to_owned(),
            role: role.to_owned(),
            ..Principal::default()
        };
        let (set_cookie, _csrf, _id) = self
            .state
            .auth
            .create_session_identity(principal, false, None, "127.0.0.1:1234", false)
            .await?;
        let cookie_pair = set_cookie
            .split(';')
            .next()
            .ok_or("missing session cookie pair")?;
        Ok(cookie_pair.to_owned())
    }

    pub async fn get_with_cookie(
        &self,
        uri: &str,
        cookie: Option<&str>,
    ) -> Result<(StatusCode, axum::http::HeaderMap, Vec<u8>), Box<dyn std::error::Error>> {
        let mut builder = Request::builder().method(Method::GET).uri(uri);
        if let Some(c) = cookie {
            builder = builder.header(COOKIE, c);
        }
        let req = builder.body(Body::empty())?;
        let resp = self.router.clone().oneshot(req).await?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = to_bytes(resp.into_body(), usize::MAX).await?.to_vec();
        Ok((status, headers, bytes))
    }

    pub async fn get_json(
        &self,
        uri: &str,
        cookie: Option<&str>,
    ) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
        let (status, _headers, bytes) = self.get_with_cookie(uri, cookie).await?;
        let parsed: Value = serde_json::from_slice(&bytes)?;
        Ok((status, parsed))
    }
}
