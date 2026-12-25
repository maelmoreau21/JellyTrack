# JellyTrack Rust Workspace Architecture

This document defines the modular crate layout, dependency boundaries, Go-to-Rust migration mapping, and compatibility guarantees for the JellyTrack Rust rewrite (`rust/`).

## 1. Crate Dependency DAG

Dependencies flow strictly downward. Circular dependencies between crates are forbidden.

```text
                    +--------------------+
                    |   jellytrack-cli   |  (binary: `jellytrack`, CLI & lifecycle)
                    +--------------------+
                              |
                              v
                    +--------------------+
                    |   jellytrack-web   |  (Axum router, API handlers, SPA assets)
                    +--------------------+
          /        /          |          \         \
         v        v           v           v         v
  +--------+ +--------+ +--------+ +--------+ +--------+
  | plugin | |  auth  | | stats  | | backup | |        |
  +--------+ +---+----+ +---+----+ +--------+ |        |
       |         |          |           |     |        |
       |         +-----+----+-----------+-----+        |
       |               |                |              v
       |               +-------> +----------+ <--------+
       |                         | jellyfin |
       |                         +----+-----+
       |                              |
       +--------------+---------------+---------------+
                      |                               |
                      v                               v
                    +--------------------+
                    |   jellytrack-db    |  (SQLx pools, migrations, SQL binding)
                    +--------------------+
                              |
                              v
                    +--------------------+
                    |  jellytrack-core   |  (config, models, logging, crypto, geoip, tls)
                    +--------------------+
```

### Layering Rules

1. **`jellytrack-core`**: Zero dependencies on any other workspace crate. Pure domain types, configuration loading, structured logging, security/crypto primitives, client IP extraction, GeoIP lookup, post-quantum TLS policy, and shared error types.
2. **`jellytrack-db`**: Depends only on `jellytrack-core`. Owns database pool creation (`SQLite` & `PostgreSQL`), PRAGMA tuning, embedded SQL migrations, driver-aware query placeholder binding (`?` -> `$1, $2, ...`), PostgreSQL-to-SQLite import helpers, and test database fixtures.
3. **Domain crates** (`jellytrack-jellyfin`, `jellytrack-plugin`, `jellytrack-auth`, `jellytrack-stats`, `jellytrack-backup`):
   - All domain crates depend on `jellytrack-core` and `jellytrack-db`.
   - `jellytrack-auth` and `jellytrack-stats` also depend on `jellytrack-jellyfin` (for Jellyfin login verification and shared `media` helpers, respectively). This keeps the graph strictly acyclic (`jellytrack-jellyfin` never depends on `auth`, `stats`, `plugin`, or `backup`).
   - Keep domain crates decoupled from HTTP transport details where possible (exception: `jellytrack-auth` provides Axum auth/admin middleware extractors and `jellytrack-plugin` exposes its event ingestion handler).
4. **`jellytrack-web`**: Composes all domain crates into the Axum HTTP router, security headers, API compression, SSE/live events, and embedded Svelte 5 static assets.
5. **`jellytrack-cli`**: Thin binary entrypoint (`jellytrack`) handling `.env` loading, CLI subcommands (`serve`, `healthcheck`, `decrypt-backup`, `reencrypt-backup`, `import-postgres`), graceful shutdown, native TLS, and background scheduler lifecycle.

## 2. Go Package to Rust Crate Mapping

| Existing Go Package(s) | Target Rust Crate | Responsibility |
| --- | --- | --- |
| `internal/config`, `internal/logging`, `internal/models`, `internal/security`, `internal/requestip`, `internal/geoip`, `internal/pqtls` | `jellytrack-core` | Runtime config & `.env` loading, JSON logging, serde domain models, crypto/token helpers, proxy-aware client IP, MaxMind GeoIP, TLS 1.3 / `PQ_STRICT` policy |
| `internal/database`, `migrations/` (embedded directly), `internal/testdb` | `jellytrack-db` | SQLite/PostgreSQL pool open & PRAGMAs, `bind_query`, `schema_migrations` runner, `import-postgres` snapshot copier, reusable test DB helpers |
| `internal/jellyfin`, `internal/media` | `jellytrack-jellyfin` | Jellyfin HTTP API client, server identity, catalog sync/reconciliation, media/library name normalization & parent matching |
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
1. Write portable SQL using `?` placeholders and pass it through `jellytrack_db::bind_query(sql, driver)` so both SQLite and PostgreSQL work identically.
2. Quote PascalCase table and column names (e.g. `"PlaybackHistory"`, `"createdAt"`) to preserve exact PostgreSQL case-sensitivity parity with the existing schema.
3. Never `.unwrap()` or `.expect()` in production code; propagate typed `thiserror` errors cleanly.

### Adding a New Migration
1. Add matching numbered SQL files to BOTH `migrations/sqlite/NNN_<name>.sql` and `migrations/postgres/NNN_<name>.sql` at the repository root.
2. Never duplicate or fork `.sql` files inside `rust/` — `jellytrack-db` embeds the root `migrations/` directory directly at compile time.
3. Verify idempotency and compatibility with existing `schema_migrations` tables via `cargo test --manifest-path rust/Cargo.toml -p jellytrack-db`.

## 4. Parity & Compatibility Guarantees

- **Zero-downtime database compatibility**: Opens existing Go-created SQLite (`WAL`, `busy_timeout=5000`, `synchronous=NORMAL`, `foreign_keys=ON`, `mmap_size=1073741824`) and PostgreSQL databases seamlessly, honoring the existing `schema_migrations (version PRIMARY KEY, applied_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP)` table.
- **Svelte 5 frontend compatibility**: Serves the existing `web/svelte` bundle with identical `/api/*` JSON contracts, field names, status codes, security headers, and SPA fallback behavior.
- **Jellyfin C# plugin compatibility**: Preserves `/api/plugin/events` payloads, authentication headers, rate limiting, multi-server identity resolution, and error semantics expected by `jellyfin-plugin-JellyTrack`.
- **Backup format compatibility**: Reads, writes, decrypts, and re-encrypts v2 AES-GCM backups interoperably with the Go implementation using `BACKUP_ENCRYPTION_KEY` and `BACKUP_ENCRYPTION_PREVIOUS_KEYS`.
- **CLI & healthcheck parity**: Matches Go binary subcommands (`serve` default, `healthcheck`, `decrypt-backup INPUT OUTPUT`, `reencrypt-backup INPUT OUTPUT`, `import-postgres --target PATH`) and `GET /api/health` (`200 OK`, `Cache-Control: no-store`, `{"status":"ok"}`).

## 5. Building, Running, Docker & CI

### Local Development & Verification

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
2. **`builder`** (`rust:1-slim-bookworm`): builds `--release --locked -p jellytrack-cli`, embedding canonical `migrations/` and the compiled `web/svelte` bundle.
3. **`runner`** (`debian:bookworm-slim`): minimal non-root (`1000:1000`) image with `/data/{backups,logs}`, `PORT=3000`, `VOLUME ["/data"]`, and `HEALTHCHECK` running `/app/jellytrack healthcheck`.

```bash
docker build -f Dockerfile.rust -t jellytrack:rust .
docker run -p 3000:3000 -v jellytrack_data:/data jellytrack:rust
```

### Continuous Integration

`.github/workflows/ci.yml` includes the `rust-test-and-lint` job alongside the existing Go, SvelteKit, browser security, and Docker jobs. On every push/PR to `main`, `master`, or `develop`, it builds `frontend/` and runs `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `cargo build --release -p jellytrack-cli`.
