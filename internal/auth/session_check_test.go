package auth

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/maelmoreau21/jellytrack/internal/jellyfin"
)

func TestStaleJellyfinSessionsAreRevoked(t *testing.T) {
	m, db := testManager(t)
	t.Setenv("JELLYFIN_URL", "")
	account := func(id string, admin, disabled bool) jellyfin.AuthenticatedUser {
		user := jellyfin.AuthenticatedUser{ID: id, Name: id}
		user.Policy.IsAdministrator, user.Policy.IsDisabled = admin, disabled
		return user
	}
	var answer []jellyfin.AuthenticatedUser
	status := http.StatusOK
	jf := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(status)
		json.NewEncoder(w).Encode(answer)
	}))
	defer jf.Close()
	if _, err := db.Exec(`INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','One',?,'key')`, jf.URL); err != nil {
		t.Fatal(err)
	}
	for user, role := range map[string]string{"active": "user", "disabled": "user", "removed": "user", "admin": "server_admin", "demoted": "server_admin", "oidc-subject": "user"} {
		principal := Principal{Username: user, Role: role, JellyfinUserID: user, AuthServerID: "s1", AuthMethod: "jellyfin"}
		if _, err := m.createSessionIdentity(httptest.NewRecorder(), httptest.NewRequest("GET", "/", nil), principal); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := m.createSessionIdentity(httptest.NewRecorder(), httptest.NewRequest("GET", "/", nil), Principal{Username: "local", Role: "super_admin", AuthMethod: "local-admin"}); err != nil {
		t.Fatal(err)
	}
	remaining := func() map[string]bool {
		rows, err := db.Query(`SELECT "username" FROM "AuthSession"`)
		if err != nil {
			t.Fatal(err)
		}
		defer rows.Close()
		names := map[string]bool{}
		for rows.Next() {
			var name string
			if err := rows.Scan(&name); err != nil {
				t.Fatal(err)
			}
			names[name] = true
		}
		return names
	}

	// Neither a failure nor an empty list proves that the accounts are gone.
	status = http.StatusInternalServerError
	if revoked, err := RevokeStaleSessions(context.Background(), db, "sqlite"); revoked != 0 || err == nil {
		t.Fatalf("server failure revoked %d sessions (err=%v)", revoked, err)
	}
	status = http.StatusOK
	if revoked, err := RevokeStaleSessions(context.Background(), db, "sqlite"); revoked != 0 || err != nil {
		t.Fatalf("empty list revoked %d sessions (err=%v)", revoked, err)
	}

	answer = []jellyfin.AuthenticatedUser{account("active", false, false), account("disabled", false, true), account("admin", true, false), account("demoted", false, false)}
	if revoked, err := RevokeStaleSessions(context.Background(), db, "sqlite"); revoked != 3 || err != nil {
		t.Fatalf("revoked=%d err=%v, want 3", revoked, err)
	}
	left := remaining()
	for _, name := range []string{"active", "admin", "oidc-subject", "local"} {
		if !left[name] {
			t.Errorf("session of %s was closed", name)
		}
	}
	if len(left) != 4 {
		t.Errorf("sessions left: %v", left)
	}
}

func TestOIDCNameNeverCreatesAnAccountInsteadOfARefusal(t *testing.T) {
	for _, tc := range []struct {
		name, provider, ldapOnly string
		disabled, down, known    bool
		wantID                   string
		wantErr                  error
	}{
		{name: "ldap", provider: jellyfin.LDAPAuthenticationProvider, ldapOnly: "true", known: true, wantID: "u1"},
		{name: "native account reserved for its password", provider: jellyfin.LocalAuthenticationProvider, ldapOnly: "true", known: true, wantErr: errSSOProvider},
		{name: "native account allowed", provider: jellyfin.LocalAuthenticationProvider, ldapOnly: "false", known: true, wantID: "u1"},
		{name: "server down", ldapOnly: "true", down: true, wantErr: errServerUnreachable},
		{name: "unknown everywhere", ldapOnly: "true", wantID: "oidc-subject"},
		{name: "disabled", provider: jellyfin.LDAPAuthenticationProvider, ldapOnly: "true", known: true, disabled: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			m, db := testManager(t)
			t.Setenv("JELLYFIN_URL", "")
			t.Setenv("OIDC_USERNAME_CLAIM", "")
			t.Setenv("LDAP_SSO_ONLY", tc.ldapOnly)
			jf := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if tc.down {
					w.WriteHeader(http.StatusBadGateway)
					return
				}
				users := []jellyfin.AuthenticatedUser{{ID: "other", Name: "Other"}}
				if tc.known {
					user := jellyfin.AuthenticatedUser{ID: "u1", Name: "Alice"}
					user.Policy.AuthenticationProviderID, user.Policy.IsDisabled = tc.provider, tc.disabled
					users = append(users, user)
				}
				json.NewEncoder(w).Encode(users)
			}))
			defer jf.Close()
			if _, err := db.Exec(`INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','One',?,'key')`, jf.URL); err != nil {
				t.Fatal(err)
			}
			account, _, err := m.oidcAccount(context.Background(), map[string]any{"name": "Alice", "sub": "subject"})
			if account.ID != tc.wantID || (err == nil) != (tc.wantID != "") {
				t.Fatalf("account=%q err=%v, want %q", account.ID, err, tc.wantID)
			}
			if tc.wantErr != nil && err != tc.wantErr {
				t.Fatalf("err=%v, want %v", err, tc.wantErr)
			}
		})
	}
}
