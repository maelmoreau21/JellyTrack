//! Local admin password strength policy, bcrypt hashing, secret validation,
//! random token generation, and in-memory login rate limiting.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jellytrack_core::requestip::rate_limit_key;
use jellytrack_core::security::generate_random_bytes;

use crate::error::AuthError;
use crate::identity::eq_fold;

/// Maximum login attempts allowed per client IP/prefix in one rate-limit window.
pub const MAX_LOGIN_ATTEMPTS: usize = 5;
/// Duration of one login rate-limit window (15 minutes).
pub const LOGIN_RATE_LIMIT_WINDOW: Duration = Duration::from_mins(15);
/// Maximum map entries before pruning expired rate-limit buckets.
const MAX_LOGIN_BUCKETS: usize = 2048;

/// Returns the first trimmed non-empty string from `values`.
pub fn first_non_empty(values: &[Option<&str>]) -> String {
    for value in values.iter().flatten() {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    String::new()
}

/// Validates and selects the first acceptable session secret (>= 32 chars, not
/// prefixed with `"CHANGE_ME"`).
///
/// Mirrors Go's `secretValue`.
pub fn secret_value(values: &[Option<&str>]) -> String {
    for value in values.iter().flatten() {
        let trimmed = value.trim();
        if trimmed.len() >= 32 && !trimmed.starts_with("CHANGE_ME") {
            return trimmed.to_owned();
        }
    }
    String::new()
}

/// Evaluates whether a local admin password satisfies JellyTrack's complexity policy:
/// 12..=1024 bytes, not case-insensitively equal to `username`, and containing at
/// least 3 of 4 character classes (lowercase, uppercase, digit, symbol).
///
/// Mirrors Go's `strongPassword`.
pub fn strong_password(username: &str, password: &str) -> bool {
    if password.len() < 12 || password.len() > 1024 || eq_fold(password, username) {
        return false;
    }
    let mut lower = false;
    let mut upper = false;
    let mut digit = false;
    let mut symbol = false;
    for ch in password.chars() {
        match ch {
            'a'..='z' => lower = true,
            'A'..='Z' => upper = true,
            '0'..='9' => digit = true,
            _ => symbol = true,
        }
    }
    let classes =
        usize::from(lower) + usize::from(upper) + usize::from(digit) + usize::from(symbol);
    classes >= 3
}

/// Hashes a password with bcrypt using the default cost (10, matching Go's `bcrypt.DefaultCost`).
pub fn hash_password(password: &str) -> Result<String, AuthError> {
    Ok(bcrypt::hash(password, 10)?)
}

/// Verifies a plaintext password against a bcrypt hash.
pub fn verify_password(password: &str, hash: &str) -> bool {
    if hash.is_empty() {
        return false;
    }
    bcrypt::verify(password, hash).unwrap_or(false)
}

/// Runs [`verify_password`] off the async workers: one bcrypt check takes tens of
/// milliseconds of CPU.
pub(crate) async fn verify_password_blocking(password: &str, hash: &str) -> bool {
    let (password, hash) = (password.to_owned(), hash.to_owned());
    tokio::task::spawn_blocking(move || verify_password(&password, &hash))
        .await
        .unwrap_or(false)
}

/// Generates `num_bytes` cryptographically secure random bytes encoded as unpadded URL-safe base64.
///
/// Mirrors Go's `randomValue(n)`.
pub fn random_base64url(num_bytes: usize) -> String {
    URL_SAFE_NO_PAD.encode(generate_random_bytes(num_bytes))
}

#[derive(Debug, Clone, Copy)]
struct LoginBucket {
    count: usize,
    reset_at: Instant,
}

/// In-memory per-IP/prefix login rate limiter matching Go's `loginAttempts` map
/// (5 attempts per 15-minute window, IPv6 grouped by `/64`).
#[derive(Debug)]
pub struct LoginRateLimiter {
    buckets: Mutex<HashMap<String, LoginBucket>>,
    max_attempts: usize,
    window: Duration,
}

impl Default for LoginRateLimiter {
    fn default() -> Self {
        Self::new(MAX_LOGIN_ATTEMPTS, LOGIN_RATE_LIMIT_WINDOW)
    }
}

impl LoginRateLimiter {
    /// Creates a login rate limiter with custom attempt cap and window duration.
    pub fn new(max_attempts: usize, window: Duration) -> Self {
        Self {
            buckets: Mutex::new(HashMap::new()),
            max_attempts,
            window,
        }
    }

    /// Checks whether `client_ip` is currently rate-limited, incrementing the counter
    /// when allowed. Returns `Err(AuthError::RateLimited { .. })` if the limit is reached.
    pub fn check_and_increment(&self, client_ip: &str) -> Result<(), AuthError> {
        let key = rate_limit_key(client_ip);
        let now = Instant::now();
        let mut guard = self
            .buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let bucket = guard
            .entry(key)
            .and_modify(|b| {
                if b.reset_at <= now {
                    b.count = 0;
                    b.reset_at = now + self.window;
                }
            })
            .or_insert(LoginBucket {
                count: 0,
                reset_at: now + self.window,
            });

        if bucket.count >= self.max_attempts {
            return Err(AuthError::RateLimited {
                retry_after_secs: self.window.as_secs(),
            });
        }
        bucket.count += 1;

        if guard.len() > MAX_LOGIN_BUCKETS {
            guard.retain(|_, b| b.reset_at > now);
        }
        Ok(())
    }

    /// Clears the rate-limit bucket for `client_ip` after a successful authentication.
    pub fn reset(&self, client_ip: &str) {
        let key = rate_limit_key(client_ip);
        let mut guard = self
            .buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::{hash_password, verify_password_blocking};

    #[tokio::test]
    async fn password_check_leaves_the_async_worker_free() {
        let hash = hash_password("secret").unwrap();
        let mut check = std::pin::pin!(verify_password_blocking("secret", &hash));
        tokio::select! {
            biased;
            _ = &mut check => panic!("bcrypt ran on the async worker"),
            () = std::future::ready(()) => {}
        }
        assert!(check.await);
        assert!(!verify_password_blocking("wrong", &hash).await);
    }
}
