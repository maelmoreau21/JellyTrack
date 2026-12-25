//! Per-IP and per-key sliding-window rate limiter matching Go's `internal/plugin/limiter.go`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Default maximum events per key per window.
pub const DEFAULT_RATE_LIMIT_MAX: usize = 1_200;

/// Default rate-limit window duration in seconds.
pub const DEFAULT_RATE_LIMIT_WINDOW_SECS: u64 = 60;

/// Sweep expired keys once the table exceeds this size.
const SWEEP_THRESHOLD: usize = 20_000;

/// Hard cap on tracked rate-limit keys to prevent unbounded memory growth.
const MAX_TRACKED_KEYS: usize = 50_000;

#[derive(Debug, Clone, Copy)]
struct LimiterEntry {
    count: usize,
    reset: Instant,
}

#[derive(Debug)]
struct LimiterState {
    entries: HashMap<String, LimiterEntry>,
    calls: u64,
}

/// Thread-safe fixed-window rate limiter for plugin event ingestion.
#[derive(Debug)]
pub struct RateLimiter {
    state: Mutex<LimiterState>,
    max: usize,
    window: Duration,
}

impl RateLimiter {
    /// Creates a rate limiter allowing at most `max` requests per `window` for each key.
    pub fn new(max: usize, window: Duration) -> Self {
        Self {
            state: Mutex::new(LimiterState {
                entries: HashMap::new(),
                calls: 0,
            }),
            max: max.max(1),
            window: if window.is_zero() {
                Duration::from_secs(DEFAULT_RATE_LIMIT_WINDOW_SECS)
            } else {
                window
            },
        }
    }

    /// Creates a rate limiter honoring `PLUGIN_EVENT_RATE_LIMIT_MAX` and
    /// `PLUGIN_EVENT_RATE_LIMIT_WINDOW_SECONDS`.
    pub fn from_env() -> Self {
        Self::from_env_with(|key| std::env::var(key).ok())
    }

    /// Deterministic environment-reader variant of [`Self::from_env`].
    pub fn from_env_with<F>(get: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let max = get("PLUGIN_EVENT_RATE_LIMIT_MAX")
            .and_then(|raw| raw.trim().parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(DEFAULT_RATE_LIMIT_MAX);

        let window_secs = get("PLUGIN_EVENT_RATE_LIMIT_WINDOW_SECONDS")
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .filter(|&n| (1..=3600).contains(&n))
            .unwrap_or(DEFAULT_RATE_LIMIT_WINDOW_SECS);

        Self::new(max, Duration::from_secs(window_secs))
    }

    /// Consumes one slot for `key`.
    ///
    /// Returns `Ok(())` when allowed, or `Err(retry_after_seconds)` when throttled.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn consume(&self, key: &str) -> Result<(), u64> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        guard.calls = guard.calls.wrapping_add(1);

        if guard.calls.is_multiple_of(128) || guard.entries.len() > SWEEP_THRESHOLD {
            guard.entries.retain(|_, entry| entry.reset > now);
        }

        let exists = guard.entries.contains_key(key);
        if !exists && guard.entries.len() >= MAX_TRACKED_KEYS {
            return Err(self.window.as_secs_f64().ceil().max(1.0) as u64);
        }

        let entry = match guard.entries.get_mut(key) {
            Some(existing) if existing.reset > now => existing,
            _ => {
                guard.entries.insert(
                    key.to_owned(),
                    LimiterEntry {
                        count: 0,
                        reset: now + self.window,
                    },
                );
                // Safe because we just inserted `key` while holding the mutex.
                match guard.entries.get_mut(key) {
                    Some(inserted) => inserted,
                    None => return Err(1),
                }
            }
        };

        entry.count = entry.count.saturating_add(1);
        if entry.count > self.max {
            let remaining = entry
                .reset
                .saturating_duration_since(now)
                .as_secs_f64()
                .ceil() as u64;
            return Err(remaining.max(1));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_limit_per_key_and_resets_after_window() {
        let limiter = RateLimiter::new(2, Duration::from_millis(60));
        assert!(limiter.consume("ip:1").is_ok());
        assert!(limiter.consume("ip:1").is_ok());
        let retry = limiter.consume("ip:1").unwrap_err();
        assert!(retry >= 1);

        // Distinct key is unaffected.
        assert!(limiter.consume("ip:2").is_ok());

        std::thread::sleep(Duration::from_millis(80));
        assert!(limiter.consume("ip:1").is_ok());
    }

    #[test]
    fn from_env_respects_bounds() {
        let limiter = RateLimiter::from_env_with(|key| match key {
            "PLUGIN_EVENT_RATE_LIMIT_MAX" => Some("5".to_owned()),
            "PLUGIN_EVENT_RATE_LIMIT_WINDOW_SECONDS" => Some("120".to_owned()),
            _ => None,
        });
        assert_eq!(limiter.max, 5);
        assert_eq!(limiter.window, Duration::from_secs(120));

        let fallback = RateLimiter::from_env_with(|key| match key {
            "PLUGIN_EVENT_RATE_LIMIT_MAX" => Some("0".to_owned()),
            "PLUGIN_EVENT_RATE_LIMIT_WINDOW_SECONDS" => Some("99999".to_owned()),
            _ => None,
        });
        assert_eq!(fallback.max, DEFAULT_RATE_LIMIT_MAX);
        assert_eq!(
            fallback.window,
            Duration::from_secs(DEFAULT_RATE_LIMIT_WINDOW_SECS)
        );
    }
}
