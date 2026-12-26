//! Multi-provider adapter wrapping [`Client`] behind [`MediaServerProvider`]
//! and a [`ProviderRegistry`] that prepares JellyTrack for future `Emby` and
//! `Plex` implementations.

use std::sync::Arc;

use jellytrack_core::provider::{
    MediaServerProvider, ProviderCredentials, ProviderError, ProviderFuture, ProviderItem,
    ProviderKind, ProviderLibrary, ProviderServerInfo, ProviderSession, ProviderUser,
    ProviderUserAccess,
};

use crate::client::{
    AuthenticatedUser, Client, Library, Session, SystemInfo, User, authenticate, item_resolution,
};
use crate::error::JellyfinError;
use crate::item_json::Item;

/// Supported media server providers currently enabled in this build.
const SUPPORTED_PROVIDERS: &[ProviderKind] = &[ProviderKind::Jellyfin];

/// Jellyfin implementation of [`MediaServerProvider`].
#[derive(Debug, Clone)]
pub struct JellyfinProvider {
    client: Client,
}

impl JellyfinProvider {
    /// Creates a new [`JellyfinProvider`] using the given base URL and API key.
    pub fn new(base_url: &str, api_key: &str) -> Result<Self, ProviderError> {
        let client = Client::new(base_url, api_key).map_err(map_jellyfin_error)?;
        Ok(Self { client })
    }

    /// Returns a reference to the underlying Jellyfin [`Client`].
    pub const fn client(&self) -> &Client {
        &self.client
    }
}

impl MediaServerProvider for JellyfinProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Jellyfin
    }

    fn system_info(&self) -> ProviderFuture<'_, ProviderServerInfo> {
        Box::pin(async move {
            let info = self
                .client
                .system_info()
                .await
                .map_err(map_jellyfin_error)?;
            Ok(map_system_info(info))
        })
    }

    fn users(&self) -> ProviderFuture<'_, Vec<ProviderUser>> {
        Box::pin(async move {
            let users = self.client.users().await.map_err(map_jellyfin_error)?;
            Ok(users.into_iter().map(map_user).collect())
        })
    }

    fn libraries(&self) -> ProviderFuture<'_, Vec<ProviderLibrary>> {
        Box::pin(async move {
            let libs = self.client.libraries().await.map_err(map_jellyfin_error)?;
            Ok(libs.into_iter().map(map_library).collect())
        })
    }

    fn sessions(&self) -> ProviderFuture<'_, Vec<ProviderSession>> {
        Box::pin(async move {
            let sessions = self.client.sessions().await.map_err(map_jellyfin_error)?;
            Ok(sessions.into_iter().map(map_session).collect())
        })
    }

    fn items_since<'a>(
        &'a self,
        since: Option<&'a str>,
        library_id: Option<&'a str>,
    ) -> ProviderFuture<'a, Vec<ProviderItem>> {
        Box::pin(async move {
            let items = self
                .client
                .items_since_in_library(since, library_id)
                .await
                .map_err(map_jellyfin_error)?;
            Ok(items.into_iter().map(map_item).collect())
        })
    }

    fn authenticate<'a>(
        &'a self,
        username: &'a str,
        password: &'a str,
    ) -> ProviderFuture<'a, ProviderUser> {
        Box::pin(async move {
            let user = authenticate(self.client.base_url(), username, password)
                .await
                .map_err(map_jellyfin_error)?;
            Ok(ProviderUser {
                id: user.id,
                username: user.name,
                last_active: None,
                is_admin: Some(user.policy.is_administrator),
                is_disabled: Some(user.policy.is_disabled),
            })
        })
    }

    fn user_access<'a>(&'a self, user_id: &'a str) -> ProviderFuture<'a, ProviderUserAccess> {
        Box::pin(async move {
            let user = self
                .client
                .authentication_user(user_id)
                .await
                .map_err(map_jellyfin_error)?;
            Ok(map_user_access(user))
        })
    }
}

/// Central factory resolving a [`ProviderKind`] into a boxed [`MediaServerProvider`].
///
/// Only [`ProviderKind::Jellyfin`] is currently enabled; [`ProviderKind::Emby`]
/// and [`ProviderKind::Plex`] cleanly return [`ProviderError::UnsupportedProvider`].
#[derive(Debug, Default, Clone, Copy)]
pub struct ProviderRegistry;

impl ProviderRegistry {
    /// Returns the list of provider families implemented in this build.
    pub const fn supported_providers() -> &'static [ProviderKind] {
        SUPPORTED_PROVIDERS
    }

    /// Reports whether `kind` has an active adapter implementation.
    pub const fn supports(kind: ProviderKind) -> bool {
        matches!(kind, ProviderKind::Jellyfin)
    }

    /// Instantiates a provider adapter for `kind` using `credentials`.
    pub fn open(
        kind: ProviderKind,
        credentials: &ProviderCredentials,
    ) -> Result<Arc<dyn MediaServerProvider>, ProviderError> {
        match kind {
            ProviderKind::Jellyfin => {
                let provider = JellyfinProvider::new(&credentials.base_url, &credentials.api_key)?;
                Ok(Arc::new(provider))
            }
            ProviderKind::Emby | ProviderKind::Plex => {
                Err(ProviderError::UnsupportedProvider(kind))
            }
        }
    }
}

fn map_jellyfin_error(err: JellyfinError) -> ProviderError {
    match err {
        JellyfinError::InvalidConfig(msg) => ProviderError::InvalidConfig(msg),
        JellyfinError::Security(sec) => ProviderError::InvalidConfig(sec.to_string()),
        JellyfinError::InvalidCredentials => ProviderError::InvalidCredentials,
        other => ProviderError::Unavailable(other.to_string()),
    }
}

fn map_system_info(info: SystemInfo) -> ProviderServerInfo {
    ProviderServerInfo {
        id: info.id,
        name: info.server_name,
        version: info.version,
        provider: ProviderKind::Jellyfin,
    }
}

fn map_user(user: User) -> ProviderUser {
    let last_active = if !user.last_activity_date.is_empty() {
        Some(user.last_activity_date)
    } else if !user.last_login_date.is_empty() {
        Some(user.last_login_date)
    } else {
        None
    };
    ProviderUser {
        id: user.id,
        username: user.name,
        last_active,
        is_admin: user.policy.as_ref().map(|policy| policy.is_administrator),
        is_disabled: user.policy.as_ref().map(|policy| policy.is_disabled),
    }
}

fn map_user_access(user: AuthenticatedUser) -> ProviderUserAccess {
    ProviderUserAccess {
        user_id: user.id,
        disabled: user.policy.is_disabled,
        administrator: user.policy.is_administrator,
        all_libraries: user.policy.enable_all_folders,
        library_ids: user.policy.enabled_folders,
    }
}

fn map_library(lib: Library) -> ProviderLibrary {
    ProviderLibrary {
        id: lib.id,
        name: lib.name,
        collection_type: lib.collection_type,
    }
}

fn map_session(session: Session) -> ProviderSession {
    let (now_playing_id, now_playing_title) = match session.now_playing_item {
        Some(item) => (
            (!item.id.is_empty()).then_some(item.id),
            (!item.name.is_empty()).then_some(item.name),
        ),
        None => (None, None),
    };
    ProviderSession {
        id: session.id,
        user_id: session.user_id,
        username: session.user_name,
        client: session.client,
        device_name: session.device_name,
        remote_endpoint: session.remote_end_point,
        position_ticks: session.play_state.position_ticks,
        is_paused: session.play_state.is_paused,
        now_playing_id,
        now_playing_title,
    }
}

fn map_item(item: Item) -> ProviderItem {
    let resolution = item_resolution(&item).map(str::to_owned);
    let size_bytes = item
        .media_sources
        .iter()
        .rev()
        .find(|source| source.size > 0)
        .map(|source| source.size);
    let parent_id = [
        item.album_id.as_str(),
        item.season_id.as_str(),
        item.series_id.as_str(),
        item.parent_id.as_str(),
    ]
    .into_iter()
    .find(|candidate| !candidate.trim().is_empty())
    .map(str::to_owned);
    let runtime_ms = (item.runtime_ticks > 0).then_some(item.runtime_ticks / 10_000);
    let artist = (!item.album_artist.is_empty()).then_some(item.album_artist);
    let date_added = (!item.date_created.is_empty()).then_some(item.date_created);

    ProviderItem {
        id: item.id,
        title: item.name,
        item_type: item.item_type,
        parent_id,
        runtime_ms,
        size_bytes,
        resolution,
        genres: item.genres,
        directors: item.directors,
        actors: item.actors,
        studios: item.studios,
        artist,
        date_added,
        provider_ids: item.provider_ids,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use axum::extract::Query;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::json;
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn registry_rejects_unimplemented_emby_and_plex_cleanly() {
        let creds = ProviderCredentials {
            base_url: "http://127.0.0.1:8096".to_owned(),
            api_key: "test-key".to_owned(),
        };

        assert!(ProviderRegistry::supports(ProviderKind::Jellyfin));
        assert!(!ProviderRegistry::supports(ProviderKind::Emby));
        assert!(!ProviderRegistry::supports(ProviderKind::Plex));
        assert_eq!(
            ProviderRegistry::supported_providers(),
            &[ProviderKind::Jellyfin]
        );

        let jf = ProviderRegistry::open(ProviderKind::Jellyfin, &creds).unwrap();
        assert_eq!(jf.kind(), ProviderKind::Jellyfin);
        assert!(jf.capabilities().supports_plugin);

        assert_eq!(
            ProviderRegistry::open(ProviderKind::Emby, &creds).err(),
            Some(ProviderError::UnsupportedProvider(ProviderKind::Emby))
        );
        assert_eq!(
            ProviderRegistry::open(ProviderKind::Plex, &creds).err(),
            Some(ProviderError::UnsupportedProvider(ProviderKind::Plex))
        );
    }

    #[tokio::test]
    async fn jellyfin_provider_implements_trait_over_http() {
        let app = Router::new()
            .route(
                "/System/Info",
                get(|| async {
                    Json(json!({
                        "Id": "srv-1",
                        "ServerName": "Home Jellyfin",
                        "Version": "10.10.0"
                    }))
                }),
            )
            .route(
                "/Users",
                get(|| async {
                    Json(json!([{
                        "Id": "u-1",
                        "Name": "Alice",
                        "LastActivityDate": "2026-01-02T03:04:05Z"
                    }]))
                }),
            )
            .route(
                "/Library/VirtualFolders",
                get(|| async {
                    Json(json!([{
                        "ItemId": "lib-1",
                        "Name": "Movies",
                        "CollectionType": "movies"
                    }]))
                }),
            )
            .route(
                "/Sessions",
                get(|| async {
                    Json(json!([{
                        "Id": "s-1",
                        "UserId": "u-1",
                        "UserName": "Alice",
                        "Client": "Jellyfin Web",
                        "DeviceName": "Firefox",
                        "RemoteEndPoint": "127.0.0.1",
                        "PlayState": { "PositionTicks": 50000, "IsPaused": false },
                        "NowPlayingItem": { "Id": "m-1", "Name": "Dune", "Type": "Movie" }
                    }]))
                }),
            )
            .route(
                "/Items",
                get(|| async {
                    Json(json!({
                        "TotalRecordCount": 1,
                        "Items": [{
                            "Id": "m-1",
                            "Name": "Dune",
                            "Type": "Movie",
                            "RunTimeTicks": 93_000_000_000_i64,
                            "Genres": ["Sci-Fi"],
                            "MediaSources": [{
                                "Size": 4096,
                                "MediaStreams": [{ "Type": "Video", "Width": 3840, "Height": 2160 }]
                            }],
                            "ProviderIds": { "Tmdb": "438631" }
                        }]
                    }))
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let creds = ProviderCredentials {
            base_url: format!("http://{addr}"),
            api_key: "secret-key".to_owned(),
        };
        let provider = ProviderRegistry::open(ProviderKind::Jellyfin, &creds).unwrap();

        let info = provider.system_info().await.unwrap();
        assert_eq!(info.id, "srv-1");
        assert_eq!(info.name, "Home Jellyfin");
        assert_eq!(info.provider, ProviderKind::Jellyfin);

        let users = provider.users().await.unwrap();
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].username, "Alice");

        let libs = provider.libraries().await.unwrap();
        assert_eq!(libs.len(), 1);
        assert_eq!(libs[0].collection_type, "movies");

        let sessions = provider.sessions().await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].now_playing_title.as_deref(), Some("Dune"));

        let items = provider.items_since(None, None).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].resolution.as_deref(), Some("4K"));
        assert_eq!(items[0].size_bytes, Some(4096));

        server.abort();
    }

    /// Serves `app` on a loopback port and opens it as a Jellyfin provider.
    async fn open_mock(app: Router) -> Arc<dyn MediaServerProvider> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let creds = ProviderCredentials {
            base_url: format!("http://{addr}"),
            api_key: "secret-key".to_owned(),
        };
        ProviderRegistry::open(ProviderKind::Jellyfin, &creds).unwrap()
    }

    #[tokio::test]
    async fn accounts_report_their_real_state_or_nothing() {
        let blocked = json!({
            "Id": "u-1",
            "Name": "Alice",
            "Policy": {
                "IsAdministrator": true,
                "IsDisabled": true,
                "EnableAllFolders": false,
                "EnabledFolders": ["lib-1"]
            }
        });
        let listed = json!([blocked, { "Id": "u-2", "Name": "Bob" }]);
        let login = json!({ "User": blocked });
        let provider = open_mock(
            Router::new()
                .route("/Users", get(move || async { Json(listed) }))
                .route("/Users/u-1", get(move || async { Json(blocked) }))
                .route(
                    "/Users/AuthenticateByName",
                    post(move || async { Json(login) }),
                ),
        )
        .await;

        let users = provider.users().await.unwrap();
        assert_eq!(
            (users[0].is_admin, users[0].is_disabled),
            (Some(true), Some(true))
        );
        assert_eq!((users[1].is_admin, users[1].is_disabled), (None, None));

        let account = provider.authenticate("Alice", "pw").await.unwrap();
        assert_eq!(account.id, "u-1");
        assert_eq!(account.is_disabled, Some(true));

        assert_eq!(
            provider.user_access("u-1").await.unwrap(),
            ProviderUserAccess {
                user_id: "u-1".to_owned(),
                disabled: true,
                administrator: true,
                all_libraries: false,
                library_ids: vec!["lib-1".to_owned()],
            }
        );
    }

    #[tokio::test]
    async fn items_can_be_limited_to_one_library() {
        let provider = open_mock(Router::new().route(
            "/Items",
            get(|Query(params): Query<HashMap<String, String>>| async move {
                let library = params.get("ParentId").cloned().unwrap_or_default();
                Json(json!({ "Items": [{ "Id": format!("from-{library}"), "Type": "Movie" }] }))
            }),
        ))
        .await;
        let items = provider.items_since(None, Some("lib-1")).await.unwrap();
        assert_eq!(items[0].id, "from-lib-1");
    }
}
