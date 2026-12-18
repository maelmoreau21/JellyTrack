package backup

import (
	"archive/zip"
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"encoding/base64"
	"io"
	"path/filepath"
	"strings"
	"testing"

	"database/sql"

	"github.com/maelmoreau21/jellytrack/internal/config"
	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/testdb"
)

func TestStandardBackupRedactsSecretsAndEncryptedBackupRestoresConnections(t *testing.T) {
	ctx := context.Background()
	db, err := database.Open(ctx, config.Config{DatabaseDriver: "sqlite", DatabasePath: filepath.Join(t.TempDir(), "source.db")})
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	verifyEncryptedBackupRoundtrip(t, db, "sqlite")
}

func TestPostgresEncryptedBackupRoundtrip(t *testing.T) {
	verifyEncryptedBackupRoundtrip(t, testdb.Postgres(t), "postgres")
}

func verifyEncryptedBackupRoundtrip(t *testing.T, db *sql.DB, driver string) {
	ctx := context.Background()
	for _, q := range []string{
		`INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s','j','Server','http://server','private-server-key')`,
		`INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice')`,
		`INSERT INTO "PersonAccount"("accountId","personId","createdAt") VALUES('u','person','2025-01-01')`,
		`INSERT INTO "GlobalSettings"("id","pluginApiKey","discordWebhookUrl","ssoSettings") VALUES('global','private-plugin-key','private-webhook','{"clientSecret":"private-oidc-key"}')`,
	} {
		if _, err := db.Exec(q); err != nil {
			t.Fatal(err)
		}
	}
	genres := any(`["Drama"]`)
	if driver == "postgres" {
		genres = []string{"Drama"}
	}
	if _, err := db.Exec(database.Bind(`INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","genres","size","isAvailable") VALUES('m','s','jm','Film','Movie',?,?,0)`, driver), genres, int64(9007199254740993)); err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(`INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched") VALUES('p','s','u','m','DirectPlay',3600)`); err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(`INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs") VALUES('t','s','p','progress',0)`); err != nil {
		t.Fatal(err)
	}
	standard, err := CreateZipBackup(ctx, db, driver)
	if err != nil {
		t.Fatal(err)
	}
	zr, err := zip.NewReader(bytes.NewReader(standard), int64(len(standard)))
	if err != nil {
		t.Fatal(err)
	}
	for _, f := range zr.File {
		if f.Name == "database.sql" {
			t.Fatal("fake SQL dump remains")
		}
		r, _ := f.Open()
		content, _ := io.ReadAll(r)
		r.Close()
		if bytes.Contains(content, []byte("private-")) {
			t.Fatalf("plaintext export exposes secret in %s", f.Name)
		}
	}
	t.Setenv("BACKUP_ENCRYPTION_KEY", base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{42}, 32)))
	encrypted, err := CreateEncryptedBackup(ctx, db, driver)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.HasPrefix(encrypted, encryptedMagic) || bytes.Contains(encrypted, []byte("private-")) {
		t.Fatal("unencrypted complete export")
	}
	var target *sql.DB
	if driver == "postgres" {
		target = testdb.Postgres(t)
	} else {
		target, err = database.Open(ctx, config.Config{DatabaseDriver: "sqlite", DatabasePath: filepath.Join(t.TempDir(), "target.db")})
	}
	if err != nil {
		t.Fatal(err)
	}
	defer target.Close()
	if _, err := RestoreBackupBuffer(ctx, target, driver, encrypted, DefaultMaxBackupImportBytes); err != nil {
		t.Fatal(err)
	}
	var key, plugin, person string
	if err := target.QueryRow(`SELECT "jellyfinApiKey" FROM "Server" WHERE "id"='s'`).Scan(&key); err != nil {
		t.Fatal(err)
	}
	target.QueryRow(`SELECT "pluginApiKey" FROM "GlobalSettings"`).Scan(&plugin)
	target.QueryRow(`SELECT "personId" FROM "PersonAccount"`).Scan(&person)
	if key != "private-server-key" || plugin != "private-plugin-key" || person != "person" {
		t.Fatalf("complete restore loses data: %s %s %s", key, plugin, person)
	}
	var size int64
	var available bool
	var telemetry int
	if err := target.QueryRow(`SELECT "size","isAvailable" FROM "Media" WHERE "id"='m'`).Scan(&size, &available); err != nil {
		t.Fatal(err)
	}
	if err := target.QueryRow(`SELECT COUNT(*) FROM "TelemetryEvent" WHERE "playbackId"='p'`).Scan(&telemetry); err != nil {
		t.Fatal(err)
	}
	if size != 9007199254740993 || available || telemetry != 1 {
		t.Fatalf("snapshot lost columns or integer precision: %d %v %d", size, available, telemetry)
	}
	encrypted[len(encrypted)-1] ^= 1
	if _, err := RestoreBackupBuffer(ctx, target, driver, encrypted, DefaultMaxBackupImportBytes); err == nil {
		t.Fatal("tampered ciphertext restored")
	}
	var count int
	target.QueryRow(`SELECT COUNT(*) FROM "Server"`).Scan(&count)
	if count != 1 {
		t.Fatal("failed authentication changed target database")
	}
}

func testKey(b byte) string { return base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{b}, 32)) }

func TestBackupKeyRotation(t *testing.T) {
	plain := []byte("PK zip payload with private-secret")
	t.Setenv("BACKUP_ENCRYPTION_PREVIOUS_KEYS", "")
	t.Setenv("BACKUP_ENCRYPTION_KEY", testKey(1))
	old, err := EncryptBackupBytes(plain)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.HasPrefix(old, encryptedMagic) {
		t.Fatal("new archives must use the v2 format")
	}

	// Rotate: the old archive needs the retired key, which is now explicit.
	t.Setenv("BACKUP_ENCRYPTION_KEY", testKey(2))
	if _, err := DecryptBackupBytes(old); err == nil || !strings.Contains(err.Error(), "unknown key") {
		t.Fatalf("expected an unknown key error, got %v", err)
	}
	t.Setenv("BACKUP_ENCRYPTION_PREVIOUS_KEYS", testKey(9)+", "+testKey(1))
	got, err := DecryptBackupBytes(old)
	if err != nil || !bytes.Equal(got, plain) {
		t.Fatalf("retired key must still open old archives: %v", err)
	}

	// Re-encrypt to the current key, then retire the old key completely.
	migrated, err := ReencryptBackupBytes(old)
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv("BACKUP_ENCRYPTION_PREVIOUS_KEYS", "")
	if got, err := DecryptBackupBytes(migrated); err != nil || !bytes.Equal(got, plain) {
		t.Fatalf("migrated archive must open with the current key only: %v", err)
	}
}

func TestLegacyV1BackupStillOpens(t *testing.T) {
	plain := []byte("legacy archive")
	t.Setenv("BACKUP_ENCRYPTION_KEY", testKey(3))
	t.Setenv("BACKUP_ENCRYPTION_PREVIOUS_KEYS", testKey(4))
	// Build a v1 archive exactly as the previous release did, with the retired key.
	block, _ := aes.NewCipher(bytes.Repeat([]byte{4}, 32))
	aead, _ := cipher.NewGCM(block)
	nonce := bytes.Repeat([]byte{7}, aead.NonceSize())
	v1 := aead.Seal(append(append([]byte{}, legacyMagic...), nonce...), nonce, plain, legacyMagic)
	got, err := DecryptBackupBytes(v1)
	if err != nil || !bytes.Equal(got, plain) {
		t.Fatalf("v1 archive must open with any known key: %v", err)
	}
	tampered := append([]byte{}, v1...)
	tampered[len(tampered)-1] ^= 1
	if _, err := DecryptBackupBytes(tampered); err == nil {
		t.Fatal("tampered archive must be rejected")
	}
}

func TestInvalidPreviousKeyIsReported(t *testing.T) {
	t.Setenv("BACKUP_ENCRYPTION_KEY", testKey(5))
	t.Setenv("BACKUP_ENCRYPTION_PREVIOUS_KEYS", "not-base64")
	encrypted, err := EncryptBackupBytes([]byte("x"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := DecryptBackupBytes(encrypted); err == nil || !strings.Contains(err.Error(), "PREVIOUS_KEYS") {
		t.Fatalf("a malformed retired key must be reported, got %v", err)
	}
}
