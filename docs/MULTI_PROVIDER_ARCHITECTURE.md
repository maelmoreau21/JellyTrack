# Multi-provider architecture (Jellyfin, then Emby and Plex)

JellyTrack only supports **Jellyfin** today. The Rust workspace is prepared so that
Emby and Plex can be added as new crates. Nothing here is implemented for them yet:
an event, a login or a server setting naming `emby` or `plex` is refused, never
recorded as Jellyfin.

## What is in place

| Piece | Where |
| --- | --- |
| `ProviderKind` (`jellyfin`, `emby`, `plex`), `ProviderCapabilities`, neutral DTOs, `ProviderError` | `rust/crates/jellytrack-core/src/provider.rs` |
| `MediaServerProvider` trait (dyn-compatible, boxed futures) | same file |
| `JellyfinProvider` and `ProviderRegistry::open(kind, credentials)` | `rust/crates/jellytrack-jellyfin/src/provider.rs` |
| `"Server"."provider"` column, `'jellyfin'` by default | migration `011_server_provider.sql`, SQLite and PostgreSQL |
| Shared HTTP client for any configured server: TLS 1.3, no redirect, addresses checked when connecting | `rust/crates/jellytrack-jellyfin/src/http.rs` |
| Identifier spelling rules (compact or dashed UUID, opaque otherwise) | `rust/crates/jellytrack-core/src/identity.rs` |

The trait covers `system_info`, `users`, `libraries`, `sessions`,
`items_since(since, library_id)`, `authenticate(username, password)` and
`user_access(user_id)`.

Two rules matter when implementing it:

- `ProviderUser.is_admin` and `is_disabled` are `Option<bool>`. `None` means the
  server did not say; never treat it as "not disabled".
- `user_access` decides which libraries a person may see. An error must deny access.

### Already going through the registry

- connection tests of a server (`jellytrack-web/src/multiserver.rs`);
- library permissions (`jellytrack-web/src/library_access.rs`);
- the personal server page (`jellytrack-web/src/routes/users/personal.rs`).

Login skips a server whose provider is not implemented and tries the next one.
Catalogue sync only loads servers whose provider is `jellyfin`.

## What is still specific to Jellyfin

These places call the Jellyfin client or API directly and must be adapted for a
second provider:

| Area | Where |
| --- | --- |
| Password login, SSO account matching, revocation of disabled accounts | `jellytrack-auth`: `login_policy/`, `session.rs` |
| Catalogue sync and file-replacement matching | `jellytrack-jellyfin`: `sync/`, `catalog_reconcile/` |
| Live sessions, library repair, deleted-user sync | `jellytrack-web`: `multiserver.rs`, `admin/repair/planner.rs`, `admin/users_admin.rs` |
| Posters, live metadata, stop/message commands, stale movie deletion, poster rotation | `jellytrack-web`: `media_streams/`, `admin/cleanup/stale_movies.rs`, `admin/maintenance/poster_rotator.rs` |
| Column names `jellyfinServerId`, `jellyfinUserId`, `jellyfinMediaId`, `jellyfinApiKey` | database schema |

Keep the column names: they hold the remote identifier of whichever server owns the
row, every table is already keyed by `"serverId"`, and renaming them would break
existing databases, backups and the Go application.

`jellytrack-stats` and `jellytrack-backup` do not depend on any provider crate.

## Collecting events

| Provider | Likely source | Notes |
| --- | --- | --- |
| Jellyfin | JellyTrack plugin (`POST /api/plugin/events`), legacy webhook | In production |
| Emby | Webhooks or a plugin | API close to Jellyfin; check each endpoint against a real server |
| Plex | Webhooks (`multipart/form-data`) and polling of `/status/sessions` | Webhooks require Plex Pass; sign-in goes through plex.tv, not a local password |

Whatever the source, an adapter ends up writing the same tables (`PlaybackHistory`,
`ActiveStream`, `TelemetryEvent`) and sets `sourceEventId` so retries are ignored.

## Adding a provider

1. Create `rust/crates/jellytrack-emby` or `jellytrack-plex`, depending on
   `jellytrack-core` and `jellytrack-db`.
2. Move `http.rs` out of `jellytrack-jellyfin` into a crate both providers can use.
3. Implement `MediaServerProvider`, then test it against a mock HTTP server as in
   `jellytrack-jellyfin/src/provider.rs`.
4. Move `ProviderRegistry` above the provider crates and register the new kind.
   Correct `ProviderKind::capabilities` to what the adapter really does.
5. Replace the direct Jellyfin calls listed above, one area at a time.
6. Accept the new value in the server settings API
   (`jellytrack-web/src/routes/settings_servers/`) and in event ingestion
   (`ensure_supported_provider` in `jellytrack-plugin`).
7. Run the tests on SQLite and on PostgreSQL.
