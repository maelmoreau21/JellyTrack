//! Encryption v2/v1 wire format, key rotation, and archives of earlier versions.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use jellytrack_backup::{
    BackupError, BackupKey, BackupKeyRing, ENCRYPTED_MAGIC_V2, KEY_ID_SIZE, LEGACY_MAGIC_V1,
    NONCE_SIZE,
};
use sha2::{Digest as _, Sha256};

const TAG_SIZE: usize = 16;

fn test_key_b64(byte: u8) -> String {
    BASE64_STANDARD.encode([byte; 32])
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

#[test]
fn v2_wire_format_layout() {
    let key = BackupKey::from_bytes([42u8; 32]);
    let nonce = [7u8; NONCE_SIZE];
    let plain = b"PK zip payload with private-secret";

    let sealed = key.encrypt_v2_with_nonce(plain, nonce).unwrap();

    assert_eq!(
        sealed.len(),
        ENCRYPTED_MAGIC_V2.len() + KEY_ID_SIZE + NONCE_SIZE + plain.len() + TAG_SIZE
    );
    assert!(sealed.starts_with(ENCRYPTED_MAGIC_V2));
    assert_eq!(&sealed[20..28], &key.id());
    assert_eq!(&sealed[28..40], &nonce);
    assert!(!sealed.windows(8).any(|w| w == b"private-"));

    let mut hasher = Sha256::new();
    hasher.update(b"JellyTrack backup key id\0");
    hasher.update([42u8; 32]);
    let digest = hasher.finalize();
    assert_eq!(&key.id()[..], &digest[..8]);

    let ring = BackupKeyRing::from_keys(Some(key), Vec::new());
    assert_eq!(ring.decrypt_bytes(&sealed).unwrap(), plain);

    let mut tampered_header = sealed.clone();
    tampered_header[0] ^= 1;
    assert!(ring.decrypt_bytes(&tampered_header).is_err());

    let mut tampered_tag = sealed;
    let last = tampered_tag.len() - 1;
    tampered_tag[last] ^= 1;
    assert!(matches!(
        ring.decrypt_bytes(&tampered_tag),
        Err(BackupError::AuthenticationFailed)
    ));
}

#[test]
fn key_rotation_and_reencrypt() {
    let plain = b"PK zip payload with private-secret";
    let ring_v1 = BackupKeyRing::from_raw(Some(&test_key_b64(1)), None).unwrap();
    let old_archive = ring_v1.encrypt_bytes(plain).unwrap();
    assert!(old_archive.starts_with(ENCRYPTED_MAGIC_V2));

    let ring_rotated_no_prev = BackupKeyRing::from_raw(Some(&test_key_b64(2)), None).unwrap();
    let err = ring_rotated_no_prev
        .decrypt_bytes(&old_archive)
        .unwrap_err();
    assert!(matches!(err, BackupError::UnknownKey));
    assert!(err.to_string().contains("unknown key"));

    let prev_csv = format!("{}, {}", test_key_b64(9), test_key_b64(1));
    let ring_with_prev = BackupKeyRing::from_raw(Some(&test_key_b64(2)), Some(&prev_csv)).unwrap();
    assert_eq!(ring_with_prev.decrypt_bytes(&old_archive).unwrap(), plain);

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
            &Nonce::from(nonce),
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
fn archives_of_earlier_versions_match_byte_for_byte() {
    // Computed with the algorithm of version 3.4.0, key = [42u8; 32] and
    // nonce = [7u8; 12]. Never regenerate them.
    const KEY_ID_HEX: &str = "1755d4858d63553d";
    const V2_HEX: &str = "4a454c4c59545241434b2d4241434b55502d320a1755d4858d63553d070707070707070707070707759a93c92cc057509a2150d6b8dcf05406ab5321eb4e1415da5bf0fe284522649bcf80740c38e4aa7f7b853241ff86abddc4d06f6d";
    const V1_HEX: &str = "4a454c4c59545241434b2d4241434b55502d310a070707070707070707070707759a93c92cc057509a2150d6b8dcf05406ab5321eb4e1415da5bf0fe284522649bcf80740cd1a502e4f562e9b0aed86420eb59dfd1";

    let decode_hex = |hex: &str| -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    };

    let key = BackupKey::from_bytes([42u8; 32]);
    let plain = b"JellyTrack v2 Go<->Rust parity vector";

    assert_eq!(hex_encode(&key.id()), KEY_ID_HEX);

    let sealed = key.encrypt_v2_with_nonce(plain, [7u8; NONCE_SIZE]).unwrap();
    assert_eq!(hex_encode(&sealed), V2_HEX);

    let ring = BackupKeyRing::from_keys(Some(key), Vec::new());
    assert_eq!(ring.decrypt_bytes(&decode_hex(V2_HEX)).unwrap(), plain);
    assert_eq!(ring.decrypt_bytes(&decode_hex(V1_HEX)).unwrap(), plain);
}

/// `BACKUP_ENCRYPTION_KEY` typed by hand may set the unused bits of its last character.
#[test]
fn a_key_with_unused_trailing_bits_is_the_same_key() {
    let canonical = BackupKey::parse("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopo=").unwrap();
    let typed = BackupKey::parse("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq=").unwrap();
    let other = BackupKey::parse("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnops=").unwrap();
    assert_eq!(typed.id(), canonical.id());
    assert_ne!(typed.id(), other.id());
}
