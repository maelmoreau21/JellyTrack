# JellyTrack Rust Workspace Architecture

This document defines the modular crate layout, dependency boundaries, Go-to-Rust migration mapping, and compatibility guarantees for the JellyTrack Rust rewrite (`rust/`).

## 1. Crate Dependency DAG

Dependencies flow strictly downward. Circular dependencies between crates are forbidden.

```text
cli ──> web ──> auth, plugin, stats, backup, jellyfin
auth ──> jellyfin
plugin ──> jellyfin
auth, plugin, stats, backup, jellyfin ──> db ──> core
```

### Layering Rules

1. **`jellytrack-core`**: no dependency on another workspace crate. Configuration, logging, crypto primitives, URL and address policy, client IP resolution, GeoIP, TLS policy (`pqtls`), identifier spelling (`identity`) and the provider contract (`provider`).
2. **`jellytrack-db`**: depends on `core` only. SQLite and PostgreSQL pools, embedded migrations, `?` placeholder binding, shared SQL fragments (`media`), audit entries, timestamp helpers, PostgreSQL import and test databases.
3. **Domain crates**:
   - `jellytrack-jellyfin`: the only crate that knows the Jellyfin API. Client, guarded HTTP client (`http`), catalogue sync, `JellyfinProvider` and `ProviderRegistry`. It never depends on another domain crate. See the [multi-provider guide](../docs/MULTI_PROVIDER_ARCHITECTURE.md).
   - `jellytrack-auth`: sessions, login policy, OIDC, and the Axum middleware.
   - `jellytrack-plugin`: plugin event ingestion, keys, rate limiting, notifications.
   - `jellytrack-stats` and `jellytrack-backup`: no dependency on any provider.
4. **`jellytrack-web`**: Axum router (`routes/{media_streams,analytics_history,users,settings_servers,admin}`), caches, compression, embedded interface.
5. **`jellytrack-cli`**: the `jellytrack` binary. Subcommands, the HTTP/HTTPS accept loop (`server.rs`), TLS files, scheduler.

### Conventions worth knowing

- **Requests**: `server.rs` inserts a `PeerInfo` extension on every request. `Principal.client_ip` derives from it. Never guess an address: a missing peer stays empty.
- **Admin mutations** run in their own task (`protect_admin`), so they finish and are audited even if the browser disconnects; the dashboard and library caches are cleared afterwards.
- **Requests to a media server** always go through `jellytrack_jellyfin::http::upstream_client`, with a per-request timeout.
- **Dynamic SQL** is wrapped in `sqlx::AssertSqlSafe`. Only trusted fragments and `?` marks may be formatted into it; values are always bound.
- **Timestamps**: SQLite stores RFC 3339 text and filters compare it as text, so never rely on `CURRENT_TIMESTAMP` for a column used in a date filter. PostgreSQL needs a `DateTime<Utc>`, not a string. Use `jellytrack_db::api_time` before returning one in JSON.
- **CPU-heavy work** (scrypt, bcrypt, backups) runs in `spawn_blocking`.
- Source files stay under about 500 lines and functions under 100 (Clippy).

## 2. Go Package to Rust Crate Mapping

| Existing Go Package(s) | Target Rust Crate | Responsibility |
| --- | --- | --- |
| `internal/config`, `internal/logging`, `internal/security`, `internal/requestip`, `internal/geoip`, `internal/pqtls` | `jellytrack-core` | Runtime config & `.env` loading, JSON logging, crypto/token helpers, proxy-aware client IP, MaxMind GeoIP, TLS 1.3 / `PQ_STRICT` policy |
| `internal/database`, `internal/media`, `migrations/` (embedded directly), `internal/testdb` | `jellytrack-db` | SQLite/PostgreSQL pool open & PRAGMAs, `bind_query`, `schema_migrations` runner, `import-postgres` snapshot copier, reusable test DB helpers |
| `internal/jellyfin` | `jellytrack-jellyfin` | Jellyfin HTTP API client, server identity, catalog sync/reconciliation, provider adapter |
| `internal/plugin`, `internal/settings` | `jellytrack-plugin` | Jellyfin C# plugin event ingestion, API key lifecycle & caching, rate limiting, playback tracking, webhook/Discord notifications, telemetry settings |
| `internal/auth`, `internal/users` | `jellytrack-auth` | Session management, local & Jellyfin login policies, OIDC/SSO integration, role enforcement, personal accounts & user directory helpers |
| `internal/stats`, `internal/history`, `internal/cleanup` | `jellytrack-stats` | Dashboard aggregations, analytics, client ecosystem metrics, playback history filtering/export, orphan/unassigned cleanup routines |
| `internal/backup` | `jellytrack-backup` | v2 AES-GCM encrypted backups, key rotation / re-encryption, atomic snapshot & restore, backup settings |
| `internal/api`, `web/` | `jellytrack-web` | Axum HTTP router, `/api/*` REST & SSE endpoints, response compression, security headers, embedded `web/svelte` SPA serving |
| `cmd/jellytrack`, `internal/scheduler` | `jellytrack-cli` | Binary CLI (`serve`, `healthcheck`, `decrypt-backup`, `reencrypt-backup`, `import-postgres`), background job scheduling, graceful shutdown |

## 3. Guidelines for Extending the Codebase

### Adding a New HTTP Endpoint
1. Implement business logic and data access in the appropriate domain crate (`jellytrack-stats`, `jellytrack-auth`, etc.) with unit tests.
2. Add a thin Axum handler in `jellytrack-web` that parses request parameters, invokes the domain service, and serializes a typed response struct.
3. Register the route under the appropriate auth/admin middleware layer in `jellytrack-web`, keeping `/api/health` and explicit public endpoints unauthenticated and uncached (`Cache-Control: no-store`).

### Adding a New Database Query
1. Write portable SQL using `?` placeholders and pass it through `db.bind(sql)` so both SQLite and PostgreSQL work identically.
2. Quote PascalCase table and column names (e.g. `"PlaybackHistory"`, `"createdAt"`) to preserve exact PostgreSQL case-sensitivity parity with the existing schema.
3. Never `.unwrap()` or `.expect()` in production code; propagate typed `thiserror` errors cleanly.

### Adding a New Migration
1. Add matching numbered SQL files to BOTH `migrations/sqlite/NNN_<name>.sql` and `migrations/postgres/NNN_<name>.sql` at the repository root.
2. Never duplicate or fork `.sql` files inside `rust/` — `jellytrack-db` embeds the root `migrations/` directory directly at compile time.
3. Verify idempotency and compatibility with existing `schema_migrations` tables via `cargo test --manifest-path rust/Cargo.toml -p jellytrack-db`.

## 4. Parity & Compatibility Guarantees

- **Zero-downtime database compatibility**: Opens existing Go-created SQLite (`WAL`, `busy_timeout=5000`, `synchronous=NORMAL`, `foreign_keys=ON`) and PostgreSQL databases seamlessly, honoring the existing `schema_migrations (version PRIMARY KEY, applied_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP)` table.
- **Svelte 5 frontend compatibility**: Serves the existing `web/svelte` bundle with identical `/api/*` JSON contracts, field names, status codes, security headers, and SPA fallback behavior.
- **Jellyfin C# plugin compatibility**: Preserves `/api/plugin/events` payloads, authentication headers, rate limiting, multi-server identity resolution, and error semantics expected by `jellyfin-plugin-JellyTrack`.
- **Backup format compatibility**: Reads, writes, decrypts, and re-encrypts v2 AES-GCM backups interoperably with the Go implementation using `BACKUP_ENCRYPTION_KEY` and `BACKUP_ENCRYPTION_PREVIOUS_KEYS`.
- **CLI & healthcheck parity**: Matches Go binary subcommands (`serve` default, `healthcheck`, `decrypt-backup INPUT OUTPUT`, `reencrypt-backup INPUT OUTPUT`, `import-postgres --target PATH`) and `GET /api/health` (`200 OK`, `Cache-Control: no-store`, `{"status":"ok"}`).

## 5. Building, Running, Docker & CI

### Local Development & Verification

Release builds use `[profile.release]` in `rust/Cargo.toml` (`opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`), and workspace lints enforce `unsafe_code = "forbid"`, `cargo::unused_dependencies = "warn"`, and strict Clippy pedantic checks.

Build the frontend bundle first whenever `frontend/` has changed (`npm ci --prefix frontend && npm run build --prefix frontend`), then run Cargo from the repository root:

```bash
# Format, lint, and test all 9 workspace crates
cargo fmt --manifest-path rust/Cargo.toml --check
cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --manifest-path rust/Cargo.toml --workspace

# Build the release binary (outputs rust/target/release/jellytrack)
cargo build --manifest-path rust/Cargo.toml --release -p jellytrack-cli
```

### Running the Binary

```bash
# Start HTTP/HTTPS server + background scheduler (default subcommand)
./rust/target/release/jellytrack

# Verify local /api/health over loopback
./rust/target/release/jellytrack healthcheck

# Decrypt or re-encrypt a v2 AES-256-GCM backup (exclusive output creation)
./rust/target/release/jellytrack decrypt-backup input.jtb output.zip
./rust/target/release/jellytrack reencrypt-backup old.jtb rotated.jtb

# Import a consistent PostgreSQL snapshot into a new SQLite file
./rust/target/release/jellytrack import-postgres --target ./jellytrack.db
```

### Docker (`Dockerfile.rust`)

`Dockerfile.rust` builds the Rust image independently of the Go `Dockerfile` in three stages:
1. **`frontend-build`** (`node:26-alpine`): compiles `frontend/` into `web/svelte`.
2. **`builder`** (`rust:1-slim-trixie`): builds `--release --locked -p jellytrack-cli`, embedding canonical `migrations/` and the compiled `web/svelte` bundle.
3. **`runner`** (`debian:trixie-slim`): minimal non-root (`1000:1000`) image with `/data/{backups,logs}`, `PORT=3000`, `VOLUME ["/data"]`, and `HEALTHCHECK` running `/app/jellytrack healthcheck`.

```bash
docker build -f Dockerfile.rust -t jellytrack:rust .
docker run -p 3000:3000 -v jellytrack_data:/data jellytrack:rust
```

### PostgreSQL tests

Tests that need PostgreSQL are skipped unless `JELLYTRACK_TEST_POSTGRES_URL` points to a local server; each one works in its own temporary schema.

```bash
docker run -d --name jt-pg -e POSTGRES_USER=qa -e POSTGRES_PASSWORD=qa -e POSTGRES_DB=jellytrack_qa \
  -p 127.0.0.1:55439:5432 postgres:18-alpine -c max_connections=400
JELLYTRACK_TEST_POSTGRES_URL="postgresql://qa:qa@127.0.0.1:55439/jellytrack_qa?sslmode=disable" \
  cargo test --manifest-path rust/Cargo.toml --workspace
```

`jellytrack-web/tests/driver_parity.rs` calls every endpoint on both databases and compares the answers. Extend it when adding an endpoint.

### Continuous Integration

The `rust-test-and-lint` job in `.github/workflows/ci.yml` builds the frontend, then runs formatting, Clippy, the tests against PostgreSQL 18 and 19, and a release build. The `postgres-post-quantum-tls` job checks that strict mode accepts an ML-KEM PostgreSQL server and refuses a classical one.
