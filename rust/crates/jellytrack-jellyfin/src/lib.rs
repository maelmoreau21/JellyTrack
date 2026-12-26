//! Jellyfin HTTP API client, server identity resolution,
//! catalog synchronization, and multi-provider registry adapter.

pub mod catalog_reconcile;
pub mod client;
pub mod error;
pub mod http;
pub mod identity;
pub mod item_json;
pub mod provider;
pub mod sync;

pub use catalog_reconcile::{ProviderIndex, provider_keys};
pub use client::{
    AuthenticatedUser, AuthenticatedUserPolicy, Client, LDAP_AUTHENTICATION_PROVIDER,
    LOCAL_AUTHENTICATION_PROVIDER, Library, PlayState, Session, SystemInfo, User, authenticate,
    item_resolution, resolution_label,
};
pub use error::{JellyfinError, JellyfinResult};
pub use identity::is_legacy_server_alias;
pub use item_json::{Item, MediaSource, MediaStream};
pub use provider::{JellyfinProvider, ProviderRegistry};
pub use sync::{SyncResult, SyncTarget, sync_all_servers, sync_one};
