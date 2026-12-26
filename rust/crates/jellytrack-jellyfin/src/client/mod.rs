//! Bounded, SSRF-hardened Jellyfin HTTP API client.
//!
//! Mirrors Go's `internal/jellyfin/client.go`: refuses URL credentials,
//! never follows credential-bearing redirects, disables system HTTP proxies,
//! validates resolved IP addresses against cloud metadata / prohibited ranges
//! and `REQUIRE_TLS_UPSTREAM`, and caps response payloads at 16 MiB.

mod auth;
mod types;

use std::time::Duration;

use jellytrack_core::security::validate_safe_server_url;
use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde::de::DeserializeOwned;
use url::Url;

use crate::error::{JellyfinError, JellyfinResult};
use crate::http::{read_bounded_body, upstream_client};
use crate::item_json::Item;

pub use auth::authenticate;
pub use types::{
    AuthenticatedUser, AuthenticatedUserPolicy, LDAP_AUTHENTICATION_PROVIDER,
    LOCAL_AUTHENTICATION_PROVIDER, Library, PlayState, Session, SystemInfo, User, item_resolution,
    resolution_label,
};

use types::{ItemPage, UsersQueryResponse};

const PAGE_SIZE: usize = 200;
const MAX_ENUMERATION_ITEMS: usize = 1_000_000;
const MAX_RESPONSE_BYTES: usize = 16 << 20;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(45);

const SYNC_ITEM_TYPES: &str = "Movie,Series,Season,Episode,Video,MusicVideo,Trailer,Audio,MusicAlbum,Book,AudioBook,Comic,BoxSet";
const SYNC_ITEM_FIELDS: &str = "ProviderIds,Genres,People,Studios,MediaSources,ParentId,RunTimeTicks,DateCreated,SeriesId,SeasonId,AlbumId";

/// Bounded HTTP client for interacting with a single Jellyfin server.
#[derive(Clone)]
pub struct Client {
    base_url: Url,
    api_key: String,
    http: reqwest::Client,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("base_url", &self.base_url.as_str())
            .finish_non_exhaustive()
    }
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
        let http = upstream_client(&parsed)?;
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
        let resp = self
            .http
            .get(url)
            .timeout(CLIENT_TIMEOUT)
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

pub(super) fn build_endpoint_url(
    base: &Url,
    path: &str,
    query: &[(&str, &str)],
) -> JellyfinResult<Url> {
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
