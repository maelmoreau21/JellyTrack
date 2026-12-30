# Go vs Rust benchmark

Measured on 26 December 2026 with both applications built from the same commit
tree and started on copies of the same SQLite database. The Go server has since been
removed: these are the last figures that compare the two.

- Windows 11, Intel Core i9-9900K. Go 1.27.5 (`-trimpath -ldflags "-s -w"`),
  Rust 1.100.1 (`--release`, thin LTO, stripped).
- Database (57 MB): 1 server, 20 users, 20,000 media, 50,000 plays over one year,
  25,000 telemetry events, 3 live streams.
- One HTTP client on a kept-alive connection, requests sent one after the other
  (16 to 200 per route, after 3 warm-up requests). Median and 95th percentile in ms.

These are single-client numbers from one machine: they compare the two versions,
they do not predict the load a server can take. PostgreSQL was not measured.

## Latency

| Request | Go p50 | Go p95 | Rust p50 | Rust p95 |
| --- | ---: | ---: | ---: | ---: |
| `GET /api/health` | 0.20 | 0.27 | 0.19 | 0.20 |
| `GET /api/dashboard`, cached | 0.39 | 0.65 | 0.27 | 0.35 |
| `GET /api/dashboard`, not cached | 194.7 | 211.9 | 140.8 | 146.8 |
| `GET /api/history?limit=50` | 21.1 | 22.7 | 10.8 | 11.2 |
| `GET /api/media?limit=50` | 142.4 | 152.6 | 96.6 | 106.9 |
| `GET /api/media/{id}` | 12.2 | 13.5 | 3.1 | 8.3 |
| `GET /api/users/{id}` | 31.9 | 44.9 | 28.8 | 30.2 |
| `GET /api/stats/granular?days=30` | 90.5 | 97.3 | 56.5 | 59.0 |
| `GET /api/streams` | 0.69 | 0.90 | 0.54 | 0.62 |
| Plugin heartbeat | 0.72 | 0.93 | 0.70 | 0.86 |
| Plugin playback progress | **1.26** | **1.60** | 1.73 | 3.27 |

Rust is slower on playback progress. The event runs several small queries, and
`sqlx` hands each one to a separate SQLite thread, where Go calls SQLite directly.

## Memory, startup and size

| | Go | Rust |
| --- | ---: | ---: |
| Private memory, idle | 62.0 MB | 7.4 MB |
| Private memory, after the run | 81.5 MB | 26.5 MB |
| Working set, after the run | 51.0 MB | 36.7 MB |
| Start to first healthy answer (median of 5) | 296 ms | 206 ms |
| Binary | 22.6 MB | 32.5 MB |

The working set includes pages of the memory-mapped database, which the system can
reclaim.

## Same answers

The 50 read routes used by the interface were called on both versions with this
database. The remaining differences are empty lists that Go returns as `null`, the
new `provider` field of a server, and randomly generated identifiers.

## Queries that changed most

`GET /api/media/{id}` took 478 ms in Go and 236 ms in Rust before this version. Each
of its queries rebuilt the parent/child links of the whole library and aggregated
the whole history; both versions now follow only the relatives of the requested
item, through indexes.

## Wave 4 optimization before/after (5.6 MB seeded SQLite)

Measured on the same machine (`Windows 11`, Go `1.27.5` default `go build`, Rust
`1.100.1` `--release`) against byte-identical copies of a 5.6 MB seeded SQLite
database (`1` server, `20` users, `500` media, `5,000` plays, `2,000` telemetry
events, `3` live streams) comparing the initial Rust port (`7ea0096`, pre-LTO /
unstripped) against the Wave 4 optimized build (`opt-level = 3`, thin LTO,
`codegen-units = 1`, `strip = "symbols"`, SQLite `cache_size = -64000` /
`temp_store = MEMORY` / `statement_cache_capacity(256)`, `tokio::join!` /
`try_join!` query parallelization, zero-copy `Bytes` caches, and batched plugin
heartbeat writes).

### Binary, startup and memory

| Metric | Go (same run) | Rust before (`7ea0096`) | Rust after (Wave 4) | Delta (before -> after) |
| --- | ---: | ---: | ---: | ---: |
| Binary size | 30.33 MB | 35.23 MB | **31.12 MB** | **-11.7%** (-4.11 MB) |
| Cold startup (median of 3) | 508.7 ms | 513.1 ms | 524.3 ms | +2.2% |
| Idle RAM (Working Set / Private) | 23.73 / 60.88 MB | 12.85 / 3.54 MB | **16.14 / 7.29 MB** | **8.4x lower** Private vs Go |
| Post-load RAM (Working Set / Private) | 71.06 / 101.59 MB | 23.87 / 12.76 MB | **26.11 / 15.11 MB** | **6.7x lower** Private vs Go |

*(Rust idle/post-load RAM rose ~2.3–3.7 MB due to SQLite's 64 MiB page cache and
larger prepared-statement cache, while staying 6.7–8.4x below Go's private memory.)*

### Endpoint latency & throughput

| Endpoint | Go avg (p95, req/s) | Rust before avg (p95, req/s) | Rust after avg (p50 / p95, req/s) | Rust delta |
| --- | ---: | ---: | ---: | ---: |
| `GET /api/health` | 0.19 ms (0.26, 5,223/s) | 0.19 ms (5,128/s) | **0.19 ms** (0.18 / 0.20, **5,329/s**) | +3.9% req/s |
| `GET /api/dashboard` (cached) | 0.52 ms (0.66, 1,920/s) | 0.31 ms (3,254/s) | **0.27 ms** (0.26 / 0.34, **3,699/s**) | **-13.1%** avg (**1.93x** vs Go) |
| `GET /api/dashboard` (uncached) | 60.34 ms (74.52, 16.6/s) | 64.41 ms (75.87, 15.5/s) | **52.34 ms** (50.42 / 67.59, **19.1/s**) | **-18.7%** avg (**1.15x** vs Go) |
| `GET /api/history?limit=50` | 9.08 ms (12.59, 110.1/s) | 5.31 ms (6.08, 188.3/s) | **5.18 ms** (4.89 / 7.29, **193.1/s**) | **-2.5%** avg (**1.75x** vs Go) |
| `GET /api/media?limit=50` | 13.52 ms (18.07, 74.0/s) | 6.88 ms (8.49, 145.3/s) | **8.26 ms** (8.17 / 9.33, **121.0/s**) | **1.64x** vs Go |
| `GET /api/stats/granular?days=30` | 36.59 ms (45.96, 27.3/s) | 33.13 ms (30.2/s) | **24.89 ms** (24.60 / 30.73, **40.2/s**) | **-24.9%** avg (**1.47x** vs Go) |
| `POST /api/plugin/events` (Heartbeat) | 0.66 ms (0.76, 1,515/s) | 1.04 ms (958/s) | **0.70 ms** (0.68 / 0.85, **1,431/s**) | **-32.9%** avg (**+49.4%** req/s) |
