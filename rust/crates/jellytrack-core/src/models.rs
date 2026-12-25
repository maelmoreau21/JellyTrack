//! Core database and domain models for JellyTrack.
//!
//! Mirrors Go's `internal/models/models.go` with exact `serde` JSON field name
//! and `omitempty` (`skip_serializing_if = "Option::is_none"`) parity.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A configured Jellyfin media server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    /// Internal server record ID.
    pub id: String,
    /// Jellyfin server identifier.
    pub jellyfin_server_id: String,
    /// Human-readable server name.
    pub name: String,
    /// Server base URL.
    pub url: String,
    /// Optional Jellyfin API key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jellyfin_api_key: Option<String>,
    /// Whether authentication may fall back to this server.
    pub allow_auth_fallback: bool,
    /// Whether this server is active.
    pub is_active: bool,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last update timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

/// A Jellyfin user associated with a [`Server`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    /// Internal user record ID.
    pub id: String,
    /// Owning server record ID.
    pub server_id: String,
    /// Jellyfin user identifier.
    pub jellyfin_user_id: String,
    /// Username.
    pub username: String,
    /// Whether this user is active.
    pub is_active: bool,
    /// Last observed activity timestamp (UTC).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active: Option<DateTime<Utc>>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last update timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

/// An item in the Jellyfin media catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Media {
    /// Internal media record ID.
    pub id: String,
    /// Owning server record ID.
    pub server_id: String,
    /// Jellyfin media identifier.
    pub jellyfin_media_id: String,
    /// Media title.
    pub title: String,
    /// Media type (e.g. `"Movie"`, `"Episode"`, `"Track"`).
    #[serde(rename = "type")]
    pub media_type: String,
    /// Optional Jellyfin collection type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_type: Option<String>,
    /// Optional library display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_name: Option<String>,
    /// Associated genre names.
    pub genres: Vec<String>,
    /// Optional video resolution label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    /// Optional runtime in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    /// Optional file size in bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
    /// Associated directors.
    pub directors: Vec<String>,
    /// Associated actors.
    pub actors: Vec<String>,
    /// Associated studios.
    pub studios: Vec<String>,
    /// Optional parent item ID (e.g. season/series/album).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// Optional artist name for audio items.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    /// Optional date the item was added to Jellyfin (UTC).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_added: Option<DateTime<Utc>>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last update timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

/// A watched media session or completed download.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackHistory {
    /// Playback history record ID.
    pub id: String,
    /// Owning server record ID.
    pub server_id: String,
    /// Optional user record ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    /// Media record ID.
    pub media_id: String,
    /// Play method (e.g. `"DirectPlay"`, `"Transcode"`, `"Download"`).
    pub play_method: String,
    /// Event source (`"playback"` or `"download"`).
    pub event_source: String,
    /// Optional source event identifier for deduplication.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_event_id: Option<String>,
    /// Optional client application name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,
    /// Optional device name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    /// Optional client IP address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip_address: Option<String>,
    /// Optional resolved country.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// Optional resolved city.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    /// Watched duration in seconds.
    pub duration_watched: i64,
    /// Playback start timestamp (UTC).
    pub started_at: DateTime<Utc>,
    /// Optional playback end timestamp (UTC).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    /// Optional audio track language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_language: Option<String>,
    /// Optional audio codec.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_codec: Option<String>,
    /// Optional subtitle language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_language: Option<String>,
    /// Optional subtitle codec.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_codec: Option<String>,
    /// Optional stream bitrate in bps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<i64>,
    /// Number of pause events.
    pub pause_count: i32,
    /// Number of audio stream switches.
    pub audio_changes: i32,
    /// Number of subtitle switches.
    pub subtitle_changes: i32,
    /// Number of seek events.
    pub seek_count: i32,
    /// Number of rewatch completions.
    pub rewatch_count: i32,
    /// Number of playback rate changes.
    pub speed_change_count: i32,
    /// Maximum observed playback rate multiplier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_playback_rate: Option<f64>,
}

/// An event recorded during playback (pause, seek, audio/subtitles change, download, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryEvent {
    /// Event record ID.
    pub id: String,
    /// Owning server record ID.
    pub server_id: String,
    /// Associated playback record ID.
    pub playback_id: String,
    /// Event type name.
    pub event_type: String,
    /// Playback position in milliseconds.
    pub position_ms: i64,
    /// Optional serialized JSON metadata payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<String>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// An ongoing playback session on a Jellyfin server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveStream {
    /// Active stream record ID.
    pub id: String,
    /// Owning server record ID.
    pub server_id: String,
    /// Jellyfin session identifier.
    pub session_id: String,
    /// User record ID.
    pub user_id: String,
    /// Media record ID.
    pub media_id: String,
    /// Optional linked playback history ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playback_id: Option<String>,
    /// Play method.
    pub play_method: String,
    /// Optional client application name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,
    /// Optional device name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    /// Optional client IP address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip_address: Option<String>,
    /// Optional resolved country.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// Optional resolved city.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    /// Optional video codec.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_codec: Option<String>,
    /// Optional audio codec.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_codec: Option<String>,
    /// Optional transcode frames per second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcode_fps: Option<f64>,
    /// Optional stream bitrate in bps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<i64>,
    /// Optional audio language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_language: Option<String>,
    /// Optional subtitle language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_language: Option<String>,
    /// Optional subtitle codec.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_codec: Option<String>,
    /// Optional current playback speed multiplier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playback_rate: Option<f64>,
    /// Optional Jellyfin position in ticks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position_ticks: Option<i64>,
    /// Stream start timestamp (UTC).
    pub started_at: DateTime<Utc>,
    /// Most recent heartbeat/ping timestamp (UTC).
    pub last_ping_at: DateTime<Utc>,
}

/// Application-wide configuration singleton (`GlobalSettings` table).
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSettings {
    /// Singleton identifier (normally `"global"`).
    pub id: String,
    /// Optional Discord webhook URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discord_webhook_url: Option<String>,
    /// Discord alert trigger condition.
    pub discord_alert_condition: String,
    /// Whether Discord alerts are enabled.
    pub discord_alerts_enabled: bool,
    /// Alert threshold for concurrent transcodes.
    pub max_concurrent_transcodes: i32,
    /// Libraries excluded from analytics.
    pub excluded_libraries: Vec<String>,
    /// Daily sync schedule hour.
    pub sync_cron_hour: i32,
    /// Daily sync schedule minute.
    pub sync_cron_minute: i32,
    /// Daily backup schedule hour.
    pub backup_cron_hour: i32,
    /// Daily backup schedule minute.
    pub backup_cron_minute: i32,
    /// Default UI locale.
    pub default_locale: String,
    /// Preferred time display format (`"24h"` or `"12h"`).
    pub time_format: String,
    /// Whether the Wrapped feature is visible.
    pub wrapped_visible: bool,
    /// Whether Wrapped visibility is restricted to a calendar window.
    pub wrapped_period_enabled: bool,
    /// Wrapped window start month (1-12).
    pub wrapped_start_month: i32,
    /// Wrapped window start day (1-31).
    pub wrapped_start_day: i32,
    /// Wrapped window end month (1-12).
    pub wrapped_end_month: i32,
    /// Wrapped window end day (1-31).
    pub wrapped_end_day: i32,
    /// Active plugin API key (stored/hashed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_api_key: Option<String>,
    /// Previous plugin API key during rotation grace period.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_previous_api_key: Option<String>,
    /// Expiration timestamp of the previous plugin API key (UTC).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_previous_api_key_expires_at: Option<DateTime<Utc>>,
    /// Creation timestamp of the current plugin API key (UTC).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_key_created_at: Option<DateTime<Utc>>,
    /// Expiration timestamp of the current plugin API key (UTC).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_key_expires_at: Option<DateTime<Utc>>,
    /// Plugin API key rotation period in days.
    pub plugin_key_rotation_days: i32,
    /// Whether automatic plugin key rotation is enabled.
    pub plugin_auto_rotate_enabled: bool,
    /// Grace period in hours for the previous plugin key after rotation.
    pub plugin_key_rotation_grace_hours: i32,
    /// Last timestamp a plugin heartbeat was received (UTC).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_last_seen: Option<DateTime<Utc>>,
    /// Last reported JellyTrack plugin version.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_version: Option<String>,
    /// Last reported Jellyfin server name from the plugin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_server_name: Option<String>,
    /// Optional serialized JSON plugin telemetry settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_telemetry_settings: Option<String>,
    /// Whether 30-day "remember me" sessions are allowed.
    pub auth_remember_thirty_days_enabled: bool,
    /// Timestamp before which all auth sessions are revoked (UTC).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_sessions_revoked_at: Option<DateTime<Utc>>,
    /// Optional serialized JSON resolution threshold overrides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution_thresholds: Option<String>,
    /// Optional serialized JSON SSO/OIDC settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sso_settings: Option<String>,
    /// Last update timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

/// Security and administrative audit log record (`AdminAuditLog` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminAuditLog {
    /// Audit record ID.
    pub id: String,
    /// Audit action name.
    pub action: String,
    /// Optional acting user ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor_user_id: Option<String>,
    /// Optional acting username.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor_username: Option<String>,
    /// Optional target resource.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Optional source IP address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip_address: Option<String>,
    /// Optional JSON details string.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// Health status snapshot of background system components (`SystemHealthState` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemHealthState {
    /// State record ID.
    pub id: String,
    /// Serialized JSON monitor status.
    pub monitor: String,
    /// Serialized JSON sync status.
    pub sync: String,
    /// Serialized JSON backup status.
    pub backup: String,
    /// Last update timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

/// Health anomaly or state transition event (`SystemHealthEvent` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemHealthEvent {
    /// Event record ID.
    pub id: String,
    /// Parent health state ID.
    pub state_id: String,
    /// Source subsystem name.
    pub source: String,
    /// Event kind (e.g. `"monitor_ping"`).
    pub kind: String,
    /// Human-readable message.
    pub message: String,
    /// Optional JSON details string.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// Aggregated daily viewing statistics (`DailyStats` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyStats {
    /// Daily stats record ID.
    pub id: String,
    /// Aggregation date (UTC).
    pub date: DateTime<Utc>,
    /// Optional user record ID filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    /// Optional library name filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_name: Option<String>,
    /// Optional media type filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// Total play count.
    pub total_plays: i32,
    /// Total watch duration in seconds.
    pub total_duration: i32,
    /// Count of direct play sessions.
    pub direct_plays: i32,
    /// Count of transcoded sessions.
    pub transcodes: i32,
    /// Count of unique media items played.
    pub unique_media: i32,
    /// Last update timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

/// Active authenticated user session (`AuthSession` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthSession {
    /// Session identifier.
    pub id: String,
    /// Authenticated username.
    pub username: String,
    /// User role (`"user"` or `"admin"`).
    pub role: String,
    /// Expiration timestamp (UTC).
    pub expires_at: DateTime<Utc>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn sample_time() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 15, 12, 30, 0).unwrap()
    }

    #[test]
    fn server_json_parity_and_omitempty() {
        let server = Server {
            id: "s1".to_owned(),
            jellyfin_server_id: "jf1".to_owned(),
            name: "Main".to_owned(),
            url: "https://jf.local".to_owned(),
            jellyfin_api_key: None,
            allow_auth_fallback: true,
            is_active: true,
            created_at: sample_time(),
            updated_at: sample_time(),
        };
        let value = serde_json::to_value(&server).unwrap();
        let obj = value.as_object().unwrap();
        assert!(obj.contains_key("jellyfinServerId"));
        assert!(obj.contains_key("allowAuthFallback"));
        assert!(obj.contains_key("isActive"));
        assert!(!obj.contains_key("jellyfinApiKey"));

        let roundtrip: Server = serde_json::from_value(value).unwrap();
        assert_eq!(roundtrip, server);
    }

    #[test]
    fn media_renames_media_type_to_type() {
        let media = Media {
            id: "m1".to_owned(),
            server_id: "s1".to_owned(),
            jellyfin_media_id: "jfm1".to_owned(),
            title: "Inception".to_owned(),
            media_type: "Movie".to_owned(),
            collection_type: None,
            library_name: Some("Films".to_owned()),
            genres: vec!["Sci-Fi".to_owned()],
            resolution: Some("4K".to_owned()),
            duration_ms: Some(8_880_000),
            size: None,
            directors: vec!["Christopher Nolan".to_owned()],
            actors: vec![],
            studios: vec![],
            parent_id: None,
            artist: None,
            date_added: None,
            created_at: sample_time(),
            updated_at: sample_time(),
        };
        let value = serde_json::to_value(&media).unwrap();
        let obj = value.as_object().unwrap();
        assert_eq!(obj["type"], "Movie");
        assert!(!obj.contains_key("mediaType"));
        assert!(!obj.contains_key("collectionType"));
        assert_eq!(obj["libraryName"], "Films");
        assert_eq!(obj["durationMs"], 8_880_000);
        assert!(!obj.contains_key("size"));

        let roundtrip: Media = serde_json::from_value(value).unwrap();
        assert_eq!(roundtrip, media);
    }

    #[test]
    fn active_stream_and_global_settings_json_tags_match_go() {
        let stream = ActiveStream {
            id: "as1".to_owned(),
            server_id: "s1".to_owned(),
            session_id: "sess1".to_owned(),
            user_id: "u1".to_owned(),
            media_id: "m1".to_owned(),
            playback_id: None,
            play_method: "Transcode".to_owned(),
            client_name: Some("Jellyfin Web".to_owned()),
            device_name: None,
            ip_address: Some("10.0.0.10".to_owned()),
            country: None,
            city: None,
            video_codec: Some("h264".to_owned()),
            audio_codec: Some("aac".to_owned()),
            transcode_fps: Some(59.94),
            bitrate: Some(8_000_000),
            audio_language: None,
            subtitle_language: None,
            subtitle_codec: None,
            playback_rate: Some(1.0),
            position_ticks: Some(10_000_000),
            started_at: sample_time(),
            last_ping_at: sample_time(),
        };
        let stream_val = serde_json::to_value(&stream).unwrap();
        assert_eq!(stream_val["transcodeFps"], 59.94);
        assert_eq!(stream_val["ipAddress"], "10.0.0.10");
        assert!(stream_val.get("playbackId").is_none());

        let settings = GlobalSettings {
            id: "global".to_owned(),
            discord_webhook_url: None,
            discord_alert_condition: "all".to_owned(),
            discord_alerts_enabled: false,
            max_concurrent_transcodes: 3,
            excluded_libraries: vec!["Private".to_owned()],
            sync_cron_hour: 3,
            sync_cron_minute: 0,
            backup_cron_hour: 4,
            backup_cron_minute: 30,
            default_locale: "fr".to_owned(),
            time_format: "24h".to_owned(),
            wrapped_visible: true,
            wrapped_period_enabled: false,
            wrapped_start_month: 12,
            wrapped_start_day: 1,
            wrapped_end_month: 1,
            wrapped_end_day: 15,
            plugin_api_key: Some("hash".to_owned()),
            plugin_previous_api_key: None,
            plugin_previous_api_key_expires_at: None,
            plugin_key_created_at: None,
            plugin_key_expires_at: None,
            plugin_key_rotation_days: 90,
            plugin_auto_rotate_enabled: true,
            plugin_key_rotation_grace_hours: 24,
            plugin_last_seen: None,
            plugin_version: Some("2.3.0".to_owned()),
            plugin_server_name: None,
            plugin_telemetry_settings: None,
            auth_remember_thirty_days_enabled: true,
            auth_sessions_revoked_at: None,
            resolution_thresholds: None,
            sso_settings: Some("{}".to_owned()),
            updated_at: sample_time(),
        };
        let settings_val = serde_json::to_value(&settings).unwrap();
        assert_eq!(settings_val["pluginApiKey"], "hash");
        assert_eq!(settings_val["ssoSettings"], "{}");
        assert_eq!(settings_val["authRememberThirtyDaysEnabled"], true);
        assert!(settings_val.get("discordWebhookUrl").is_none());
        assert!(settings_val.get("pluginPreviousApiKey").is_none());
    }

    #[test]
    fn playback_history_and_daily_stats_roundtrip() {
        let history = PlaybackHistory {
            id: "p1".to_owned(),
            server_id: "s1".to_owned(),
            user_id: Some("u1".to_owned()),
            media_id: "m1".to_owned(),
            play_method: "DirectPlay".to_owned(),
            event_source: "playback".to_owned(),
            source_event_id: None,
            client_name: None,
            device_name: None,
            ip_address: None,
            country: Some("France".to_owned()),
            city: Some("Paris".to_owned()),
            duration_watched: 3600,
            started_at: sample_time(),
            ended_at: None,
            audio_language: None,
            audio_codec: None,
            subtitle_language: None,
            subtitle_codec: None,
            bitrate: None,
            pause_count: 1,
            audio_changes: 0,
            subtitle_changes: 2,
            seek_count: 3,
            rewatch_count: 0,
            speed_change_count: 1,
            max_playback_rate: Some(1.5),
        };
        let encoded = serde_json::to_value(&history).unwrap();
        assert_eq!(encoded["durationWatched"], 3600);
        assert_eq!(encoded["maxPlaybackRate"], 1.5);
        assert!(encoded.get("endedAt").is_none());
        assert_eq!(
            serde_json::from_value::<PlaybackHistory>(encoded).unwrap(),
            history
        );

        let stats = DailyStats {
            id: "d1".to_owned(),
            date: sample_time(),
            user_id: None,
            library_name: Some("Films".to_owned()),
            media_type: Some("Movie".to_owned()),
            total_plays: 10,
            total_duration: 12000,
            direct_plays: 8,
            transcodes: 2,
            unique_media: 7,
            updated_at: sample_time(),
        };
        let stats_val = serde_json::to_value(&stats).unwrap();
        assert_eq!(stats_val["mediaType"], "Movie");
        assert!(stats_val.get("userId").is_none());
        assert_eq!(
            serde_json::from_value::<DailyStats>(stats_val).unwrap(),
            stats
        );
    }
}
