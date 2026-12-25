//! In-memory cache of verified scrypt plugin API keys matching Go's `internal/plugin/key_cache.go`.
//!
//! Only successful expensive scrypt checks are cached, keyed by
//! `SHA-256(stored_hash || 0x00 || raw_token)`. Rotation or revocation changes
//! `stored_hash`, taking effect immediately on the next request. Failed guesses
//! and raw tokens are never retained.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::keys::verify_hash;

/// Maximum cached verified key hashes.
const MAX_CACHED_KEYS: usize = 16;

/// Cache TTL for a verified `(stored_hash, token)` pair.
const CACHE_TTL: Duration = Duration::from_secs(60);

/// Bounded, TTL-expiring cache of verified plugin API keys.
#[derive(Debug, Default)]
pub struct KeyCache {
    entries: Mutex<HashMap<[u8; 32], Instant>>,
}

impl KeyCache {
    /// Creates an empty key cache.
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Verifies `token` against `stored` scrypt hash using `peppers`, caching
    /// successful verifications for 60 seconds.
    pub fn verify_repeated_hash(&self, token: &str, stored: &str, peppers: &[String]) -> bool {
        let digest = cache_key(stored, token);
        let now = Instant::now();

        {
            let guard = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(&until) = guard.get(&digest)
                && now < until
            {
                return true;
            }
        }

        if !verify_hash(token, stored, peppers) {
            return false;
        }

        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        guard.retain(|_, until| now < *until);
        if guard.len() >= MAX_CACHED_KEYS
            && let Some(&evict) = guard.keys().next()
        {
            guard.remove(&evict);
        }
        guard.insert(digest, now + CACHE_TTL);
        true
    }

    /// Clears all cached entries.
    pub fn invalidate_all(&self) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.clear();
    }

    /// Returns the number of currently cached entries (including not-yet-swept expired ones).
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Returns `true` when the cache has no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn cache_key(stored: &str, token: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(stored.as_bytes());
    hasher.update([0u8]);
    hasher.update(token.as_bytes());
    hasher.finalize().into()
}
