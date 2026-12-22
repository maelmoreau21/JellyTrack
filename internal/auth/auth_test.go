package auth

import (
	"bytes"
	"context"
	"crypto/tls"
	"database/sql"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"testing"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/config"
	"github.com/maelmoreau21/jellytrack/internal/database"
)

func testManager(t *testing.T) (*Manager, *sql.DB) {
	t.Helper()
	t.Setenv("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef")
	t.Setenv("JELLYTRACK_LOCAL_ADMIN_USER", "admin")
	t.Setenv("JELLYTRACK_LOCAL_ADMIN_PASSWORD", "A-strong-passphrase-2026!")
	db, err := database.Open(context.Background(), config.Config{DatabaseDriver: "sqlite", DatabasePath: filepath.Join(t.TempDir(), "auth.db")})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })
	return New(db, "sqlite"), db
}

func TestStableUserIDPreservesDistinctUsersAndHandlesShortIDs(t *testing.T) {
	if stableUserID("server-prefix-123", "alice") == stableUserID("server-prefix-123", "bob") {
		t.Fatal("user IDs collide on shared server prefix")
	}
	if stableUserID("s", "u") == "" {
		t.Fatal("short identifiers were not supported")
	}
}
func TestLoginAndCSRFProtectedLogout(t *testing.T) {
	m, _ := testManager(t)
	body, _ := json.Marshal(map[string]string{"username": "admin", "password": "A-strong-passphrase-2026!"})
	req := httptest.NewRequest("POST", "/api/auth/login", bytes.NewReader(body))
	req.Host = "localhost:3000"
	req.Header.Set("Origin", "http://localhost:3000")
	w := httptest.NewRecorder()
	m.login(w, req)
	if w.Code != 200 {
		t.Fatalf("login status %d: %s", w.Code, w.Body.String())
	}
	var result Principal
	if err := json.Unmarshal(w.Body.Bytes(), &result); err != nil {
		t.Fatal(err)
	}
	cookies := w.Result().Cookies()
	if len(cookies) != 1 || !cookies[0].HttpOnly || cookies[0].Secure || cookies[0].SameSite != http.SameSiteLaxMode || cookies[0].MaxAge != 24*3600 {
		t.Fatalf("cookie attributes: %#v", cookies)
	}
	httpsReq := httptest.NewRequest("POST", "/api/auth/login", bytes.NewReader(body))
	httpsReq.TLS = &tls.ConnectionState{}
	httpsReq.Host = "jellytrack.example.com"
	httpsReq.Header.Set("Origin", "https://jellytrack.example.com")
	httpsW := httptest.NewRecorder()
	m.login(httpsW, httpsReq)
	httpsCookies := httpsW.Result().Cookies()
	if len(httpsCookies) != 1 || !httpsCookies[0].Secure {
		t.Fatalf("expected Secure cookie over HTTPS, got %#v", httpsCookies)
	}
	logout := httptest.NewRequest("POST", "/api/auth/logout", nil)
	logout.Host = req.Host
	logout.Header.Set("Origin", req.Header.Get("Origin"))
	logout.Header.Set("X-CSRF-Token", result.CSRFToken)
	logout.AddCookie(cookies[0])
	out := httptest.NewRecorder()
	m.logout(out, logout)
	if out.Code != 200 {
		t.Fatalf("logout status %d: %s", out.Code, out.Body.String())
	}
}
func TestRememberMeSetsThirtyDayPersistentCookie(t *testing.T) {
	m, _ := testManager(t)
	body, _ := json.Marshal(map[string]any{"username": "admin", "password": "A-strong-passphrase-2026!", "rememberMe": true})
	req := httptest.NewRequest("POST", "/api/auth/login", bytes.NewReader(body))
	req.Host = "localhost:3000"
	req.Header.Set("Origin", "http://localhost:3000")
	w := httptest.NewRecorder()
	m.login(w, req)
	if w.Code != 200 {
		t.Fatalf("login status %d: %s", w.Code, w.Body.String())
	}
	cookies := w.Result().Cookies()
	if len(cookies) != 1 {
		t.Fatalf("expected 1 cookie, got %d", len(cookies))
	}
	if cookies[0].MaxAge != 30*24*3600 {
		t.Fatalf("expected 30d MaxAge=%d, got %d", 30*24*3600, cookies[0].MaxAge)
	}
	if time.Until(cookies[0].Expires) < 29*24*time.Hour {
		t.Fatalf("expected ~30d Expires, got %v", cookies[0].Expires)
	}
	checkReq := httptest.NewRequest("GET", "/api/auth/me", nil)
	checkReq.AddCookie(cookies[0])
	if _, ok := m.authenticate(checkReq); !ok {
		t.Fatal("expected rememberMe session to authenticate")
	}
}

func TestWeakAdminPasswordDisablesLocalLogin(t *testing.T) {
	t.Setenv("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef")
	t.Setenv("JELLYTRACK_LOCAL_ADMIN_USER", "admin")
	t.Setenv("JELLYTRACK_LOCAL_ADMIN_PASSWORD", "password")
	db, err := database.Open(context.Background(), config.Config{DatabaseDriver: "sqlite", DatabasePath: filepath.Join(t.TempDir(), "auth.db")})
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	m := New(db, "sqlite")
	req := httptest.NewRequest("POST", "/api/auth/login", bytes.NewBufferString(`{"username":"admin","password":"password"}`))
	req.Host = "localhost"
	req.Header.Set("Origin", "http://localhost")
	w := httptest.NewRecorder()
	m.login(w, req)
	if w.Code != 503 {
		t.Fatalf("status=%d expected configuration refusal", w.Code)
	}
}

func TestAdminMiddlewareEnforcesRole(t *testing.T) {
	m, _ := testManager(t)

	// Create user session and admin session
	userReq := httptest.NewRequest("GET", "/", nil)
	userRec := httptest.NewRecorder()
	userCSRF, err := m.createSession(userRec, userReq, "regular_user", "user")
	if err != nil {
		t.Fatal(err)
	}
	_ = userCSRF
	userCookie := userRec.Result().Cookies()[0]

	adminReq := httptest.NewRequest("GET", "/", nil)
	adminRec := httptest.NewRecorder()
	adminCSRF, err := m.createSession(adminRec, adminReq, "admin_user", "admin")
	if err != nil {
		t.Fatal(err)
	}
	_ = adminCSRF
	adminCookie := adminRec.Result().Cookies()[0]

	protectedHandler := m.AdminMiddleware(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusOK)
		w.Write([]byte("admin-ok"))
	}))

	// User role access should return 403 Forbidden
	reqUser := httptest.NewRequest("GET", "/api/admin/test", nil)
	reqUser.AddCookie(userCookie)
	wUser := httptest.NewRecorder()
	protectedHandler.ServeHTTP(wUser, reqUser)
	if wUser.Code != http.StatusForbidden {
		t.Fatalf("expected 403 for user role, got %d", wUser.Code)
	}

	// Admin role access should succeed
	reqAdmin := httptest.NewRequest("GET", "/api/admin/test", nil)
	reqAdmin.AddCookie(adminCookie)
	wAdmin := httptest.NewRecorder()
	protectedHandler.ServeHTTP(wAdmin, reqAdmin)
	if wAdmin.Code != http.StatusOK {
		t.Fatalf("expected 200 for admin role, got %d", wAdmin.Code)
	}
}

func TestCSRFProtectionRejectsInvalidToken(t *testing.T) {
	m, _ := testManager(t)
	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/", nil)
	_, err := m.createSession(rec, req, "admin", "admin")
	if err != nil {
		t.Fatal(err)
	}
	cookie := rec.Result().Cookies()[0]

	postHandler := m.Middleware(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusOK)
	}))

	// POST without CSRF token should return 403
	postReq := httptest.NewRequest("POST", "/api/test", nil)
	postReq.Host = "localhost:3000"
	postReq.Header.Set("Origin", "http://localhost:3000")
	postReq.AddCookie(cookie)
	w := httptest.NewRecorder()
	postHandler.ServeHTTP(w, postReq)
	if w.Code != http.StatusForbidden {
		t.Fatalf("expected 403 for missing CSRF token, got %d", w.Code)
	}
}

func TestAuthEndpoints(t *testing.T) {
	m, _ := testManager(t)
	mux := http.NewServeMux()
	m.Routes(mux)

	// GET /api/auth/csrf without session
	reqCSRF := httptest.NewRequest("GET", "/api/auth/csrf", nil)
	wCSRF := httptest.NewRecorder()
	mux.ServeHTTP(wCSRF, reqCSRF)
	if wCSRF.Code != 200 {
		t.Fatalf("expected 200 for csrf, got %d", wCSRF.Code)
	}

	// GET /api/auth/providers
	reqProv := httptest.NewRequest("GET", "/api/auth/providers", nil)
	wProv := httptest.NewRecorder()
	mux.ServeHTTP(wProv, reqProv)
	if wProv.Code != 200 {
		t.Fatalf("expected 200 for providers, got %d", wProv.Code)
	}

	// GET /api/auth/session without session should return 200 with empty json
	reqSess := httptest.NewRequest("GET", "/api/auth/session", nil)
	wSess := httptest.NewRecorder()
	mux.ServeHTTP(wSess, reqSess)
	if wSess.Code != 200 {
		t.Fatalf("expected 200 for empty session, got %d", wSess.Code)
	}

	// Login and test session with cookie
	rec := httptest.NewRecorder()
	loginReq := httptest.NewRequest("GET", "/", nil)
	_, err := m.createSession(rec, loginReq, "testuser", "user")
	if err != nil {
		t.Fatal(err)
	}
	cookie := rec.Result().Cookies()[0]

	reqSessAuth := httptest.NewRequest("GET", "/api/auth/session", nil)
	reqSessAuth.AddCookie(cookie)
	wSessAuth := httptest.NewRecorder()
	mux.ServeHTTP(wSessAuth, reqSessAuth)
	if wSessAuth.Code != 200 {
		t.Fatalf("expected 200 for authenticated session, got %d", wSessAuth.Code)
	}
	var sessData struct {
		User struct {
			Name    string `json:"name"`
			Role    string `json:"role"`
			IsAdmin bool   `json:"isAdmin"`
		} `json:"user"`
	}
	if err := json.Unmarshal(wSessAuth.Body.Bytes(), &sessData); err != nil {
		t.Fatal(err)
	}
	if sessData.User.Name != "testuser" || sessData.User.Role != "user" || sessData.User.IsAdmin {
		t.Fatalf("unexpected session data: %+v", sessData)
	}
}

func TestRevokedSessionRejected(t *testing.T) {
	m, db := testManager(t)

	// Create session
	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/", nil)
	_, err := m.createSession(rec, req, "revoked_user", "admin")
	if err != nil {
		t.Fatal(err)
	}
	cookie := rec.Result().Cookies()[0]

	// Verify session works before revocation
	authReq := httptest.NewRequest("GET", "/api/auth/me", nil)
	authReq.AddCookie(cookie)
	p, ok := m.authenticate(authReq)
	if !ok || p.Username != "revoked_user" {
		t.Fatal("expected valid authentication before revocation")
	}

	// Revoke sessions via GlobalSettings
	futureRevoke := time.Now().UTC().Add(1 * time.Second).Format(time.RFC3339Nano)
	_, err = db.Exec(`INSERT INTO "GlobalSettings" ("id","authSessionsRevokedAt") VALUES ('global',?) ON CONFLICT("id") DO UPDATE SET "authSessionsRevokedAt"=excluded."authSessionsRevokedAt"`, futureRevoke)
	if err != nil {
		t.Fatal(err)
	}

	// Now authenticate should reject
	_, ok = m.authenticate(authReq)
	if ok {
		t.Fatal("expected session to be rejected after revocation")
	}
}

func TestSessionIsRefusedWhenRevocationCannotBeChecked(t *testing.T) {
	m, db := testManager(t)
	rec := httptest.NewRecorder()
	if _, err := m.createSession(rec, httptest.NewRequest("GET", "/", nil), "user", "admin"); err != nil {
		t.Fatal(err)
	}
	req := httptest.NewRequest("GET", "/api/auth/me", nil)
	req.AddCookie(rec.Result().Cookies()[0])
	if _, ok := m.authenticate(req); !ok {
		t.Fatal("valid session refused")
	}
	if _, err := db.Exec(`ALTER TABLE "GlobalSettings" RENAME TO "Unavailable"`); err != nil {
		t.Fatal(err)
	}
	if _, ok := m.authenticate(req); ok {
		t.Fatal("session accepted without revocation check")
	}
}

func TestReverseProxyOrigin(t *testing.T) {
	t.Setenv("TRUST_PROXY_HEADERS", "true")
	t.Setenv("TRUSTED_PROXY_CIDRS", "192.0.2.0/24")
	req := httptest.NewRequest("POST", "/api/test", nil)
	req.Host = "internal-go:8080"
	req.Header.Set("X-Forwarded-Host", "jellytrack.mydomain.com")
	req.Header.Set("Origin", "https://jellytrack.mydomain.com")

	if !SameOrigin(req) {
		t.Fatal("expected sameOrigin to return true for matching X-Forwarded-Host origin")
	}
}

func TestExtractGroupsFromClaims(t *testing.T) {
	claims := map[string]any{
		"groups":                        []any{"jellyfin-users", "media"},
		"https://goauthentik.io/groups": []any{"authentik-admins"},
		"realm_access": map[string]any{
			"roles": []any{"keycloak-user"},
		},
	}
	extracted := extractGroupsFromClaims(claims)
	wantMap := map[string]bool{"jellyfin-users": true, "media": true, "authentik-admins": true, "keycloak-user": true}
	for _, g := range extracted {
		delete(wantMap, g)
	}
	if len(wantMap) != 0 {
		t.Fatalf("missing extracted groups: %+v (extracted: %+v)", wantMap, extracted)
	}
}

func TestDetectBaseURL(t *testing.T) {
	t.Setenv("TRUST_PROXY_HEADERS", "true")
	t.Setenv("TRUSTED_PROXY_CIDRS", "192.0.2.0/24")
	t.Setenv("JELLYTRACK_URL", "https://custom.jellytrack.io")
	if u := detectBaseURL(nil); u != "https://custom.jellytrack.io" {
		t.Fatalf("expected custom URL, got %s", u)
	}

	t.Setenv("JELLYTRACK_URL", "http://localhost:3000")
	req := httptest.NewRequest("GET", "/api/auth/oidc/start", nil)
	req.Header.Set("X-Forwarded-Host", "jellytrack.nas.lan")
	req.Header.Set("X-Forwarded-Proto", "https")
	if u := detectBaseURL(req); u != "https://jellytrack.nas.lan" {
		t.Fatalf("expected proxy forwarded URL, got %s", u)
	}
}

func TestGroupClaimsAcceptScalarWithoutInventingMemberships(t *testing.T) {
	for _, tc := range []struct {
		name  string
		value any
		want  []string
	}{
		{"single group", " admins ", []string{"admins"}},
		{"name containing spaces", "media admins", []string{"media admins"}},
		{"comma is part of the name", "users,admins", []string{"users,admins"}},
		{"typed list", []string{" users ", "admins"}, []string{"users", "admins"}},
		{"invalid claim", true, nil},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got := extractGroupsFromClaims(map[string]any{"groups": tc.value})
			if len(got) != len(tc.want) {
				t.Fatalf("groups=%v want=%v", got, tc.want)
			}
			for i := range got {
				if got[i] != tc.want[i] {
					t.Fatalf("groups=%v want=%v", got, tc.want)
				}
			}
		})
	}
}

func (m *Manager) createSession(w http.ResponseWriter, r *http.Request, username, role string, rememberMe ...bool) (string, error) {
	return m.createSessionIdentity(w, r, Principal{Username: username, Role: role}, rememberMe...)
}
