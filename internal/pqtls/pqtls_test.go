package pqtls

import (
	"crypto/tls"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
)

func newServer(t *testing.T, cfg *tls.Config) *httptest.Server {
	t.Helper()
	server := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !IsPostQuantumGroup(r.TLS.CurveID) {
			w.Header().Set("X-Classical", "1")
		}
	}))
	server.TLS = cfg
	server.StartTLS()
	t.Cleanup(server.Close)
	return server
}

func clientFor(server *httptest.Server, cfg *tls.Config) *http.Client {
	base := server.Client().Transport.(*http.Transport).TLSClientConfig
	cfg.RootCAs = base.RootCAs
	return &http.Client{Transport: &http.Transport{TLSClientConfig: cfg}}
}

func classicalOnly() *tls.Config {
	return &tls.Config{MinVersion: tls.VersionTLS13, CurvePreferences: []tls.CurveID{tls.X25519, tls.CurveP256}}
}

func TestStrictIsDefault(t *testing.T) {
	t.Setenv("PQ_STRICT", "")
	if !Strict() {
		t.Fatal("strict mode must be the default")
	}
	t.Setenv("PQ_STRICT", "false")
	if Strict() {
		t.Fatal("PQ_STRICT=false must disable strict mode")
	}
}

func TestPostQuantumHandshake(t *testing.T) {
	t.Setenv("PQ_STRICT", "true")
	server := newServer(t, ServerConfig(true))
	resp, err := clientFor(server, ClientConfig()).Get(server.URL)
	if err != nil {
		t.Fatalf("post-quantum handshake failed: %v", err)
	}
	resp.Body.Close()
	if resp.Header.Get("X-Classical") != "" {
		t.Fatal("server negotiated a classical group")
	}
}

func TestStrictServerRefusesClassicalClient(t *testing.T) {
	server := newServer(t, ServerConfig(true))
	if _, err := clientFor(server, classicalOnly()).Get(server.URL); err == nil {
		t.Fatal("strict server accepted a classical-only client")
	}
}

func TestStrictClientRefusesClassicalServer(t *testing.T) {
	t.Setenv("PQ_STRICT", "true")
	server := newServer(t, classicalOnly())
	_, err := clientFor(server, ClientConfig()).Get(server.URL)
	if !errors.Is(err, ErrClassicalKeyExchange) {
		t.Fatalf("expected ErrClassicalKeyExchange, got %v", err)
	}
}

func TestNonStrictAllowsClassicalFallback(t *testing.T) {
	t.Setenv("PQ_STRICT", "false")
	server := newServer(t, ServerConfig(false))
	resp, err := clientFor(server, classicalOnly()).Get(server.URL)
	if err != nil {
		t.Fatalf("non-strict server refused classical client: %v", err)
	}
	resp.Body.Close()
	resp, err = clientFor(server, ClientConfig()).Get(server.URL)
	if err != nil {
		t.Fatalf("hybrid client failed against non-strict server: %v", err)
	}
	resp.Body.Close()
	if resp.Header.Get("X-Classical") != "" {
		t.Fatal("hybrid client and server must still prefer ML-KEM")
	}
}

func TestStrictRefusesTLS12(t *testing.T) {
	server := newServer(t, ServerConfig(true))
	legacy := &tls.Config{MaxVersion: tls.VersionTLS12}
	if _, err := clientFor(server, legacy).Get(server.URL); err == nil {
		t.Fatal("TLS 1.2 must be refused")
	}
}

func TestHardenClientKeepsExistingVerification(t *testing.T) {
	called := false
	cfg := &tls.Config{ServerName: "db.example", VerifyConnection: func(tls.ConnectionState) error { called = true; return nil }}
	HardenClient(cfg)
	if cfg.ServerName != "db.example" || cfg.MinVersion != tls.VersionTLS13 {
		t.Fatal("HardenClient must keep the server name and require TLS 1.3")
	}
	t.Setenv("PQ_STRICT", "true")
	if err := cfg.VerifyConnection(tls.ConnectionState{CurveID: tls.X25519MLKEM768}); err != nil || !called {
		t.Fatalf("existing verification must run first, err=%v", err)
	}
	if err := cfg.VerifyConnection(tls.ConnectionState{CurveID: tls.X25519}); !errors.Is(err, ErrClassicalKeyExchange) {
		t.Fatalf("classical group must be refused, got %v", err)
	}
}

func TestTransportOf(t *testing.T) {
	cases := []struct {
		state     *tls.ConnectionState
		forwarded bool
		want      string
	}{
		{&tls.ConnectionState{CurveID: tls.X25519MLKEM768}, false, "post-quantum"},
		{&tls.ConnectionState{CurveID: tls.X25519}, true, "classical"},
		{nil, true, "proxy"},
		{nil, false, "plaintext"},
	}
	for _, c := range cases {
		if got := TransportOf(c.state, c.forwarded).Mode; got != c.want {
			t.Errorf("TransportOf(%v, %v) = %s, want %s", c.state, c.forwarded, got, c.want)
		}
	}
}
