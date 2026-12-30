//! HTTP API router, middleware, live SSE stream, and embedded Svelte 5 SPA serving for JellyTrack.

pub mod audit;
pub mod compression;
pub mod dashboard_cache;
pub mod enrichment;
pub mod filters;
pub mod hardware;
pub mod health;
pub mod library_access;
pub mod live_events;
pub mod multiserver;
pub mod newsletter_access;
pub mod responses;
pub mod routes;
pub mod state;
pub mod static_assets;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{any, get};
use jellytrack_core::requestip::PeerInfo;
use tower_http::timeout::RequestBodyTimeoutLayer;
use tracing::{error, info};

use crate::compression::compress_api_middleware;
use crate::responses::json_raw;
use crate::state::{AppState, protect_admin};
use crate::static_assets::{StaticAssets, security_headers_middleware, spa_fallback};

/// Longest pause tolerated between two chunks of a request body.
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// Builds the complete JellyTrack HTTP router (auth, plugin, domain APIs, SSE,
/// `/api/health`, SPA static assets, selective API gzip compression, and security headers).
pub fn build_router(state: AppState) -> Router {
    StaticAssets::global();
    let admin_core = protect_admin(
        Router::new()
            .route("/api/hardware", get(hardware::handler))
            .route("/api/dashboard/live", get(live_events::handler)),
        &state,
    );

    let domain_api: Router<AppState> = Router::new()
        .merge(admin_core)
        .merge(routes::media_streams::router(state.clone()))
        .merge(routes::analytics_history::router(state.clone()))
        .merge(routes::users::router(state.clone()))
        .merge(routes::settings_servers::router(state.clone()))
        .merge(routes::admin::router(state.clone()));

    let live_snapshot_router: Router = domain_api.clone().with_state(state.clone());
    let _ = state.live_router.set(live_snapshot_router);

    let auth_router = Arc::clone(&state.auth).router();
    let plugin_router = Arc::clone(&state.plugin).axum_router();

    let private_api_not_found = Router::new()
        .route(
            "/api/{*rest}",
            any(|| async {
                json_raw(StatusCode::NOT_FOUND, r#"{"error":"not found"}"#.to_owned())
            }),
        )
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state.auth),
            jellytrack_auth::require_auth,
        ));

    Router::new()
        .route("/api/health", get(health::handler))
        .merge(auth_router)
        .merge(plugin_router)
        .merge(domain_api.with_state(state))
        .merge(private_api_not_found)
        .fallback(spa_fallback)
        .layer(middleware::from_fn(compress_api_middleware))
        .layer(RequestBodyTimeoutLayer::new(BODY_READ_TIMEOUT))
        .layer(middleware::from_fn(access_log_middleware))
        .layer(middleware::from_fn(security_headers_middleware))
}

/// Logs one line per request. Only the path is recorded: the query string of the
/// OIDC callback carries an authorization code.
async fn access_log_middleware(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let remote_addr = request
        .extensions()
        .get::<PeerInfo>()
        .map_or_default(|peer| peer.remote_addr.clone());
    let started = Instant::now();
    let response = next.run(request).await;
    let status = response.status().as_u16();
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if response.status().is_server_error() {
        error!(%method, path, status, remote_addr, duration_ms, "request failed");
    } else {
        info!(%method, path, status, remote_addr, duration_ms, "request");
    }
    response
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::to_bytes;
    use axum::http::header::{ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE};
    use axum::http::{HeaderName, Method, Request, StatusCode};
    use jellytrack_auth::AuthManager;
    use jellytrack_core::config::Config;
    use jellytrack_core::geoip::Resolver as GeoIpResolver;
    use jellytrack_db::testdb::TestDatabase;
    use jellytrack_plugin::PluginHandler;
    use tower::ServiceExt;

    use crate::build_router;
    use crate::health::HealthResponse;
    use crate::state::AppState;

    fn health_router() -> axum::Router {
        axum::Router::new().route("/api/health", axum::routing::get(crate::health::handler))
    }

    #[tokio::test]
    async fn health_endpoint_answers_only_its_status() {
        let request = Request::builder()
            .method(Method::GET)
            .uri("/api/health")
            .body(axum::body::Body::empty())
            .unwrap();

        let response = health_router().oneshot(request).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(CONTENT_TYPE).unwrap(),
            "application/json; charset=utf-8"
        );
        assert_eq!(response.headers().get(CACHE_CONTROL).unwrap(), "no-store");

        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body_str = std::str::from_utf8(&body).unwrap();
        assert_eq!(body_str, r#"{"status":"ok"}"#);

        let parsed: HealthResponse = serde_json::from_str(body_str).unwrap();
        assert_eq!(parsed, HealthResponse::ok());
    }

    #[tokio::test]
    async fn health_endpoint_rejects_post() {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/health")
            .body(axum::body::Body::empty())
            .unwrap();

        let response = health_router().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn full_router_serves_health_security_headers_and_spa() {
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

        // 1. /api/health is uncompressed and carries security headers
        let req = Request::builder()
            .method(Method::GET)
            .uri("/api/health")
            .header(ACCEPT_ENCODING, "gzip")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers().get(CONTENT_ENCODING).is_none());
        let csp = resp
            .headers()
            .get(HeaderName::from_static("content-security-policy"))
            .unwrap()
            .to_str()
            .unwrap();
        assert!(csp.contains("script-src 'self';"));
        assert!(csp.contains("style-src 'self';"));
        assert!(!csp.contains("unsafe-"));

        // 2. Unknown /api/* requires authentication
        let req_api = Request::builder()
            .method(Method::GET)
            .uri("/api/nonexistent-endpoint")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_api = app.clone().oneshot(req_api).await.unwrap();
        assert_eq!(resp_api.status(), StatusCode::UNAUTHORIZED);

        // 3. POST to SPA root returns 405 Method Not Allowed with plugin guidance
        let req_post = Request::builder()
            .method(Method::POST)
            .uri("/")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_post = app.clone().oneshot(req_post).await.unwrap();
        assert_eq!(resp_post.status(), StatusCode::METHOD_NOT_ALLOWED);

        // 4. GET SPA root serves embedded index.html
        let req_root = Request::builder()
            .method(Method::GET)
            .uri("/")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_root = app.oneshot(req_root).await.unwrap();
        assert_eq!(resp_root.status(), StatusCode::OK);
        assert!(
            resp_root
                .headers()
                .get(CONTENT_TYPE)
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
    }
}
