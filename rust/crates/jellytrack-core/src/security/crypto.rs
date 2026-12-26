//! Cryptographic helpers: constant-time equality, secure random tokens, SHA-256, and HMAC.

use std::fmt::Write as _;

use hmac::{Hmac, KeyInit as _, Mac};
use rand::Rng as _;
use sha2::{Digest, Sha256};

use crate::error::SecurityError;

/// Constant-time byte-slice equality comparison without early exit on differing bytes.
///
/// Returns `false` immediately only when slice lengths differ.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&lhs, &rhs) in a.iter().zip(b.iter()) {
        diff |= lhs ^ rhs;
    }
    diff == 0
}

/// Generates `len` cryptographically secure random bytes.
pub fn generate_random_bytes(len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    rand::rng().fill_bytes(&mut buf);
    buf
}

/// Generates `byte_len` cryptographically secure random bytes encoded as lowercase hex.
pub fn generate_hex_token(byte_len: usize) -> String {
    encode_hex(&generate_random_bytes(byte_len))
}

/// Generates a 16-byte (32 lowercase hex chars) audit record identifier matching Go's `LogAudit`.
pub fn generate_audit_id() -> String {
    generate_hex_token(16)
}

/// Computes the lowercase hex-encoded SHA-256 digest of `input`.
pub fn sha256_hex(input: &[u8]) -> String {
    let digest = Sha256::digest(input);
    encode_hex(&digest)
}

/// Computes an HMAC-SHA256 tag over `data` with `key`.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<Vec<u8>, SecurityError> {
    type HmacSha256 = Hmac<Sha256>;
    let mut mac =
        HmacSha256::new_from_slice(key).map_err(|e| SecurityError::Crypto(e.to_string()))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().to_vec())
}

/// Encodes `bytes` as lowercase hexadecimal.
pub fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}
