//! Main Jellyfin plugin event ingestion handler (`POST /api/plugin/events`).
//!
//! Mirrors Go's `internal/plugin/events.go` including CORS, content-type and
//! size bounds, pre-auth & post-auth rate limiting, API key & scoped `jts4.`
//! authentication, schema version validation, multi-server & legacy identity
//! resolution, monitor heartbeat tracking, and Axum adapter support.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use jellytrack_core::config::environment_bool;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_core::pqtls::{Transport, transport_of};
use jellytrack_core::requestip::{client_ip, rate_limit_key, trusted_peer};
use jellytrack_db::{Database, format_utc};
use rustls::NamedGroup;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use tracing::{error, warn};
use uuid::Uuid;

use crate::audit::AuditThrottle;
use crate::catalogue::{handle_library_changed, server_identity, upsert_server};
use crate::error::PluginResult;
use crate::key_cache::KeyCache;
use crate::keys::{
    extract_key_from_headers, is_key_expired, peppers_from_env, read_key_snapshot, verify_key,
};
use crate::legacy_server_identity::{LegacyIdentityCache, verify_legacy_server};
use crate::limiter::RateLimiter;
use crate::notifications::{NotificationDispatcher, NotificationTransport};
use crate::payload::{
    SchemaVersion, array_value, first_string, is_compact_jellyfin_uuid, is_dashed_jellyfin_uuid,
    json_text, non_negative_integer, normalize_id, nullable_string, object_value, schema_version,
    string_value, validate_payload,
};
use crate::playback::{
    empty_geoip_resolver, handle_media_downloaded, handle_playback_end, handle_playback_progress,
    handle_playback_start, handle_state_changed,
};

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
    fn cors_headers() -> Vec<(String, String)> {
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

    fn json(status: u16, body: Value) -> Self {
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

    fn no_content() -> Self {
        Self {
            status: 204,
            headers: Self::cors_headers(),
            body: None,
        }
    }

    fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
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
    db: Database,
    rate: RateLimiter,
    peppers: Vec<String>,
    max_bytes: usize,
    enforce_key_expiry: Option<bool>,
    key_cache: KeyCache,
    identity_cache: LegacyIdentityCache,
    audit_throttle: AuditThrottle,
    monitor_mu: Mutex<Option<Instant>>,
    session_mu: Mutex<()>,
    geoip: Arc<GeoIpResolver>,
    notifications: NotificationDispatcher,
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
            monitor_mu: Mutex::new(None),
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
            .with_state(self)
    }

    /// Handles a single plugin HTTP request end-to-end with full Go parity.
    #[allow(clippy::too_many_lines)]
    pub async fn handle_request(&self, req: PluginRequest) -> PluginResponse {
        if req.method.eq_ignore_ascii_case("OPTIONS") {
            return PluginResponse::no_content();
        }
        if req.method.eq_ignore_ascii_case("GET") {
            return PluginResponse::json(
                200,
                json!({
                    "ok": true,
                    "endpoint": "/api/plugin/events",
                    "method": "POST",
                    "message": "Endpoint reachable. Send plugin events with POST and API key headers.",
                }),
            );
        }
        if !req.method.eq_ignore_ascii_case("POST") {
            return PluginResponse::json(405, json!({ "error": "Method not allowed." }))
                .with_header("Allow", "GET, POST, OPTIONS");
        }

        let xff_refs: Vec<&str> = req.x_forwarded_for.iter().map(String::as_str).collect();
        let ip = client_ip(&req.remote_addr, &xff_refs, req.x_real_ip.as_deref());
        let limit_key = rate_limit_key(&ip);

        let content_type = req
            .content_type
            .as_deref()
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if content_type != "application/json" {
            self.audit_throttle
                .record(&self.db, "plugin.events.invalid_content_type", &ip, None)
                .await;
            return PluginResponse::json(
                415,
                json!({ "error": "Unsupported content type. Expected application/json." }),
            );
        }

        if req.content_length.is_some_and(|len| len > self.max_bytes)
            || req.body.len() > self.max_bytes
        {
            self.audit_throttle
                .record(&self.db, "plugin.events.payload_too_large", &ip, None)
                .await;
            return PluginResponse::json(413, json!({ "error": "Payload too large." }));
        }

        if let Err(retry) = self.rate.consume(&format!("preauth:{limit_key}")) {
            self.audit_throttle
                .record(&self.db, "plugin.events.rate_limited", &ip, None)
                .await;
            return PluginResponse::json(
                429,
                json!({
                    "error": "Too many plugin events. Please retry later.",
                    "retryAfterSeconds": retry,
                }),
            )
            .with_header("Retry-After", retry.to_string());
        }

        let key = extract_key_from_headers(req.authorization.as_deref(), req.x_api_key.as_deref());
        let snapshot = match read_key_snapshot(&self.db).await {
            Ok(snap) => snap,
            Err(err) => {
                error!(error = %err, "read plugin authentication settings");
                return PluginResponse::json(500, json!({ "error": "Internal Server Error" }));
            }
        };

        let verified = verify_key(&key, &snapshot, &self.key_cache, &self.peppers);
        let enforce_expiry = self.enforce_key_expiry.unwrap_or_else(|| {
            std::env::var("PLUGIN_KEY_ENFORCE_EXPIRY").is_ok_and(|raw| environment_bool(&raw))
        });

        let Some(verified) = verified else {
            let details = json!({ "keyPresent": !key.is_empty() });
            self.audit_throttle
                .record(&self.db, "plugin.events.unauthorized", &ip, Some(&details))
                .await;
            return PluginResponse::json(
                401,
                json!({ "error": "Unauthorized — invalid or missing API key." }),
            );
        };

        if !verified.used_previous && is_key_expired(&self.db, enforce_expiry).await {
            self.audit_throttle
                .record(&self.db, "plugin.key.expired", &ip, None)
                .await;
            return PluginResponse::json(
                401,
                json!({ "error": "Unauthorized — the plugin API key has expired. Rotate it in JellyTrack." }),
            );
        }

        let key_digest = Sha256::digest(key.as_bytes());
        let post_auth_key = format!("{limit_key}:{}", URL_SAFE_NO_PAD.encode(&key_digest[..12]));
        if let Err(retry) = self.rate.consume(&post_auth_key) {
            self.audit_throttle
                .record(&self.db, "plugin.events.rate_limited", &ip, None)
                .await;
            return PluginResponse::json(
                429,
                json!({
                    "error": "Too many plugin events. Please retry later.",
                    "retryAfterSeconds": retry,
                }),
            )
            .with_header("Retry-After", retry.to_string());
        }

        let Ok(Value::Object(payload)) = serde_json::from_slice::<Value>(&req.body) else {
            let details = json!({ "reason": "invalid JSON" });
            self.audit_throttle
                .record(
                    &self.db,
                    "plugin.events.invalid_payload",
                    &ip,
                    Some(&details),
                )
                .await;
            return PluginResponse::json(400, json!({ "error": "Invalid JSON payload." }));
        };

        if let Err(reason) = validate_payload(&payload) {
            let details = json!({ "reason": reason });
            self.audit_throttle
                .record(
                    &self.db,
                    "plugin.events.invalid_payload",
                    &ip,
                    Some(&details),
                )
                .await;
            return PluginResponse::json(400, json!({ "error": reason }));
        }

        let raw_event = string_value(&payload, &["event", "Event"]);
        if raw_event.is_empty() {
            return PluginResponse::json(400, json!({ "error": "Missing 'event' field." }));
        }
        let event = normalize_event_name(&raw_event);
        if !ALLOWED_EVENTS.contains(&event) {
            return PluginResponse::json(
                400,
                json!({ "error": format!("Unknown event: {event}") }),
            );
        }

        let version = match schema_version(&payload) {
            SchemaVersion::Missing | SchemaVersion::Invalid => {
                return PluginResponse::json(
                    400,
                    json!({
                        "error": "Invalid or missing eventSchemaVersion. Expected a positive integer.",
                        "minSupported": MIN_SCHEMA_VERSION,
                        "maxSupported": CURRENT_SCHEMA_VERSION,
                    }),
                );
            }
            SchemaVersion::Valid(v)
                if !(MIN_SCHEMA_VERSION..=CURRENT_SCHEMA_VERSION).contains(&v) =>
            {
                return PluginResponse::json(
                    400,
                    json!({
                        "error": "Unsupported eventSchemaVersion.",
                        "schemaVersion": v,
                        "minSupported": MIN_SCHEMA_VERSION,
                        "maxSupported": CURRENT_SCHEMA_VERSION,
                    }),
                );
            }
            SchemaVersion::Valid(v) => v,
        };

        let node = object_value(&payload, &["server", "Server"]);
        let mut explicit_server = first_string(
            &node,
            &[
                "serverId",
                "ServerId",
                "jellyfinServerId",
                "JellyfinServerId",
            ],
        );
        if explicit_server.is_empty() {
            explicit_server = first_string(
                &payload,
                &[
                    "serverId",
                    "ServerId",
                    "jellyfinServerId",
                    "JellyfinServerId",
                    "serverUniqueId",
                    "ServerUniqueId",
                ],
            );
        }

        let configured_count = match self.count_servers().await {
            Ok(c) => c,
            Err(err) => {
                error!(error = %err, "read servers");
                return PluginResponse::json(500, json!({ "error": "Internal Server Error" }));
            }
        };
        if configured_count >= 2 && explicit_server.is_empty() {
            return PluginResponse::json(
                400,
                json!({ "error": "An explicit serverId is required with multiple servers." }),
            );
        }

        let mut server = server_identity(&payload);
        if let Some(ref scoped_server) = verified.scoped_server {
            if normalize_id(scoped_server) != normalize_id(&server.id) {
                let Some(configured) =
                    verify_legacy_server(&self.db, &self.identity_cache, scoped_server, &server.id)
                        .await
                else {
                    return PluginResponse::json(
                        403,
                        json!({
                            "error": "Forbidden — scoped plugin key does not match payload server.",
                            "tokenServerId": scoped_server,
                            "payloadServerId": server.id,
                        }),
                    );
                };
                server = configured;
            }

            server.id = scoped_server.clone();
            if is_compact_jellyfin_uuid(scoped_server) || is_dashed_jellyfin_uuid(scoped_server) {
                let all_ids = match self.list_server_identities().await {
                    Ok(ids) => ids,
                    Err(err) => {
                        error!(error = %err, "read server identities");
                        return PluginResponse::json(
                            500,
                            json!({ "error": "Internal Server Error" }),
                        );
                    }
                };
                let target = normalize_id(scoped_server);
                let matches: Vec<String> = all_ids
                    .into_iter()
                    .filter(|id| normalize_id(id) == target)
                    .collect();
                if matches.len() > 1 {
                    return PluginResponse::json(
                        409,
                        json!({ "error": "Ambiguous Jellyfin server identity: multiple configured servers have the same UUID." }),
                    );
                }
                if let Some(existing_spelling) = matches.into_iter().next() {
                    server.id = existing_spelling;
                }
            }
        }

        match self.lookup_stored_server(&server.id).await {
            Ok(Some((stored_name, stored_url))) => {
                if first_string(&node, &["serverUrl", "ServerUrl", "url", "Url"]).is_empty()
                    && first_string(&payload, &["serverUrl", "ServerUrl", "url", "Url"]).is_empty()
                {
                    server.url = stored_url;
                }
                if first_string(&node, &["serverName", "ServerName", "name", "Name"]).is_empty()
                    && first_string(
                        &payload,
                        &[
                            "serverName",
                            "ServerName",
                            "pluginServerName",
                            "PluginServerName",
                        ],
                    )
                    .is_empty()
                {
                    server.name = stored_name;
                }
            }
            Ok(None) => {}
            Err(err) => {
                error!(error = %err, "read server");
                return PluginResponse::json(500, json!({ "error": "Internal Server Error" }));
            }
        }

        let server_db_id = match upsert_server(&self.db, &server).await {
            Ok(id) => id,
            Err(err) => {
                error!(error = %err, "upsert server");
                return PluginResponse::json(500, json!({ "error": "Internal Server Error" }));
            }
        };

        if let Err(err) = self
            .db
            .record_server_connection(&server_db_id, true, None)
            .await
        {
            error!(error = %err, "record server connection");
            return PluginResponse::json(500, json!({ "error": "Internal Server Error" }));
        }

        if event != "Heartbeat" && event != "PlaybackProgress" {
            let _ = self.touch_plugin_last_seen().await;
        }

        let transport = request_transport(
            &req.remote_addr,
            req.x_forwarded_proto.as_deref(),
            req.tls_group,
        );

        let result = self
            .dispatch_event(event, &payload, &server_db_id, version, Some(transport))
            .await;

        let (status, body) = match result {
            Ok(pair) => pair,
            Err(err) => {
                error!(error = %err, "handle plugin event");
                return PluginResponse::json(500, json!({ "error": "Internal Server Error" }));
            }
        };

        if verified.used_previous {
            warn!(server_id = %server.id, "plugin event used previous key");
            let details = json!({ "serverId": server.id });
            self.audit_throttle
                .record(
                    &self.db,
                    "plugin.key.previous_key_used",
                    &ip,
                    Some(&details),
                )
                .await;
        }

        PluginResponse::json(status, body)
    }

    /// Dispatches an already-validated plugin event payload to its domain handler.
    pub async fn dispatch_event(
        &self,
        event: &str,
        payload: &Map<String, Value>,
        server_id: &str,
        schema_ver: i32,
        transport: Option<Transport>,
    ) -> PluginResult<(u16, Value)> {
        match event {
            "MediaDownloaded" => handle_media_downloaded(self, payload, server_id).await,
            "Heartbeat" => {
                self.handle_heartbeat(payload, server_id, schema_ver, transport)
                    .await
            }
            "PlaybackStart" => handle_playback_start(self, payload, server_id).await,
            "PlaybackProgress" => handle_playback_progress(self, payload, server_id).await,
            "PlaybackStop" | "SessionEnded" => {
                handle_playback_end(self, payload, event, server_id).await
            }
            "PlaybackStateChanged" => handle_state_changed(self, payload, server_id).await,
            "LibraryChanged" => handle_library_changed(&self.db, payload, server_id).await,
            _ => Ok((400, json!({ "error": format!("Unknown event: {event}") }))),
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn handle_heartbeat(
        &self,
        payload: &Map<String, Value>,
        server_id: &str,
        schema_ver: i32,
        transport: Option<Transport>,
    ) -> PluginResult<(u16, Value)> {
        let users = array_value(payload, &["users", "Users"]);
        let mut synced = 0usize;
        for raw in users {
            let Some(user) = raw.as_object() else {
                continue;
            };
            let id = first_string(user, &["jellyfinUserId", "JellyfinUserId", "id", "Id"]);
            let name = first_string(user, &["username", "Username", "name", "Name"]);
            if id.is_empty() || name.is_empty() {
                continue;
            }
            crate::catalogue::upsert_user(&self.db, server_id, &id, &name, false).await?;
            synced += 1;
        }

        let metrics = object_value(payload, &["pluginMetrics", "PluginMetrics"]);
        self.mark_monitor_poll(users.len()).await?;

        let mut details = Map::new();
        details.insert("sessions".to_owned(), Value::from(users.len()));
        details.insert(
            "version".to_owned(),
            Value::String(first_string(payload, &["pluginVersion", "PluginVersion"])),
        );
        details.insert(
            "jellyfinVersion".to_owned(),
            Value::String(first_string(
                payload,
                &["jellyfinVersion", "JellyfinVersion"],
            )),
        );
        details.insert("eventSchemaVersion".to_owned(), Value::from(schema_ver));
        details.insert(
            "heartbeatIntervalSeconds".to_owned(),
            non_negative_integer(
                payload,
                &["heartbeatIntervalSeconds", "HeartbeatIntervalSeconds"],
            )
            .map_or(Value::Null, Value::from),
        );
        details.insert(
            "queueDepth".to_owned(),
            non_negative_integer(&metrics, &["queueDepth", "QueueDepth"])
                .map_or(Value::Null, Value::from),
        );
        details.insert(
            "retries".to_owned(),
            non_negative_integer(
                &metrics,
                &["retries", "Retries", "retryCount", "RetryCount"],
            )
            .map_or(Value::Null, Value::from),
        );
        details.insert(
            "lastHttpCode".to_owned(),
            non_negative_integer(
                &metrics,
                &[
                    "lastHttpCode",
                    "LastHttpCode",
                    "lastHttpStatusCode",
                    "LastHttpStatusCode",
                ],
            )
            .map_or(Value::Null, Value::from),
        );
        details.insert(
            "coalescedProgressEvents".to_owned(),
            non_negative_integer(
                &metrics,
                &["coalescedProgressEvents", "CoalescedProgressEvents"],
            )
            .map_or(Value::Null, Value::from),
        );
        if let Some(t) = transport
            && let Ok(val) = serde_json::to_value(t)
        {
            details.insert("transport".to_owned(), val);
        }

        let now = Utc::now();
        let plugin_version =
            nullable_string(&first_string(payload, &["pluginVersion", "PluginVersion"]));
        let server_name = first_string(payload, &["serverName", "ServerName"]);
        let health_event_id = Uuid::new_v4().to_string();
        let message = format!("Monitor heartbeat received ({} sessions)", users.len());
        let details_json = json_text(&details);

        match &self.db {
            Database::Sqlite(pool) => {
                let now_str = format_utc(now);
                sqlx::query(
                    r#"INSERT INTO "GlobalSettings" ("id","pluginLastSeen","pluginVersion","pluginServerName")
                       VALUES ('global',?,?,?)
                       ON CONFLICT("id") DO UPDATE SET
                         "pluginLastSeen"=excluded."pluginLastSeen",
                         "pluginVersion"=excluded."pluginVersion",
                         "pluginServerName"=excluded."pluginServerName""#,
                )
                .bind(&now_str)
                .bind(plugin_version.as_deref())
                .bind(&server_name)
                .execute(pool)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "SystemHealthState" ("id") VALUES ('global') ON CONFLICT("id") DO NOTHING"#,
                )
                .execute(pool)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "SystemHealthEvent" ("id","source","kind","message","details","createdAt")
                       VALUES (?,'monitor','monitor_ping',?,?,?)"#,
                )
                .bind(&health_event_id)
                .bind(&message)
                .bind(&details_json)
                .bind(&now_str)
                .execute(pool)
                .await?;
            }
            Database::Postgres(pool) => {
                sqlx::query(
                    r#"INSERT INTO "GlobalSettings" ("id","pluginLastSeen","pluginVersion","pluginServerName")
                       VALUES ('global',$1,$2,$3)
                       ON CONFLICT("id") DO UPDATE SET
                         "pluginLastSeen"=excluded."pluginLastSeen",
                         "pluginVersion"=excluded."pluginVersion",
                         "pluginServerName"=excluded."pluginServerName""#,
                )
                .bind(now)
                .bind(plugin_version.as_deref())
                .bind(&server_name)
                .execute(pool)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "SystemHealthState" ("id") VALUES ('global') ON CONFLICT("id") DO NOTHING"#,
                )
                .execute(pool)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "SystemHealthEvent" ("id","source","kind","message","details","createdAt")
                       VALUES ($1,'monitor','monitor_ping',$2,CAST($3 AS JSONB),$4)"#,
                )
                .bind(&health_event_id)
                .bind(&message)
                .bind(&details_json)
                .bind(now)
                .execute(pool)
                .await?;
            }
        }

        Ok((
            200,
            json!({
                "success": true,
                "message": format!("Heartbeat OK, {synced} users synced."),
            }),
        ))
    }

    pub(crate) async fn mark_monitor_poll(&self, session_count: usize) -> PluginResult<()> {
        let mut guard = self.monitor_mu.lock().await;
        let now_instant = Instant::now();
        if let Some(last) = *guard
            && now_instant.saturating_duration_since(last) < Duration::from_secs(10)
        {
            return Ok(());
        }

        let now = Utc::now();
        let now_str = format_utc(now);

        match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query(
                    r#"INSERT INTO "SystemHealthState" ("id") VALUES ('global') ON CONFLICT("id") DO NOTHING"#,
                )
                .execute(pool)
                .await?;

                let raw: String = sqlx::query_scalar(
                    r#"SELECT "monitor" FROM "SystemHealthState" WHERE "id"='global'"#,
                )
                .fetch_one(pool)
                .await?;
                let mut state: Map<String, Value> = serde_json::from_str(&raw).unwrap_or_default();
                populate_monitor_state(&mut state, session_count, &now_str);

                sqlx::query(
                    r#"UPDATE "SystemHealthState" SET "monitor"=?,"updatedAt"=? WHERE "id"='global'"#,
                )
                .bind(json_text(&state))
                .bind(&now_str)
                .execute(pool)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "GlobalSettings"("id","pluginLastSeen") VALUES('global',?) ON CONFLICT("id") DO UPDATE SET "pluginLastSeen"=excluded."pluginLastSeen""#,
                )
                .bind(&now_str)
                .execute(pool)
                .await?;
            }
            Database::Postgres(pool) => {
                sqlx::query(
                    r#"INSERT INTO "SystemHealthState" ("id") VALUES ('global') ON CONFLICT("id") DO NOTHING"#,
                )
                .execute(pool)
                .await?;

                let raw: String = sqlx::query_scalar(
                    r#"SELECT "monitor"::text FROM "SystemHealthState" WHERE "id"='global'"#,
                )
                .fetch_one(pool)
                .await?;
                let mut state: Map<String, Value> = serde_json::from_str(&raw).unwrap_or_default();
                populate_monitor_state(&mut state, session_count, &now_str);

                sqlx::query(
                    r#"UPDATE "SystemHealthState" SET "monitor"=CAST($1 AS JSONB),"updatedAt"=$2 WHERE "id"='global'"#,
                )
                .bind(json_text(&state))
                .bind(now)
                .execute(pool)
                .await?;

                sqlx::query(
                    r#"INSERT INTO "GlobalSettings"("id","pluginLastSeen") VALUES('global',$1) ON CONFLICT("id") DO UPDATE SET "pluginLastSeen"=excluded."pluginLastSeen""#,
                )
                .bind(now)
                .execute(pool)
                .await?;
            }
        }

        *guard = Some(now_instant);
        Ok(())
    }

    async fn touch_plugin_last_seen(&self) -> PluginResult<()> {
        let now = Utc::now();
        match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query(
                    r#"INSERT INTO "GlobalSettings" ("id","pluginLastSeen") VALUES ('global',?) ON CONFLICT("id") DO UPDATE SET "pluginLastSeen"=excluded."pluginLastSeen""#,
                )
                .bind(format_utc(now))
                .execute(pool)
                .await?;
            }
            Database::Postgres(pool) => {
                sqlx::query(
                    r#"INSERT INTO "GlobalSettings" ("id","pluginLastSeen") VALUES ('global',$1) ON CONFLICT("id") DO UPDATE SET "pluginLastSeen"=excluded."pluginLastSeen""#,
                )
                .bind(now)
                .execute(pool)
                .await?;
            }
        }
        Ok(())
    }

    async fn count_servers(&self) -> PluginResult<i64> {
        let count: i64 = match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query_scalar(r#"SELECT COUNT(*) FROM "Server""#)
                    .fetch_one(pool)
                    .await?
            }
            Database::Postgres(pool) => {
                sqlx::query_scalar(r#"SELECT COUNT(*) FROM "Server""#)
                    .fetch_one(pool)
                    .await?
            }
        };
        Ok(count)
    }

    async fn list_server_identities(&self) -> PluginResult<Vec<String>> {
        let ids: Vec<String> = match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server""#)
                    .fetch_all(pool)
                    .await?
            }
            Database::Postgres(pool) => {
                sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server""#)
                    .fetch_all(pool)
                    .await?
            }
        };
        Ok(ids)
    }

    async fn lookup_stored_server(
        &self,
        jellyfin_server_id: &str,
    ) -> PluginResult<Option<(String, String)>> {
        let sql = self
            .db
            .bind(r#"SELECT "name","url" FROM "Server" WHERE "jellyfinServerId"=?"#);
        let row: Option<(String, String)> = match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query_as(&sql)
                    .bind(jellyfin_server_id)
                    .fetch_optional(pool)
                    .await?
            }
            Database::Postgres(pool) => {
                sqlx::query_as(&sql)
                    .bind(jellyfin_server_id)
                    .fetch_optional(pool)
                    .await?
            }
        };
        Ok(row)
    }
}

fn populate_monitor_state(state: &mut Map<String, Value>, session_count: usize, now_str: &str) {
    state.insert("active".to_owned(), Value::Bool(true));
    state.insert("sessionCount".to_owned(), Value::from(session_count));
    state.insert("consecutiveErrors".to_owned(), Value::from(0));
    state.insert("lastPollAt".to_owned(), Value::String(now_str.to_owned()));
    state.insert("status".to_owned(), Value::String("ok".to_owned()));
    state.insert(
        "lastSuccessAt".to_owned(),
        Value::String(now_str.to_owned()),
    );
    state.insert("lastError".to_owned(), Value::Null);
    state.insert("lastErrorAt".to_owned(), Value::Null);
}

/// Classifies the request's TLS/proxy posture for admin visibility.
pub fn request_transport(
    remote_addr: &str,
    x_forwarded_proto: Option<&str>,
    tls_group: Option<NamedGroup>,
) -> Transport {
    let forwarded = if trusted_peer(remote_addr) {
        x_forwarded_proto
            .and_then(|v| v.split(',').next())
            .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"))
    } else {
        false
    };
    transport_of(tls_group, forwarded)
}

async fn axum_plugin_events_handler(
    State(handler): State<Arc<PluginHandler>>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let content_type = headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let authorization = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let x_api_key = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let x_forwarded_for = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(ToOwned::to_owned)
        .collect();
    let x_real_ip = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let x_forwarded_proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let content_length = headers
        .get(http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.trim().parse::<usize>().ok());

    let req = PluginRequest {
        method: method.as_str().to_owned(),
        content_type,
        authorization,
        x_api_key,
        remote_addr: "127.0.0.1:0".to_owned(),
        x_forwarded_for,
        x_real_ip,
        x_forwarded_proto,
        tls_group: None,
        content_length,
        body: body.to_vec(),
    };
    handler.handle_request(req).await.into_axum_response()
}
