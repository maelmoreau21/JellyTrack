<p align="center">
  <img src="frontend/static/assets/logo.svg" width="108" alt="JellyTrack logo">
</p>

<h1 align="center">JellyTrack</h1>

<p align="center">
  <strong>Self-hosted Jellyfin analytics, live monitoring and detailed playback telemetry — powered by Go.</strong>
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
  <a href="https://go.dev/"><img alt="Go" src="https://img.shields.io/badge/backend-Go%201.27-00ADD8?logo=go&logoColor=white"></a>
  <a href="https://svelte.dev/"><img alt="SvelteKit" src="https://img.shields.io/badge/frontend-SvelteKit-FF3E00?logo=svelte&logoColor=white"></a>
</p>

JellyTrack is a single Go binary that collects playback activity from one or
more Jellyfin servers, stores it in SQLite or PostgreSQL and serves an embedded
web interface for statistics, history, users and administration.

## Screenshots

Screenshots taken with synthetic data, not a live production deployment.

### Dashboard

[![Dashboard](docs/screenshots/dashboard-desktop-dark.png)](docs/screenshots/dashboard-desktop-dark.png)

### Users and activity

[![Users](docs/screenshots/users-desktop-dark.png)](docs/screenshots/users-desktop-dark.png)

### Media library

[![Media library](docs/screenshots/media-all-desktop-dark.png)](docs/screenshots/media-all-desktop-dark.png)

### Playback history

[![Playback history](docs/screenshots/logs-desktop-dark.png)](docs/screenshots/logs-desktop-dark.png)

### Jellyfin connection settings

[![Jellyfin settings](docs/screenshots/settings-jellyfin-desktop-dark.png)](docs/screenshots/settings-jellyfin-desktop-dark.png)

<details>
<summary>More screenshots — mobile, light theme, user profile, recently added, system health</summary>

**Mobile dashboard**

![Mobile dashboard](docs/screenshots/dashboard-mobile-dark.png)

**Light theme**

![Light dashboard](docs/screenshots/dashboard-desktop-light.png)

**User profile**

![User profile](docs/screenshots/users-alice-desktop-dark.png)

**Recently added**

![Recently added](docs/screenshots/recent-desktop-dark.png)

**System health**

![System health](docs/screenshots/admin-health-desktop-dark.png)

</details>

## Features

| Area | Capabilities |
| --- | --- |
| **Live sessions** | Active Jellyfin playback, devices, clients, direct play and transcoding, supported administrative controls. |
| **Playback history** | Search, filter, inspect and export sessions, with event consolidation and detailed session views. |
| **Analytics** | Activity, trends, popular content, time-of-day patterns, clients, network and transcoding. |
| **Media library** | Movies, series, music and other media, with details and collections. |
| **Users** | Activity, individual profiles, statistics and Wrapped. |
| **Monthly recap** | 30-day summary, image download and Discord post. Administrators only, unless opened to standard users in Settings > Notifications. |
| **Telemetry** | Pause/resume, seek, progress and audio/subtitle changes, when the client and plugin report them. |
| **Multiple servers** | Several Jellyfin servers, with account association and private multi-server Wrapped ([details](docs/MULTISERVER_IDENTITIES.md)). |
| **Administration** | System health, cleanup, scheduler, encrypted backups and configuration. |
| **Authentication** | Jellyfin login, local administrator and OpenID Connect (Authentik and others). |
| **Security** | TLS 1.3 with post-quantum key exchange on every connection ([details](docs/POST_QUANTUM.md)). |
| **Interface** | Responsive layout, light/dark themes, 10 languages. |

Data depends on the Jellyfin version, the plugin and the events actually received.

## How it works

```text
Jellyfin server
   |
   | Jellyfin API + JellyTrack plugin events
   v
JellyTrack (single Go binary)
   |-- HTTP API, authentication and background tasks
   |-- Embedded SvelteKit interface
   |-- SQLite OR PostgreSQL
   `-- Browser on port 3000 (default)
```

| Component | Implementation |
| --- | --- |
| Backend (Go) | Go 1.27, standard library `net/http` (`cmd/`, `internal/`) |
| Backend (Rust) | Same features and database, in `rust/` (Axum, SQLx, rustls). Built with `Dockerfile.rust`; the published images still use Go. [Architecture](rust/ARCHITECTURE.md), [benchmark](rust/BENCHMARK.md) |
| Frontend | SvelteKit 3 / Svelte 5 / TypeScript (`frontend/`), compiled into `web/svelte/` and embedded |
| Charts | Bundled Chart.js 4.6.4 |
| Embedded database | SQLite through `modernc.org/sqlite` (no CGO) |
| External database | PostgreSQL 18 or 19 through `pgx` |
| Migrations | SQL in `migrations/sqlite/` and `migrations/postgres/` |
| Containers | Alpine, distroless and scratch Dockerfiles for Go, Debian for Rust |

Node.js is only needed to build the frontend; the runtime is the Go binary alone.

## Requirements

- A Jellyfin server reachable from JellyTrack, and a Jellyfin API key.
- Docker with the Compose plugin, **or** Go 1.27 and Node.js 26 to build from source.
- SQLite **or** a reachable PostgreSQL database.
- The [JellyTrack Jellyfin plugin](https://github.com/maelmoreau21/jellyfin-plugin-JellyTrack): without it, JellyTrack collects almost nothing useful.

## Installation — Docker Compose

```bash
git clone https://github.com/maelmoreau21/JellyTrack.git
cd JellyTrack
cp .env.example .env
```

Edit `.env` first: replace every `CHANGE_ME_*` value, generate a strong
`JELLYTRACK_SECRET` (32 characters or more), and set `JELLYFIN_URL`,
`JELLYFIN_API_KEY` and `JELLYTRACK_URL`. `http://jellyfin:8096` only works if
that hostname resolves from the JellyTrack container.

Add `--build` to the commands below to build the image from your checkout
instead of pulling `ghcr.io/maelmoreau21/jellytrack:latest`.

### Option A — SQLite (no database server)

```bash
docker compose -f docker-compose.sqlite.yml up -d
```

The database is stored at `/data/jellytrack.db` on a persistent volume.

### Option B — External PostgreSQL

Set in `.env` (example values):

```dotenv
DATABASE_DRIVER=postgres
DATABASE_URL=postgresql://jellytrack:YOUR_PASSWORD@postgres.example.lan:5432/jellytrack?sslmode=require
```

URL-encode special characters in credentials. Do not use `sslmode=disable`
over an untrusted network.

```bash
docker compose -f docker-compose.postgres-external.yml up -d
```

PostgreSQL 18 and 19 are both tested in CI. JellyTrack applies its own schema
migrations on upgrade; back up the database first.

### Option C — Bundled PostgreSQL 18

Set a strong `POSTGRES_PASSWORD` in `.env`, then:

```bash
docker compose up -d
```

Data is stored under `/var/lib/postgresql` (PostgreSQL 18 image layout). Do not
change the image version of an existing volume without a backup.

#### Upgrading the bundled database to PostgreSQL 19

Changing the image tag alone migrates nothing: the 19 image keeps its data in
`/var/lib/postgresql/19/docker`, so JellyTrack would start on an empty database.
Dump and restore instead:

```bash
docker compose stop JellyTrack
docker compose exec -T postgres pg_dumpall -U JellyTrack > jellytrack-pg18.sql
# In docker-compose.yml: image: mirror.gcr.io/library/postgres:19-alpine
docker compose up -d postgres
docker compose exec -T postgres psql -U JellyTrack -d postgres < jellytrack-pg18.sql
docker compose up -d JellyTrack
```

Use your own `POSTGRES_USER` if it is not `JellyTrack`. A "role already exists"
message is expected. Keep the dump and the old volume until you have checked
your history.

### Check startup

```bash
docker compose -f docker-compose.sqlite.yml logs -f JellyTrack
```

Open `http://localhost:3000` (port set by `APP_PORT` and `PORT`). Behind a
reverse proxy, set `JELLYTRACK_URL` to the public HTTPS address, plus
`TRUST_PROXY_HEADERS=true` and `TRUSTED_PROXY_CIDRS` (the proxy address ranges)
so the login limit and the audit log see real client addresses.

After replacing media files in Jellyfin, run a full sync once: see
[Catalog and history after a file replacement](docs/CATALOG_RECONCILIATION.md).

## Install the JellyTrack plugin in Jellyfin

1. Open **Jellyfin Dashboard → Plugins → Repositories**.
2. Add a repository named `JellyTrack` with this URL:

   ```text
   https://raw.githubusercontent.com/maelmoreau21/jellyfin-plugin-JellyTrack/main/manifest.json
   ```
3. Install the package that matches your Jellyfin version.
4. Restart Jellyfin, open the plugin settings, enter the **JellyTrack URL** and
   the **plugin API key generated by JellyTrack**, and enable the plugin. Use only
   the base address (`http://host:3000`), not a page such as `/dashboard`.
5. Click **Test connection**.

The plugin sends events to `POST /api/plugin/events`. Jellyfin must reach the
JellyTrack URL **from the Jellyfin server**, not only from your browser. Keep
the key private. Source and troubleshooting:
[jellyfin-plugin-JellyTrack](https://github.com/maelmoreau21/jellyfin-plugin-JellyTrack).

## Environment variables

[`.env.example`](.env.example) lists every variable with its default.

| Variable | Purpose |
| --- | --- |
| `JELLYTRACK_URL` | Public URL of JellyTrack. |
| `JELLYTRACK_SECRET` | Session secret, 32 random characters or more. |
| `JELLYFIN_URL` / `JELLYFIN_API_KEY` | Primary Jellyfin server and its administrative API key. |
| `DATABASE_DRIVER` | `sqlite` or `postgres`. |
| `DATABASE_PATH` | SQLite file, normally `/data/jellytrack.db`. |
| `DATABASE_URL` | PostgreSQL connection string. |
| `POSTGRES_*` / `DB_*` | Alternative PostgreSQL connection parameters. |
| `JELLYFIN_WEBHOOK_SECRET` / `PLUGIN_KEY_PEPPER` | Secrets for the plugin integration. |
| `PLUGIN_KEY_PREVIOUS_PEPPERS` | Former peppers, comma separated, still accepted after a pepper change. |
| `PLUGIN_HEARTBEAT_TIMEOUT_SEC` | Silence, in seconds, before the plugin is shown offline. Default: 2.5 times the interval reported by the plugin (25 minutes for the default 10). |
| `PLUGIN_KEY_ENFORCE_EXPIRY` | `false` (default). `true` refuses the plugin key after its expiry date: collection stops until you rotate it. |
| `OIDC_*` | Optional OpenID Connect single sign-on (see below). |
| `JELLYTRACK_LOCAL_ADMIN_USER`, `JELLYTRACK_LOCAL_ADMIN_PASSWORD` | Optional local recovery administrator. |
| `BACKUP_ENCRYPTION_KEY` | Enables encrypted `.jtb` backups that keep server credentials. Without it, ZIP backups omit secrets. |
| `PORT`, `APP_PORT`, `TZ` | Application port, published port, timezone of the charts and planned tasks. |
| `GOMEMLIMIT` | Go only: soft heap target, `192MiB` in the images. Raise it to match a larger container memory limit. |
| `PUID`, `PGID` | Container user/group. Volumes must be writable by that identity. |
| `TRUST_PROXY_HEADERS`, `TRUSTED_PROXY_CIDRS` | Read client addresses from `X-Forwarded-For`, only when the peer is in these ranges. Off by default. |
| `TRUSTED_PROXY_HOPS` | Optional fixed number of proxies before the one connecting to JellyTrack (`0` = a single proxy). Leave unset to use the ranges. |
| `PQ_STRICT` | `true` (default): every TLS peer must negotiate post-quantum ML-KEM. |
| `TLS_CERT_FILE`, `TLS_KEY_FILE` | Optional native HTTPS. Leave empty behind a reverse proxy. |
| `REQUIRE_TLS_UPSTREAM` | `true` (default): refuse `http://` Jellyfin URLs that resolve to a public address. |

Use HTTPS for any exposed instance. Never commit `.env`, credentials, cookies or
database dumps.

## Login policy: Jellyfin, LDAP and SSO

The backend enforces these rules regardless of which login buttons are shown:

- `JELLYFIN_AUTH_ENABLED=true` (default) allows classic Jellyfin login next to
  SSO. `false` disables it; the local recovery administrator still works.
- `LDAP_SSO_ONLY=true` (default) forces LDAP accounts through SSO and native
  Jellyfin accounts through their password. `false` allows both methods for
  both providers; a verified Jellyfin identity is still required.
- Unknown providers, disabled accounts and missing metadata are refused.
  Disabling OIDC does not enable LDAP passwords.

Jellyfin must expose `Policy.AuthenticationProviderId` through its admin API.
Only `Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider` and
`Jellyfin.Plugin.LDAP_Auth.LdapAuthenticationProviderPlugin` are supported. A
refusal on the primary server never falls through to another server.

SSO is configured **only** through environment variables: `OIDC_ENABLED`,
`OIDC_ISSUER` (aliases `OIDC_URL`, `AUTHENTIK_URL`, `JELLYTRACK_AUTHENTIK_URL`),
`OIDC_CLIENT_ID`, `OIDC_CLIENT_SECRET`, `OIDC_USER_GROUP`, `OIDC_ADMIN_GROUP`,
`OIDC_USERNAME_CLAIM` and `OIDC_AUTO_REDIRECT` (alias `OIDC_AUTO_LOGIN`). Restart the container after
changing them. Register this callback with your provider:

```text
https://your-jellytrack-domain.example/api/auth/oidc/callback
```

Example for mixed native Jellyfin / LDAP accounts:

```dotenv
OIDC_ENABLED=true
JELLYFIN_AUTH_ENABLED=true
LDAP_SSO_ONLY=true
OIDC_AUTO_REDIRECT=false
OIDC_URL=https://auth.example.com/application/o/jellytrack/
OIDC_CLIENT_ID=jellytrack
OIDC_CLIENT_SECRET=REPLACE_WITH_YOUR_SECRET
OIDC_USER_GROUP=
OIDC_ADMIN_GROUP=
```

With both groups empty, the verified Jellyfin `Policy.IsAdministrator` sets the
SSO role. When a group is set, token groups decide access and role; being a
Jellyfin administrator does not bypass them.

The identity provider must issue an RS256-signed ID token with the stable `sub`.
The safest setup also sends two administrator-controlled claims:

- `jellyfin_server_id`: JellyTrack's internal server ID (`Server.id`), **not**
  Jellyfin's server ID.
- `jellyfin_user_id`: the Jellyfin user UUID of that account.

Users must not be able to edit these claims. With Authentik, one safe mapping is an administrator-maintained
dictionary keyed by the immutable user primary key:

```python
# Replace every identifier with the real administrator-verified value.
links = {
    "42": {
        "jellyfin_server_id": "REPLACE_WITH_JELLYTRACK_SERVER_ID",
        "jellyfin_user_id": "REPLACE_WITH_JELLYFIN_LDAP_USER_UUID",
    },
}
return links.get(str(request.user.pk), {})
```

Add it as a scope mapping on scope `profile` and include the claims in the ID
token. See Authentik's
[property mappings](https://docs.goauthentik.io/add-secure-apps/providers/property-mappings/)
and [OIDC provider](https://docs.goauthentik.io/add-secure-apps/providers/oauth2/) guides.

Without these two claims, JellyTrack looks for the Jellyfin account with the same
name. It reads `name` first, then `preferred_username`, `username`, `nickname`,
`email` and `sub`. Many providers let users edit their display name, so an account
found **only** that way never receives administrator rights, neither from Jellyfin
nor from `JELLYTRACK_SUPER_ADMIN_IDENTITIES`. To keep them, use one of:

- `OIDC_ADMIN_GROUP`: administrators come from a provider group;
- `OIDC_USERNAME_CLAIM=preferred_username` (recommended): only the login name is
  used, which also prevents a user from taking another user's display name;
- `OIDC_USERNAME_CLAIM=name`: only if users cannot edit their name at the provider.

The chosen claim must be in the ID token; there is no fallback to another claim.

Sessions keep the verified identity and are not rechecked on each request:
revoke all sessions in the security settings after changing account ownership,
disabling accounts or editing identity mappings.

## Docker images

Four image variants, not meant to run together:

```bash
docker build -f Dockerfile -t jellytrack:alpine .                 # default (Go)
docker build -f Dockerfile.rust -t jellytrack:rust .              # Rust release binary
docker build -f Dockerfile.distroless -t jellytrack:distroless .  # Go distroless
docker build -f Dockerfile.scratch -t jellytrack:scratch .        # Go scratch
```

All four build the embedded Svelte 5 frontend before the backend binary. The Rust image (`Dockerfile.rust`) embeds the canonical `migrations/` and `web/svelte/` assets and runs as non-root `1000:1000` with identical environment variables, volumes, and `HEALTHCHECK`. Before using distroless or scratch in production, check the healthcheck, certificates, timezones, permissions and volumes. Published images carry an SPDX SBOM and a keyless cosign signature.

## Development

```bash
npm ci --prefix frontend
npm run check --prefix frontend
npm run build --prefix frontend   # installs the build into web/svelte
go test ./...
go vet ./...
go build ./...
```

Run locally with SQLite (POSIX shell):

```bash
DATABASE_DRIVER=sqlite DATABASE_PATH=./data/jellytrack.db go run ./cmd/jellytrack
```

The Rust version is built and tested separately:

```bash
cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --manifest-path rust/Cargo.toml --workspace
cargo build --manifest-path rust/Cargo.toml --release -p jellytrack-cli
```

In PowerShell, set `$env:DATABASE_DRIVER` and `$env:DATABASE_PATH`, then run
`go run ./cmd/jellytrack`.

- [Rust workspace architecture](rust/ARCHITECTURE.md)
- [Go vs Rust benchmark](rust/BENCHMARK.md)
- [Multi-provider architecture (Jellyfin, Plex & Emby)](docs/MULTI_PROVIDER_ARCHITECTURE.md)
- [Frontend sources and tests](frontend/README.md)
- [Multi-server identities and backups](docs/MULTISERVER_IDENTITIES.md)
- [Post-quantum encryption](docs/POST_QUANTUM.md)
- [Roadmap](ROADMAP.md)

## License

JellyTrack is licensed under the [MIT License](LICENSE).
