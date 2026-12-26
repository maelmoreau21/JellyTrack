//! Hot-path request authentication, payload validation, and event dispatch for
//! `POST /api/plugin/events`.

use std::fmt::Display;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use jellytrack_core::config::environment_bool;
use jellytrack_core::pqtls::Transport;
use jellytrack_core::requestip::{client_ip, rate_limit_key};
use jellytrack_db::{Database, format_utc};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tracing::{error, warn};

use super::{
    ALLOWED_EVENTS, CURRENT_SCHEMA_VERSION, MIN_SCHEMA_VERSION, PluginHandler, PluginRequest,
    PluginResponse, normalize_event_name, request_transport,
};
use crate::catalogue::{ensure_supported_provider, handle_library_changed};
use crate::error::PluginResult;
use crate::keys::{VerifiedKey, extract_key_from_headers, verify_key};
use crate::payload::{SchemaVersion, first_str, schema_version, validate_payload};
use crate::playback::{
    handle_media_downloaded, handle_playback_end, handle_playback_progress, handle_playback_start,
    handle_state_changed,
};
use crate::settings::{EventSettings, read_event_settings};

/// A structurally valid event of a supported type, schema version, and provider.
struct ParsedEvent {
    name: &'static str,
    version: i32,
    payload: Map<String, Value>,
}

/// Address of the caller, for the audit log and for rate limiting.
struct Caller {
    ip: String,
    limit_key: String,
}

/// Logs a failed step and returns the generic `500` answer.
pub(super) fn internal_error(step: &str, err: impl Display) -> PluginResponse {
    error!(error = %err, "{step}");
    PluginResponse::json(500, json!({ "error": "Internal Server Error" }))
}

impl PluginHandler {
    /// Handles a single plugin HTTP request end-to-end with full Go parity.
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
        match self.ingest(&req).await {
            Ok(response) | Err(response) => response,
        }
    }

    /// Runs every step of a `POST`; the error is the answer that stopped it.
    async fn ingest(&self, req: &PluginRequest) -> Result<PluginResponse, PluginResponse> {
        let xff_refs: Vec<&str> = req.x_forwarded_for.iter().map(String::as_str).collect();
        let ip = client_ip(&req.remote_addr, &xff_refs, req.x_real_ip.as_deref());
        let caller = Caller {
            limit_key: rate_limit_key(&ip),
            ip,
        };

        self.check_envelope(req, &caller).await?;
        let (settings, verified) = self.authenticate(req, &caller).await?;
        let event = self.parse_event(&req.body, &caller).await?;
        let (server, server_db_id) = self
            .resolve_server(&event.payload, verified.scoped_server.as_deref())
            .await?;

        // Heartbeat batches `ServerConnectionState` into its single write transaction.
        if event.name != "Heartbeat" {
            self.db
                .record_server_connection(&server_db_id, true, None)
                .await
                .map_err(|err| internal_error("record server connection", err))?;
            if event.name != "PlaybackProgress" {
                let _ = self.touch_plugin_last_seen().await;
            }
        }

        let transport = request_transport(
            &req.remote_addr,
            req.x_forwarded_proto.as_deref(),
            req.tls_group,
        );
        let (status, body) = self
            .dispatch_event(
                event.name,
                &event.payload,
                &server_db_id,
                event.version,
                Some(transport),
                &settings,
            )
            .await
            .map_err(|err| internal_error("handle plugin event", err))?;

        if verified.used_previous {
            warn!(server_id = %server.id, "plugin event used previous key");
            let details = json!({ "serverId": server.id });
            self.audit(&caller, "plugin.key.previous_key_used", Some(&details))
                .await;
        }
        Ok(PluginResponse::json(status, body))
    }

    async fn audit(&self, caller: &Caller, action: &str, details: Option<&Value>) {
        self.audit_throttle
            .record(&self.db, action, &caller.ip, details)
            .await;
    }

    /// Consumes one request from `key`'s quota.
    async fn check_rate(&self, caller: &Caller, key: &str) -> Result<(), PluginResponse> {
        let Err(retry) = self.rate.consume(key) else {
            return Ok(());
        };
        self.audit(caller, "plugin.events.rate_limited", None).await;
        Err(PluginResponse::json(
            429,
            json!({
                "error": "Too many plugin events. Please retry later.",
                "retryAfterSeconds": retry,
            }),
        )
        .with_header("Retry-After", retry.to_string()))
    }

    /// Checks the content type, size, and per-address quota before any database work.
    async fn check_envelope(
        &self,
        req: &PluginRequest,
        caller: &Caller,
    ) -> Result<(), PluginResponse> {
        let content_type_ok = req
            .content_type
            .as_deref()
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json");
        if !content_type_ok {
            self.audit(caller, "plugin.events.invalid_content_type", None)
                .await;
            return Err(PluginResponse::json(
                415,
                json!({ "error": "Unsupported content type. Expected application/json." }),
            ));
        }

        if req.content_length.is_some_and(|len| len > self.max_bytes)
            || req.body.len() > self.max_bytes
        {
            self.audit(caller, "plugin.events.payload_too_large", None)
                .await;
            return Err(PluginResponse::json(
                413,
                json!({ "error": "Payload too large." }),
            ));
        }

        self.check_rate(caller, &format!("preauth:{}", caller.limit_key))
            .await
    }

    /// Verifies the plugin key and returns the settings read along with it.
    async fn authenticate(
        &self,
        req: &PluginRequest,
        caller: &Caller,
    ) -> Result<(EventSettings, VerifiedKey), PluginResponse> {
        let key = extract_key_from_headers(req.authorization.as_deref(), req.x_api_key.as_deref());
        let settings = read_event_settings(&self.db)
            .await
            .map_err(|err| internal_error("read plugin settings", err))?;

        let Some(verified) = verify_key(&key, &settings.keys, &self.key_cache, &self.peppers).await
        else {
            let details = json!({ "keyPresent": !key.is_empty() });
            self.audit(caller, "plugin.events.unauthorized", Some(&details))
                .await;
            return Err(PluginResponse::json(
                401,
                json!({ "error": "Unauthorized — invalid or missing API key." }),
            ));
        };

        let enforce_expiry = self.enforce_key_expiry.unwrap_or_else(|| {
            std::env::var("PLUGIN_KEY_ENFORCE_EXPIRY").is_ok_and(|raw| environment_bool(&raw))
        });
        if enforce_expiry && !verified.used_previous && settings.keys.is_expired() {
            self.audit(caller, "plugin.key.expired", None).await;
            return Err(PluginResponse::json(
                401,
                json!({ "error": "Unauthorized — the plugin API key has expired. Rotate it in JellyTrack." }),
            ));
        }

        let key_digest = Sha256::digest(key.as_bytes());
        let post_auth_key = format!(
            "{}:{}",
            caller.limit_key,
            URL_SAFE_NO_PAD.encode(&key_digest[..12])
        );
        self.check_rate(caller, &post_auth_key).await?;
        Ok((settings, verified))
    }

    /// Decodes the body and checks its structure, event name, version, and provider.
    async fn parse_event(
        &self,
        body: &[u8],
        caller: &Caller,
    ) -> Result<ParsedEvent, PluginResponse> {
        let bad_request = |error: String| PluginResponse::json(400, json!({ "error": error }));

        let Ok(Value::Object(payload)) = serde_json::from_slice::<Value>(body) else {
            let details = json!({ "reason": "invalid JSON" });
            self.audit(caller, "plugin.events.invalid_payload", Some(&details))
                .await;
            return Err(bad_request("Invalid JSON payload.".to_owned()));
        };
        if let Err(reason) = validate_payload(&payload) {
            let details = json!({ "reason": reason });
            self.audit(caller, "plugin.events.invalid_payload", Some(&details))
                .await;
            return Err(bad_request(reason));
        }

        let raw_event = first_str(&payload, &["event", "Event"]);
        if raw_event.is_empty() {
            return Err(bad_request("Missing 'event' field.".to_owned()));
        }
        let event = normalize_event_name(raw_event);
        let Some(name) = ALLOWED_EVENTS.iter().copied().find(|name| *name == event) else {
            return Err(bad_request(format!("Unknown event: {event}")));
        };

        let version = match schema_version(&payload) {
            SchemaVersion::Missing | SchemaVersion::Invalid => {
                return Err(PluginResponse::json(
                    400,
                    json!({
                        "error": "Invalid or missing eventSchemaVersion. Expected a positive integer.",
                        "minSupported": MIN_SCHEMA_VERSION,
                        "maxSupported": CURRENT_SCHEMA_VERSION,
                    }),
                ));
            }
            SchemaVersion::Valid(v)
                if !(MIN_SCHEMA_VERSION..=CURRENT_SCHEMA_VERSION).contains(&v) =>
            {
                return Err(PluginResponse::json(
                    400,
                    json!({
                        "error": "Unsupported eventSchemaVersion.",
                        "schemaVersion": v,
                        "minSupported": MIN_SCHEMA_VERSION,
                        "maxSupported": CURRENT_SCHEMA_VERSION,
                    }),
                ));
            }
            SchemaVersion::Valid(v) => v,
        };
        ensure_supported_provider(&payload).map_err(|err| bad_request(err.to_string()))?;

        Ok(ParsedEvent {
            name,
            version,
            payload,
        })
    }

    /// Dispatches an already-validated plugin event payload to its domain handler.
    pub async fn dispatch_event(
        &self,
        event: &str,
        payload: &Map<String, Value>,
        server_id: &str,
        schema_ver: i32,
        transport: Option<Transport>,
        settings: &EventSettings,
    ) -> PluginResult<(u16, Value)> {
        match event {
            "MediaDownloaded" => handle_media_downloaded(self, payload, server_id, settings).await,
            "Heartbeat" => {
                self.handle_heartbeat(payload, server_id, schema_ver, transport)
                    .await
            }
            "PlaybackStart" => handle_playback_start(self, payload, server_id, settings).await,
            "PlaybackProgress" => {
                handle_playback_progress(self, payload, server_id, settings).await
            }
            "PlaybackStop" | "SessionEnded" => {
                handle_playback_end(self, payload, event, server_id).await
            }
            "PlaybackStateChanged" => handle_state_changed(self, payload, server_id).await,
            "LibraryChanged" => {
                handle_library_changed(&self.db, payload, server_id, &settings.excluded_libraries)
                    .await
            }
            _ => Ok((400, json!({ "error": format!("Unknown event: {event}") }))),
        }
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
}
