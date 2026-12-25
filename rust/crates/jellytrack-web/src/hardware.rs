//! Host hardware metrics (`GET /api/hardware`).
//!
//! Mirrors Go's `internal/api/hardware.go`: reports measured values only
//! (`null` when the host OS does not expose `/proc` or `/sys` counters).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};

use crate::responses::json_response;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CpuTimes {
    busy: u64,
    total: u64,
}

#[derive(Debug, Default)]
struct CpuSample {
    at: Option<Instant>,
    last: CpuTimes,
    usage: Option<f64>,
}

static CPU_SAMPLE: Mutex<CpuSample> = Mutex::new(CpuSample {
    at: None,
    last: CpuTimes { busy: 0, total: 0 },
    usage: None,
});

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Parses the aggregate `cpu` summary line of Linux `/proc/stat`.
#[cfg_attr(not(test), allow(dead_code))]
fn parse_cpu_times(stat: &str) -> Option<CpuTimes> {
    let line = stat.lines().next()?;
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 5 || fields[0] != "cpu" {
        return None;
    }
    let mut times = CpuTimes::default();
    for (idx, field) in fields[1..].iter().enumerate() {
        if idx >= 8 {
            break;
        }
        let value = field.parse::<u64>().ok()?;
        times.total = times.total.saturating_add(value);
        if idx != 3 && idx != 4 {
            times.busy = times.busy.saturating_add(value);
        }
    }
    Some(times)
}

#[allow(clippy::cast_precision_loss)]
fn cpu_usage_between(a: CpuTimes, b: CpuTimes) -> Option<f64> {
    if b.total <= a.total || b.busy < a.busy {
        return None;
    }
    let busy_delta = (b.busy - a.busy) as f64;
    let total_delta = (b.total - a.total) as f64;
    Some(round1((busy_delta / total_delta) * 100.0))
}

fn read_proc_stat() -> Option<CpuTimes> {
    let raw = std::fs::read_to_string("/proc/stat").ok()?;
    parse_cpu_times(&raw)
}

fn cpu_usage() -> Option<f64> {
    let mut sample = CPU_SAMPLE.lock().ok()?;
    let now = Instant::now();
    if let Some(at) = sample.at
        && now.duration_since(at) < Duration::from_secs(1)
    {
        return sample.usage;
    }
    let previous = if sample
        .at
        .is_none_or(|at| now.duration_since(at) > Duration::from_secs(60))
    {
        let first = read_proc_stat()?;
        std::thread::sleep(Duration::from_millis(100));
        first
    } else {
        sample.last
    };
    let current = read_proc_stat()?;
    let usage = cpu_usage_between(previous, current);
    sample.at = Some(Instant::now());
    sample.last = current;
    sample.usage = usage;
    usage
}

/// Parses Linux `/proc/meminfo` returning `(used_bytes, total_bytes)`.
fn parse_mem_info(info: &str) -> Option<(u64, u64)> {
    let mut values = HashMap::new();
    for line in info.lines() {
        if let Some((name, rest)) = line.split_once(':')
            && let Some(first_field) = rest.split_whitespace().next()
            && let Ok(kb) = first_field.parse::<u64>()
        {
            values.insert(name, kb.saturating_mul(1024));
        }
    }
    let total = *values.get("MemTotal")?;
    let available = *values.get("MemAvailable")?;
    if total == 0 || available == 0 || available > total {
        return None;
    }
    Some((total - available, total))
}

fn read_number(path: &Path) -> Option<u64> {
    let raw = std::fs::read_to_string(path).ok()?;
    raw.trim().parse::<u64>().ok()
}

fn machine_memory() -> Option<(u64, u64)> {
    let raw = std::fs::read_to_string("/proc/meminfo").ok()?;
    let host = parse_mem_info(&raw);
    let limit = read_number(Path::new("/sys/fs/cgroup/memory.max"));
    let current = read_number(Path::new("/sys/fs/cgroup/memory.current"));
    if let (Some(limit_bytes), Some(current_bytes)) = (limit, current)
        && limit_bytes > 0
        && host.is_none_or(|(_, total)| limit_bytes < total)
    {
        return Some((current_bytes, limit_bytes));
    }
    host
}

#[allow(clippy::cast_precision_loss)]
fn hottest_zone(base_dir: &Path) -> Option<f64> {
    let entries = std::fs::read_dir(base_dir).ok()?;
    let mut highest = 0_u64;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with("thermal_zone") {
            continue;
        }
        let temp_path = entry.path().join("temp");
        if let Some(value) = read_number(&temp_path)
            && value < 150_000
        {
            highest = highest.max(value);
        }
    }
    if highest == 0 {
        None
    } else {
        Some(round1(highest as f64 / 1000.0))
    }
}

/// Computes the JSON payload returned by `GET /api/hardware`.
#[allow(clippy::cast_precision_loss)]
pub fn hardware_snapshot() -> Value {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);

    let (used_gb, total_gb, usage_percent) = match machine_memory() {
        Some((used, total)) if total > 0 => (
            Some(used as f64 / GIB),
            Some(total as f64 / GIB),
            Some(round1((used as f64 / total as f64) * 100.0)),
        ),
        _ => (None, None, None),
    };

    json!({
        "cpu": {
            "usagePercent": cpu_usage(),
            "cores": cores,
        },
        "memory": {
            "allocMb": 0.0,
            "sysMb": 0.0,
            "totalAllocMb": 0.0,
            "usagePercent": usage_percent,
            "usedGb": used_gb,
            "totalGb": total_gb,
        },
        "temperature": {
            "main": hottest_zone(Path::new("/sys/class/thermal")),
        },
        "runtime": {
            "goroutines": 1,
            "goos": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
        },
    })
}

/// Handles `GET /api/hardware`.
pub async fn handler() -> Response {
    let payload = tokio::task::spawn_blocking(hardware_snapshot)
        .await
        .unwrap_or_else(|_| {
            json!({
                "cpu": { "usagePercent": null, "cores": 1 },
                "memory": { "allocMb": 0.0, "sysMb": 0.0, "totalAllocMb": 0.0, "usagePercent": null, "usedGb": null, "totalGb": null },
                "temperature": { "main": null },
                "runtime": { "goroutines": 1, "goos": std::env::consts::OS, "arch": std::env::consts::ARCH },
            })
        });
    json_response(StatusCode::OK, &payload)
}

#[cfg(test)]
mod tests {
    use super::{CpuTimes, cpu_usage_between, parse_cpu_times, parse_mem_info};

    #[test]
    fn parses_proc_stat_and_computes_usage() {
        let a = parse_cpu_times("cpu  100 0 50 850 0 0 0 0 0 0\n").unwrap();
        let b = parse_cpu_times("cpu  200 0 100 1700 0 0 0 0 0 0\n").unwrap();
        assert_eq!(
            a,
            CpuTimes {
                busy: 150,
                total: 1000
            }
        );
        assert_eq!(cpu_usage_between(a, b), Some(15.0));
        assert_eq!(cpu_usage_between(b, a), None);
    }

    #[test]
    fn parses_proc_meminfo() {
        let info = "MemTotal:       16384000 kB\nMemFree:         2000000 kB\nMemAvailable:    4096000 kB\n";
        let (used, total) = parse_mem_info(info).unwrap();
        assert_eq!(total, 16_384_000 * 1024);
        assert_eq!(used, (16_384_000 - 4_096_000) * 1024);
    }
}
