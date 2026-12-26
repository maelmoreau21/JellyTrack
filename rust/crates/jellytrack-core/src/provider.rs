//! Media server provider abstraction preparing JellyTrack for multi-provider
//! support (`Jellyfin` today, with `Emby` and `Plex` groundwork ready).
//!
//! Only `Jellyfin` is implemented right now (in `jellytrack-jellyfin::provider`);
//! `Emby` and `Plex` return [`ProviderError::UnsupportedProvider`] cleanly until
//! their dedicated adapter crates are implemented.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Supported media server families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    /// Jellyfin media server (fully supported default).
    #[default]
    Jellyfin,
    /// Emby media server (planned).
    Emby,
    /// Plex Media Server (planned).
    Plex,
}

impl ProviderKind {
    /// Returns the lowercase wire/database identifier (`"jellyfin"`, `"emby"`, `"plex"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Jellyfin => "jellyfin",
            Self::Emby => "emby",
            Self::Plex => "plex",
        }
    }

    /// Returns the human-readable display name.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Jellyfin => "Jellyfin",
            Self::Emby => "Emby",
            Self::Plex => "Plex",
        }
    }

    /// Returns `true` when this is the default [`ProviderKind::Jellyfin`] variant.
    ///
    /// Used with `#[serde(skip_serializing_if = "ProviderKind::is_default")]` to keep
    /// existing Jellyfin JSON payloads 100% backward-compatible.
    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Jellyfin)
    }

    /// Returns the declared feature capability flags for this provider family.
    pub const fn capabilities(self) -> ProviderCapabilities {
        match self {
            Self::Jellyfin => ProviderCapabilities {
                supports_webhooks: true,
                supports_plugin: true,
                supports_session_control: true,
                supports_library_sync: true,
                supports_user_auth: true,
                supports_image_proxy: true,
            },
            Self::Emby => ProviderCapabilities {
                supports_webhooks: true,
                supports_plugin: false,
                supports_session_control: true,
                supports_library_sync: true,
                supports_user_auth: true,
                supports_image_proxy: true,
            },
            Self::Plex => ProviderCapabilities {
                supports_webhooks: true,
                supports_plugin: false,
                supports_session_control: false,
                supports_library_sync: true,
                supports_user_auth: false,
                supports_image_proxy: true,
            },
        }
    }
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProviderKind {
    type Err = ProviderError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "jellyfin" => Ok(Self::Jellyfin),
            "emby" => Ok(Self::Emby),
            "plex" => Ok(Self::Plex),
            other => Err(ProviderError::UnknownProvider(other.to_owned())),
        }
    }
}

/// Feature flags advertised by a media server provider implementation.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCapabilities {
    /// Whether the server can push webhook notifications to JellyTrack.
    pub supports_webhooks: bool,
    /// Whether a native JellyTrack telemetry plugin is available.
    pub supports_plugin: bool,
    /// Whether active sessions can be messaged or stopped remotely.
    pub supports_session_control: bool,
    /// Whether full/incremental media library synchronization is supported.
    pub supports_library_sync: bool,
    /// Whether users can log into JellyTrack using provider credentials.
    pub supports_user_auth: bool,
    /// Whether item/user images can be proxied from the server.
    pub supports_image_proxy: bool,
}

/// Connection parameters required to instantiate a [`MediaServerProvider`].
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderCredentials {
    /// Base HTTP(S) URL of the media server.
    pub base_url: String,
    /// Server API key or access token.
    pub api_key: String,
}

impl fmt::Debug for ProviderCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderCredentials")
            .field("base_url", &self.base_url)
            .field("has_api_key", &!self.api_key.is_empty())
            .finish()
    }
}

/// Provider-neutral server identity returned by a health/info probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderServerInfo {
    /// Remote server unique identifier.
    pub id: String,
    /// Display name reported by the server.
    pub name: String,
    /// Server software version.
    pub version: String,
    /// Provider family that returned this info.
    pub provider: ProviderKind,
}

/// Provider-neutral user account summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUser {
    /// Remote user identifier.
    pub id: String,
    /// Username.
    pub username: String,
    /// Optional RFC 3339 last activity timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active: Option<String>,
    /// Whether the user has server administrator privileges (`None` when the
    /// server did not report it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_admin: Option<bool>,
    /// Whether the account is disabled on the remote server (`None` when the
    /// server did not report it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_disabled: Option<bool>,
}

/// Provider-neutral permissions of one user account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUserAccess {
    /// Remote user identifier.
    pub user_id: String,
    /// Whether the account is disabled on the remote server.
    pub disabled: bool,
    /// Whether the user has server administrator privileges.
    pub administrator: bool,
    /// Whether the user may see every library.
    pub all_libraries: bool,
    /// Libraries the user may see when `all_libraries` is `false`.
    pub library_ids: Vec<String>,
}

/// Provider-neutral virtual library / section summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderLibrary {
    /// Remote library identifier.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Normalized collection category (`movies`, `tvshows`, `music`, `books`, etc.).
    pub collection_type: String,
}

/// Provider-neutral active playback session snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSession {
    /// Remote session identifier.
    pub id: String,
    /// Remote user identifier.
    pub user_id: String,
    /// Username.
    pub username: String,
    /// Client application name.
    pub client: String,
    /// Device name.
    pub device_name: String,
    /// Client remote IP address.
    pub remote_endpoint: String,
    /// Current playback position in ticks (10,000 ticks = 1 ms).
    pub position_ticks: i64,
    /// Whether playback is currently paused.
    pub is_paused: bool,
    /// Currently playing remote media item ID, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub now_playing_id: Option<String>,
    /// Currently playing media title, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub now_playing_title: Option<String>,
}

/// Provider-neutral catalog item summary.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderItem {
    /// Remote item identifier.
    pub id: String,
    /// Display title.
    pub title: String,
    /// Media kind (`Movie`, `Series`, `Season`, `Episode`, `MusicAlbum`, `Audio`, etc.).
    #[serde(rename = "type")]
    pub item_type: String,
    /// Optional parent item identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// Optional runtime in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_ms: Option<i64>,
    /// Optional file size in bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<i64>,
    /// Optional normalized video resolution (`4K`, `1440p`, `1080p`, `720p`, `480p`, `SD`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    /// Genre labels.
    pub genres: Vec<String>,
    /// Director names.
    pub directors: Vec<String>,
    /// Actor names.
    pub actors: Vec<String>,
    /// Studio names.
    pub studios: Vec<String>,
    /// Optional album artist for audio items.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    /// Optional creation/added timestamp string.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_added: Option<String>,
    /// External provider IDs (`Tmdb`, `Imdb`, `Tvdb`, etc.).
    pub provider_ids: HashMap<String, String>,
}

/// Errors produced by media server provider resolution or remote API calls.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProviderError {
    /// Unknown provider string passed to [`ProviderKind::from_str`].
    #[error("unknown media server provider: {0}")]
    UnknownProvider(String),
    /// Recognized provider whose adapter is not yet implemented.
    #[error("media server provider '{0}' is not yet supported (only jellyfin is enabled)")]
    UnsupportedProvider(ProviderKind),
    /// Missing or invalid provider connection configuration.
    #[error("invalid provider configuration: {0}")]
    InvalidConfig(String),
    /// Provider rejected credentials.
    #[error("invalid provider credentials")]
    InvalidCredentials,
    /// Upstream provider request failed or returned an unexpected error.
    #[error("provider request failed: {0}")]
    Unavailable(String),
}

/// Boxed, `Send`-safe future returned by [`MediaServerProvider`] methods so the
/// trait remains dyn-compatible (`Arc<dyn MediaServerProvider>`) without macro deps.
pub type ProviderFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, ProviderError>> + Send + 'a>>;

/// Uniform async contract implemented by every media server backend adapter.
pub trait MediaServerProvider: Send + Sync {
    /// Returns the provider family (`Jellyfin`, `Emby`, `Plex`).
    fn kind(&self) -> ProviderKind;

    /// Returns the provider's capability matrix.
    fn capabilities(&self) -> ProviderCapabilities {
        self.kind().capabilities()
    }

    /// Probes the server for identity and version metadata.
    fn system_info(&self) -> ProviderFuture<'_, ProviderServerInfo>;

    /// Lists user accounts configured on the remote server.
    fn users(&self) -> ProviderFuture<'_, Vec<ProviderUser>>;

    /// Lists virtual libraries / media sections configured on the remote server.
    fn libraries(&self) -> ProviderFuture<'_, Vec<ProviderLibrary>>;

    /// Lists active playback sessions currently open on the remote server.
    fn sessions(&self) -> ProviderFuture<'_, Vec<ProviderSession>>;

    /// Enumerates catalog items, optionally limited to those added after `since`
    /// and to one library. Items do not name their library, so a caller that needs
    /// it asks for one library at a time.
    fn items_since<'a>(
        &'a self,
        since: Option<&'a str>,
        library_id: Option<&'a str>,
    ) -> ProviderFuture<'a, Vec<ProviderItem>>;

    /// Verifies a user's own credentials; the server's API key is not used.
    fn authenticate<'a>(
        &'a self,
        username: &'a str,
        password: &'a str,
    ) -> ProviderFuture<'a, ProviderUser>;

    /// Reads one user's current permissions.
    fn user_access<'a>(&'a self, user_id: &'a str) -> ProviderFuture<'a, ProviderUserAccess>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_kind_parsing_display_and_serde() {
        assert_eq!(ProviderKind::default(), ProviderKind::Jellyfin);
        assert!(ProviderKind::Jellyfin.is_default());
        assert!(!ProviderKind::Plex.is_default());

        assert_eq!("".parse::<ProviderKind>().unwrap(), ProviderKind::Jellyfin);
        assert_eq!(
            "Jellyfin".parse::<ProviderKind>().unwrap(),
            ProviderKind::Jellyfin
        );
        assert_eq!("emby".parse::<ProviderKind>().unwrap(), ProviderKind::Emby);
        assert_eq!(
            " PLEX ".parse::<ProviderKind>().unwrap(),
            ProviderKind::Plex
        );
        assert_eq!(
            "kodi".parse::<ProviderKind>(),
            Err(ProviderError::UnknownProvider("kodi".to_owned()))
        );

        assert_eq!(ProviderKind::Jellyfin.to_string(), "jellyfin");
        assert_eq!(ProviderKind::Emby.display_name(), "Emby");
        assert_eq!(ProviderKind::Plex.display_name(), "Plex");

        let json_val = serde_json::to_value(ProviderKind::Plex).unwrap();
        assert_eq!(json_val, serde_json::json!("plex"));
        assert_eq!(
            serde_json::from_value::<ProviderKind>(json_val).unwrap(),
            ProviderKind::Plex
        );
    }

    #[test]
    fn credentials_debug_output_hides_the_api_key() {
        let credentials = ProviderCredentials {
            base_url: "https://media.test".to_owned(),
            api_key: "top-secret".to_owned(),
        };
        let printed = format!("{credentials:?}");
        assert!(!printed.contains("top-secret"));
        assert!(printed.contains("has_api_key: true"));
    }

    #[test]
    fn provider_capabilities_reflect_each_backend() {
        let jf = ProviderKind::Jellyfin.capabilities();
        assert!(jf.supports_plugin && jf.supports_webhooks && jf.supports_session_control);
        assert!(jf.supports_library_sync && jf.supports_user_auth && jf.supports_image_proxy);

        let emby = ProviderKind::Emby.capabilities();
        assert!(!emby.supports_plugin && emby.supports_webhooks && emby.supports_session_control);

        let plex = ProviderKind::Plex.capabilities();
        assert!(!plex.supports_plugin && !plex.supports_session_control && plex.supports_webhooks);
        assert!(plex.supports_library_sync && plex.supports_image_proxy);
    }
}
