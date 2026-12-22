package auth

import (
	"crypto/rand"
	"crypto/rsa"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/go-jose/go-jose/v4"
	"github.com/maelmoreau21/jellytrack/internal/jellyfin"
)

// A user who renames their provider profile to "Admin" must not become a
// Jellyfin administrator, nor inherit a global grant of that account.
func TestOIDCDisplayNameCannotGrantAdministration(t *testing.T) {
	key, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	signer, err := jose.NewSigner(jose.SigningKey{Algorithm: jose.RS256, Key: jose.JSONWebKey{Key: key, KeyID: "key1"}}, nil)
	if err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		name, login, usernameClaim, grants, role string
	}{
		{"renamed profile", "eve", "", `[]`, "user"},
		{"renamed profile with a global grant on the target", "eve", "", `[{"serverId":"s1","userId":"admin-id"}]`, "user"},
		{"real login name", "admin", "", `[]`, "server_admin"},
		{"real login name with a global grant", "admin", "", `[{"serverId":"s1","userId":"admin-id"}]`, "super_admin"},
		{"name vouched for by the operator", "eve", "name", `[]`, "server_admin"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			m, db := testManager(t)
			admin := jellyfin.AuthenticatedUser{ID: "admin-id", Name: "Admin"}
			admin.Policy.IsAdministrator = true
			admin.Policy.AuthenticationProviderID = jellyfin.LDAPAuthenticationProvider
			jf := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				json.NewEncoder(w).Encode([]jellyfin.AuthenticatedUser{admin})
			}))
			defer jf.Close()
			if _, err := db.Exec(`INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','One',?,'key')`, jf.URL); err != nil {
				t.Fatal(err)
			}
			var issuer, token string
			idp := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				w.Header().Set("Content-Type", "application/json")
				switch r.URL.Path {
				case "/.well-known/openid-configuration":
					json.NewEncoder(w).Encode(map[string]any{"issuer": issuer, "authorization_endpoint": issuer + "/authorize", "token_endpoint": issuer + "/token", "jwks_uri": issuer + "/jwks", "id_token_signing_alg_values_supported": []string{"RS256"}})
				case "/jwks":
					json.NewEncoder(w).Encode(jose.JSONWebKeySet{Keys: []jose.JSONWebKey{{Key: &key.PublicKey, KeyID: "key1", Algorithm: "RS256", Use: "sig"}}})
				case "/token":
					json.NewEncoder(w).Encode(map[string]any{"access_token": "opaque", "token_type": "Bearer", "id_token": token})
				default:
					w.WriteHeader(404)
				}
			}))
			defer idp.Close()
			issuer = idp.URL
			raw, _ := json.Marshal(map[string]any{"iss": issuer, "aud": "test-client", "sub": "subject", "exp": time.Now().Add(time.Hour).Unix(), "iat": time.Now().Unix(), "nonce": "nonce", "name": "Admin", "preferred_username": tc.login})
			signed, err := signer.Sign(raw)
			if err != nil {
				t.Fatal(err)
			}
			if token, err = signed.CompactSerialize(); err != nil {
				t.Fatal(err)
			}
			for name, value := range map[string]string{
				"JELLYFIN_URL": "", "OIDC_ENABLED": "true", "OIDC_ISSUER": issuer, "OIDC_CLIENT_ID": "test-client",
				"OIDC_USER_GROUP": "", "OIDC_ADMIN_GROUP": "", "OIDC_USERNAME_CLAIM": tc.usernameClaim, "JELLYTRACK_SUPER_ADMIN_IDENTITIES": tc.grants,
			} {
				t.Setenv(name, value)
			}
			req := httptest.NewRequest("GET", "http://localhost/api/auth/callback/oidc?state=state&code=code", nil)
			req.AddCookie(&http.Cookie{Name: oidcFlowCookie, Value: "state.nonce.verifier"})
			w := httptest.NewRecorder()
			m.oidcCallback(w, req)
			if location := w.Header().Get("Location"); location != "/" {
				t.Fatalf("login refused: %s", location)
			}
			for _, cookie := range w.Result().Cookies() {
				if cookie.Name == cookieName {
					req.AddCookie(cookie)
				}
			}
			p, ok := m.authenticate(req)
			if !ok || p.JellyfinUserID != "admin-id" || p.Role != tc.role {
				t.Fatalf("role=%s want %s (%+v, authenticated=%v)", p.Role, tc.role, p, ok)
			}
		})
	}
}
