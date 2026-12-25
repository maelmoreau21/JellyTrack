//! Bounded, SSRF-hardened Jellyfin HTTP API client.
//!
//! Mirrors Go's `internal/jellyfin/client.go`: refuses URL credentials,
//! never follows credential-bearing redirects, disables system HTTP proxies,
//! validates resolved IP addresses against cloud metadata / prohibited ranges
//! and `REQUIRE_TLS_UPSTREAM`, and caps response payloads at 16 MiB.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use jellytrack_core::security::{
    require_tls_upstream, validate_safe_server_url, validate_upstream_target,
};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::redirect::Policy;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{JellyfinError, JellyfinResult};
use crate::item_json::Item;

const PAGE_SIZE: usize = 200;
const MAX_ENUMERATION_ITEMS: usize = 1_000_000;
const MAX_RESPONSE_BYTES: usize = 16 << 20;
const MAX_LOGIN_RESPONSE_BYTES: usize = 64 << 10;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(45);
const AUTH_TIMEOUT: Duration = Duration::from_secs(12);

const SYNC_ITEM_TYPES: &str = "Movie,Series,Season,Episode,Video,MusicVideo,Trailer,Audio,MusicAlbum,Book,AudioBook,Comic,BoxSet";
const SYNC_ITEM_FIELDS: &str = "ProviderIds,Genres,People,Studios,MediaSources,ParentId,RunTimeTicks,DateCreated,SeriesId,SeasonId,AlbumId";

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
    #[serde(rename = "Id", default)]
    pub id: String,
    /// Human-readable server name.
    #[serde(rename = "ServerName", default)]
    pub server_name: String,
    /// Jellyfin server version string.
    #[serde(rename = "Version", default)]
    pub version: String,
}

/// Jellyfin user summary returned by `GET /Users` or `GET /Users/Query`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct User {
    /// Jellyfin user ID.
    #[serde(rename = "Id", default)]
    pub id: String,
    /// Username.
    #[serde(rename = "Name", default)]
    pub name: String,
    /// Last activity timestamp (RFC 3339).
    #[serde(rename = "LastActivityDate", default)]
    pub last_activity_date: String,
    /// Last login timestamp (RFC 3339).
    #[serde(rename = "LastLoginDate", default)]
    pub last_login_date: String,
}

/// Jellyfin virtual library folder returned by `GET /Library/VirtualFolders`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Library {
    /// Jellyfin library item ID (`ItemId`).
    #[serde(rename = "ItemId", default)]
    pub id: String,
    /// Library display name.
    #[serde(rename = "Name", default)]
    pub name: String,
    /// Collection type (e.g. `movies`, `tvshows`, `music`).
    #[serde(rename = "CollectionType", default)]
    pub collection_type: String,
}

/// Playback state snapshot inside a Jellyfin [`Session`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlayState {
    /// Playback position in ticks.
    #[serde(rename = "PositionTicks", default)]
    pub position_ticks: i64,
    /// Whether playback is currently paused.
    #[serde(rename = "IsPaused", default)]
    pub is_paused: bool,
}

/// Active Jellyfin client session returned by `GET /Sessions`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Session {
    /// Jellyfin session ID.
    #[serde(rename = "Id", default)]
    pub id: String,
    /// User ID for this session.
    #[serde(rename = "UserId", default)]
    pub user_id: String,
    /// Username for this session.
    #[serde(rename = "UserName", default)]
    pub user_name: String,
    /// Client application name.
    #[serde(rename = "Client", default)]
    pub client: String,
    /// Device name.
    #[serde(rename = "DeviceName", default)]
    pub device_name: String,
    /// Currently playing media item, if any.
    #[serde(rename = "NowPlayingItem", default)]
    pub now_playing_item: Option<Item>,
    /// Playback position and pause state.
    #[serde(rename = "PlayState", default)]
    pub play_state: PlayState,
    /// Client remote IP endpoint.
    #[serde(rename = "RemoteEndPoint", default)]
    pub remote_end_point: String,
}

/// Authorization policy embedded in an [`AuthenticatedUser`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AuthenticatedUserPolicy {
    /// Whether the user has Jellyfin administrator privileges.
    #[serde(rename = "IsAdministrator", default)]
    pub is_administrator: bool,
    /// Configured Jellyfin authentication provider class name.
    #[serde(rename = "AuthenticationProviderId", default)]
    pub authentication_provider_id: String,
    /// Whether the account is disabled in Jellyfin.
    #[serde(rename = "IsDisabled", default)]
    pub is_disabled: bool,
    /// Whether the user has access to all media libraries.
    #[serde(rename = "EnableAllFolders", default)]
    pub enable_all_folders: bool,
    /// Explicitly enabled library folder IDs when `enable_all_folders` is false.
    #[serde(rename = "EnabledFolders", default)]
    pub enabled_folders: Vec<String>,
}

/// Jellyfin user + policy returned by authentication and `/Users` endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AuthenticatedUser {
    /// Jellyfin user ID.
    #[serde(rename = "Id", default)]
    pub id: String,
    /// Username.
    #[serde(rename = "Name", default)]
    pub name: String,
    /// User access policy.
    #[serde(rename = "Policy", default)]
    pub policy: AuthenticatedUserPolicy,
}

#[derive(Deserialize)]
struct ItemPage {
    #[serde(rename = "Items", default)]
    items: Vec<Item>,
    #[serde(rename = "TotalRecordCount", default)]
    total_record_count: usize,
}

#[derive(Deserialize)]
struct UsersQueryResponse {
    #[serde(rename = "Items", default)]
    items: Vec<User>,
}

#[derive(Deserialize)]
struct AuthenticateResponse {
    #[serde(rename = "User")]
    user: AuthenticatedUser,
}

#[derive(Serialize)]
struct AuthenticateRequest<'a> {
    #[serde(rename = "Username")]
    username: &'a str,
    #[serde(rename = "Pw")]
    password: &'a str,
}

/// DNS resolver wrapper enforcing SSRF and `REQUIRE_TLS_UPSTREAM` checks at dial time.
#[derive(Debug, Clone)]
struct SafeServerResolver {
    plaintext: bool,
}

impl Resolve for SafeServerResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let plaintext = self.plaintext;
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let ips: Vec<IpAddr> = addrs.iter().map(SocketAddr::ip).collect();
            validate_upstream_target(&host, &ips, plaintext, require_tls_upstream())
                .map_err(|err| Box::new(err) as Box<dyn std::error::Error + Send + Sync>)?;
            let iter: Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

/// Bounded HTTP client for interacting with a single Jellyfin server.
#[derive(Debug, Clone)]
pub struct Client {
    base_url: Url,
    api_key: String,
    http: reqwest::Client,
}

impl Client {
    /// Creates a validated Jellyfin API client.
    ///
    /// Rejects empty inputs, embedded credentials, non-HTTP(S) schemes, cloud
    /// metadata hosts, and plaintext `http://` to public literal IP addresses
    /// when `REQUIRE_TLS_UPSTREAM` is active.
    pub fn new(base_url: &str, api_key: &str) -> JellyfinResult<Self> {
        let trimmed_url = base_url.trim().trim_end_matches('/');
        let trimmed_key = api_key.trim();
        if trimmed_url.is_empty() || trimmed_key.is_empty() {
            return Err(JellyfinError::InvalidConfig(
                "Jellyfin URL and API key are required".to_owned(),
            ));
        }
        let parsed = validate_safe_server_url(trimmed_url)?;
        check_literal_ip_policy(&parsed)?;
        let http = build_safe_http_client(parsed.scheme() == "http", CLIENT_TIMEOUT)?;
        Ok(Self {
            base_url: parsed,
            api_key: trimmed_key.to_owned(),
            http,
        })
    }

    /// Returns the normalized base URL (without trailing slash).
    pub fn base_url(&self) -> &str {
        self.base_url.as_str().trim_end_matches('/')
    }

    /// Fetches `GET /System/Info`.
    pub async fn system_info(&self) -> JellyfinResult<SystemInfo> {
        self.get_json("/System/Info", &[]).await
    }

    /// Fetches `GET /Users`, falling back to `GET /Users/Query` if needed.
    pub async fn users(&self) -> JellyfinResult<Vec<User>> {
        if let Ok(users) = self.get_json::<Vec<User>>("/Users", &[]).await {
            return Ok(users);
        }
        let fallback: UsersQueryResponse = self.get_json("/Users/Query", &[]).await?;
        Ok(fallback.items)
    }

    /// Fetches `GET /Library/VirtualFolders`.
    pub async fn libraries(&self) -> JellyfinResult<Vec<Library>> {
        self.get_json("/Library/VirtualFolders", &[]).await
    }

    /// Fetches `GET /Sessions`.
    pub async fn sessions(&self) -> JellyfinResult<Vec<Session>> {
        self.get_json("/Sessions", &[]).await
    }

    /// Fetches all users with their authentication policies (`GET /Users`).
    pub async fn authentication_users(&self) -> JellyfinResult<Vec<AuthenticatedUser>> {
        self.get_json("/Users", &[]).await
    }

    /// Fetches a single user with their authentication policy (`GET /Users/{id}`).
    pub async fn authentication_user(&self, id: &str) -> JellyfinResult<AuthenticatedUser> {
        let mut url = self.base_url.clone();
        {
            let mut segments = url.path_segments_mut().map_err(|()| {
                JellyfinError::InvalidConfig("Jellyfin URL cannot be a base".to_owned())
            })?;
            segments.push("Users");
            segments.push(id);
        }
        self.get_url_json(url, "/Users/{id}").await
    }

    /// Fetches an image or binary resource from Jellyfin (e.g. `/Items/{id}/Images/Primary`),
    /// enforcing the 16 MiB body cap and returning `(bytes, content_type)`.
    pub async fn fetch_image(&self, path: &str) -> JellyfinResult<(Vec<u8>, Option<String>)> {
        let full_url = build_endpoint_url(&self.base_url, path, &[])?;
        check_literal_ip_policy(&full_url)?;
        let resp = self
            .http
            .get(full_url)
            .header("X-MediaBrowser-Token", &self.api_key)
            .header(AUTHORIZATION, mediabrowser_token_header(&self.api_key))
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            return Err(JellyfinError::HttpStatus {
                status: status.as_u16(),
                path: path.to_owned(),
            });
        }
        let content_type = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = read_bounded_body(resp, MAX_RESPONSE_BYTES).await?;
        Ok((bytes, content_type))
    }

    /// Enumerates all catalog items, optionally filtered by `MinDateCreated`.
    pub async fn items_since(&self, since: Option<&str>) -> JellyfinResult<Vec<Item>> {
        self.items_since_in_library(since, None).await
    }

    /// Enumerates catalog items, optionally scoped to `parent` library and `since` timestamp.
    pub async fn items_since_in_library(
        &self,
        since: Option<&str>,
        parent: Option<&str>,
    ) -> JellyfinResult<Vec<Item>> {
        let mut collected = Vec::new();
        let mut start: usize = 0;

        while start < MAX_ENUMERATION_ITEMS {
            let start_str = start.to_string();
            let limit_str = PAGE_SIZE.to_string();
            let mut query: Vec<(&str, &str)> = vec![
                ("IncludeItemTypes", SYNC_ITEM_TYPES),
                ("Recursive", "true"),
                ("Fields", SYNC_ITEM_FIELDS),
                ("StartIndex", &start_str),
                ("Limit", &limit_str),
            ];
            if let Some(parent_id) = parent.filter(|p| !p.is_empty()) {
                query.push(("ParentId", parent_id));
            }
            if let Some(min_date) = since.filter(|s| !s.is_empty()) {
                query.push(("MinDateCreated", min_date));
                query.push(("SortBy", "DateCreated"));
                query.push(("SortOrder", "Descending"));
            }

            let page: ItemPage = self.get_json("/Items", &query).await?;
            let count = page.items.len();
            collected.extend(page.items);
            start = start.saturating_add(count);

            if page.total_record_count > start && count == 0 {
                return Err(JellyfinError::Pagination(
                    "Jellyfin returned an incomplete media page".to_owned(),
                ));
            }
            if (page.total_record_count > 0 && start >= page.total_record_count)
                || (page.total_record_count == 0 && count < PAGE_SIZE)
            {
                return Ok(collected);
            }
        }

        Err(JellyfinError::Pagination(
            "Jellyfin catalogue exceeds the synchronization enumeration limit".to_owned(),
        ))
    }

    /// Enumerates items belonging to a single library for library-repair flows.
    pub async fn library_items(&self, library_id: &str) -> JellyfinResult<Vec<Item>> {
        let mut collected = Vec::new();
        let mut start: usize = 0;

        while start < MAX_ENUMERATION_ITEMS {
            let start_str = start.to_string();
            let limit_str = PAGE_SIZE.to_string();
            let query = [
                ("ParentId", library_id),
                ("Recursive", "true"),
                ("Fields", "MediaSources,ProviderIds"),
                ("StartIndex", start_str.as_str()),
                ("Limit", limit_str.as_str()),
            ];

            let page: ItemPage = self.get_json("/Items", &query).await?;
            let count = page.items.len();
            collected.extend(page.items.into_iter().filter(|item| !item.id.is_empty()));
            start = start.saturating_add(count);

            if page.total_record_count > start && count == 0 {
                return Err(JellyfinError::Pagination(
                    "Jellyfin returned an incomplete library page".to_owned(),
                ));
            }
            if (page.total_record_count > 0 && start >= page.total_record_count)
                || (page.total_record_count == 0 && count < PAGE_SIZE)
            {
                return Ok(collected);
            }
        }

        Err(JellyfinError::Pagination(
            "Jellyfin library exceeds the repair enumeration limit".to_owned(),
        ))
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> JellyfinResult<T> {
        let url = build_endpoint_url(&self.base_url, path, query)?;
        self.get_url_json(url, path).await
    }

    async fn get_url_json<T: DeserializeOwned>(&self, url: Url, path: &str) -> JellyfinResult<T> {
        check_literal_ip_policy(&url)?;
        let resp = self
            .http
            .get(url)
            .header(ACCEPT, "application/json")
            .header("X-MediaBrowser-Token", &self.api_key)
            .header(AUTHORIZATION, mediabrowser_token_header(&self.api_key))
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            return Err(JellyfinError::HttpStatus {
                status: status.as_u16(),
                path: path.to_owned(),
            });
        }

        let bytes = read_bounded_body(resp, MAX_RESPONSE_BYTES).await?;
        serde_json::from_slice(&bytes).map_err(|source| JellyfinError::InvalidJson {
            path: path.to_owned(),
            source,
        })
    }
}

/// Authenticates a user against a Jellyfin server via `POST /Users/AuthenticateByName`.
///
/// Used by `jellytrack-auth` for Jellyfin credential login.
pub async fn authenticate(
    base_url: &str,
    username: &str,
    password: &str,
) -> JellyfinResult<AuthenticatedUser> {
    let trimmed_url = base_url.trim().trim_end_matches('/');
    if trimmed_url.is_empty() || username.is_empty() || password.is_empty() {
        return Err(JellyfinError::InvalidConfig(
            "Jellyfin URL, username, and password are required".to_owned(),
        ));
    }
    let parsed_base = validate_safe_server_url(trimmed_url)?;
    check_literal_ip_policy(&parsed_base)?;
    let endpoint = build_endpoint_url(&parsed_base, "/Users/AuthenticateByName", &[])?;
    let http = build_safe_http_client(parsed_base.scheme() == "http", AUTH_TIMEOUT)?;

    let version = env!("CARGO_PKG_VERSION");
    let auth_header = format!(
        r#"MediaBrowser Client="JellyTrack", Device="Server", DeviceId="JellyTrack-1", Version="{version}""#
    );

    let resp = http
        .post(endpoint)
        .header(ACCEPT, "application/json")
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, auth_header)
        .json(&AuthenticateRequest { username, password })
        .send()
        .await?;

    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(JellyfinError::InvalidCredentials);
    }
    if !status.is_success() {
        return Err(JellyfinError::HttpStatus {
            status: status.as_u16(),
            path: "/Users/AuthenticateByName".to_owned(),
        });
    }

    let bytes = read_bounded_body(resp, MAX_LOGIN_RESPONSE_BYTES).await?;
    let decoded: AuthenticateResponse =
        serde_json::from_slice(&bytes).map_err(|source| JellyfinError::InvalidJson {
            path: "/Users/AuthenticateByName".to_owned(),
            source,
        })?;

    if decoded.user.id.is_empty() || decoded.user.name.is_empty() {
        return Err(JellyfinError::Sync(
            "Jellyfin login response has no user".to_owned(),
        ));
    }
    Ok(decoded.user)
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

/// Maps video pixel dimensions to a resolution label matching Go's `resolutionLabel`.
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

fn build_safe_http_client(plaintext: bool, timeout: Duration) -> JellyfinResult<reqwest::Client> {
    let resolver = Arc::new(SafeServerResolver { plaintext });
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .no_proxy()
        .redirect(Policy::none())
        .dns_resolver(resolver)
        .build()?;
    Ok(client)
}

fn check_literal_ip_policy(url: &Url) -> JellyfinResult<()> {
    let Some(host) = url.host_str() else {
        return Err(JellyfinError::InvalidConfig(
            "Jellyfin URL missing hostname".to_owned(),
        ));
    };
    let clean = host
        .strip_prefix('[')
        .unwrap_or(host)
        .strip_suffix(']')
        .unwrap_or(host);
    if let Ok(ip) = clean.parse::<IpAddr>() {
        validate_upstream_target(clean, &[ip], url.scheme() == "http", require_tls_upstream())?;
    }
    Ok(())
}

fn build_endpoint_url(base: &Url, path: &str, query: &[(&str, &str)]) -> JellyfinResult<Url> {
    let joined = format!(
        "{}/{}",
        base.as_str().trim_end_matches('/'),
        path.trim_start_matches('/')
    );
    let mut url = Url::parse(&joined).map_err(|err| {
        JellyfinError::InvalidConfig(format!("invalid Jellyfin endpoint URL: {err}"))
    })?;
    if !query.is_empty() {
        let mut pairs = url.query_pairs_mut();
        for &(k, v) in query {
            pairs.append_pair(k, v);
        }
    }
    Ok(url)
}

fn mediabrowser_token_header(api_key: &str) -> String {
    let clean = api_key.replace('"', "");
    format!(r#"MediaBrowser Token="{clean}""#)
}

async fn read_bounded_body(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> JellyfinResult<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(JellyfinError::ResponseTooLarge { max_bytes });
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_rejects_credentials_and_metadata_urls() {
        assert!(Client::new("https://user:password@example.test", "key").is_err());
        assert!(Client::new("http://169.254.169.254:8096", "key").is_err());
        assert!(Client::new("ftp://example.test", "key").is_err());
        assert!(Client::new("", "key").is_err());
        assert!(Client::new("http://127.0.0.1:8096", "").is_err());
        assert!(Client::new("http://127.0.0.1:8096", "key").is_ok());
    }

    #[test]
    fn resolution_label_recognizes_1440p_and_cropped_video() {
        let cases = [
            (2560, 1440, Some("1440p")),
            (3840, 1600, Some("4K")),
            (1920, 800, Some("1080p")),
            (1280, 536, Some("720p")),
            (720, 480, Some("480p")),
            (640, 360, Some("SD")),
            (0, 0, None),
        ];
        for (w, h, want) in cases {
            assert_eq!(resolution_label(w, h), want, "{w}x{h}");
        }
    }
}
