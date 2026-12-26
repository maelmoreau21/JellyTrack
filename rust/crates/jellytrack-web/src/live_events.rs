//! Server-Sent Events (`GET /api/dashboard/live`) streaming dashboard snapshots.
//!
//! Mirrors Go's `internal/api/live_events.go`: re-authorizes admin credentials on
//! every tick, emits `event: revoked` if session was invalidated, streams
//! `streams` (every 2s), `hardware` (every 10s), and `health` (every 30s) up to
//! a 24s reconnect window, and sends `: heartbeat` comments when unchanged.

use std::convert::Infallible;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Uri};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tower::ServiceExt;

use crate::state::AppState;

const LIVE_TICK_INTERVAL: Duration = Duration::from_secs(2);
const LIVE_STREAM_DEADLINE: Duration = Duration::from_secs(24);
const MAX_SNAPSHOT_BODY_BYTES: usize = 8 * 1024 * 1024;

/// Handles `GET /api/dashboard/live` for authenticated administrators.
pub async fn handler(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(16);
    // Snapshots honour the same `?servers=` filter as the page that opened the stream.
    let query = uri.query().map_or_default(|raw| format!("?{raw}"));

    tokio::spawn(async move {
        if tx
            .send(Ok(Event::default().retry(Duration::from_secs(1))))
            .await
            .is_err()
        {
            return;
        }

        let deadline = Instant::now() + LIVE_STREAM_DEADLINE;
        // The first snapshot is sent below, so the first tick must wait.
        let mut ticker = tokio::time::interval_at(
            tokio::time::Instant::now() + LIVE_TICK_INTERVAL,
            LIVE_TICK_INTERVAL,
        );
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut previous: Option<String> = None;
        let mut tick: u64 = 0;

        loop {
            if Instant::now() >= deadline {
                break;
            }

            let authorized = state
                .auth
                .authenticate_headers(&headers)
                .await
                .is_some_and(|p| p.is_admin());

            if !authorized {
                let _ = tx
                    .send(Ok(Event::default().event("revoked").data("{}")))
                    .await;
                break;
            }

            let mut snapshot = Map::new();
            if let Some(router) = state.live_router.get() {
                let mut endpoints = vec![("streams", "/api/streams")];
                if tick.is_multiple_of(5) {
                    endpoints.push(("hardware", "/api/hardware"));
                }
                if tick.is_multiple_of(15) {
                    endpoints.push(("health", "/api/admin/health"));
                }

                for (name, path) in endpoints {
                    if let Some(value) =
                        capture_json(router, &format!("{path}{query}"), &headers).await
                    {
                        snapshot.insert(name.to_owned(), value);
                    }
                }
            }

            let Ok(serialized) = serde_json::to_string(&Value::Object(snapshot)) else {
                break;
            };

            if previous.as_deref() != Some(serialized.as_str()) {
                if tx
                    .send(Ok(Event::default()
                        .event("dashboard")
                        .data(serialized.clone())))
                    .await
                    .is_err()
                {
                    break;
                }
                previous = Some(serialized);
            } else if tick.is_multiple_of(5)
                && tx
                    .send(Ok(Event::default().comment("heartbeat")))
                    .await
                    .is_err()
            {
                break;
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }

            tokio::select! {
                _ = ticker.tick() => {
                    tick = tick.saturating_add(1);
                }
                () = tokio::time::sleep(remaining) => {
                    break;
                }
            }
        }
    });

    let mut response = Sse::new(ReceiverStream::new(rx)).into_response();
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response.headers_mut().insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    response
}

async fn capture_json(router: &Router, path: &str, headers: &HeaderMap) -> Option<Value> {
    let mut builder = Request::builder().method(Method::GET).uri(path);
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    let req = builder.body(Body::empty()).ok()?;
    let resp = router.clone().oneshot(req).await.ok()?;
    if resp.status().as_u16() >= 400 {
        return None;
    }
    let bytes = to_bytes(resp.into_body(), MAX_SNAPSHOT_BODY_BYTES)
        .await
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}
