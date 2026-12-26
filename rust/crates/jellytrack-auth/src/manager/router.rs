//! Axum router assembly and HTTP response helpers for [`AuthManager`].

use jellytrack_core::requestip::PeerInfo;
use std::sync::Arc;

use axum::Router;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware as axum_middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use serde::Serialize;

use crate::manager::{
    AuthManager, accounts_handlers, login, oidc_handlers, require_auth, session_handlers,
};

impl AuthManager {
    /// Builds an Axum [`Router`] exposing all `/api/auth/*` and `/api/me/accounts*` endpoints.
    ///
    /// Mirrors Go's `Manager.Routes(mux)`.
    pub fn router(self: Arc<Self>) -> Router {
        let protected_accounts = Router::new()
            .route(
                "/api/me/accounts",
                get(accounts_handlers::handle_linked_accounts),
            )
            .route(
                "/api/me/accounts/proof",
                post(accounts_handlers::handle_account_proof),
            )
            .route(
                "/api/me/accounts/link",
                post(accounts_handlers::handle_link_account),
            )
            .route(
                "/api/me/accounts/{id}",
                delete(accounts_handlers::handle_unlink_account),
            )
            .layer(axum_middleware::from_fn_with_state(
                Arc::clone(&self),
                require_auth,
            ));

        Router::new()
            .merge(protected_accounts)
            .route(
                "/api/auth/options",
                get(session_handlers::handle_auth_options),
            )
            .route(
                "/api/auth/sso/config",
                get(session_handlers::handle_sso_config),
            )
            .route(
                "/api/auth/status",
                get(session_handlers::handle_auth_status),
            )
            .route("/api/auth/login", post(login::handle_login))
            .route("/api/auth/me", get(session_handlers::handle_me))
            .route("/api/auth/logout", post(session_handlers::handle_logout))
            .route("/api/auth/signout", post(session_handlers::handle_logout))
            .route(
                "/api/auth/oidc/start",
                get(oidc_handlers::handle_oidc_start),
            )
            .route(
                "/api/auth/oidc/callback",
                get(oidc_handlers::handle_oidc_callback),
            )
            .route(
                "/api/auth/callback/oidc",
                get(oidc_handlers::handle_oidc_callback),
            )
            .route(
                "/api/auth/callback/sso",
                get(oidc_handlers::handle_oidc_callback),
            )
            .route(
                "/api/auth/session",
                get(session_handlers::handle_auth_session),
            )
            .route("/api/auth/csrf", get(session_handlers::handle_auth_csrf))
            .route(
                "/api/auth/providers",
                get(session_handlers::handle_auth_providers),
            )
            .with_state(self)
    }
}

pub(crate) fn peer_info_from_extensions(extensions: &axum::http::Extensions) -> PeerInfo {
    extensions.get::<PeerInfo>().cloned().unwrap_or_default()
}

pub(crate) fn json_response(status: StatusCode, body: impl Serialize) -> Response {
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = (status, bytes).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

pub(crate) fn redirect_response(
    status: StatusCode,
    location: &str,
    cookies: &[String],
) -> Response {
    let mut resp = status.into_response();
    if let Ok(val) = HeaderValue::from_str(location) {
        resp.headers_mut().insert(header::LOCATION, val);
    }
    for cookie in cookies {
        if let Ok(val) = HeaderValue::from_str(cookie) {
            resp.headers_mut().append(header::SET_COOKIE, val);
        }
    }
    resp
}

pub(crate) fn append_cookie(resp: &mut Response, cookie: &str) {
    if let Ok(val) = HeaderValue::from_str(cookie) {
        resp.headers_mut().append(header::SET_COOKIE, val);
    }
}
