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
    /// Held during a scrypt check: at most one runs at a time, as in Go, so a flood
    /// of wrong keys cannot take every CPU core.
    verifying: tokio::sync::Mutex<()>,
}

impl KeyCache {
    /// Creates an empty key cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Verifies `token` against `stored` scrypt hash using `peppers`, caching
    /// successful verifications for 60 seconds. The scrypt work runs on a blocking
    /// thread, off the async workers that serve every other request.
    pub async fn verify_repeated_hash(
        &self,
        token: &str,
        stored: &str,
        peppers: &[String],
    ) -> bool {
        let digest = cache_key(stored, token);
        if self.is_cached(&digest) {
            return true;
        }
        let _turn = self.verifying.lock().await;
        // The previous holder may have just verified this same key.
        if self.is_cached(&digest) {
            return true;
        }
        let (token, stored, peppers) = (token.to_owned(), stored.to_owned(), peppers.to_vec());
        let verified =
            tokio::task::spawn_blocking(move || verify_hash(&token, &stored, &peppers)).await;
        if !matches!(verified, Ok(true)) {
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

    fn is_cached(&self, digest: &[u8; 32]) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(digest)
            .is_some_and(|until| Instant::now() < *until)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::hash_plugin_key;

    #[tokio::test(flavor = "current_thread")]
    async fn wrong_keys_do_not_block_other_requests() {
        let cache = KeyCache::new();
        let stored = hash_plugin_key("jt_right", "").unwrap();
        let verification = cache.verify_repeated_hash("jt_wrong", &stored, &[]);
        tokio::pin!(verification);
        // With a single async thread, an inline scrypt would finish in the first poll.
        tokio::select! {
            biased;
            _ = &mut verification => panic!("the hash was computed on the async thread"),
            () = tokio::task::yield_now() => {}
        }
        assert!(!verification.await);
        assert!(cache.is_empty());
    }
}
