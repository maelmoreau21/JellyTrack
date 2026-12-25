//! Jellyfin C# plugin event ingestion, API key lifecycle & caching, rate limiting,
//! multi-server legacy identity resolution, playback tracking, Discord notifications,
//! and global/telemetry settings.

pub mod audit;
pub mod catalogue;
pub mod error;
pub mod events;
pub mod key_cache;
pub mod keys;
pub mod legacy_server_identity;
pub mod limiter;
pub mod notifications;
pub mod payload;
pub mod playback;
pub mod settings;

pub use error::{PluginError, PluginResult};
pub use events::{
    ALLOWED_EVENTS, CANONICAL_DOWNLOAD_EVENT, CURRENT_SCHEMA_VERSION, DOWNLOAD_EVENT_ALIASES,
    MAX_EVENT_BYTES, MIN_SCHEMA_VERSION, PluginHandler, PluginHandlerConfig, PluginRequest,
    PluginResponse, normalize_event_name,
};
pub use key_cache::KeyCache;
pub use keys::{
    KEY_HASH_LENGTH, KEY_PEPPER_CONTEXT, KeySnapshot, ScopedToken, VerifiedKey,
    generate_plugin_key, hash_plugin_key, parse_scoped_token, read_key_snapshot, scoped_key,
    verify_hash, verify_key, verify_scoped,
};
pub use limiter::RateLimiter;
pub use notifications::{NotificationDispatcher, NotificationTransport, WebhookDelivery};
pub use settings::{
    GlobalSettingsUpdate, default_global_settings, get_global_settings, normalize_telemetry,
    revoke_global_plugin_key, rotate_global_plugin_key, rotate_global_plugin_key_with_pepper,
    update_global_settings,
};
