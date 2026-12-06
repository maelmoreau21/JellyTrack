package database

import (
	"context"
	"crypto/tls"
	"errors"
	"os"
	"testing"
	"time"

	"github.com/jackc/pgx/v5/stdlib"
	"github.com/maelmoreau21/jellytrack/internal/pqtls"
)

// Real PostgreSQL servers, started by CI (see .github/workflows/ci.yml):
//   JELLYTRACK_TEST_POSTGRES_PQ_URL        ssl_groups = 'X25519MLKEM768'
//   JELLYTRACK_TEST_POSTGRES_CLASSICAL_URL ssl_groups = 'X25519'
// Both use sslmode=require so a refused handshake cannot fall back to plaintext.

func negotiatedGroup(t *testing.T, dsn string) (tls.CurveID, error) {
	t.Helper()
	db, err := openPostgres(dsn)
	if err != nil {
		return 0, err
	}
	defer db.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	conn, err := db.Conn(ctx)
	if err != nil {
		return 0, err
	}
	defer conn.Close()
	var group tls.CurveID
	err = conn.Raw(func(driverConn any) error {
		tlsConn, ok := driverConn.(*stdlib.Conn).Conn().PgConn().Conn().(*tls.Conn)
		if !ok {
			return errors.New("connection is not TLS")
		}
		group = tlsConn.ConnectionState().CurveID
		return nil
	})
	return group, err
}

func TestPostgresPostQuantumTLS(t *testing.T) {
	dsn := os.Getenv("JELLYTRACK_TEST_POSTGRES_PQ_URL")
	if dsn == "" {
		t.Skip("JELLYTRACK_TEST_POSTGRES_PQ_URL not set")
	}
	t.Setenv("PQ_STRICT", "true")
	group, err := negotiatedGroup(t, dsn)
	if err != nil {
		t.Fatalf("strict post-quantum connection failed: %v", err)
	}
	if !pqtls.IsPostQuantumGroup(group) {
		t.Fatalf("negotiated %s, want a hybrid ML-KEM group", group)
	}
}

func TestPostgresClassicalTLSIsRefusedInStrictMode(t *testing.T) {
	dsn := os.Getenv("JELLYTRACK_TEST_POSTGRES_CLASSICAL_URL")
	if dsn == "" {
		t.Skip("JELLYTRACK_TEST_POSTGRES_CLASSICAL_URL not set")
	}
	t.Setenv("PQ_STRICT", "true")
	if _, err := negotiatedGroup(t, dsn); err == nil || !errors.Is(err, pqtls.ErrClassicalKeyExchange) {
		t.Fatalf("strict mode must refuse a classical PostgreSQL handshake, got %v", err)
	}
	t.Setenv("PQ_STRICT", "false")
	if _, err := negotiatedGroup(t, dsn); err != nil {
		t.Fatalf("PQ_STRICT=false must allow the classical fallback: %v", err)
	}
}
