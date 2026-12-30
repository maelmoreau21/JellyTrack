---
description: "Instructions and memory for AI agents - JellyTrack"
paths:
  - "."
  - "rust/**/*.rs"
  - "web/**/*"
---

# JellyTrack - Instructions For AI Agents

Read this document before changing the project.

- The Jellyfin companion plugin is required. JellyTrack does not collect useful data without it.
- Docker Compose is the canonical install mode.
- Rust is the application runtime. Node/npm are build and QA dependencies for the embedded SvelteKit frontend.
- Do not commit, push, create branches, or merge without an explicit user request.
- `.env.example` contains placeholders only. Never add real secrets.

## Frontend source and delivery

`frontend` owns the SvelteKit 3 / Svelte 5 / TypeScript sources (see
`frontend/README.md`). `npm run build` produces `frontend/build` and installs
`web/svelte`, which the server embeds. The Dockerfile builds this frontend before
the server. Every page is a Svelte component. Preserve API contracts, permissions,
multi-server identity and data. Use the versions locked in
`frontend/package-lock.json`; do not force incompatible peer versions.

## Canonical Stack

- Language: stable Rust, edition 2024 (`rust/`, see `rust/ARCHITECTURE.md`)
- Server: Axum; the interface and the migrations are embedded with `include_dir`
- Frontend: SvelteKit 3 / Svelte 5 / TypeScript 7, CSS and Chart.js 4.6.
- Database: Dual driver support - PostgreSQL and SQLite through SQLx
- Schema Migrations: Embedded SQL scripts in `migrations/`
- Auth: Custom session management, local admin bcrypt authentication, and OIDC Single Sign-On with PKCE
- Task Scheduler: background runner in `jellytrack-cli` (`src/scheduler`)

## Plugin Event Rules

Source of truth: `rust/crates/jellytrack-plugin/src/events/`.

- Canonical download event: `MediaDownloaded`.
- Accepted download aliases: `ItemDownloaded`, `DownloadCompleted`.
- Downloads create closed `PlaybackHistory` rows with `eventSource = "download"`, `playMethod = "Download"`, full `durationWatched`, and a `TelemetryEvent` with `eventType = "download"`.
- `PlaybackHistory.sourceEventId` deduplicates plugin retries per server.
- Downloads always count as complete views unless an excluded library filter rejects them.
- Plugin events must respect excluded libraries and reject malformed required user/media payloads.

## Quality Gate

Before finalization when code changed:
1. Run `cargo fmt --manifest-path rust/Cargo.toml --check`
2. Run `cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings`
3. Run `cargo test --manifest-path rust/Cargo.toml --workspace`
