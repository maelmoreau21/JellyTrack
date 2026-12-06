package database

import (
	"database/sql"
	"log/slog"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/stdlib"
	"github.com/maelmoreau21/jellytrack/internal/pqtls"
)

// openPostgres opens PostgreSQL with the post-quantum TLS policy on every
// TLS attempt (sslmode=require, verify-ca, verify-full, and the TLS leg of
// prefer/allow). PostgreSQL 18 built with OpenSSL 3.5+ needs
// ssl_groups = 'X25519MLKEM768:X25519' for strict mode to succeed.
func openPostgres(dsn string) (*sql.DB, error) {
	cfg, err := pgx.ParseConfig(dsn)
	if err != nil {
		return nil, err
	}
	pqtls.HardenClient(cfg.TLSConfig)
	plaintextAllowed := cfg.TLSConfig == nil
	for _, fallback := range cfg.Fallbacks {
		pqtls.HardenClient(fallback.TLSConfig)
		plaintextAllowed = plaintextAllowed || fallback.TLSConfig == nil
	}
	if plaintextAllowed {
		// sslmode=disable/allow/prefer: a refused or downgraded TLS attempt
		// falls back to plaintext. Acceptable only on a private Docker network.
		slog.Warn("PostgreSQL connection may be unencrypted; use sslmode=verify-full for a remote database")
	}
	return stdlib.OpenDB(*cfg), nil
}
