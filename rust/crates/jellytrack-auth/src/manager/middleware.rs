//! Axum authentication & authorization middleware and principal extractors.

use std::sync::Arc;

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::json;

use crate::manager::{AuthManager, json_response, peer_info_from_extensions};
use crate::origin::{client_ip_from_headers_with, request_host};
use crate::roles::Principal;

/// Axum middleware enforcing a valid session cookie and CSRF + `SameOrigin` on
/// mutating HTTP methods (`POST`, `PUT`, `PATCH`, `DELETE`).
///
/// Inserts the verified [`Principal`] into request extensions.
pub async fn require_auth(
    State(manager): State<Arc<AuthManager>>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(mut principal) = manager.authenticate_headers(req.headers()).await else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error": "Session requise."}),
        );
    };

    let remote = peer_info_from_extensions(req.extensions()).remote_addr;
    principal.client_ip = client_ip_from_headers_with(&remote, req.headers(), |k| (manager.env)(k));
    if requires_csrf(req.method()) {
        let host = request_host(req.headers(), req.uri());
        if !manager.check_csrf(req.headers(), &host, &remote, &principal) {
            return json_response(
                StatusCode::FORBIDDEN,
                json!({"error": "Jeton CSRF invalide."}),
            );
        }
    }

    req.extensions_mut().insert(principal);
    next.run(req).await
}

/// Axum middleware enforcing [`require_auth`] plus global admin privileges (`principal.is_admin()`).
pub async fn require_admin(
    State(manager): State<Arc<AuthManager>>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(mut principal) = manager.authenticate_headers(req.headers()).await else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error": "Session requise."}),
        );
    };

    let remote = peer_info_from_extensions(req.extensions()).remote_addr;
    principal.client_ip = client_ip_from_headers_with(&remote, req.headers(), |k| (manager.env)(k));
    if requires_csrf(req.method()) {
        let host = request_host(req.headers(), req.uri());
        if !manager.check_csrf(req.headers(), &host, &remote, &principal) {
            return json_response(
                StatusCode::FORBIDDEN,
                json!({"error": "Jeton CSRF invalide."}),
            );
        }
    }

    if !principal.is_admin() {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Droits administrateur requis."}),
        );
    }

    req.extensions_mut().insert(principal);
    next.run(req).await
}

#[inline]
fn requires_csrf(method: &Method) -> bool {
    method != Method::GET && method != Method::HEAD && method != Method::OPTIONS
}

/// Axum extractor retrieving the authenticated [`Principal`] inserted by [`require_auth`]
/// or [`require_admin`].
#[derive(Debug, Clone)]
pub struct AuthenticatedPrincipal(pub Principal);

impl<S> FromRequestParts<S> for AuthenticatedPrincipal
where
    S: Send + Sync,
{
    type Rejection = Response;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(
            parts
                .extensions
                .get::<Principal>()
                .cloned()
                .map(Self)
                .ok_or_else(|| {
                    json_response(
                        StatusCode::UNAUTHORIZED,
                        json!({"error": "Session requise."}),
                    )
                }),
        )
    }
}

/// Axum extractor enforcing global administration privileges on the [`Principal`].
#[derive(Debug, Clone)]
pub struct AdminPrincipal(pub Principal);

impl<S> FromRequestParts<S> for AdminPrincipal
where
    S: Send + Sync,
{
    type Rejection = Response;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        let Some(principal) = parts.extensions.get::<Principal>().cloned() else {
            return std::future::ready(Err(json_response(
                StatusCode::UNAUTHORIZED,
                json!({"error": "Session requise."}),
            )));
        };
        if !principal.is_admin() {
            return std::future::ready(Err(json_response(
                StatusCode::FORBIDDEN,
                json!({"error": "Droits administrateur requis."}),
            )));
        }
        std::future::ready(Ok(Self(principal)))
    }
}
