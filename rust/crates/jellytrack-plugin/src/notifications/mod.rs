//! Asynchronous Discord playback & capacity alert notifications.
//!
//! Mirrors Go's `internal/plugin/notifications.go`:
//! - Never blocks or fails playback ingestion if Discord is unreachable.
//! - Bounds pending dispatches to [`MAX_PENDING_NOTIFICATIONS`] (8).
//! - Validates webhook URLs and redirect targets against `is_valid_discord_webhook`.
//! - Attaches Jellyfin primary posters as RFC 2046 `multipart/form-data` when reachable.

pub mod playback_alerts;

use std::fmt::Debug;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use jellytrack_core::security::{generate_hex_token, is_valid_discord_webhook};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, Semaphore};
use tokio::task::JoinHandle;
use tracing::warn;

use crate::error::{PluginError, PluginResult};
pub use playback_alerts::{PlaybackStartNotification, fetch_poster, notify_playback_start};

/// Maximum concurrent in-flight Discord notification batches.
pub const MAX_PENDING_NOTIFICATIONS: usize = 8;

/// Timeout for posting to Discord.
pub(crate) const DISCORD_TIMEOUT: Duration = Duration::from_secs(10);

/// A single Discord embed notification plus an optional Jellyfin poster URL.
#[derive(Debug, Clone)]
pub struct NotificationMessage {
    /// Discord embed object (`title`, `color`, `timestamp`, `fields`, ...).
    pub embed: Map<String, Value>,
    /// Optional Jellyfin poster image URL to download and attach.
    pub poster_url: Option<String>,
}

/// Outbound HTTP delivery request constructed for a Discord notification.
#[derive(Debug, Clone)]
pub struct WebhookDelivery {
    /// Validated Discord webhook URL.
    pub webhook_url: String,
    /// `application/json` or `multipart/form-data; boundary=...`.
    pub content_type: String,
    /// Raw request body bytes.
    pub body: Vec<u8>,
    /// Bounded timeout for delivery.
    pub timeout: Duration,
}

/// Pluggable webhook delivery transport so tests never contact Discord.
pub trait NotificationTransport: Send + Sync + Debug {
    /// Delivers a single formatted webhook payload.
    fn send<'a>(
        &'a self,
        delivery: WebhookDelivery,
    ) -> Pin<Box<dyn Future<Output = Result<u16, String>> + Send + 'a>>;
}

/// Production Discord webhook transport backed by `reqwest` with TLS 1.3 and
/// strict redirect target validation.
#[derive(Debug)]
pub struct ReqwestNotificationTransport {
    client: reqwest::Client,
}

impl ReqwestNotificationTransport {
    /// Builds a hardened Discord webhook client.
    pub fn new() -> PluginResult<Self> {
        Ok(Self {
            client: build_discord_client()?,
        })
    }
}

impl NotificationTransport for ReqwestNotificationTransport {
    fn send<'a>(
        &'a self,
        delivery: WebhookDelivery,
    ) -> Pin<Box<dyn Future<Output = Result<u16, String>> + Send + 'a>> {
        Box::pin(async move {
            let response = self
                .client
                .post(delivery.webhook_url.trim())
                .timeout(delivery.timeout)
                .header(http::header::CONTENT_TYPE, delivery.content_type)
                .body(delivery.body)
                .send()
                .await
                .map_err(|err| err.to_string())?;
            let status = response.status().as_u16();
            let _ = response.bytes().await;
            Ok(status)
        })
    }
}

/// Validates whether a Discord webhook redirect target is permitted (max 5 hops,
/// destination must itself be a valid Discord webhook URL).
pub fn is_allowed_discord_redirect(target_url: &str, previous_hops: usize) -> bool {
    previous_hops < 5 && is_valid_discord_webhook(target_url)
}

/// Builds a `reqwest::Client` hardened for Discord webhooks (TLS 1.3 minimum,
/// 10s timeout, redirect validation matching Go's `newNotificationClient`).
pub fn build_discord_client() -> PluginResult<reqwest::Client> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if is_allowed_discord_redirect(attempt.url().as_str(), attempt.previous().len()) {
            attempt.follow()
        } else {
            attempt.error("invalid Discord webhook redirect")
        }
    });

    reqwest::Client::builder()
        .timeout(DISCORD_TIMEOUT)
        .min_tls_version(reqwest::tls::Version::TLS_1_3)
        .redirect(policy)
        .build()
        .map_err(|err| PluginError::Http(err.to_string()))
}

/// Coordinates bounded asynchronous Discord notification dispatch and awaits
/// pending deliveries during graceful shutdown or tests.
#[derive(Debug)]
pub struct NotificationDispatcher {
    transport: Arc<dyn NotificationTransport>,
    slots: Arc<Semaphore>,
    pending: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl NotificationDispatcher {
    /// Creates a dispatcher backed by the default hardened `reqwest` client.
    pub fn default_reqwest() -> PluginResult<Self> {
        let transport: Arc<dyn NotificationTransport> =
            Arc::new(ReqwestNotificationTransport::new()?);
        Ok(Self::with_transport(transport))
    }

    /// Creates a dispatcher with a custom transport (for unit/integration tests).
    pub fn with_transport(transport: Arc<dyn NotificationTransport>) -> Self {
        Self {
            transport,
            slots: Arc::new(Semaphore::new(MAX_PENDING_NOTIFICATIONS)),
            pending: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Spawns background delivery for `messages` if a concurrency slot is available.
    pub async fn dispatch(&self, webhook: String, messages: Vec<NotificationMessage>) {
        if messages.is_empty() {
            return;
        }
        let Ok(permit) = Arc::clone(&self.slots).try_acquire_owned() else {
            warn!("Discord playback notification dropped: too many are pending");
            return;
        };
        let transport = Arc::clone(&self.transport);
        let handle = tokio::spawn(async move {
            let _permit = permit;
            for message in messages {
                post_notification(transport.as_ref(), &webhook, message).await;
            }
        });
        let mut guard = self.pending.lock().await;
        guard.retain(|h| !h.is_finished());
        guard.push(handle);
    }

    /// Waits for all currently dispatched notification tasks to complete.
    pub async fn wait_all(&self) {
        let handles: Vec<JoinHandle<()>> = {
            let mut guard = self.pending.lock().await;
            std::mem::take(&mut *guard)
        };
        for handle in handles {
            let _ = handle.await;
        }
    }
}

async fn post_notification(
    transport: &dyn NotificationTransport,
    webhook: &str,
    mut message: NotificationMessage,
) {
    let poster = match message.poster_url.as_deref() {
        Some(url) if !url.is_empty() => fetch_poster(url).await,
        _ => None,
    };

    if poster.is_some() {
        message.embed.insert(
            "thumbnail".to_owned(),
            json!({ "url": "attachment://poster.jpg" }),
        );
    }

    let envelope = json!({
        "embeds": [Value::Object(message.embed)],
        "allowed_mentions": { "parse": [] },
    });
    let Ok(payload_bytes) = serde_json::to_vec(&envelope) else {
        return;
    };

    let (body, content_type) = match poster {
        Some(image) => build_multipart_payload(&payload_bytes, &image),
        None => (payload_bytes, "application/json".to_owned()),
    };

    let delivery = WebhookDelivery {
        webhook_url: webhook.trim().to_owned(),
        content_type,
        body,
        timeout: DISCORD_TIMEOUT,
    };

    match transport.send(delivery).await {
        Ok(status) if status >= 400 => {
            warn!(status, "Discord playback notification rejected");
        }
        Ok(_) => {}
        Err(_) => {
            warn!("Discord playback notification failed");
        }
    }
}

fn build_multipart_payload(payload_json: &[u8], image: &[u8]) -> (Vec<u8>, String) {
    let boundary = format!("jellytrack-{}", generate_hex_token(12));
    let mut body = Vec::with_capacity(payload_json.len() + image.len() + 256);

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"payload_json\"\r\n\r\n");
    body.extend_from_slice(payload_json);
    body.extend_from_slice(b"\r\n");

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"files[0]\"; filename=\"poster.jpg\"\r\n",
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(image);
    body.extend_from_slice(b"\r\n");

    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

    (body, format!("multipart/form-data; boundary={boundary}"))
}

/// Parses `transcodeFps` / `TranscodeFps` from a session object, rejecting NaN,
/// infinity, and negative values.
pub fn transcode_rate(session: &Map<String, Value>) -> Option<f64> {
    for key in ["transcodeFps", "TranscodeFps"] {
        let Some(raw) = session.get(key) else {
            continue;
        };
        if raw.is_null() {
            continue;
        }
        let parsed = match raw {
            Value::Number(num) => num.as_f64(),
            Value::String(text) => text.trim().parse::<f64>().ok(),
            _ => return None,
        };
        if let Some(value) = parsed
            && value.is_finite()
            && value >= 0.0
        {
            return Some(value);
        }
        return None;
    }
    None
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn transcode_rate_handles_aliases_strings_and_invalid_values() {
        let s1 = json!({ "TranscodeFps": 24.5 });
        assert_eq!(transcode_rate(s1.as_object().unwrap()), Some(24.5));

        let s2 = json!({ "transcodeFps": "29.97" });
        assert_eq!(transcode_rate(s2.as_object().unwrap()), Some(29.97));

        let s3 = json!({ "transcodeFps": "NaN" });
        assert_eq!(transcode_rate(s3.as_object().unwrap()), None);

        let s4 = json!({ "transcodeFps": -1.0 });
        assert_eq!(transcode_rate(s4.as_object().unwrap()), None);
    }

    #[test]
    fn redirect_validation_blocks_non_discord_and_deep_chains() {
        assert!(is_allowed_discord_redirect(
            "https://discord.com/api/webhooks/1/tok",
            0
        ));
        assert!(!is_allowed_discord_redirect(
            "https://example.com/api/webhooks/1/tok",
            1
        ));
        assert!(!is_allowed_discord_redirect(
            "https://discord.com/api/webhooks/1/tok",
            5
        ));
    }
}
