//! Main Jellyfin plugin event ingestion handler (`POST /api/plugin/events`).
//!
//! Covers CORS, content-type and size bounds, pre-auth & post-auth rate limiting,
//! API key & scoped `jts4.` authentication, schema version validation, multi-server
//! & legacy identity resolution, monitor heartbeat tracking, and Axum adapter support.

mod heartbeat;
mod ingest;
mod server;

use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use axum::Extension;
use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_core::pqtls::{Transport, transport_of};
use jellytrack_core::requestip::{PeerInfo, trusted_peer};
use jellytrack_db::Database;
use rustls::NamedGroup;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::audit::AuditThrottle;
use crate::error::PluginResult;
use crate::key_cache::KeyCache;
use crate::keys::peppers_from_env;
use crate::legacy_server_identity::LegacyIdentityCache;
use crate::limiter::RateLimiter;
use crate::notifications::{NotificationDispatcher, NotificationTransport};
use crate::playback::empty_geoip_resolver;

/// Default maximum accepted plugin event request body size (1 MiB).
pub const MAX_EVENT_BYTES: usize = 1 << 20;

/// Current supported plugin event schema version.
pub const CURRENT_SCHEMA_VERSION: i32 = 3;

/// Minimum supported plugin event schema version.
pub const MIN_SCHEMA_VERSION: i32 = 3;

/// Canonical download event name.
pub const CANONICAL_DOWNLOAD_EVENT: &str = "MediaDownloaded";

/// Accepted download event aliases normalized to [`CANONICAL_DOWNLOAD_EVENT`].
pub const DOWNLOAD_EVENT_ALIASES: &[&str] = &["ItemDownloaded", "DownloadCompleted"];

/// Canonical allowed plugin event names after alias normalization.
pub const ALLOWED_EVENTS: &[&str] = &[
    "Heartbeat",
    "MediaDownloaded",
    "PlaybackStart",
    "PlaybackProgress",
    "PlaybackStop",
    "PlaybackStateChanged",
    "SessionEnded",
    "LibraryChanged",
];

/// Normalizes download event aliases (`ItemDownloaded`, `DownloadCompleted`)
/// into the canonical `"MediaDownloaded"` event name.
pub fn normalize_event_name(event: &str) -> &str {
    if DOWNLOAD_EVENT_ALIASES.contains(&event) {
        CANONICAL_DOWNLOAD_EVENT
    } else {
        event
    }
}

/// Framework-agnostic HTTP request envelope for plugin event ingestion.
#[derive(Debug, Clone)]
pub struct PluginRequest {
    /// HTTP method (e.g. `"POST"`, `"GET"`, `"OPTIONS"`).
    pub method: String,
    /// `Content-Type` header value, if present.
    pub content_type: Option<String>,
    /// `Authorization` header value, if present.
    pub authorization: Option<String>,
    /// `X-Api-Key` header value, if present.
    pub x_api_key: Option<String>,
    /// Immediate TCP peer address (`ip:port` or `ip`).
    pub remote_addr: String,
    /// All `X-Forwarded-For` header lines.
    pub x_forwarded_for: Vec<String>,
    /// `X-Real-IP` header value, if present.
    pub x_real_ip: Option<String>,
    /// `X-Forwarded-Proto` header value, if present.
    pub x_forwarded_proto: Option<String>,
    /// Negotiated TLS key exchange group when TLS terminated directly at JellyTrack.
    pub tls_group: Option<NamedGroup>,
    /// Optional declared `Content-Length` header value.
    pub content_length: Option<usize>,
    /// Raw request body bytes.
    pub body: Vec<u8>,
}

impl Default for PluginRequest {
    fn default() -> Self {
        Self {
            method: "POST".to_owned(),
            content_type: Some("application/json".to_owned()),
            authorization: None,
            x_api_key: None,
            remote_addr: "127.0.0.1:12345".to_owned(),
            x_forwarded_for: Vec::new(),
            x_real_ip: None,
            x_forwarded_proto: None,
            tls_group: None,
            content_length: None,
            body: Vec::new(),
        }
    }
}

/// Framework-agnostic HTTP response returned by [`PluginHandler::handle_request`].
#[derive(Debug, Clone)]
pub struct PluginResponse {
    /// HTTP status code.
    pub status: u16,
    /// Response headers (always includes CORS + `Cache-Control: no-store` when JSON).
    pub headers: Vec<(String, String)>,
    /// Optional JSON response body (`None` for `204 No Content`).
    pub body: Option<Value>,
}

impl PluginResponse {
    pub(crate) fn cors_headers() -> Vec<(String, String)> {
        vec![
            ("Access-Control-Allow-Origin".to_owned(), "*".to_owned()),
            (
                "Access-Control-Allow-Methods".to_owned(),
                "POST, OPTIONS".to_owned(),
            ),
            (
                "Access-Control-Allow-Headers".to_owned(),
                "Content-Type, Authorization, X-Api-Key".to_owned(),
            ),
        ]
    }

    pub(crate) fn json(status: u16, body: Value) -> Self {
        let mut headers = Self::cors_headers();
        headers.push((
            "Content-Type".to_owned(),
            "application/json; charset=utf-8".to_owned(),
        ));
        headers.push(("Cache-Control".to_owned(), "no-store".to_owned()));
        Self {
            status,
            headers,
            body: Some(body),
        }
    }

    pub(crate) fn no_content() -> Self {
        Self {
            status: 204,
            headers: Self::cors_headers(),
            body: None,
        }
    }

    pub(crate) fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    /// Converts this response into an Axum HTTP [`Response`].
    pub fn into_axum_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut response = match self.body {
            Some(val) => {
                let bytes = serde_json::to_vec(&val).unwrap_or_else(|_| b"{}".to_vec());
                (status, bytes).into_response()
            }
            None => status.into_response(),
        };
        let hdrs = response.headers_mut();
        for (name, value) in self.headers {
            if let (Ok(k), Ok(v)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(&value),
            ) {
                hdrs.insert(k, v);
            }
        }
        response
    }
}

/// Optional configuration overrides for constructing a [`PluginHandler`].
#[derive(Debug, Clone)]
pub struct PluginHandlerConfig {
    /// Candidate peppers for scrypt verification.
    pub peppers: Vec<String>,
    /// Maximum accepted payload size in bytes (`1024..=16 MiB`).
    pub max_bytes: usize,
    /// Optional explicit override for `PLUGIN_KEY_ENFORCE_EXPIRY` (`None` reads env dynamically).
    pub enforce_key_expiry: Option<bool>,
    /// Rate limiter maximum requests per window (`None` reads env / default 1200).
    pub rate_limit_max: Option<usize>,
    /// Rate limiter window duration (`None` reads env / default 60s).
    pub rate_limit_window: Option<Duration>,
    /// Optional MaxMind GeoIP resolver.
    pub geoip: Option<Arc<GeoIpResolver>>,
}

impl Default for PluginHandlerConfig {
    fn default() -> Self {
        let max_bytes = std::env::var("PLUGIN_EVENT_MAX_BYTES")
            .ok()
            .and_then(|raw| raw.trim().parse::<usize>().ok())
            .filter(|&n| (1024..=(16 << 20)).contains(&n))
            .unwrap_or(MAX_EVENT_BYTES);

        Self {
            peppers: peppers_from_env(),
            max_bytes,
            enforce_key_expiry: None,
            rate_limit_max: None,
            rate_limit_window: None,
            geoip: None,
        }
    }
}

/// Stateful Jellyfin plugin event handler.
#[derive(Debug)]
pub struct PluginHandler {
    pub(super) db: Database,
    pub(super) rate: RateLimiter,
    pub(super) peppers: Vec<String>,
    pub(super) max_bytes: usize,
    pub(super) enforce_key_expiry: Option<bool>,
    pub(super) key_cache: KeyCache,
    pub(super) identity_cache: LegacyIdentityCache,
    pub(super) audit_throttle: AuditThrottle,
    pub(super) monitor_last_poll: StdMutex<Option<Instant>>,
    pub(super) monitor_write_mu: Mutex<()>,
    pub(super) session_mu: Mutex<()>,
    pub(super) geoip: Arc<GeoIpResolver>,
    pub(super) notifications: NotificationDispatcher,
}

impl PluginHandler {
    /// Creates a new handler reading pepper, size, and rate-limit configuration from the environment.
    pub fn new(db: Database) -> PluginResult<Self> {
        Self::with_config(db, PluginHandlerConfig::default())
    }

    /// Creates a new handler with explicit configuration (ideal for deterministic tests).
    pub fn with_config(db: Database, config: PluginHandlerConfig) -> PluginResult<Self> {
        let notifications = NotificationDispatcher::default_reqwest()?;
        Ok(Self::with_config_and_notifications(
            db,
            config,
            notifications,
        ))
    }

    /// Creates a new handler with a custom [`NotificationTransport`] (never contacts Discord in tests).
    pub fn with_custom_transport(
        db: Database,
        config: PluginHandlerConfig,
        transport: Arc<dyn NotificationTransport>,
    ) -> Self {
        Self::with_config_and_notifications(
            db,
            config,
            NotificationDispatcher::with_transport(transport),
        )
    }

    fn with_config_and_notifications(
        db: Database,
        config: PluginHandlerConfig,
        notifications: NotificationDispatcher,
    ) -> Self {
        let rate = match (config.rate_limit_max, config.rate_limit_window) {
            (Some(max), Some(win)) => RateLimiter::new(max, win),
            (Some(max), None) => RateLimiter::new(max, Duration::from_secs(60)),
            (None, Some(win)) => RateLimiter::new(1_200, win),
            (None, None) => RateLimiter::from_env(),
        };

        Self {
            db,
            rate,
            peppers: config.peppers,
            max_bytes: config.max_bytes.clamp(1024, 16 << 20),
            enforce_key_expiry: config.enforce_key_expiry,
            key_cache: KeyCache::new(),
            identity_cache: LegacyIdentityCache::new(),
            audit_throttle: AuditThrottle::new(),
            monitor_last_poll: StdMutex::new(None),
            monitor_write_mu: Mutex::new(()),
            session_mu: Mutex::new(()),
            geoip: config.geoip.unwrap_or_else(empty_geoip_resolver),
            notifications,
        }
    }

    /// Borrows the underlying database handle.
    pub fn db(&self) -> &Database {
        &self.db
    }

    /// Borrows the GeoIP resolver.
    pub fn geoip(&self) -> &GeoIpResolver {
        &self.geoip
    }

    /// Borrows the key verification cache.
    pub fn key_cache(&self) -> &KeyCache {
        &self.key_cache
    }

    /// Borrows the legacy server identity cache.
    pub fn identity_cache(&self) -> &LegacyIdentityCache {
        &self.identity_cache
    }

    /// Borrows the configured candidate peppers.
    pub fn peppers(&self) -> &[String] {
        &self.peppers
    }

    /// Borrows the Discord notification dispatcher.
    pub fn notifications(&self) -> &NotificationDispatcher {
        &self.notifications
    }

    /// Waits for all pending background Discord notification dispatches to complete.
    pub async fn wait_for_notifications(&self) {
        self.notifications.wait_all().await;
    }

    pub(crate) fn session_lock(&self) -> &Mutex<()> {
        &self.session_mu
    }

    /// Builds an Axum [`Router`] serving `/api/plugin/events` backed by this handler.
    pub fn axum_router(self: Arc<Self>) -> Router {
        Router::new()
            .route("/api/plugin/events", any(axum_plugin_events_handler))
            // One extra byte tells an oversized body from one of exactly the allowed size.
            .layer(DefaultBodyLimit::max(self.max_bytes + 1))
            .with_state(self)
    }
}

/// Classifies the request's TLS/proxy posture for admin visibility.
pub fn request_transport(
    remote_addr: &str,
    x_forwarded_proto: Option<&str>,
    tls_group: Option<NamedGroup>,
) -> Transport {
    let forwarded = trusted_peer(remote_addr)
        && x_forwarded_proto
            .and_then(|v| v.split(',').next())
            .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"));
    transport_of(tls_group, forwarded)
}

impl PluginRequest {
    /// Collects the parts of an HTTP request that event ingestion needs.
    pub fn from_http(method: &Method, headers: &HeaderMap, peer: PeerInfo, body: Vec<u8>) -> Self {
        let header = |name: &str| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(ToOwned::to_owned)
        };
        Self {
            method: method.as_str().to_owned(),
            content_type: header("content-type"),
            authorization: header("authorization"),
            x_api_key: header("x-api-key"),
            remote_addr: peer.remote_addr,
            x_forwarded_for: headers
                .get_all("x-forwarded-for")
                .iter()
                .filter_map(|value| value.to_str().ok())
                .map(ToOwned::to_owned)
                .collect(),
            x_real_ip: header("x-real-ip"),
            x_forwarded_proto: header("x-forwarded-proto"),
            tls_group: peer.tls_group,
            content_length: header("content-length").and_then(|raw| raw.trim().parse().ok()),
            body,
        }
    }
}

async fn axum_plugin_events_handler(
    State(handler): State<Arc<PluginHandler>>,
    peer: Option<Extension<PeerInfo>>,
    method: Method,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let peer = peer.map_or_default(|Extension(peer)| peer);
    let mut request = PluginRequest::from_http(&method, &headers, peer, Vec::new());
    match body {
        Ok(body) => request.body = body.to_vec(),
        // Goes through the handler like any other refusal, so that it is audited.
        Err(refused) if refused.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            request.content_length = Some(usize::MAX);
        }
        Err(refused) => return refused.into_response(),
    }
    handler.handle_request(request).await.into_axum_response()
}
