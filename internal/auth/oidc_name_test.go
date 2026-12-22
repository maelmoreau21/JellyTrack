package auth

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/maelmoreau21/jellytrack/internal/jellyfin"
)

func TestOIDCProfileNameMatchesHistoricalMain(t *testing.T) {
	for _, tc := range []struct {
		claims map[string]any
		want   string
	}{
		{map[string]any{"name": " Maël Moreau ", "preferred_username": "mmoreau", "email": "mail@example.test", "sub": "subject"}, "Maël Moreau"},
		{map[string]any{"name": " ", "preferred_username": "mmoreau", "sub": "subject"}, "mmoreau"},
		{map[string]any{"username": "login", "nickname": "nickname"}, "login"},
		{map[string]any{"name": 42, "email": "mail@example.test"}, "mail@example.test"},
		{map[string]any{"sub": "subject"}, "subject"},
		{map[string]any{}, ""},
	} {
		if got := oidcProfileName(tc.claims); got != tc.want {
			t.Fatalf("got %q, want %q", got, tc.want)
		}
	}
}

func TestOIDCReconcilesAuthentikFullNameToRealJellyfinAccount(t *testing.T) {
	m, db := testManager(t)
	t.Setenv("LDAP_SSO_ONLY", "true")
	duplicate := false
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		users := []jellyfin.AuthenticatedUser{
			{ID: "login-account", Name: "mmoreau"},
			{ID: "full-name-account", Name: "Maël Moreau"},
		}
		for i := range users {
			users[i].Policy.AuthenticationProviderID = jellyfin.LDAPAuthenticationProvider
		}
		if duplicate {
			users = append(users, jellyfin.AuthenticatedUser{ID: "duplicate", Name: "Maël Moreau"})
		}
		json.NewEncoder(w).Encode(users)
	}))
	defer server.Close()
	t.Setenv("JELLYFIN_URL", server.URL)
	t.Setenv("JELLYFIN_API_KEY", "test-key")
	t.Setenv("JELLYFIN_SERVER_ID", "s1")
	if _, err := db.Exec(`INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','Server',?,'test-key')`, server.URL); err != nil {
		t.Fatal(err)
	}
	account, sid, err := m.oidcAccount(context.Background(), map[string]any{"name": "Maël Moreau", "preferred_username": "mmoreau", "sub": "subject"})
	if err != nil || sid != "s1" || account.ID != "full-name-account" || account.Name != "Maël Moreau" {
		t.Fatalf("wrong linked account: %+v %s %v", account, sid, err)
	}
	duplicate = true
	if _, _, err = m.oidcAccount(context.Background(), map[string]any{"name": "Maël Moreau", "preferred_username": "mmoreau", "sub": "subject"}); err == nil {
		t.Fatal("ambiguous full name selected another account")
	}

}

func TestOIDCEditableNameDoesNotProveIdentity(t *testing.T) {
	admin := jellyfin.AuthenticatedUser{ID: "admin-id", Name: "Admin"}
	for _, tc := range []struct {
		name   string
		claim  string
		claims map[string]any
		want   bool
	}{
		{"display name set to another account", "", map[string]any{"name": "Admin", "preferred_username": "eve", "sub": "s"}, false},
		{"nickname", "", map[string]any{"nickname": "admin", "sub": "s"}, false},
		{"unverified email", "", map[string]any{"email": "admin", "email_verified": false, "sub": "s"}, false},
		{"verified email", "", map[string]any{"email": "admin", "email_verified": true, "sub": "s"}, true},
		{"login name", "", map[string]any{"name": "Admin", "preferred_username": "admin", "sub": "s"}, true},
		{"signed Jellyfin ID", "", map[string]any{"name": "Other", "jellyfin_user_id": "admin-id", "sub": "s"}, true},
		{"linked account", "", map[string]any{"jellyfin_accounts": []any{map[string]any{"serverId": "x", "userId": "admin-id"}}}, true},
		{"unrelated linked account", "", map[string]any{"name": "Admin", "jellyfin_accounts": []any{map[string]any{"serverId": "x", "userId": "other"}}}, false},
		{"claim vouched for by the operator", "name", map[string]any{"name": "Admin", "preferred_username": "eve", "sub": "s"}, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			t.Setenv("OIDC_USERNAME_CLAIM", tc.claim)
			if got := oidcIdentityProven(tc.claims, admin); got != tc.want {
				t.Fatalf("proven=%v, want %v", got, tc.want)
			}
		})
	}
	if !oidcIdentityProven(map[string]any{"name": "Eve", "sub": "s"}, jellyfin.AuthenticatedUser{ID: "oidc-s", Name: "Eve"}) {
		t.Fatal("synthetic account is bound to the stable subject")
	}
}

func TestOIDCUsernameClaimHasNoFallback(t *testing.T) {
	t.Setenv("OIDC_USERNAME_CLAIM", "preferred_username")
	if got := oidcAccountName(map[string]any{"name": "Admin", "preferred_username": " eve ", "sub": "s"}); got != "eve" {
		t.Fatalf("got %q", got)
	}
	if got := oidcAccountName(map[string]any{"name": "Admin", "sub": "s"}); got != "" {
		t.Fatalf("missing claim fell back to %q", got)
	}
}
