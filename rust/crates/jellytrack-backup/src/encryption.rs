//! AES-256-GCM encrypted backup wire format (v2 read/write + v1 legacy read)
//! and key rotation support.
//!
//! Wire formats (archives of earlier versions must keep opening, never change them):
//! - **v2**: `"JELLYTRACK-BACKUP-2\n"` (20 B) | `key_id` (8 B) | `nonce` (12 B) | `ciphertext + tag` (16 B tag).
//!   `AAD = magic || key_id` (28 B).
//!   `key_id = SHA-256("JellyTrack backup key id\0" || key_bytes)[..8]`.
//! - **v1** (read-only): `"JELLYTRACK-BACKUP-1\n"` (20 B) | `nonce` (12 B) | `ciphertext + tag` (16 B tag).
//!   `AAD = magic` (20 B). Every known key in the ring is tried.

use std::fmt;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::alphabet;
use base64::engine::general_purpose::{GeneralPurpose, PAD};
use rand::Rng as _;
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

/// Earlier versions accepted keys whose last character carries unused bits, as in a
/// key typed by hand: refusing them would lock their owner out of every archive.
const KEY_ENCODING: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    PAD.with_decode_allow_trailing_bits(true),
);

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
        let decoded = KEY_ENCODING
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
                &Nonce::from(nonce),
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
        let Some((nonce, ciphertext)) = payload.split_first_chunk::<NONCE_SIZE>() else {
            return Err(BackupError::TruncatedEncrypted);
        };
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|err| BackupError::Cipher(err.to_string()))?;

        cipher
            .decrypt(
                &Nonce::from(*nonce),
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
