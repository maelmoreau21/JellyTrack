package auth

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/jellyfin"
)

// serverAPIKey prefers the environment key for the server named by JELLYFIN_URL.
func serverAPIKey(serverURL, stored string) string {
	if strings.EqualFold(strings.TrimRight(serverURL, "/"), strings.TrimRight(os.Getenv("JELLYFIN_URL"), "/")) {
		return first(os.Getenv("JELLYFIN_API_KEY"), os.Getenv("JELLYTRACK_JELLYFIN_API_KEY"), stored)
	}
	return stored
}

// RevokeStaleSessions closes the sessions of Jellyfin accounts that were removed,
// disabled, or lost the administrator rights their session still carries. A
// server that does not answer with a usable list changes nothing.
func RevokeStaleSessions(ctx context.Context, db *sql.DB, driver string) (int, error) {
	type session struct {
		id, userID string
		admin      bool
	}
	rows, err := db.QueryContext(ctx, `SELECT "id","role",COALESCE("identity",'') FROM "AuthSession"`)
	if err != nil {
		return 0, err
	}
	byServer := map[string][]session{}
	for rows.Next() {
		var id, role, raw string
		if err = rows.Scan(&id, &role, &raw); err != nil {
			break
		}
		var identity Principal
		if json.Unmarshal([]byte(raw), &identity) != nil || identity.AuthServerID == "" || identity.JellyfinUserID == "" || strings.HasPrefix(identity.JellyfinUserID, "oidc-") {
			continue
		}
		byServer[identity.AuthServerID] = append(byServer[identity.AuthServerID], session{id, identity.JellyfinUserID, role == "server_admin" || role == "admin"})
	}
	if err == nil {
		err = rows.Err()
	}
	rows.Close()
	if err != nil {
		return 0, err
	}
	revoked := 0
	var failures []error
	for serverID, sessions := range byServer {
		users, err := serverAccounts(ctx, db, driver, serverID)
		if err != nil {
			failures = append(failures, fmt.Errorf("server %s: %w", serverID, err))
			continue
		}
		accounts := make(map[string]jellyfin.AuthenticatedUser, len(users))
		for _, user := range users {
			if user.ID != "" {
				accounts[JellyfinIDForms(user.ID)[0]] = user
			}
		}
		if len(accounts) == 0 {
			continue
		}
		for _, s := range sessions {
			account, exists := accounts[JellyfinIDForms(s.userID)[0]]
			if exists && !account.Policy.IsDisabled && (!s.admin || account.Policy.IsAdministrator) {
				continue
			}
			if _, err := db.ExecContext(ctx, database.Bind(`DELETE FROM "AuthSession" WHERE "id"=?`, driver), s.id); err != nil {
				return revoked, err
			}
			revoked++
		}
	}
	return revoked, errors.Join(failures...)
}

func serverAccounts(ctx context.Context, db *sql.DB, driver, serverID string) ([]jellyfin.AuthenticatedUser, error) {
	var serverURL, stored string
	if err := db.QueryRowContext(ctx, database.Bind(`SELECT "url",COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "id"=?`, driver), serverID).Scan(&serverURL, &stored); err != nil {
		return nil, err
	}
	client, err := jellyfin.New(serverURL, serverAPIKey(serverURL, stored))
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return client.AuthenticationUsers(ctx)
}
