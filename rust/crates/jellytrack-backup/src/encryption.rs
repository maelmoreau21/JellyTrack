//! AES-256-GCM encrypted backup wire format (v2 read/write + v1 legacy read)
//! and key rotation support.
//!
//! Wire formats (100% byte-compatible with Go `internal/backup/encryption.go`):
//! - **v2**: `"JELLYTRACK-BACKUP-2\n"` (20 B) | `key_id` (8 B) | `nonce` (12 B) | `ciphertext + tag` (16 B tag).
//!   `AAD = magic || key_id` (28 B).
//!   `key_id = SHA-256("JellyTrack backup key id\0" || key_bytes)[..8]`.
//! - **v1** (read-only): `"JELLYTRACK-BACKUP-1\n"` (20 B) | `nonce` (12 B) | `ciphertext + tag` (16 B tag).
//!   `AAD = magic` (20 B). Every known key in the ring is tried.

use std::fmt;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rand::RngCore as _;
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};

use crate::error::{BackupError, BackupResult};

/// Header magic for v2 encrypted backups.
pub const ENCRYPTED_MAGIC_V2: &[u8] = b"JELLYTRACK-BACKUP-2\n";
/// Header magic for legacy v1 encrypted backups (read-only).
pub const LEGACY_MAGIC_V1: &[u8] = b"JELLYTRACK-BACKUP-1\n";
/// Length in bytes of the truncated SHA-256 key identifier in v2 headers.
pub const KEY_ID_SIZE: usize = 8;
/// AES-256 key length in bytes.
pub const BACKUP_KEY_LEN: usize = 32;
/// Standard AES-GCM 96-bit nonce length in bytes.
pub const NONCE_SIZE: usize = 12;
/// AES-GCM authentication tag length in bytes.
const TAG_SIZE: usize = 16;

const KEY_ID_DOMAIN: &[u8] = b"JellyTrack backup key id\0";

const REDACTED_SETTINGS_KEYS: &[&str] = &[
    "pluginApiKey",
    "pluginPreviousApiKey",
    "discordWebhookUrl",
    "ssoSettings",
];

/// Environment variable holding the active base64-encoded 32-byte AES-256 key.
pub const BACKUP_ENCRYPTION_KEY_ENV: &str = "BACKUP_ENCRYPTION_KEY";
/// Environment variable holding comma-separated retired base64-encoded keys.
pub const BACKUP_ENCRYPTION_PREVIOUS_KEYS_ENV: &str = "BACKUP_ENCRYPTION_PREVIOUS_KEYS";

/// A validated 256-bit AES-GCM backup key and its public 8-byte key identifier.
#[derive(Clone)]
pub struct BackupKey {
    id: [u8; KEY_ID_SIZE],
    key: [u8; BACKUP_KEY_LEN],
}

impl fmt::Debug for BackupKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackupKey")
            .field("id_hex", &hex_encode(&self.id))
            .finish_non_exhaustive()
    }
}

impl BackupKey {
    /// Parses a base64-encoded 32-byte AES-256 key.
    pub fn parse(raw_base64: &str) -> BackupResult<Self> {
        let decoded = BASE64_STANDARD
            .decode(raw_base64.trim())
            .map_err(|_| BackupError::MissingEncryptionKey)?;
        let key: [u8; BACKUP_KEY_LEN] = decoded
            .try_into()
            .map_err(|_| BackupError::MissingEncryptionKey)?;
        Ok(Self::from_bytes(key))
    }

    /// Constructs a [`BackupKey`] from raw 32-byte key material.
    pub fn from_bytes(key: [u8; BACKUP_KEY_LEN]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(KEY_ID_DOMAIN);
        hasher.update(key);
        let digest = hasher.finalize();

        let mut id = [0u8; KEY_ID_SIZE];
        id.copy_from_slice(&digest[..KEY_ID_SIZE]);
        Self { id, key }
    }

    /// Returns the 8-byte non-secret identifier written into v2 headers.
    pub fn id(&self) -> [u8; KEY_ID_SIZE] {
        self.id
    }

    /// Seals `plain` into the v2 encrypted backup wire format with a fresh
    /// cryptographically random 96-bit nonce.
    pub fn encrypt_v2(&self, plain: &[u8]) -> BackupResult<Vec<u8>> {
        let mut nonce = [0u8; NONCE_SIZE];
        rand::rng().fill_bytes(&mut nonce);
        self.encrypt_v2_with_nonce(plain, nonce)
    }

    /// Seals `plain` into the v2 encrypted backup wire format using the given
    /// `nonce` (exposed for deterministic wire-format interoperability tests).
    pub fn encrypt_v2_with_nonce(
        &self,
        plain: &[u8],
        nonce: [u8; NONCE_SIZE],
    ) -> BackupResult<Vec<u8>> {
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|err| BackupError::Cipher(err.to_string()))?;

        let mut header = Vec::with_capacity(ENCRYPTED_MAGIC_V2.len() + KEY_ID_SIZE);
        header.extend_from_slice(ENCRYPTED_MAGIC_V2);
        header.extend_from_slice(&self.id);

        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plain,
                    aad: &header,
                },
            )
            .map_err(|err| BackupError::Cipher(err.to_string()))?;

        let mut out = Vec::with_capacity(header.len() + NONCE_SIZE + ciphertext.len());
        out.extend_from_slice(&header);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    fn open_sealed(&self, aad: &[u8], payload: &[u8]) -> BackupResult<Vec<u8>> {
        if payload.len() < NONCE_SIZE + TAG_SIZE {
            return Err(BackupError::TruncatedEncrypted);
        }
        let (nonce, ciphertext) = payload.split_at(NONCE_SIZE);
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|err| BackupError::Cipher(err.to_string()))?;

        cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad,
                },
            )
            .map_err(|_| BackupError::AuthenticationFailed)
    }
}

/// Active and retired backup encryption keys for encryption, decryption, and
/// rotation (`reencrypt-backup`).
#[derive(Debug, Clone)]
pub struct BackupKeyRing {
    current: Option<BackupKey>,
    previous: Vec<BackupKey>,
}

impl BackupKeyRing {
    /// Constructs a key ring directly from parsed keys.
    pub fn from_keys(current: Option<BackupKey>, previous: Vec<BackupKey>) -> Self {
        Self { current, previous }
    }

    /// Parses the active key and comma-separated retired keys from raw strings.
    ///
    /// Matches Go `knownBackupKeys()` validation semantics:
    /// - A missing/invalid current key is allowed only if valid previous keys
    ///   are provided (for decrypt-only scenarios);
    /// - Any malformed entry in `previous_csv` is reported immediately with the
    ///   `BACKUP_ENCRYPTION_PREVIOUS_KEYS` context.
    pub fn from_raw(current: Option<&str>, previous_csv: Option<&str>) -> BackupResult<Self> {
        let parsed_current = current.and_then(|raw| BackupKey::parse(raw).ok());
        let mut previous = Vec::new();

        if let Some(csv) = previous_csv {
            for entry in csv.split(',') {
                let trimmed = entry.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let key = BackupKey::parse(trimmed)
                    .map_err(|err| BackupError::InvalidPreviousKey(err.to_string()))?;
                previous.push(key);
            }
        }

        if parsed_current.is_none() && previous.is_empty() {
            return Err(BackupError::MissingEncryptionKey);
        }

        Ok(Self {
            current: parsed_current,
            previous,
        })
    }

    /// Loads the key ring from `BACKUP_ENCRYPTION_KEY` and
    /// `BACKUP_ENCRYPTION_PREVIOUS_KEYS`.
    pub fn from_env() -> BackupResult<Self> {
        let current = std::env::var(BACKUP_ENCRYPTION_KEY_ENV).ok();
        let previous = std::env::var(BACKUP_ENCRYPTION_PREVIOUS_KEYS_ENV).ok();
        Self::from_raw(current.as_deref(), previous.as_deref())
    }

    /// Returns the active key if configured.
    pub fn current(&self) -> Option<&BackupKey> {
        self.current.as_ref()
    }

    /// Iterates over all known keys (active key first, then retired keys).
    pub fn all_keys(&self) -> impl Iterator<Item = &BackupKey> {
        self.current.iter().chain(self.previous.iter())
    }

    /// Encrypts `plain` in the v2 format using the active key.
    pub fn encrypt_bytes(&self, plain: &[u8]) -> BackupResult<Vec<u8>> {
        let key = self
            .current
            .as_ref()
            .ok_or(BackupError::MissingEncryptionKey)?;
        key.encrypt_v2(plain)
    }

    /// Decrypts a v2 or legacy v1 JellyTrack archive using any known key.
    ///
    /// Rejects plaintext inputs with [`BackupError::NotEncrypted`].
    pub fn decrypt_bytes(&self, data: &[u8]) -> BackupResult<Vec<u8>> {
        if !is_encrypted_backup(data) {
            return Err(BackupError::NotEncrypted);
        }
        self.decrypt_if_encrypted(data)
    }

    /// Decrypts `data` if it begins with a JellyTrack encrypted header;
    /// otherwise returns `data` cloned verbatim.
    pub fn decrypt_if_encrypted(&self, data: &[u8]) -> BackupResult<Vec<u8>> {
        if !is_encrypted_backup(data) {
            return Ok(data.to_vec());
        }

        if let Some(after_magic) = data.strip_prefix(ENCRYPTED_MAGIC_V2) {
            if after_magic.len() < KEY_ID_SIZE {
                return Err(BackupError::TruncatedEncrypted);
            }
            let header_len = ENCRYPTED_MAGIC_V2.len() + KEY_ID_SIZE;
            let header = &data[..header_len];
            let id = &after_magic[..KEY_ID_SIZE];
            let payload = &data[header_len..];

            for key in self.all_keys() {
                if key.id == id {
                    return key.open_sealed(header, payload);
                }
            }
            return Err(BackupError::UnknownKey);
        }

        if let Some(payload) = data.strip_prefix(LEGACY_MAGIC_V1) {
            for key in self.all_keys() {
                if let Ok(plain) = key.open_sealed(LEGACY_MAGIC_V1, payload) {
                    return Ok(plain);
                }
            }
            return Err(BackupError::AuthenticationFailed);
        }

        Err(BackupError::NotEncrypted)
    }

    /// Opens an encrypted v1 or v2 archive with any known key and re-seals it
    /// in v2 format with the active key.
    pub fn reencrypt_bytes(&self, data: &[u8]) -> BackupResult<Vec<u8>> {
        let plain = self.decrypt_bytes(data)?;
        self.encrypt_bytes(&plain)
    }
}

/// Returns `true` when `data` begins with either the v2 or legacy v1 encrypted
/// JellyTrack backup header.
pub fn is_encrypted_backup(data: &[u8]) -> bool {
    data.starts_with(ENCRYPTED_MAGIC_V2) || data.starts_with(LEGACY_MAGIC_V1)
}

/// Reads and validates the active key from `BACKUP_ENCRYPTION_KEY`.
pub fn current_backup_key_from_env() -> BackupResult<BackupKey> {
    let raw = std::env::var(BACKUP_ENCRYPTION_KEY_ENV).unwrap_or_default();
    BackupKey::parse(&raw)
}

/// Verifies that `BACKUP_ENCRYPTION_KEY` is configured and valid.
pub fn encryption_available() -> BackupResult<()> {
    current_backup_key_from_env().map(|_| ())
}

/// Encrypts `plain` in v2 format using `BACKUP_ENCRYPTION_KEY`.
pub fn encrypt_backup_bytes(plain: &[u8]) -> BackupResult<Vec<u8>> {
    current_backup_key_from_env()?.encrypt_v2(plain)
}

/// Decrypts a v2 or legacy v1 encrypted backup using `BACKUP_ENCRYPTION_KEY`
/// and `BACKUP_ENCRYPTION_PREVIOUS_KEYS`.
pub fn decrypt_backup_bytes(data: &[u8]) -> BackupResult<Vec<u8>> {
    if !is_encrypted_backup(data) {
        return Err(BackupError::NotEncrypted);
    }
    BackupKeyRing::from_env()?.decrypt_if_encrypted(data)
}

/// Re-encrypts a v1 or v2 encrypted backup under the active
/// `BACKUP_ENCRYPTION_KEY` in v2 format.
pub fn reencrypt_backup_bytes(data: &[u8]) -> BackupResult<Vec<u8>> {
    let plain = decrypt_backup_bytes(data)?;
    encrypt_backup_bytes(&plain)
}

/// Strips credential fields from `GlobalSettings` for unencrypted exports.
pub(crate) fn redact_settings(settings: &mut Map<String, Value>) {
    for key in REDACTED_SETTINGS_KEYS {
        settings.remove(*key);
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_key_b64(byte: u8) -> String {
        BASE64_STANDARD.encode([byte; 32])
    }

    #[test]
    fn v2_wire_format_layout_matches_go_spec() {
        let key = BackupKey::from_bytes([42u8; 32]);
        let nonce = [7u8; NONCE_SIZE];
        let plain = b"PK zip payload with private-secret";

        let sealed = key.encrypt_v2_with_nonce(plain, nonce).unwrap();

        // Exact header + key_id + nonce + ciphertext + 16-byte GCM tag.
        assert_eq!(
            sealed.len(),
            ENCRYPTED_MAGIC_V2.len() + KEY_ID_SIZE + NONCE_SIZE + plain.len() + TAG_SIZE
        );
        assert!(sealed.starts_with(ENCRYPTED_MAGIC_V2));
        assert_eq!(&sealed[20..28], &key.id());
        assert_eq!(&sealed[28..40], &nonce);
        assert!(!sealed.windows(8).any(|w| w == b"private-"));

        // Verify SHA-256 key_id matches Go's sha256("JellyTrack backup key id\x00" || key)[:8].
        let mut hasher = Sha256::new();
        hasher.update(b"JellyTrack backup key id\0");
        hasher.update([42u8; 32]);
        let digest = hasher.finalize();
        assert_eq!(&key.id()[..], &digest[..8]);

        // Round-trip decrypt with exact AAD check.
        let ring = BackupKeyRing::from_keys(Some(key.clone()), Vec::new());
        assert_eq!(ring.decrypt_bytes(&sealed).unwrap(), plain);

        // Tampering with key_id in header (AAD) must fail authentication or key lookup.
        let mut tampered_header = sealed.clone();
        tampered_header[0] ^= 1;
        assert!(ring.decrypt_bytes(&tampered_header).is_err());

        // Tampering with ciphertext/tag must fail authentication.
        let mut tampered_tag = sealed;
        let last = tampered_tag.len() - 1;
        tampered_tag[last] ^= 1;
        assert!(matches!(
            ring.decrypt_bytes(&tampered_tag),
            Err(BackupError::AuthenticationFailed)
        ));
    }

    #[test]
    fn key_rotation_and_reencrypt_match_go_tests() {
        let plain = b"PK zip payload with private-secret";
        let ring_v1 = BackupKeyRing::from_raw(Some(&test_key_b64(1)), None).unwrap();
        let old_archive = ring_v1.encrypt_bytes(plain).unwrap();
        assert!(old_archive.starts_with(ENCRYPTED_MAGIC_V2));

        // Rotate without retired key: must report unknown key.
        let ring_rotated_no_prev = BackupKeyRing::from_raw(Some(&test_key_b64(2)), None).unwrap();
        let err = ring_rotated_no_prev
            .decrypt_bytes(&old_archive)
            .unwrap_err();
        assert!(matches!(err, BackupError::UnknownKey));
        assert!(err.to_string().contains("unknown key"));

        // Add retired key to previous keys: decrypt succeeds.
        let prev_csv = format!("{}, {}", test_key_b64(9), test_key_b64(1));
        let ring_with_prev =
            BackupKeyRing::from_raw(Some(&test_key_b64(2)), Some(&prev_csv)).unwrap();
        assert_eq!(ring_with_prev.decrypt_bytes(&old_archive).unwrap(), plain);

        // Re-encrypt under active key, then retire old key completely.
        let migrated = ring_with_prev.reencrypt_bytes(&old_archive).unwrap();
        assert_eq!(
            ring_rotated_no_prev.decrypt_bytes(&migrated).unwrap(),
            plain
        );
    }

    #[test]
    fn legacy_v1_backup_still_opens_and_rejects_tampering() {
        let plain = b"legacy archive";
        let retired_bytes = [4u8; 32];
        let cipher = Aes256Gcm::new_from_slice(&retired_bytes).unwrap();
        let nonce = [7u8; NONCE_SIZE];
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plain,
                    aad: LEGACY_MAGIC_V1,
                },
            )
            .unwrap();

        let mut v1 = Vec::new();
        v1.extend_from_slice(LEGACY_MAGIC_V1);
        v1.extend_from_slice(&nonce);
        v1.extend_from_slice(&ciphertext);

        let ring = BackupKeyRing::from_raw(Some(&test_key_b64(3)), Some(&test_key_b64(4))).unwrap();
        assert_eq!(ring.decrypt_bytes(&v1).unwrap(), plain);

        let mut tampered = v1;
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(matches!(
            ring.decrypt_bytes(&tampered),
            Err(BackupError::AuthenticationFailed)
        ));
    }

    #[test]
    fn malformed_previous_key_is_reported() {
        let err = BackupKeyRing::from_raw(Some(&test_key_b64(5)), Some("not-base64")).unwrap_err();
        assert!(err.to_string().contains("BACKUP_ENCRYPTION_PREVIOUS_KEYS"));
    }

    #[test]
    fn rejects_plaintext_truncated_and_invalid_keys() {
        let ring = BackupKeyRing::from_raw(Some(&test_key_b64(1)), None).unwrap();
        assert!(matches!(
            ring.decrypt_bytes(b"plain json"),
            Err(BackupError::NotEncrypted)
        ));
        assert_eq!(
            ring.decrypt_if_encrypted(b"plain json").unwrap(),
            b"plain json"
        );
        assert!(matches!(
            ring.decrypt_bytes(b"JELLYTRACK-BACKUP-2\nabc"),
            Err(BackupError::TruncatedEncrypted)
        ));
        assert!(matches!(
            BackupKey::parse("short"),
            Err(BackupError::MissingEncryptionKey)
        ));
    }

    #[test]
    fn go_reference_wire_format_vectors_match_byte_for_byte() {
        // Golden vectors generated directly by Go crypto/aes + crypto/cipher.NewGCM
        // + crypto/sha256 using the exact internal/backup/encryption.go algorithm:
        // key = [42u8; 32], nonce = [7u8; 12], plain = "JellyTrack v2 Go<->Rust parity vector".
        const GO_KEY_ID_HEX: &str = "1755d4858d63553d";
        const GO_V2_HEX: &str = "4a454c4c59545241434b2d4241434b55502d320a1755d4858d63553d070707070707070707070707759a93c92cc057509a2150d6b8dcf05406ab5321eb4e1415da5bf0fe284522649bcf80740c38e4aa7f7b853241ff86abddc4d06f6d";
        const GO_V1_HEX: &str = "4a454c4c59545241434b2d4241434b55502d310a070707070707070707070707759a93c92cc057509a2150d6b8dcf05406ab5321eb4e1415da5bf0fe284522649bcf80740cd1a502e4f562e9b0aed86420eb59dfd1";

        let decode_hex = |hex: &str| -> Vec<u8> {
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect()
        };

        let key = BackupKey::from_bytes([42u8; 32]);
        let plain = b"JellyTrack v2 Go<->Rust parity vector";

        assert_eq!(hex_encode(&key.id()), GO_KEY_ID_HEX);

        let rust_v2 = key.encrypt_v2_with_nonce(plain, [7u8; NONCE_SIZE]).unwrap();
        assert_eq!(hex_encode(&rust_v2), GO_V2_HEX);

        let ring = BackupKeyRing::from_keys(Some(key), Vec::new());
        assert_eq!(ring.decrypt_bytes(&decode_hex(GO_V2_HEX)).unwrap(), plain);
        assert_eq!(ring.decrypt_bytes(&decode_hex(GO_V1_HEX)).unwrap(), plain);
    }
}
