//! Plugin API key hashing, verification, scoped `jts4.` tokens, and expiry checks.
//!
//! Mirrors Go's `internal/plugin/keys.go` and `internal/settings/settings.go` scrypt format:
//! `s1$<base64url-nopad salt>$<base64url-nopad 64-byte scrypt digest>` with
//! `N = 2^14`, `r = 8`, `p = 1`.

use std::collections::HashSet;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use jellytrack_core::security::{constant_time_eq, generate_random_bytes, hmac_sha256};
use jellytrack_db::{Database, parse_time};
use scrypt::Params as ScryptParams;

use crate::error::{PluginError, PluginResult};
use crate::key_cache::KeyCache;

/// Length in bytes of scrypt-derived plugin API key hashes.
pub const KEY_HASH_LENGTH: usize = 64;

/// Scrypt `log_n` parameter (`2^14 = 16384`), matching Go `1<<14`.
const SCRYPT_LOG_N: u8 = 14;
/// Scrypt block size parameter `r`, matching Go `8`.
const SCRYPT_R: u32 = 8;
/// Scrypt parallelism parameter `p`, matching Go `1`.
const SCRYPT_P: u32 = 1;

/// Domain-separation context for HMAC-SHA256 server-scoped `jts4.` tokens.
pub const KEY_PEPPER_CONTEXT: &str = "JellyTrack scoped plugin key v1";

/// Snapshot of stored plugin API key hashes from `GlobalSettings`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeySnapshot {
    /// Active scrypt hash.
    pub current: Option<String>,
    /// Previous scrypt hash retained during rotation grace period.
    pub previous: Option<String>,
    /// Optional RFC3339/timestamp string marking previous-key expiry.
    pub previous_expires_at: Option<String>,
}

/// Parsed server-scoped `jts4.<server_b64>.<sig_b64>` plugin token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedToken {
    /// Decoded Jellyfin server ID bound into the token.
    pub server_id: String,
    /// Base64url-unpadded HMAC-SHA256 signature.
    pub signature: String,
}

/// Result of authenticating an incoming plugin token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedKey {
    /// `true` if the token matched `pluginPreviousApiKey` within its grace window.
    pub used_previous: bool,
    /// Present when the token was a server-scoped `jts4.` token.
    pub scoped_server: Option<String>,
}

/// Generates a new random raw plugin API key (`jt_<64-hex>`) and its `s1$...` scrypt hash.
pub fn generate_plugin_key(pepper: &str) -> PluginResult<(String, String)> {
    let key_bytes = generate_random_bytes(32);
    let raw_key = format!("jt_{}", hex::encode(key_bytes));
    let hashed_key = hash_plugin_key(&raw_key, pepper)?;
    Ok((raw_key, hashed_key))
}

/// Hashes an explicit `raw_key` with a fresh random 16-byte salt into Go's `s1$...` format.
pub fn hash_plugin_key(raw_key: &str, pepper: &str) -> PluginResult<String> {
    let salt = generate_random_bytes(16);
    let input = if pepper.is_empty() {
        raw_key.to_owned()
    } else {
        format!("{pepper}:{raw_key}")
    };
    let params = ScryptParams::new(SCRYPT_LOG_N, SCRYPT_R, SCRYPT_P, KEY_HASH_LENGTH)
        .map_err(|err| PluginError::Crypto(format!("invalid scrypt params: {err}")))?;
    let mut digest = [0u8; KEY_HASH_LENGTH];
    scrypt::scrypt(input.as_bytes(), &salt, &params, &mut digest)
        .map_err(|err| PluginError::Crypto(format!("scrypt derivation failed: {err}")))?;

    Ok(format!(
        "s1${}${}",
        URL_SAFE_NO_PAD.encode(salt),
        URL_SAFE_NO_PAD.encode(digest)
    ))
}

/// Issues a server-scoped `jts4.<server_b64>.<sig_b64>` plugin key derived from
/// `stored_hash` and `server_id`.
pub fn scoped_key(stored_hash: &str, server_id: &str) -> PluginResult<String> {
    let mut message = Vec::with_capacity(KEY_PEPPER_CONTEXT.len() + 1 + server_id.len());
    message.extend_from_slice(KEY_PEPPER_CONTEXT.as_bytes());
    message.push(0);
    message.extend_from_slice(server_id.as_bytes());
    let mac = hmac_sha256(stored_hash.as_bytes(), &message)?;
    Ok(format!(
        "jts4.{}.{}",
        URL_SAFE_NO_PAD.encode(server_id.as_bytes()),
        URL_SAFE_NO_PAD.encode(mac)
    ))
}

/// Parses a `jts4.` server-scoped token.
///
/// The boolean return value indicates whether the token has the `jts4.` 3-part
/// format (even if its payload failed decoding, preventing fallback to raw scrypt).
pub fn parse_scoped_token(token: &str) -> (Option<ScopedToken>, bool) {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 || parts[0] != "jts4" {
        return (None, false);
    }
    let Ok(decoded) = URL_SAFE_NO_PAD.decode(parts[1]) else {
        return (None, true);
    };
    if decoded.is_empty() || decoded.len() > 512 {
        return (None, true);
    }
    let Ok(text) = String::from_utf8(decoded) else {
        return (None, true);
    };
    let server_id = text.trim().to_owned();
    if server_id.is_empty() {
        return (None, true);
    }
    (
        Some(ScopedToken {
            server_id,
            signature: parts[2].to_owned(),
        }),
        true,
    )
}

/// Verifies a `jts4.` scoped signature against `stored_hash` and `server_id` in constant time.
pub fn verify_scoped(stored_hash: &str, server_id: &str, signature: &str) -> bool {
    if stored_hash.is_empty() || server_id.is_empty() || signature.is_empty() {
        return false;
    }
    let mut message = Vec::with_capacity(KEY_PEPPER_CONTEXT.len() + 1 + server_id.len());
    message.extend_from_slice(KEY_PEPPER_CONTEXT.as_bytes());
    message.push(0);
    message.extend_from_slice(server_id.as_bytes());
    let Ok(mac) = hmac_sha256(stored_hash.as_bytes(), &message) else {
        return false;
    };
    let expected = URL_SAFE_NO_PAD.encode(mac);
    constant_time_eq(expected.as_bytes(), signature.as_bytes())
}

/// Verifies a raw plugin API key against a stored `s1$...` scrypt hash using every
/// candidate pepper without early short-circuiting.
pub fn verify_hash(raw_key: &str, stored: &str, peppers: &[String]) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 3 || parts[0] != "s1" {
        return false;
    }
    let Ok(salt) = URL_SAFE_NO_PAD.decode(parts[1]) else {
        return false;
    };
    if salt.is_empty() || salt.len() > 64 {
        return false;
    }
    let Ok(digest) = URL_SAFE_NO_PAD.decode(parts[2]) else {
        return false;
    };
    if digest.len() != KEY_HASH_LENGTH {
        return false;
    }

    let Ok(params) = ScryptParams::new(SCRYPT_LOG_N, SCRYPT_R, SCRYPT_P, KEY_HASH_LENGTH) else {
        return false;
    };

    let candidates = if peppers.is_empty() {
        vec![String::new()]
    } else {
        unique_strings(peppers)
    };

    let mut matched = false;
    for pepper in candidates {
        let input = if pepper.is_empty() {
            raw_key.to_owned()
        } else {
            format!("{pepper}:{raw_key}")
        };
        let mut computed = [0u8; KEY_HASH_LENGTH];
        if scrypt::scrypt(input.as_bytes(), &salt, &params, &mut computed).is_err() {
            continue;
        }
        matched |= constant_time_eq(&computed, &digest);
    }

    matched
}

/// Extracts a plugin API key from `Authorization: Bearer <token>` or `X-Api-Key`.
pub fn extract_key_from_headers(authorization: Option<&str>, x_api_key: Option<&str>) -> String {
    if let Some(auth) = authorization.map(str::trim)
        && auth.len() > 7
        && auth[..7].eq_ignore_ascii_case("Bearer ")
    {
        return auth[7..].trim().to_owned();
    }
    x_api_key.map_or_default(str::trim).to_owned()
}

/// Verifies `token` against `snapshot` using `cache` and `peppers`.
///
/// Always checks previous-key grace expiry on every call even when the scrypt
/// check itself is satisfied from cache.
pub fn verify_key(
    token: &str,
    snapshot: &KeySnapshot,
    cache: &KeyCache,
    peppers: &[String],
) -> Option<VerifiedKey> {
    if token.is_empty() {
        return None;
    }
    let (parsed, scoped) = parse_scoped_token(token);

    let candidates = [
        (snapshot.current.as_deref(), false),
        (snapshot.previous.as_deref(), true),
    ];

    for (hash_opt, is_previous) in candidates {
        let Some(hash) = hash_opt.filter(|h| !h.is_empty()) else {
            continue;
        };
        if scoped {
            let Some(ref scoped_token) = parsed else {
                continue;
            };
            if verify_scoped(hash, &scoped_token.server_id, &scoped_token.signature) {
                if is_previous && !valid_expiry(snapshot.previous_expires_at.as_deref()) {
                    continue;
                }
                return Some(VerifiedKey {
                    used_previous: is_previous,
                    scoped_server: Some(scoped_token.server_id.clone()),
                });
            }
            continue;
        }

        if cache.verify_repeated_hash(token, hash, peppers) {
            if is_previous && !valid_expiry(snapshot.previous_expires_at.as_deref()) {
                continue;
            }
            return Some(VerifiedKey {
                used_previous: is_previous,
                scoped_server: None,
            });
        }
    }

    None
}

/// Reads the current and previous plugin API key hashes from `GlobalSettings`.
pub async fn read_key_snapshot(db: &Database) -> PluginResult<KeySnapshot> {
    match db {
        Database::Sqlite(pool) => {
            let row: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
                r#"SELECT "pluginApiKey","pluginPreviousApiKey","pluginPreviousApiKeyExpiresAt" FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_optional(pool)
            .await?;
            Ok(match row {
                Some((current, previous, previous_expires_at)) => KeySnapshot {
                    current,
                    previous,
                    previous_expires_at,
                },
                None => KeySnapshot::default(),
            })
        }
        Database::Postgres(pool) => {
            let row: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
                r#"SELECT "pluginApiKey","pluginPreviousApiKey","pluginPreviousApiKeyExpiresAt"::text FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_optional(pool)
            .await?;
            Ok(match row {
                Some((current, previous, previous_expires_at)) => KeySnapshot {
                    current,
                    previous,
                    previous_expires_at,
                },
                None => KeySnapshot::default(),
            })
        }
    }
}

/// Checks whether the active plugin API key is expired when expiry enforcement is enabled.
pub async fn is_key_expired(db: &Database, enforce_expiry: bool) -> bool {
    if !enforce_expiry {
        return false;
    }
    let expiry: Option<String> = match db {
        Database::Sqlite(pool) => {
            match sqlx::query_scalar::<_, Option<String>>(
                r#"SELECT "pluginKeyExpiresAt" FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_one(pool)
            .await
            {
                Ok(val) => val,
                Err(_) => return true,
            }
        }
        Database::Postgres(pool) => {
            match sqlx::query_scalar::<_, Option<String>>(
                r#"SELECT "pluginKeyExpiresAt"::text FROM "GlobalSettings" WHERE "id"='global'"#,
            )
            .fetch_one(pool)
            .await
            {
                Ok(val) => val,
                Err(_) => return true,
            }
        }
    };
    expiry
        .as_deref()
        .is_some_and(|raw| !valid_expiry(Some(raw)))
}

/// Returns `true` if `value` parses as a timestamp strictly after `Utc::now()`.
pub fn valid_expiry(value: Option<&str>) -> bool {
    let Some(raw) = value else {
        return false;
    };
    parse_time(raw).is_ok_and(|dt| dt > Utc::now())
}

/// Resolves the ordered list of candidate peppers from primary + legacy CSV env vars.
pub fn resolve_peppers(primary: Option<&str>, previous_csv: Option<&str>) -> Vec<String> {
    let mut list = Vec::new();
    list.push(primary.unwrap_or_default().trim().to_owned());
    if let Some(csv) = previous_csv {
        for item in csv.split(',') {
            list.push(item.trim().to_owned());
        }
    }
    unique_strings(&list)
}

/// Reads the primary plugin key pepper from `PLUGIN_KEY_PEPPER`, `JELLYTRACK_SECRET`,
/// or `AUTH_SECRET`.
pub fn primary_pepper_from_env() -> String {
    for key in ["PLUGIN_KEY_PEPPER", "JELLYTRACK_SECRET", "AUTH_SECRET"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    String::new()
}

/// Reads the full pepper list from the process environment.
pub fn peppers_from_env() -> Vec<String> {
    let primary = primary_pepper_from_env();
    let legacy = std::env::var("PLUGIN_KEY_PREVIOUS_PEPPERS").ok();
    resolve_peppers(Some(&primary), legacy.as_deref())
}

/// Deduplicates trimmed strings while preserving original order.
pub fn unique_strings(values: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        let trimmed = value.trim().to_owned();
        if seen.insert(trimmed.clone()) {
            out.push(trimmed);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use chrono::Duration as ChronoDuration;
    use jellytrack_db::format_utc;

    use super::*;

    #[test]
    fn generates_and_verifies_scrypt_key_and_scoped_tokens() {
        let (raw, hashed) = generate_plugin_key("my-pepper").unwrap();
        assert!(raw.starts_with("jt_"));
        assert!(hashed.starts_with("s1$"));

        let peppers = vec!["my-pepper".to_owned()];
        assert!(verify_hash(&raw, &hashed, &peppers));
        assert!(!verify_hash("wrong", &hashed, &peppers));
        assert!(!verify_hash(&raw, &hashed, &["other-pepper".to_owned()]));

        let server_id = "jf test / 1";
        let token = scoped_key(&hashed, server_id).unwrap();
        let (parsed, is_scoped) = parse_scoped_token(&token);
        assert!(is_scoped);
        let parsed = parsed.unwrap();
        assert_eq!(parsed.server_id, server_id);
        assert!(verify_scoped(&hashed, &parsed.server_id, &parsed.signature));
        assert!(!verify_scoped(&hashed, &parsed.server_id, "invalid"));
    }

    #[test]
    fn cached_verification_still_enforces_revocation_and_previous_expiry() {
        let cache = KeyCache::new();
        let peppers = vec!["test-pepper".to_owned()];
        let (raw, hashed) = generate_plugin_key("test-pepper").unwrap();

        let active = KeySnapshot {
            current: Some(hashed.clone()),
            previous: None,
            previous_expires_at: None,
        };
        let verified = verify_key(&raw, &active, &cache, &peppers).unwrap();
        assert!(!verified.used_previous);
        assert_eq!(cache.len(), 1);

        // Revoked key must be rejected even though cache is warm.
        let revoked = KeySnapshot::default();
        assert!(verify_key(&raw, &revoked, &cache, &peppers).is_none());

        // Previous key within grace window succeeds.
        let future = format_utc(Utc::now() + ChronoDuration::minutes(1));
        let grace = KeySnapshot {
            current: None,
            previous: Some(hashed.clone()),
            previous_expires_at: Some(future),
        };
        let verified_old = verify_key(&raw, &grace, &cache, &peppers).unwrap();
        assert!(verified_old.used_previous);

        // Expired previous key must be rejected even though cache is warm.
        let past = format_utc(Utc::now() - ChronoDuration::minutes(1));
        let expired = KeySnapshot {
            current: None,
            previous: Some(hashed.clone()),
            previous_expires_at: Some(past),
        };
        assert!(verify_key(&raw, &expired, &cache, &peppers).is_none());

        // Invalid guesses are never retained in cache.
        assert!(!cache.verify_repeated_hash("invalid", &hashed, &peppers));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn extracts_bearer_or_api_key_header() {
        assert_eq!(
            extract_key_from_headers(Some("Bearer jt_abc"), Some("jt_fallback")),
            "jt_abc"
        );
        assert_eq!(
            extract_key_from_headers(Some("bearer   jt_abc "), None),
            "jt_abc"
        );
        assert_eq!(
            extract_key_from_headers(None, Some(" jt_header ")),
            "jt_header"
        );
    }
}
