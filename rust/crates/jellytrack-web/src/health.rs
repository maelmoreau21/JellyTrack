//! Health endpoint matching Go's `GET /api/health` contract.

use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

/// JSON payload returned by `GET /api/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    /// Service health indicator (`"ok"`).
    pub status: String,
}

impl HealthResponse {
    /// Constructs a healthy status response matching `{"status":"ok"}`.
    pub fn ok() -> Self {
        Self {
            status: "ok".to_owned(),
        }
    }
}

/// Handles `GET /api/health` with `200 OK`, `Cache-Control: no-store`, and `{"status":"ok"}`.
pub async fn handler() -> Response {
    let body = serde_json::to_string(&HealthResponse::ok())
        .unwrap_or_else(|_| r#"{"status":"ok"}"#.to_owned());

    let mut response = (StatusCode::OK, body).into_response();
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
