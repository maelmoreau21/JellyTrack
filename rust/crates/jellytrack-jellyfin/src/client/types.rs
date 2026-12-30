//! Jellyfin API DTOs and video resolution classification helpers.

use serde::{Deserialize, Serialize};

use crate::item_json::{Item, null_default};

/// Jellyfin's built-in local authentication provider ID.
pub const LOCAL_AUTHENTICATION_PROVIDER: &str =
    "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider";
/// Jellyfin's LDAP plugin authentication provider ID.
pub const LDAP_AUTHENTICATION_PROVIDER: &str =
    "Jellyfin.Plugin.LDAP_Auth.LdapAuthenticationProviderPlugin";

/// Basic Jellyfin server metadata returned by `GET /System/Info`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SystemInfo {
    /// Jellyfin server identifier.
    #[serde(rename = "Id", default, deserialize_with = "null_default")]
    pub id: String,
    /// Human-readable server name.
    #[serde(rename = "ServerName", default, deserialize_with = "null_default")]
    pub server_name: String,
    /// Jellyfin server version string.
    #[serde(rename = "Version", default, deserialize_with = "null_default")]
    pub version: String,
}

/// Jellyfin user summary returned by `GET /Users` or `GET /Users/Query`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct User {
    /// Jellyfin user ID.
    #[serde(rename = "Id", default, deserialize_with = "null_default")]
    pub id: String,
    /// Username.
    #[serde(rename = "Name", default, deserialize_with = "null_default")]
    pub name: String,
    /// Last activity timestamp (RFC 3339).
    #[serde(
        rename = "LastActivityDate",
        default,
        deserialize_with = "null_default"
    )]
    pub last_activity_date: String,
    /// Last login timestamp (RFC 3339).
    #[serde(rename = "LastLoginDate", default, deserialize_with = "null_default")]
    pub last_login_date: String,
    /// User access policy, when the server reports it.
    #[serde(rename = "Policy", default, deserialize_with = "null_default")]
    pub policy: Option<AuthenticatedUserPolicy>,
}

/// Jellyfin virtual library folder returned by `GET /Library/VirtualFolders`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Library {
    /// Jellyfin library item ID (`ItemId`).
    #[serde(rename = "ItemId", default, deserialize_with = "null_default")]
    pub id: String,
    /// Library display name.
    #[serde(rename = "Name", default, deserialize_with = "null_default")]
    pub name: String,
    /// Collection type (e.g. `movies`, `tvshows`, `music`).
    #[serde(rename = "CollectionType", default, deserialize_with = "null_default")]
    pub collection_type: String,
}

/// Playback state snapshot inside a Jellyfin [`Session`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlayState {
    /// Playback position in ticks.
    #[serde(rename = "PositionTicks", default, deserialize_with = "null_default")]
    pub position_ticks: i64,
    /// Whether playback is currently paused.
    #[serde(rename = "IsPaused", default, deserialize_with = "null_default")]
    pub is_paused: bool,
}

/// Active Jellyfin client session returned by `GET /Sessions`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Session {
    /// Jellyfin session ID.
    #[serde(rename = "Id", default, deserialize_with = "null_default")]
    pub id: String,
    /// User ID for this session.
    #[serde(rename = "UserId", default, deserialize_with = "null_default")]
    pub user_id: String,
    /// Username for this session.
    #[serde(rename = "UserName", default, deserialize_with = "null_default")]
    pub user_name: String,
    /// Client application name.
    #[serde(rename = "Client", default, deserialize_with = "null_default")]
    pub client: String,
    /// Device name.
    #[serde(rename = "DeviceName", default, deserialize_with = "null_default")]
    pub device_name: String,
    /// Currently playing media item, if any.
    #[serde(rename = "NowPlayingItem", default, deserialize_with = "null_default")]
    pub now_playing_item: Option<Item>,
    /// Playback position and pause state.
    #[serde(rename = "PlayState", default, deserialize_with = "null_default")]
    pub play_state: PlayState,
    /// Client remote IP endpoint.
    #[serde(rename = "RemoteEndPoint", default, deserialize_with = "null_default")]
    pub remote_end_point: String,
}

/// Authorization policy embedded in an [`AuthenticatedUser`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AuthenticatedUserPolicy {
    /// Whether the user has Jellyfin administrator privileges.
    #[serde(rename = "IsAdministrator", default, deserialize_with = "null_default")]
    pub is_administrator: bool,
    /// Configured Jellyfin authentication provider class name.
    #[serde(
        rename = "AuthenticationProviderId",
        default,
        deserialize_with = "null_default"
    )]
    pub authentication_provider_id: String,
    /// Whether the account is disabled in Jellyfin.
    #[serde(rename = "IsDisabled", default, deserialize_with = "null_default")]
    pub is_disabled: bool,
    /// Whether the user has access to all media libraries.
    #[serde(
        rename = "EnableAllFolders",
        default,
        deserialize_with = "null_default"
    )]
    pub enable_all_folders: bool,
    /// Explicitly enabled library folder IDs when `enable_all_folders` is false.
    #[serde(rename = "EnabledFolders", default, deserialize_with = "null_default")]
    pub enabled_folders: Vec<String>,
}

/// Jellyfin user + policy returned by authentication and `/Users` endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AuthenticatedUser {
    /// Jellyfin user ID.
    #[serde(rename = "Id", default, deserialize_with = "null_default")]
    pub id: String,
    /// Username.
    #[serde(rename = "Name", default, deserialize_with = "null_default")]
    pub name: String,
    /// User access policy.
    #[serde(rename = "Policy", default, deserialize_with = "null_default")]
    pub policy: AuthenticatedUserPolicy,
}

#[derive(Deserialize)]
pub(super) struct ItemPage {
    #[serde(rename = "Items", default, deserialize_with = "null_default")]
    pub(super) items: Vec<Item>,
    #[serde(
        rename = "TotalRecordCount",
        default,
        deserialize_with = "null_default"
    )]
    pub(super) total_record_count: usize,
}

#[derive(Deserialize)]
pub(super) struct UsersQueryResponse {
    #[serde(rename = "Items", default, deserialize_with = "null_default")]
    pub(super) items: Vec<User>,
}

/// Extracts the video resolution label from an [`Item`]'s media sources.
pub fn item_resolution(item: &Item) -> Option<&'static str> {
    let mut result = None;
    for source in &item.media_sources {
        for stream in &source.media_streams {
            if stream.stream_type == "Video"
                && let Some(label) = resolution_label(stream.width, stream.height)
            {
                result = Some(label);
            }
        }
    }
    result
}

/// Maps video pixel dimensions to a resolution label.
///
/// Either dimension is enough: a cropped film keeps the width of its format.
pub fn resolution_label(width: i32, height: i32) -> Option<&'static str> {
    if width <= 0 || height <= 0 {
        return None;
    }
    if width >= 3800 || height >= 2100 {
        return Some("4K");
    }
    if width >= 2500 || height >= 1400 {
        return Some("1440p");
    }
    if width >= 1900 || height >= 1000 {
        return Some("1080p");
    }
    if width >= 1200 || height >= 700 {
        return Some("720p");
    }
    if width >= 700 || height >= 400 {
        return Some("480p");
    }
    Some("SD")
}
