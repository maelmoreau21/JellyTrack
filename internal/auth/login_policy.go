package auth

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"os"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/config"
	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/jellyfin"
)

func jellyfinLoginEnabled() bool {
	value, set := config.EnvironmentOverride("true", "JELLYFIN_AUTH_ENABLED")
	return !set || config.EnvironmentBool(value)
}

func ldapSSOOnly() bool {
	value, set := config.EnvironmentOverride("true", "LDAP_SSO_ONLY")
	return !set || config.EnvironmentBool(value)
}

var (
	errSSOProvider       = errors.New("LDAP_SSO_ONLY=true reserves SSO for LDAP accounts: native Jellyfin accounts use their password, or set LDAP_SSO_ONLY=false")
	errServerUnreachable = errors.New("a Jellyfin server did not return its accounts")
)

func ssoProviderAllowed(provider string) bool {
	return provider == jellyfin.LDAPAuthenticationProvider || (!ldapSSOOnly() && provider == jellyfin.LocalAuthenticationProvider)
}

func passwordProviderAllowed(provider string) bool {
	return provider == jellyfin.LocalAuthenticationProvider || (!ldapSSOOnly() && provider == jellyfin.LDAPAuthenticationProvider)
}

// A positive password result is insufficient: Jellyfin may delegate to LDAP.
// Metadata failures are terminal, including on the primary server, so fallback
// cannot turn an unverifiable or SSO-only identity into a password session.
func authenticateLocal(ctx context.Context, baseURL, apiKey, username, password string) (jellyfin.AuthenticatedUser, bool, error) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	client, err := jellyfin.New(baseURL, apiKey)
	if err != nil {
		return jellyfin.AuthenticatedUser{}, true, err
	}
	users, err := client.AuthenticationUsers(ctx)
	if err != nil {
		return jellyfin.AuthenticatedUser{}, true, err
	}
	var match *jellyfin.AuthenticatedUser
	for i := range users {
		if strings.EqualFold(users[i].Name, username) {
			if match != nil {
				return jellyfin.AuthenticatedUser{}, true, fmt.Errorf("ambiguous identity")
			}
			match = &users[i]
		}
	}
	if match == nil {
		return jellyfin.AuthenticatedUser{}, false, fmt.Errorf("invalid credentials")
	}
	if match.ID == "" || match.Policy.IsDisabled || !passwordProviderAllowed(match.Policy.AuthenticationProviderID) {
		return jellyfin.AuthenticatedUser{}, true, fmt.Errorf("password login forbidden")
	}
	user, err := jellyfin.Authenticate(ctx, baseURL, username, password)
	if err != nil {
		return user, false, err
	}
	if !sameJellyfinID(user.ID, match.ID) {
		return user, true, fmt.Errorf("identity changed")
	}
	// Re-read with the administrative API key; ordinary login responses can omit policy.
	current, err := client.AuthenticationUser(ctx, user.ID)
	if err != nil || current.Name == "" || !sameJellyfinID(current.ID, match.ID) || current.Policy.IsDisabled || !passwordProviderAllowed(current.Policy.AuthenticationProviderID) || current.Policy.AuthenticationProviderID != match.Policy.AuthenticationProviderID {
		return user, true, fmt.Errorf("unverifiable local identity")
	}
	return current, false, nil
}

func sameJellyfinID(a, b string) bool {
	if a == "" || b == "" {
		return false
	}
	return JellyfinIDForms(a)[0] == JellyfinIDForms(b)[0]
}

// Called only with claims from the verified ID token. The IdP administrator
// must own these claims; user-editable profile fields are not identity proof.
func (m *Manager) oidcAccount(ctx context.Context, claims map[string]any, selected ...string) (jellyfin.AuthenticatedUser, string, error) {
	serverID, _ := claims["jellyfin_server_id"].(string)
	userID, _ := claims["jellyfin_user_id"].(string)
	subject, _ := claims["sub"].(string)
	if len(selected) > 0 && selected[0] != "" && selected[0] != serverID {
		accounts, _ := claims["jellyfin_accounts"].([]any)
		count := 0
		for _, raw := range accounts {
			account, ok := raw.(map[string]any)
			if !ok {
				return jellyfin.AuthenticatedUser{}, "", fmt.Errorf("invalid signed account claim")
			}
			sid, _ := account["serverId"].(string)
			uid, _ := account["userId"].(string)
			if sid == selected[0] && uid != "" {
				serverID, userID = sid, uid
				count++
			}
		}
		if count != 1 {
			return jellyfin.AuthenticatedUser{}, "", fmt.Errorf("selected account is not uniquely present in signed claims")
		}
	}
	if subject == "" {
		return jellyfin.AuthenticatedUser{}, "", fmt.Errorf("missing stable identity claims: sub is required")
	}

	// 1. If explicit serverID and userID claims are provided, verify them directly
	if serverID != "" && userID != "" {
		var baseURL, apiKey string
		err := m.db.QueryRowContext(ctx, database.Bind(`SELECT "url",COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "id"=? AND "isActive"=TRUE`, m.driver), serverID).Scan(&baseURL, &apiKey)
		if err != nil {
			return jellyfin.AuthenticatedUser{}, "", err
		}
		client, err := jellyfin.New(baseURL, serverAPIKey(baseURL, apiKey))
		if err != nil {
			return jellyfin.AuthenticatedUser{}, "", err
		}
		ctxTimeout, cancel := context.WithTimeout(ctx, 10*time.Second)
		defer cancel()
		user, err := client.AuthenticationUser(ctxTimeout, userID)
		if err != nil || !sameJellyfinID(user.ID, userID) || user.Name == "" || user.Policy.IsDisabled || !ssoProviderAllowed(user.Policy.AuthenticationProviderID) {
			return jellyfin.AuthenticatedUser{}, "", fmt.Errorf("SSO requires verified Jellyfin identity and allowed authentication provider")
		}
		return user, serverID, nil
	}

	// If explicit serverID was provided without userID (or vice-versa), reject
	if serverID != "" || userID != "" {
		return jellyfin.AuthenticatedUser{}, "", fmt.Errorf("incomplete Jellyfin identity claims in token")
	}

	// 2. Automatic reconciliation fallback: Find matching Jellyfin user by OIDC username/email/name
	targetName := oidcAccountName(claims)
	if targetName == "" {
		return jellyfin.AuthenticatedUser{}, "", fmt.Errorf("missing username in claims")
	}

	type srvCandidate struct {
		id     string
		url    string
		apiKey string
	}
	var servers []srvCandidate
	seenURLs := make(map[string]bool)

	primaryURL := strings.TrimRight(strings.TrimSpace(first(os.Getenv("JELLYFIN_URL"))), "/")
	primaryID := first(os.Getenv("JELLYFIN_SERVER_ID"), "master")
	primaryKey := first(os.Getenv("JELLYFIN_API_KEY"), os.Getenv("JELLYTRACK_JELLYFIN_API_KEY"))
	if primaryURL != "" {
		servers = append(servers, srvCandidate{
			id:     primaryID,
			url:    primaryURL,
			apiKey: primaryKey,
		})
		seenURLs[strings.ToLower(primaryURL)] = true
	}

	if m.db != nil {
		rows, err := m.db.QueryContext(ctx, `SELECT "id", "url", COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "isActive"=TRUE ORDER BY "createdAt" ASC`)
		if err == nil {
			defer rows.Close()
			for rows.Next() {
				var s srvCandidate
				if err := rows.Scan(&s.id, &s.url, &s.apiKey); err == nil {
					norm := strings.ToLower(strings.TrimRight(strings.TrimSpace(s.url), "/"))
					if norm == "" {
						continue
					}
					if !seenURLs[norm] {
						seenURLs[norm] = true
						servers = append(servers, s)
					} else {
						for i := range servers {
							if strings.EqualFold(strings.TrimRight(servers[i].url, "/"), strings.TrimRight(s.url, "/")) {
								if servers[i].id == "master" || servers[i].id == "" {
									servers[i].id = s.id
								}
								if servers[i].apiKey == "" {
									servers[i].apiKey = s.apiKey
								}
							}
						}
					}
				}
			}
		}
	}

	unreachable := false
	for _, srv := range servers {
		apiKey := serverAPIKey(srv.url, srv.apiKey)
		client, err := jellyfin.New(srv.url, apiKey)
		if err != nil {
			slog.Warn("OIDC reconciliation jellyfin client init failed", "server", srv.id, "error", err)
			continue
		}
		ctxTimeout, cancel := context.WithTimeout(ctx, 10*time.Second)
		users, err := client.AuthenticationUsers(ctxTimeout)
		cancel()
		if err != nil {
			slog.Warn("OIDC reconciliation fetching users failed", "server", srv.id, "url", srv.url, "error", err)
			// Without an API key the account list can never be read.
			unreachable = unreachable || apiKey != ""
			continue
		}
		var matched jellyfin.AuthenticatedUser
		matches := 0
		for _, u := range users {
			if strings.EqualFold(strings.TrimSpace(u.Name), targetName) && u.ID != "" {
				matched = u
				matches++
			}
		}
		if matches > 1 {
			return jellyfin.AuthenticatedUser{}, "", fmt.Errorf("ambiguous Jellyfin name; explicit Jellyfin identity claims required")
		}
		if matches == 1 {
			if matched.Policy.IsDisabled {
				return jellyfin.AuthenticatedUser{}, "", errors.New("Jellyfin account disabled")
			}
			if !ssoProviderAllowed(matched.Policy.AuthenticationProviderID) {
				return jellyfin.AuthenticatedUser{}, "", errSSOProvider
			}
			return matched, srv.id, nil
		}
	}
	// The person may own an account on the silent server: a synthetic one would
	// hide their history and stay in the user list.
	if unreachable {
		return jellyfin.AuthenticatedUser{}, "", errServerUnreachable
	}

	// Allow SSO synthetic account if server exists
	if len(servers) > 0 {
		return jellyfin.AuthenticatedUser{
			ID:   "oidc-" + subject,
			Name: targetName,
		}, servers[0].id, nil
	}

	return jellyfin.AuthenticatedUser{
		ID:   "oidc-" + subject,
		Name: targetName,
	}, "master", nil
}

// oidcAccountName returns the name looked up in Jellyfin. OIDC_USERNAME_CLAIM
// restricts it to one claim chosen by the operator, without any fallback.
func oidcAccountName(claims map[string]any) string {
	if claim := strings.TrimSpace(os.Getenv("OIDC_USERNAME_CLAIM")); claim != "" {
		value, _ := claims[claim].(string)
		return strings.TrimSpace(value)
	}
	return oidcProfileName(claims)
}

// oidcIdentityProven reports whether the account was selected by something the
// user cannot freely edit at the provider: signed Jellyfin IDs, the subject, the
// login name, a verified email, or the claim vouched for by the operator.
func oidcIdentityProven(claims map[string]any, account jellyfin.AuthenticatedUser) bool {
	if id, _ := claims["jellyfin_user_id"].(string); sameJellyfinID(id, account.ID) {
		return true
	}
	linked, _ := claims["jellyfin_accounts"].([]any)
	for _, raw := range linked {
		entry, _ := raw.(map[string]any)
		if id, _ := entry["userId"].(string); sameJellyfinID(id, account.ID) {
			return true
		}
	}
	if strings.TrimSpace(os.Getenv("OIDC_USERNAME_CLAIM")) != "" {
		return true
	}
	subject, _ := claims["sub"].(string)
	if subject != "" && account.ID == "oidc-"+subject {
		return true
	}
	keys := []string{"preferred_username", "username", "sub"}
	if verified, _ := claims["email_verified"].(bool); verified {
		keys = append(keys, "email")
	}
	for _, key := range keys {
		if value, ok := claims[key].(string); ok && strings.EqualFold(strings.TrimSpace(value), strings.TrimSpace(account.Name)) {
			return true
		}
	}
	return false
}

// Match the historical main OIDC profile preference. A display name is only
// a reconciliation candidate; explicit Jellyfin IDs remain authoritative.
func oidcProfileName(claims map[string]any) string {
	for _, key := range []string{"name", "preferred_username", "username", "nickname", "email", "sub"} {
		if value, ok := claims[key].(string); ok && strings.TrimSpace(value) != "" {
			return strings.TrimSpace(value)
		}
	}
	return ""
}
