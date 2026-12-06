package main

import (
	"net/http"
	"net/http/httptest"
	"net/url"
	"testing"

	"github.com/maelmoreau21/jellytrack/internal/pqtls"
)

// The container healthcheck must keep working when native HTTPS is enabled in
// strict post-quantum mode.
func TestHealthcheckOverPostQuantumTLS(t *testing.T) {
	ts := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/api/health" || !pqtls.IsPostQuantumGroup(r.TLS.CurveID) {
			http.Error(w, "unexpected", http.StatusTeapot)
			return
		}
		w.WriteHeader(http.StatusOK)
	}))
	ts.TLS = pqtls.ServerConfig(true)
	ts.StartTLS()
	defer ts.Close()
	u, _ := url.Parse(ts.URL)

	t.Setenv("PORT", u.Port())
	t.Setenv("JELLYTRACK_SECRET", "super-secret-at-least-32-chars-long!!")
	t.Setenv("DATABASE_DRIVER", "sqlite")
	t.Setenv("PQ_STRICT", "true")
	t.Setenv("TLS_CERT_FILE", "unused-by-healthcheck.pem")
	t.Setenv("TLS_KEY_FILE", "unused-by-healthcheck.key")

	if err := healthcheck(); err != nil {
		t.Fatalf("healthcheck over post-quantum TLS failed: %v", err)
	}
}
