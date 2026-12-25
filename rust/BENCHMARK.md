# JellyTrack — Go vs Rust Benchmark

Fair, side-by-side comparison of the existing Go backend (`cmd/jellytrack`) and the Rust rewrite (`rust/crates/jellytrack-cli`) running against byte-identical seeded SQLite databases on the same machine.

## Environment & Methodology

- **OS / Architecture**: Windows 11 (`Windows-10-10.0.26200-SP0`), `x86_64` (`AMD64`)
- **CPU**: Intel Core i9-9900K @ 3.60 GHz (16 logical cores)
- **Toolchains**:
  - Go: `go1.27.5 windows/amd64` (`go build ./cmd/jellytrack`, default flags)
  - Rust: `rustc 1.100.1` (`cargo build --manifest-path rust/Cargo.toml --release -p jellytrack-cli`, default release profile without `strip`/`lto`)
- **Seeded SQLite dataset** (`5.71 MB` compacted via `PRAGMA wal_checkpoint(TRUNCATE); VACUUM;`):
  - `1` active `Server`
  - `20` `User` rows
  - `500` `Media` items (`20` `Series` + `480` `Movie`/`Episode`/`Audio` items across `Films`, `Séries`, `Musiques`)
  - `5 000` `PlaybackHistory` rows spanning 90 days (mix of `DirectPlay`, `DirectStream`, `Transcode`)
  - `2 000` `TelemetryEvent` rows (`pause`, `resume`, `seek`, `audio_change`)
  - `3` `ActiveStream` rows
  - `1` admin `AuthSession` cookie and `1` `s1$` scrypt plugin API key minted via Go's `/api/auth/login` and `/api/plugin/api-key` — reused **unchanged** by both Go and Rust, confirming wire-format session & plugin-key interoperability.
- **Execution protocol**:
  - Each binary ran individually on a free localhost port against its own fresh copy of the exact same `bench-seed.db`.
  - **Cold startup**: 3 independent process launches polling `GET /api/health` every 2 ms until `HTTP 200` (includes SQLite open, migration check, and `PRAGMA optimize`).
  - **Memory**: Measured via Windows `Get-Process` (`WorkingSet64` and `PrivateMemorySize64`) at idle (300 ms post-health) and immediately after completing the full endpoint workload.
  - **Endpoint latency**: Sequential HTTP/1.1 keep-alive client (`http.client.HTTPConnection`) with warmup requests followed by measured iterations (`100` for `/api/health` and cached `/api/dashboard`, `80` for `/api/history`, `/api/media`, and `POST /api/plugin/events`, `50` for `/api/stats/granular`, `30` for uncached `/api/dashboard?days=N` varying `N` to bypass the 30 s `DashboardCache`). Every request was verified `HTTP 200`/`202`.

## Footprint & Startup

| Metric | Go (`go1.27.5`) | Rust (`rustc 1.100.1`) | Delta (Rust vs Go) |
| --- | ---: | ---: | ---: |
| Binary size (unstripped Windows `.exe`) | 30.63 MB (`32 120 320` B) | 35.23 MB (`36 943 872` B) | +15.0% *(1)* |
| Cold startup to `/api/health` 200 (median of 3) | 525.4 ms *(528.7 / 507.4 / 525.4)* | 513.1 ms *(513.1 / 508.1 / 530.7)* | -2.3% |
| Idle RSS — Working Set | 25.86 MB | 12.85 MB | **-50.3%** (~2.0x lower) |
| Idle Memory — Private Bytes | 62.91 MB | 3.54 MB | **-94.4%** (~17.8x lower) |
| Post-load RSS — Working Set | 71.84 MB | 23.87 MB | **-66.8%** (~3.0x lower) |
| Post-load Memory — Private Bytes | 102.58 MB | 12.76 MB | **-87.6%** (~8.0x lower) |

*(1) Default `[profile.release]` in `rust/Cargo.toml` does not enable `strip = true` or `lto = true` on Windows MSVC; `Dockerfile.rust` strips the Linux release binary during the container build.*

## Endpoint Latency & Throughput

| Endpoint | Go Avg | Go p50 | Go p95 | Go req/s | Rust Avg | Rust p50 | Rust p95 | Rust req/s | Speedup (req/s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `GET /api/health` (100 reqs) | 0.20 ms | 0.19 ms | 0.26 ms | 5 030 | 0.19 ms | 0.19 ms | 0.25 ms | 5 128 | **+1.9%** |
| `GET /api/dashboard` (cached, 100 reqs) | 0.42 ms | 0.42 ms | 0.54 ms | 2 377 | 0.31 ms | 0.29 ms | 0.38 ms | 3 254 | **+36.9%** |
| `GET /api/dashboard` (uncached, 30 reqs) | 65.56 ms | 64.83 ms | 82.22 ms | 15.3 | 64.41 ms | 64.20 ms | 75.87 ms | 15.5 | **+1.8%** |
| `GET /api/history?limit=50` (80 reqs) | 7.86 ms | 7.47 ms | 10.42 ms | 127.3 | 5.31 ms | 5.21 ms | 6.08 ms | 188.3 | **+47.9%** |
| `GET /api/media?limit=50` (80 reqs) | 12.38 ms | 11.84 ms | 14.99 ms | 80.8 | 6.88 ms | 6.63 ms | 8.49 ms | 145.3 | **+79.9%** |
| `GET /api/stats/granular?days=30` (50 reqs) | 33.23 ms | 32.83 ms | 37.19 ms | 30.1 | 33.13 ms | 32.02 ms | 38.89 ms | 30.2 | **+0.3%** |
| `POST /api/plugin/events` (Heartbeat, 80 reqs) | 0.82 ms | 0.80 ms | 1.05 ms | 1 217 | 1.04 ms | 0.98 ms | 1.41 ms | 958 | -21.3% |

## Takeaways

1. **Dramatic memory reduction**: Without a GC heap, Rust uses **3.0x less working-set RAM** (23.9 MB vs 71.8 MB) and **8.0x fewer private bytes** (12.8 MB vs 102.6 MB) after serving the full analytics/catalog/plugin workload.
2. **Strong gains on read-heavy paginated & cached endpoints**: Rust is **+79.9% faster on `/api/media?limit=50`**, **+47.9% faster on `/api/history?limit=50`**, and **+36.9% faster on cached `/api/dashboard`**, with noticeably tighter p95 tail latencies (e.g. `6.08 ms` vs `10.42 ms` on `/api/history`, `8.49 ms` vs `14.99 ms` on `/api/media`).
3. **SQLite-bound analytics parity**: Heavy multi-query aggregations (`/api/dashboard` uncached, `/api/stats/granular`) spend the vast majority of time inside SQLite query execution, yielding near-identical throughput (~1–2% edge for Rust, -7.7% p95 on uncached dashboard).
4. **Small SQLite write overhead on Heartbeat**: `POST /api/plugin/events` (`Heartbeat`) averages `1.04 ms` in Rust vs `0.82 ms` in Go (+0.22 ms), reflecting `sqlx-sqlite`'s background worker thread handoff per write query versus Go's in-goroutine `modernc.org/sqlite` call, while still sustaining ~960 heartbeats/sec on a single connection.
5. **Drop-in database & auth compatibility**: The Rust binary opened the Go-migrated SQLite database directly and accepted Go's signed HMAC-SHA256 admin session cookie and `s1$` scrypt plugin API key without re-authentication or migration changes.
