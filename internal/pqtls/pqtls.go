// Package pqtls is the post-quantum transport policy shared by every network
// client and server in JellyTrack.
package pqtls

import (
	"crypto/tls"
	"errors"
	"net/http"
	"os"
	"strings"
)

// Post-quantum transport policy.
//
// Every TLS connection made or accepted by JellyTrack is TLS 1.3 and uses a
// hybrid ML-KEM key exchange (FIPS 203 combined with a classical curve). The
// hybrid keeps classical security if ML-KEM were ever broken, and protects
// recorded traffic against a future quantum computer ("harvest now, decrypt
// later"). Symmetric encryption (AES-256-GCM / ChaCha20-Poly1305) is already
// quantum resistant at these key sizes.
//
// Strict mode is the default: a peer that cannot negotiate a post-quantum
// group is refused. PQ_STRICT=false allows a classical fallback for peers that
// are not ready yet; the fallback is logged by callers through Strict.

// ErrClassicalKeyExchange is returned when a peer only negotiated a classical
// (quantum-vulnerable) key exchange while strict mode is on.
var ErrClassicalKeyExchange = errors.New("post-quantum key exchange required: peer negotiated a classical group (set PQ_STRICT=false to allow it temporarily)")

var postQuantumGroups = []tls.CurveID{tls.X25519MLKEM768, tls.SecP256r1MLKEM768, tls.SecP384r1MLKEM1024}
var classicalGroups = []tls.CurveID{tls.X25519, tls.CurveP256, tls.CurveP384}

// Strict reports whether classical-only key exchange is refused. It is read
// at handshake time, so .env files loaded after startup still apply.
func Strict() bool {
	switch strings.ToLower(strings.TrimSpace(os.Getenv("PQ_STRICT"))) {
	case "false", "0", "no", "off":
		return false
	}
	return true
}

// IsPostQuantumGroup reports whether a negotiated TLS group is a hybrid
// ML-KEM group.
func IsPostQuantumGroup(id tls.CurveID) bool {
	for _, group := range postQuantumGroups {
		if id == group {
			return true
		}
	}
	return false
}

func groups(strict bool) []tls.CurveID {
	out := append([]tls.CurveID{}, postQuantumGroups...)
	if !strict {
		out = append(out, classicalGroups...)
	}
	return out
}

func verifyPostQuantum(state tls.ConnectionState) error {
	if Strict() && !IsPostQuantumGroup(state.CurveID) {
		return ErrClassicalKeyExchange
	}
	return nil
}

// ClientConfig is the TLS configuration for every outbound connection
// (Jellyfin, OIDC, Discord, PostgreSQL). Classical groups are offered only so
// that non-strict mode can fall back; VerifyConnection enforces strict mode on
// the negotiated group after certificate verification.
func ClientConfig() *tls.Config {
	return &tls.Config{
		MinVersion:       tls.VersionTLS13,
		CurvePreferences: groups(false),
		VerifyConnection: verifyPostQuantum,
	}
}

// HardenClient applies the post-quantum policy to an existing client TLS
// configuration (for example one built by a database driver) while keeping its
// server name and root certificates.
func HardenClient(cfg *tls.Config) {
	if cfg == nil {
		return
	}
	cfg.MinVersion = tls.VersionTLS13
	cfg.CurvePreferences = groups(false)
	previous := cfg.VerifyConnection
	cfg.VerifyConnection = func(state tls.ConnectionState) error {
		if previous != nil {
			if err := previous(state); err != nil {
				return err
			}
		}
		return verifyPostQuantum(state)
	}
}

// HardenTransport applies the post-quantum client policy to an HTTP transport.
func HardenTransport(transport *http.Transport) {
	if transport.TLSClientConfig == nil {
		transport.TLSClientConfig = ClientConfig()
		return
	}
	HardenClient(transport.TLSClientConfig)
}

// HardenDefaultTransport applies the policy to http.DefaultTransport so that
// libraries using http.DefaultClient (go-oidc, oauth2) follow it too.
func HardenDefaultTransport() {
	if transport, ok := http.DefaultTransport.(*http.Transport); ok {
		HardenTransport(transport)
	}
}

// ServerConfig is the configuration for JellyTrack's own HTTPS listener. In
// strict mode only hybrid ML-KEM groups are advertised, so a client without
// post-quantum support fails the handshake instead of silently downgrading.
func ServerConfig(strict bool) *tls.Config {
	cfg := &tls.Config{
		MinVersion:       tls.VersionTLS13,
		CurvePreferences: groups(strict),
	}
	if strict {
		cfg.VerifyConnection = verifyPostQuantum
	}
	return cfg
}

// Transport describes how a request reached JellyTrack, for the admin view.
// Behind a reverse proxy the negotiated group is not visible here: "proxy"
// means HTTPS ended at the proxy, which must enforce ML-KEM itself.
type Transport struct {
	Mode  string `json:"mode"` // post-quantum, classical, proxy or plaintext
	Group string `json:"group,omitempty"`
}

func TransportOf(state *tls.ConnectionState, forwardedHTTPS bool) Transport {
	switch {
	case state != nil && IsPostQuantumGroup(state.CurveID):
		return Transport{Mode: "post-quantum", Group: state.CurveID.String()}
	case state != nil:
		return Transport{Mode: "classical", Group: state.CurveID.String()}
	case forwardedHTTPS:
		return Transport{Mode: "proxy"}
	}
	return Transport{Mode: "plaintext"}
}
