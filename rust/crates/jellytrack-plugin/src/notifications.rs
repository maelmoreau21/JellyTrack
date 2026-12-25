//! Asynchronous Discord playback & capacity alert notifications.
//!
//! Mirrors Go's `internal/plugin/notifications.go`:
//! - Never blocks or fails playback ingestion if Discord is unreachable.
//! - Bounds pending dispatches to [`MAX_PENDING_NOTIFICATIONS`] (8).
//! - Validates webhook URLs and redirect targets against `is_valid_discord_webhook`.
//! - Attaches Jellyfin primary posters as RFC 2046 `multipart/form-data` when reachable.

use std::fmt::Debug;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use jellytrack_core::security::{
    generate_hex_token, is_valid_discord_webhook, require_tls_upstream, validate_safe_server_url,
    validate_upstream_target,
};
use jellytrack_db::Database;
use serde_json::{Map, Value, json};
use tokio::net::lookup_host;
use tokio::sync::{Mutex, Semaphore};
use tokio::task::JoinHandle;
use tracing::warn;
use url::Url;

use crate::error::{PluginError, PluginResult};

/// Maximum concurrent in-flight Discord notification batches.
pub const MAX_PENDING_NOTIFICATIONS: usize = 8;

/// Maximum Jellyfin poster image size attached to a Discord embed (1 MiB).
const MAX_POSTER_BYTES: usize = 1 << 20;

/// Timeout for posting to Discord.
const DISCORD_TIMEOUT: Duration = Duration::from_secs(10);

/// Timeout for downloading a Jellyfin poster image.
const POSTER_TIMEOUT: Duration = Duration::from_secs(3);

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

/// Builds a `reqwest::Client` for probing or fetching images from a configured
/// Jellyfin server (no redirects, no ambient proxy, bounded timeout).
pub fn build_server_http_client(timeout: Duration) -> PluginResult<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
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

async fn fetch_poster(address: &str) -> Option<Vec<u8>> {
    let parsed = validate_safe_server_url(address).ok()?;
    let host = parsed.host_str()?.trim_matches(['[', ']']);
    let port = parsed.port_or_known_default()?;
    let addrs = lookup_host((host, port)).await.ok()?;
    let ips: Vec<_> = addrs.map(|s| s.ip()).collect();
    let plaintext = parsed.scheme().eq_ignore_ascii_case("http");
    if validate_upstream_target(host, &ips, plaintext, require_tls_upstream()).is_err() {
        return None;
    }

    let client = build_server_http_client(POSTER_TIMEOUT).ok()?;
    let mut response = client.get(parsed.as_str()).send().await.ok()?;
    if response.status() != reqwest::StatusCode::OK {
        return None;
    }
    let is_image = response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("image/"));
    if !is_image {
        return None;
    }

    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if data.len().saturating_add(chunk.len()) > MAX_POSTER_BYTES {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    if data.is_empty() { None } else { Some(data) }
}

/// Context needed to evaluate and send playback-start Discord alerts.
#[derive(Debug, Clone)]
pub struct PlaybackStartNotification<'a> {
    /// Internal server ID.
    pub server_id: &'a str,
    /// Internal user ID.
    pub user_id: &'a str,
    /// Playback history ID.
    pub playback_id: &'a str,
    /// Jellyfin media ID (for poster URL construction).
    pub media_key: &'a str,
    /// Media display title.
    pub title: &'a str,
    /// Play method (`"DirectPlay"`, `"Transcode"`, ...).
    pub play_method: &'a str,
    /// Client application name.
    pub client: &'a str,
    /// Device name.
    pub device: &'a str,
    /// Normalized client IP address, if known.
    pub ip: Option<&'a str>,
}

struct NotificationTexts {
    playing: &'static str,
    user: &'static str,
    device: &'static str,
    location: &'static str,
    unknown: &'static str,
    capacity: &'static str,
    capacity_text: &'static str,
    current: &'static str,
    threshold: &'static str,
}

const TEXTS_EN: NotificationTexts = NotificationTexts {
    playing: "🎬 Now Playing: ",
    user: "👤 User",
    device: "📱 Device",
    location: "🌍 Location",
    unknown: "Unknown",
    capacity: "⚠️ Capacity Alert: Critical Transcode Usage",
    capacity_text: "The number of simultaneous transcodes has reached a critical level.",
    current: "Current Transcodes",
    threshold: "Configured Threshold",
};

const TEXTS_FR: NotificationTexts = NotificationTexts {
    playing: "🎬 Lecture en cours : ",
    user: "👤 Utilisateur",
    device: "📱 Appareil",
    location: "🌍 Lieu",
    unknown: "Inconnu",
    capacity: "⚠️ Alerte de capacité : trop de transcodages",
    capacity_text: "Le nombre de transcodages simultanés a atteint un niveau critique.",
    current: "Transcodages en cours",
    threshold: "Seuil configuré",
};

fn notification_field(name: &str, value: &str) -> Value {
    json!({ "name": name, "value": value, "inline": true })
}

type NotificationSettingsRow = (bool, Option<String>, Option<String>, i32, Option<String>);

/// Evaluates Discord notification rules for a newly started playback session and
/// dispatches matching playback and/or capacity embeds asynchronously.
#[allow(clippy::too_many_lines)]
pub async fn notify_playback_start(
    db: &Database,
    dispatcher: &NotificationDispatcher,
    info: PlaybackStartNotification<'_>,
) {
    let settings_row: Option<NotificationSettingsRow> = match db {
        Database::Sqlite(pool) => sqlx::query_as(
            r#"SELECT "discordAlertsEnabled","discordWebhookUrl","discordAlertCondition","maxConcurrentTranscodes","defaultLocale" FROM "GlobalSettings" WHERE "id"='global'"#,
        )
        .fetch_optional(pool)
        .await
        .ok()
        .flatten(),
        Database::Postgres(pool) => sqlx::query_as(
            r#"SELECT "discordAlertsEnabled","discordWebhookUrl","discordAlertCondition","maxConcurrentTranscodes","defaultLocale" FROM "GlobalSettings" WHERE "id"='global'"#,
        )
        .fetch_optional(pool)
        .await
        .ok()
        .flatten(),
    };

    let Some((enabled, webhook_opt, condition_opt, capacity, locale_opt)) = settings_row else {
        return;
    };
    let Some(webhook) = webhook_opt.filter(|w| enabled && is_valid_discord_webhook(w)) else {
        return;
    };

    let texts = if locale_opt
        .as_deref()
        .is_some_and(|loc| loc.starts_with("fr"))
    {
        &TEXTS_FR
    } else {
        &TEXTS_EN
    };

    let condition = condition_opt.as_deref().unwrap_or("ALL");
    let send_playback = match condition {
        "TRANSCODE_ONLY" => info.play_method == "Transcode",
        "NEW_IP_ONLY" => {
            let count_sql = db.bind(
                r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "serverId"=? AND "userId"=? AND "id"<>? AND COALESCE("ipAddress",'')=COALESCE(CAST(? AS TEXT),'')"#,
            );
            let prior_count: Option<i64> = match db {
                Database::Sqlite(pool) => sqlx::query_scalar(&count_sql)
                    .bind(info.server_id)
                    .bind(info.user_id)
                    .bind(info.playback_id)
                    .bind(info.ip)
                    .fetch_one(pool)
                    .await
                    .ok(),
                Database::Postgres(pool) => sqlx::query_scalar(&count_sql)
                    .bind(info.server_id)
                    .bind(info.user_id)
                    .bind(info.playback_id)
                    .bind(info.ip)
                    .fetch_one(pool)
                    .await
                    .ok(),
            };
            let Some(count) = prior_count else {
                return;
            };
            count == 0
        }
        _ => true,
    };

    let mut messages = Vec::new();
    let timestamp = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

    if send_playback {
        let user_sql = db.bind(r#"SELECT "username" FROM "User" WHERE "id"=?"#);
        let geo_sql = db.bind(
            r#"SELECT "country","city" FROM "ActiveStream" WHERE "serverId"=? AND "playbackId"=? LIMIT 1"#,
        );
        let server_sql = db.bind(r#"SELECT "url" FROM "Server" WHERE "id"=?"#);

        let username: Option<String> = match db {
            Database::Sqlite(pool) => sqlx::query_scalar(&user_sql)
                .bind(info.user_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_scalar(&user_sql)
                .bind(info.user_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        };
        let geo: Option<(Option<String>, Option<String>)> = match db {
            Database::Sqlite(pool) => sqlx::query_as(&geo_sql)
                .bind(info.server_id)
                .bind(info.playback_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(&geo_sql)
                .bind(info.server_id)
                .bind(info.playback_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        };
        let server_url: Option<String> = match db {
            Database::Sqlite(pool) => sqlx::query_scalar(&server_sql)
                .bind(info.server_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_scalar(&server_sql)
                .bind(info.server_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        };

        let display_user = username
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| texts.unknown.to_owned());

        let mut location = texts.unknown.to_owned();
        if let Some((Some(country), city_opt)) = geo
            && !country.is_empty()
            && country != "Unknown"
        {
            location = match city_opt.filter(|c| !c.is_empty()) {
                Some(city) => format!("{city}, {country}"),
                None => country,
            };
        }

        let mut embed = Map::new();
        embed.insert(
            "title".to_owned(),
            Value::String(format!("{}{}", texts.playing, info.title)),
        );
        embed.insert("color".to_owned(), Value::from(10_181_046));
        embed.insert("timestamp".to_owned(), Value::String(timestamp.clone()));
        embed.insert(
            "fields".to_owned(),
            Value::Array(vec![
                notification_field(texts.user, &display_user),
                notification_field(texts.device, &format!("{} ({})", info.client, info.device)),
                notification_field(texts.location, &location),
            ]),
        );

        for env_key in ["JELLYTRACK_URL", "NEXTAUTH_URL", "APP_URL"] {
            if let Ok(app_url) = std::env::var(env_key) {
                let trimmed = app_url.trim();
                if !trimmed.is_empty() {
                    embed.insert("url".to_owned(), Value::String(trimmed.to_owned()));
                    break;
                }
            }
        }

        let poster_url = server_url
            .filter(|s| !s.is_empty())
            .and_then(|base| build_poster_url(&base, info.media_key));

        messages.push(NotificationMessage { embed, poster_url });
    }

    if capacity > 0 {
        let active_transcodes: Option<i64> = match db {
            Database::Sqlite(pool) => sqlx::query_scalar(
                r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "playMethod"='Transcode'"#,
            )
            .fetch_one(pool)
            .await
            .ok(),
            Database::Postgres(pool) => sqlx::query_scalar(
                r#"SELECT COUNT(*) FROM "ActiveStream" WHERE "playMethod"='Transcode'"#,
            )
            .fetch_one(pool)
            .await
            .ok(),
        };
        if let Some(count) = active_transcodes
            && count > i64::from(capacity)
        {
            let mut embed = Map::new();
            embed.insert("title".to_owned(), Value::String(texts.capacity.to_owned()));
            embed.insert("color".to_owned(), Value::from(16_711_680));
            embed.insert(
                "description".to_owned(),
                Value::String(texts.capacity_text.to_owned()),
            );
            embed.insert("timestamp".to_owned(), Value::String(timestamp));
            embed.insert(
                "fields".to_owned(),
                Value::Array(vec![
                    notification_field(texts.current, &count.to_string()),
                    notification_field(texts.threshold, &capacity.to_string()),
                ]),
            );
            messages.push(NotificationMessage {
                embed,
                poster_url: None,
            });
        }
    }

    dispatcher.dispatch(webhook, messages).await;
}

fn build_poster_url(server_url: &str, media_key: &str) -> Option<String> {
    let mut parsed = Url::parse(server_url.trim_end_matches('/')).ok()?;
    {
        let mut segments = parsed.path_segments_mut().ok()?;
        segments.pop_if_empty();
        segments.push("Items");
        segments.push(media_key);
        segments.push("Images");
        segments.push("Primary");
    }
    parsed.set_query(Some("maxWidth=300&quality=80&format=Jpg"));
    Some(parsed.to_string())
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
