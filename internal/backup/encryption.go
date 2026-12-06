package backup

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"crypto/sha256"
	"database/sql"
	"encoding/base64"
	"errors"
	"fmt"
	"os"
	"strings"
)

// Encrypted backup formats. AES-256-GCM is quantum resistant at this key size
// (Grover's algorithm leaves 128-bit security).
//
//	v2: "JELLYTRACK-BACKUP-2\n" | key id (8 bytes) | nonce | ciphertext+tag
//	    AAD = magic | key id. The key id lets restores pick the right key
//	    after a rotation, and lets reencrypt-backup migrate old archives.
//	v1: "JELLYTRACK-BACKUP-1\n" | nonce | ciphertext+tag, AAD = magic.
//	    Read only; every known key is tried.
var (
	encryptedMagic = []byte("JELLYTRACK-BACKUP-2\n")
	legacyMagic    = []byte("JELLYTRACK-BACKUP-1\n")
)

const keyIDSize = 8

var errNoBackupKey = errors.New("BACKUP_ENCRYPTION_KEY must be a base64 encoded 32 byte key")

type backupKey struct {
	id   []byte
	aead cipher.AEAD
}

func parseBackupKey(raw string) (backupKey, error) {
	key, err := base64.StdEncoding.DecodeString(strings.TrimSpace(raw))
	if err != nil || len(key) != 32 {
		return backupKey{}, errNoBackupKey
	}
	block, err := aes.NewCipher(key)
	if err != nil {
		return backupKey{}, err
	}
	aead, err := cipher.NewGCM(block)
	if err != nil {
		return backupKey{}, err
	}
	// The id is a hash of the key, not secret material: it only tells keys apart.
	sum := sha256.Sum256(append([]byte("JellyTrack backup key id\x00"), key...))
	return backupKey{id: sum[:keyIDSize], aead: aead}, nil
}

func currentBackupKey() (backupKey, error) {
	return parseBackupKey(os.Getenv("BACKUP_ENCRYPTION_KEY"))
}

// knownBackupKeys returns the current key first, then the retired keys listed
// in BACKUP_ENCRYPTION_PREVIOUS_KEYS (comma separated), for restores only.
func knownBackupKeys() ([]backupKey, error) {
	var keys []backupKey
	if current, err := currentBackupKey(); err == nil {
		keys = append(keys, current)
	}
	for _, raw := range strings.Split(os.Getenv("BACKUP_ENCRYPTION_PREVIOUS_KEYS"), ",") {
		if strings.TrimSpace(raw) == "" {
			continue
		}
		key, err := parseBackupKey(raw)
		if err != nil {
			return nil, fmt.Errorf("BACKUP_ENCRYPTION_PREVIOUS_KEYS: %w", err)
		}
		keys = append(keys, key)
	}
	if len(keys) == 0 {
		return nil, errNoBackupKey
	}
	return keys, nil
}

// CreateEncryptedBackup is the only export path that includes credentials.
// The operator keeps the independent encryption key outside the archive.
func CreateEncryptedBackup(ctx context.Context, db *sql.DB, driver string) ([]byte, error) {
	if err := EncryptionAvailable(); err != nil {
		return nil, err
	}
	plain, err := createZipBackup(ctx, db, driver, true)
	if err != nil {
		return nil, err
	}
	return EncryptBackupBytes(plain)
}

func EncryptionAvailable() error { _, err := currentBackupKey(); return err }

// IsEncryptedBackup reports whether data uses a JellyTrack encrypted format.
func IsEncryptedBackup(data []byte) bool {
	return bytes.HasPrefix(data, encryptedMagic) || bytes.HasPrefix(data, legacyMagic)
}

func EncryptBackupBytes(plain []byte) ([]byte, error) {
	key, err := currentBackupKey()
	if err != nil {
		return nil, err
	}
	nonce := make([]byte, key.aead.NonceSize())
	if _, err = rand.Read(nonce); err != nil {
		return nil, err
	}
	header := append(append([]byte{}, encryptedMagic...), key.id...)
	out := append(append([]byte{}, header...), nonce...)
	return key.aead.Seal(out, nonce, plain, header), nil
}

func DecryptBackupBytes(data []byte) ([]byte, error) {
	if !IsEncryptedBackup(data) {
		return nil, fmt.Errorf("not an encrypted JellyTrack backup")
	}
	return decryptBackup(data)
}

// ReencryptBackupBytes opens an archive with any known key (current or
// previous) and seals it again with the current key in the v2 format.
func ReencryptBackupBytes(data []byte) ([]byte, error) {
	plain, err := DecryptBackupBytes(data)
	if err != nil {
		return nil, err
	}
	return EncryptBackupBytes(plain)
}

func decryptBackup(buffer []byte) ([]byte, error) {
	if !IsEncryptedBackup(buffer) {
		return buffer, nil
	}
	keys, err := knownBackupKeys()
	if err != nil {
		return nil, err
	}
	if bytes.HasPrefix(buffer, encryptedMagic) {
		if len(buffer) < len(encryptedMagic)+keyIDSize {
			return nil, fmt.Errorf("truncated encrypted backup")
		}
		header := buffer[:len(encryptedMagic)+keyIDSize]
		id := header[len(encryptedMagic):]
		for _, key := range keys {
			if bytes.Equal(key.id, id) {
				return openSealed(key.aead, header, buffer[len(header):])
			}
		}
		return nil, fmt.Errorf("encrypted backup uses an unknown key: add it to BACKUP_ENCRYPTION_PREVIOUS_KEYS")
	}
	for _, key := range keys {
		if plain, err := openSealed(key.aead, legacyMagic, buffer[len(legacyMagic):]); err == nil {
			return plain, nil
		}
	}
	return nil, fmt.Errorf("encrypted backup authentication failed")
}

func openSealed(aead cipher.AEAD, header, payload []byte) ([]byte, error) {
	if len(payload) < aead.NonceSize()+aead.Overhead() {
		return nil, fmt.Errorf("truncated encrypted backup")
	}
	plain, err := aead.Open(nil, payload[:aead.NonceSize()], payload[aead.NonceSize():], header)
	if err != nil {
		return nil, fmt.Errorf("encrypted backup authentication failed")
	}
	return plain, nil
}

func redactSettings(settings map[string]any) {
	for _, key := range []string{"pluginApiKey", "pluginPreviousApiKey", "discordWebhookUrl", "ssoSettings"} {
		delete(settings, key)
	}
}
