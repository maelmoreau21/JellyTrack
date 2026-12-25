//! Jellyfin HTTP API client, media SQL helpers, server identity resolution,
//! and catalog synchronization.

pub mod catalog_reconcile;
pub mod client;
pub mod error;
pub mod identity;
pub mod item_json;
pub mod media;
pub mod sync;

pub use catalog_reconcile::{ProviderIndex, provider_keys};
pub use client::{
    AuthenticatedUser, AuthenticatedUserPolicy, Client, LDAP_AUTHENTICATION_PROVIDER,
    LOCAL_AUTHENTICATION_PROVIDER, Library, PlayState, Session, SystemInfo, User, authenticate,
    item_resolution, resolution_label,
};
pub use error::{JellyfinError, JellyfinResult};
pub use identity::{is_legacy_server_alias, same_jellyfin_server_id};
pub use item_json::{Item, MediaSource, MediaStream};
pub use media::{
    MediaDetailResult, MediaListResult, excluded_libraries_clause, library_name_sql,
    parent_match_sql,
};
pub use sync::{SyncResult, SyncTarget, sync_all_servers, sync_one};
