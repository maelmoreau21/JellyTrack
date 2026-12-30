//! Health endpoint (`GET /api/health`), read by the container health check.

use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};

use crate::responses::json_response;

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
    json_response(StatusCode::OK, &HealthResponse::ok())
}
