//! Playback-start Discord alert evaluation and Jellyfin poster retrieval.

use std::time::Duration;

use chrono::Utc;
use jellytrack_core::security::{is_valid_discord_webhook, validate_safe_server_url};
use jellytrack_db::Database;
use jellytrack_jellyfin::http::{read_bounded_body, upstream_client};
use serde_json::{Map, Value, json};
use url::Url;

use crate::notifications::{NotificationDispatcher, NotificationMessage};

/// Maximum Jellyfin poster image size attached to a Discord embed (1 MiB).
const MAX_POSTER_BYTES: usize = 1 << 20;

/// Timeout for downloading a Jellyfin poster image.
const POSTER_TIMEOUT: Duration = Duration::from_secs(3);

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

/// Downloads an optional Jellyfin primary poster image within strict SSRF, timeout,
/// MIME, and 1 MiB size bounds.
pub async fn fetch_poster(address: &str) -> Option<Vec<u8>> {
    let parsed = validate_safe_server_url(address).ok()?;
    let response = upstream_client(&parsed)
        .ok()?
        .get(parsed)
        .timeout(POSTER_TIMEOUT)
        .send()
        .await
        .ok()?;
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

    let data = read_bounded_body(response, MAX_POSTER_BYTES).await.ok()?;
    (!data.is_empty()).then_some(data)
}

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
            let prior_count: Option<i64> = match db {
                Database::Sqlite(pool) => sqlx::query_scalar(
                    r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "serverId"=? AND "userId"=? AND "id"<>? AND COALESCE("ipAddress",'')=COALESCE(CAST(? AS TEXT),'')"#,
                )
                .bind(info.server_id)
                .bind(info.user_id)
                .bind(info.playback_id)
                .bind(info.ip)
                .fetch_one(pool)
                .await
                .ok(),
                Database::Postgres(pool) => sqlx::query_scalar(
                    r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "serverId"=$1 AND "userId"=$2 AND "id"<>$3 AND COALESCE("ipAddress",'')=COALESCE(CAST($4 AS TEXT),'')"#,
                )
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
        let (username, geo, server_url) = fetch_playback_context(db, &info).await;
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

type PlaybackContext = (
    Option<String>,
    Option<(Option<String>, Option<String>)>,
    Option<String>,
);

async fn fetch_playback_context(
    db: &Database,
    info: &PlaybackStartNotification<'_>,
) -> PlaybackContext {
    match db {
        Database::Sqlite(pool) => {
            let username: Option<String> =
                sqlx::query_scalar(r#"SELECT "username" FROM "User" WHERE "id"=?"#)
                    .bind(info.user_id)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten();
            let geo: Option<(Option<String>, Option<String>)> = sqlx::query_as(
                r#"SELECT "country","city" FROM "ActiveStream" WHERE "serverId"=? AND "playbackId"=? LIMIT 1"#,
            )
            .bind(info.server_id)
            .bind(info.playback_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
            let server_url: Option<String> =
                sqlx::query_scalar(r#"SELECT "url" FROM "Server" WHERE "id"=?"#)
                    .bind(info.server_id)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten();
            (username, geo, server_url)
        }
        Database::Postgres(pool) => {
            let username: Option<String> =
                sqlx::query_scalar(r#"SELECT "username" FROM "User" WHERE "id"=$1"#)
                    .bind(info.user_id)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten();
            let geo: Option<(Option<String>, Option<String>)> = sqlx::query_as(
                r#"SELECT "country","city" FROM "ActiveStream" WHERE "serverId"=$1 AND "playbackId"=$2 LIMIT 1"#,
            )
            .bind(info.server_id)
            .bind(info.playback_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
            let server_url: Option<String> =
                sqlx::query_scalar(r#"SELECT "url" FROM "Server" WHERE "id"=$1"#)
                    .bind(info.server_id)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten();
            (username, geo, server_url)
        }
    }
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
