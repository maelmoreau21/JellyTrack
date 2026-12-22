package api

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"math"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/auth"
	"github.com/maelmoreau21/jellytrack/internal/config"
	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/logging"
	"github.com/maelmoreau21/jellytrack/internal/security"
	"github.com/maelmoreau21/jellytrack/internal/stats"
	"github.com/maelmoreau21/jellytrack/internal/users"
)

// healthSummary is the part of the health page that needs no history scan.
func (h *Handler) healthSummary(r *http.Request) (map[string]any, error) {
	err := h.db.PingContext(r.Context())
	dbStatus := "healthy"
	if err != nil {
		dbStatus = "unreachable"
	}

	var activeStreams, openPlaybackOrphans int64
	_ = h.db.QueryRowContext(r.Context(), `SELECT COUNT(*) FROM "ActiveStream"`).Scan(&activeStreams)

	checkOrphansQ := `SELECT COUNT(*) FROM "PlaybackHistory" p WHERE p."endedAt" IS NULL AND NOT EXISTS(SELECT 1 FROM "ActiveStream" a WHERE a."serverId"=p."serverId" AND (a."playbackId"=p."id" OR (a."playbackId" IS NULL AND a."userId"=p."userId" AND a."mediaId"=p."mediaId")))`
	_ = h.db.QueryRowContext(r.Context(), checkOrphansQ).Scan(&openPlaybackOrphans)

	var monRaw, syncRaw, backupRaw sql.NullString
	_ = h.db.QueryRowContext(r.Context(), `SELECT "monitor", "sync", "backup" FROM "SystemHealthState" WHERE "id"='global'`).Scan(&monRaw, &syncRaw, &backupRaw)

	monitorState := map[string]any{"status": "idle", "lastPollAt": nil}
	if monRaw.Valid && monRaw.String != "" {
		_ = json.Unmarshal([]byte(monRaw.String), &monitorState)
	}

	syncState := map[string]any{
		"status": "ok",
	}
	if syncRaw.Valid && syncRaw.String != "" {
		_ = json.Unmarshal([]byte(syncRaw.String), &syncState)
	}

	backupState := map[string]any{
		"status": "ok",
	}
	if backupRaw.Valid && backupRaw.String != "" {
		_ = json.Unmarshal([]byte(backupRaw.String), &backupState)
	}

	var exclLibs sql.NullString
	_ = h.db.QueryRowContext(r.Context(), `SELECT `+database.ListText(h.driver, `"excludedLibraries"`)+` FROM "GlobalSettings" WHERE "id"='global'`).Scan(&exclLibs)

	connections, err := h.serverConnectionInfo(r)
	if err != nil {
		return nil, err
	}
	// The Valkey fields only remain for clients of the public contract.
	return map[string]any{
		"status": map[string]any{
			"monitor": monitorState,
			"sync":    syncState,
			"backup":  backupState,
		},
		"servers":           connections,
		"database":          dbStatus,
		"driver":            h.driver,
		"timestamp":         time.Now().UTC().Format(time.RFC3339),
		"isValkeyEnabled":   false,
		"excludedLibraries": parseStringList(exclLibs.String),
		"counts": map[string]any{
			"activeStreams":          activeStreams,
			"openPlaybackOrphans":    openPlaybackOrphans,
			"dbStreamsWithoutValkey": 0,
			"valkeyOrphans":          0,
		},
	}, nil
}

func (h *Handler) securityOverview(w http.ResponseWriter, r *http.Request) {
	ov, err := security.GetSecurityOverview(r.Context(), h.db, h.driver)
	if err != nil {
		jsonError(w, 500, "Impossible de charger la vue d'ensemble de sécurité.")
		return
	}
	jsonResponse(w, 200, ov)
}

func (h *Handler) securityAudit(w http.ResponseWriter, r *http.Request) {
	p := boundedInt(r.URL.Query().Get("page"), 1, 1, 1000)
	ps := boundedInt(r.URL.Query().Get("pageSize"), 25, 1, 100)
	action := strings.TrimSpace(r.URL.Query().Get("action"))
	actor := strings.TrimSpace(r.URL.Query().Get("actor"))

	logs, total, err := security.ListAuditLogs(r.Context(), h.db, h.driver, p, ps, action, actor)
	if err != nil {
		jsonError(w, 500, "Impossible de charger les logs d'audit.")
		return
	}
	jsonResponse(w, 200, map[string]any{
		"logs":     logs,
		"total":    total,
		"page":     p,
		"pageSize": ps,
	})
}

func (h *Handler) getSmartSettings(w http.ResponseWriter, r *http.Request) {
	var raw sql.NullString
	_ = h.db.QueryRowContext(r.Context(), database.Bind(`SELECT "resolutionThresholds" FROM "GlobalSettings" WHERE "id"='global'`, h.driver)).Scan(&raw)
	defaults := map[string]any{
		"ipAttemptThreshold":     50,
		"ipWindowMinutes":        60,
		"newCountryGraceMinutes": 120,
	}
	if raw.Valid && raw.String != "" {
		_ = json.Unmarshal([]byte(raw.String), &defaults)
	}
	jsonResponse(w, 200, map[string]any{
		"thresholds": defaults,
	})
}

func (h *Handler) updateSmartSettings(w http.ResponseWriter, r *http.Request) {
	var body struct {
		Thresholds map[string]any `json:"thresholds"`
	}
	r.Body = http.MaxBytesReader(w, r.Body, 16384)
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, 400, "Payload JSON invalide.")
		return
	}

	if len(body.Thresholds) == 0 {
		jsonError(w, 400, "Seuils requis.")
		return
	}
	for key, value := range body.Thresholds {
		n, ok := value.(float64)
		if (key != "ipAttemptThreshold" && key != "ipWindowMinutes" && key != "newCountryGraceMinutes") || !ok || n < 1 || n != float64(int(n)) || n > 100000 {
			jsonError(w, 400, "Seuil invalide: "+key)
			return
		}
	}
	b, _ := json.Marshal(map[string]any{"resolutionThresholds": body.Thresholds})
	r.Body = io.NopCloser(strings.NewReader(string(b)))
	h.saveRecoveredSettings(w, r)
}

func (h *Handler) adminUserDuplicates(w http.ResponseWriter, r *http.Request) {
	if r.Method == http.MethodPost {
		// Cleanup orphan SSO users
		res, err := h.db.ExecContext(r.Context(), database.Bind(`
			DELETE FROM "User"
			WHERE "jellyfinUserId" LIKE 'oidc-%'
			  AND NOT EXISTS (SELECT 1 FROM "PlaybackHistory" p WHERE p."userId"="User"."id")
			  AND NOT EXISTS (SELECT 1 FROM "ActiveStream" a WHERE a."userId"="User"."id")
		`, h.driver))
		if err != nil {
			jsonError(w, 500, "Impossible de nettoyer les comptes SSO orphelins.")
			return
		}
		deleted, _ := res.RowsAffected()
		h.audit(r, "admin.users.cleanup_orphan_sso", "", map[string]any{"deletedCount": deleted})
		jsonResponse(w, 200, map[string]any{"success": true, "deletedCount": deleted})
		return
	}

	dups, err := users.DetectDuplicates(r.Context(), h.db)
	if err != nil {
		jsonError(w, 500, "Impossible de détecter les doublons.")
		return
	}
	jsonResponse(w, 200, map[string]any{"duplicates": dups, "count": len(dups)})
}

func (h *Handler) adminUserMerge(w http.ResponseWriter, r *http.Request) {
	var body struct {
		SourceUserID string `json:"sourceUserId"`
		TargetUserID string `json:"targetUserId"`
	}
	r.Body = http.MaxBytesReader(w, r.Body, 4096)
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.SourceUserID == "" || body.TargetUserID == "" {
		jsonError(w, 400, "sourceUserId et targetUserId requis.")
		return
	}
	principal, _ := auth.PrincipalFromContext(r.Context())
	res, err := users.MergeUsers(r.Context(), h.db, h.driver, body.SourceUserID, body.TargetUserID, &principal.JellyfinUserID, &principal.Username)
	if err != nil {
		jsonError(w, 500, err.Error())
		return
	}
	jsonResponse(w, 200, map[string]any{"success": true, "result": res})
}

func (h *Handler) adminUserSyncDeleted(w http.ResponseWriter, r *http.Request) {
	allowLongRequest(w)
	rows, err := h.db.QueryContext(r.Context(), `SELECT "id", "url", "jellyfinApiKey" FROM "Server" WHERE "isActive" = TRUE`)
	if err != nil {
		jsonError(w, 500, "Impossible de lire les serveurs.")
		return
	}
	type target struct {
		id, url string
		key     sql.NullString
	}
	targets := []target{}
	for rows.Next() {
		var s target
		if err = rows.Scan(&s.id, &s.url, &s.key); err != nil {
			rows.Close()
			jsonError(w, 500, "Cannot read servers")
			return
		}
		targets = append(targets, s)
	}
	err = rows.Err()
	rows.Close()
	if err != nil {
		jsonError(w, 500, "Cannot read servers")
		return
	}

	totalPruned := 0
	// Servers left untouched because their account list could not be trusted.
	prunedUsernames, skipped := []string{}, []string{}

	client := security.ServerHTTPClient(10 * time.Second)

	for _, target := range targets {
		srvID, srvURL, apiKey := target.id, target.url, target.key
		if !apiKey.Valid || apiKey.String == "" {
			continue
		}

		safeURL, err := security.ValidateSafeServerURL(srvURL)
		if err != nil {
			continue
		}

		req, err := http.NewRequestWithContext(r.Context(), http.MethodGet, strings.TrimRight(safeURL.String(), "/")+"/Users", nil)
		if err != nil {
			continue
		}
		req.Header.Set("X-Emby-Token", apiKey.String)

		resp, err := client.Do(req)
		if err != nil || resp.StatusCode != http.StatusOK {
			if resp != nil {
				_ = resp.Body.Close()
			}
			skipped = append(skipped, srvID)
			continue
		}

		var jUsers []struct {
			ID   string `json:"Id"`
			Name string `json:"Name"`
		}
		decodeErr := json.NewDecoder(io.LimitReader(resp.Body, 16<<20)).Decode(&jUsers)
		_ = resp.Body.Close()
		if decodeErr != nil {
			skipped = append(skipped, srvID)
			continue
		}

		validIDs := map[string]struct{}{}
		for _, ju := range jUsers {
			if id := strings.ReplaceAll(strings.ToLower(ju.ID), "-", ""); id != "" {
				validIDs[id] = struct{}{}
			}
		}
		// Jellyfin always has at least one account. An empty answer is a fault of
		// the server or of a proxy, never a reason to erase every history.
		if len(validIDs) == 0 {
			skipped = append(skipped, srvID)
			continue
		}

		uRows, err := h.db.QueryContext(r.Context(), database.Bind(`SELECT "id", "jellyfinUserId", "username" FROM "User" WHERE "serverId"=? AND NOT "jellyfinUserId" LIKE 'oidc-%'`, h.driver), srvID)
		if err != nil {
			continue
		}

		var toDeleteIDs, names []string
		for uRows.Next() {
			var uid, juid, uname string
			if uRows.Scan(&uid, &juid, &uname) == nil {
				norm := strings.ReplaceAll(strings.ToLower(juid), "-", "")
				if _, ok := validIDs[norm]; !ok {
					toDeleteIDs = append(toDeleteIDs, uid)
					names = append(names, uname)
				}
			}
		}
		uRows.Close()

		if err := h.deleteUsers(r.Context(), toDeleteIDs); err != nil {
			slog.Error("prune deleted Jellyfin users", "server", srvID, "error", err)
			skipped = append(skipped, srvID)
			continue
		}
		totalPruned += len(toDeleteIDs)
		prunedUsernames = append(prunedUsernames, names...)
	}

	h.audit(r, "USER_PRUNE_SYNC", "", map[string]any{
		"totalPruned":    totalPruned,
		"prunedUsers":    prunedUsernames,
		"skippedServers": skipped,
	})

	jsonResponse(w, 200, map[string]any{
		"success": true,
		"message": fmt.Sprintf("Pruning complete. Removed %d user(s) not found in Jellyfin.", totalPruned),
		"result": map[string]any{
			"totalPruned":    totalPruned,
			"prunedUsers":    prunedUsernames,
			"skippedServers": skipped,
		},
	})
}

// deleteUsers removes the accounts and their histories together or not at all.
func (h *Handler) deleteUsers(ctx context.Context, ids []string) error {
	tx, err := h.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	for _, id := range ids {
		for _, query := range []string{`DELETE FROM "ActiveStream" WHERE "userId"=?`, `DELETE FROM "PlaybackHistory" WHERE "userId"=?`, `DELETE FROM "User" WHERE "id"=?`} {
			if _, err := tx.ExecContext(ctx, database.Bind(query, h.driver), id); err != nil {
				return err
			}
		}
	}
	return tx.Commit()
}

func (h *Handler) adminDeleteUser(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	if id == "" {
		jsonError(w, 400, "id utilisateur requis.")
		return
	}
	switch err := users.DeleteUser(r.Context(), h.db, h.driver, id); {
	case errors.Is(err, users.ErrUserNotFound):
		jsonError(w, 404, "Utilisateur introuvable.")
		return
	case errors.Is(err, users.ErrAmbiguousUser):
		jsonError(w, 409, "Ce compte existe sur plusieurs serveurs. Sélectionnez-le depuis la liste des utilisateurs.")
		return
	case err != nil:
		jsonError(w, 500, "Impossible de supprimer l'utilisateur.")
		return
	}
	h.audit(r, "USER_DELETE", id, nil)
	jsonResponse(w, 200, map[string]any{"success": true})
}

func (h *Handler) predictions(w http.ResponseWriter, r *http.Request) {
	pred, err := stats.GetPredictions(r.Context(), h.db, h.driver)
	if err != nil {
		jsonError(w, 500, "Erreur de calcul des prédictions.")
		return
	}

	// Fetch top trending media from PlaybackHistory (last 7 days vs previous 7 days)
	now := time.Now().UTC()
	week1 := now.AddDate(0, 0, -7).Format(time.RFC3339Nano)
	week2 := now.AddDate(0, 0, -14).Format(time.RFC3339Nano)

	tRows, err := h.db.QueryContext(r.Context(), database.Bind(`
		SELECT m."title", m."jellyfinMediaId", m."type", m."serverId", COALESCE(m."parentId",''), COALESCE(m."artist",''),
		       COUNT(CASE WHEN p."startedAt" >= ? THEN 1 END) AS "currentPlays",
		       COUNT(CASE WHEN p."startedAt" >= ? AND p."startedAt" < ? THEN 1 END) AS "prevPlays"
		FROM "PlaybackHistory" p
		JOIN "Media" m ON m."id" = p."mediaId"
		WHERE p."startedAt" >= ? AND p."durationWatched" >= 60 AND `+excludedLibrariesClause(h.driver, "m")+`
		GROUP BY m."id", m."title", m."jellyfinMediaId", m."type", m."serverId", m."parentId", m."artist"
		ORDER BY "currentPlays" DESC, m."title", m."id"
		LIMIT 10
	`, h.driver), week1, week2, week1, week2)

	trending := []map[string]any{}
	parents := [][2]string{}
	if err == nil {
		defer tRows.Close()
		for tRows.Next() {
			var title, jid, mtype, serverID, parentID, artist string
			var cur, prev int
			if tRows.Scan(&title, &jid, &mtype, &serverID, &parentID, &artist, &cur, &prev) == nil {
				parents = append(parents, [2]string{parentID, artist})
				growth := 0.0
				if prev > 0 {
					growth = float64(cur-prev) / float64(prev) * 100
				}
				trending = append(trending, map[string]any{
					"title":             title,
					"jellyfinMediaId":   jid,
					"mediaType":         mtype,
					"serverId":          serverID,
					"currentWeekPlays":  cur,
					"previousWeekPlays": prev,
					"growthPercent":     growth,
					"trendScore":        cur*2 + (cur - prev),
				})
			}
		}
		// Parent lookups need the connection released first on SQLite.
		tRows.Close()
		for i, item := range trending {
			item["mediaSubtitle"] = h.profileMediaSubtitle(r, item["serverId"].(string), item["mediaType"].(string), parents[i][0], parents[i][1])
		}
	}

	pred["trendingMedia"] = trending
	peaks, _ := stats.GetPeakPredictions(r.Context(), h.db, h.driver)
	if peaks == nil {
		peaks = []stats.PeakPrediction{}
	}
	pred["peakPredictions"] = peaks

	jsonResponse(w, 200, pred)
}

func (h *Handler) metadataAudit(w http.ResponseWriter, r *http.Request) {
	audit, err := stats.GetMetadataAudit(r.Context(), h.db, h.driver)
	if err != nil {
		jsonError(w, 500, "Erreur lors de l'audit de métadonnées.")
		return
	}

	// Fetch sample examples for issues
	type exampleItem struct {
		ID              string `json:"id"`
		JellyfinMediaID string `json:"jellyfinMediaId"`
		Title           string `json:"title"`
	}

	getExamples := func(query string) []exampleItem {
		rows, err := h.db.QueryContext(r.Context(), query)
		if err != nil {
			return []exampleItem{}
		}
		defer rows.Close()
		var res []exampleItem
		for rows.Next() {
			var item exampleItem
			if rows.Scan(&item.ID, &item.JellyfinMediaID, &item.Title) == nil {
				res = append(res, item)
			}
		}
		return res
	}

	noResExamples := getExamples(`SELECT "id", "jellyfinMediaId", "title" FROM "Media" WHERE "type" IN ('Movie','Episode') AND ("resolution" IS NULL OR "resolution" = '') LIMIT 10`)
	noDurExamples := getExamples(`SELECT "id", "jellyfinMediaId", "title" FROM "Media" WHERE "durationMs" IS NULL OR "durationMs" <= 0 LIMIT 10`)

	missingRes, _ := audit["missingResolution"].(int64)
	missingDur, _ := audit["missingDuration"].(int64)
	missingGen, _ := audit["missingGenres"].(int64)

	audit["issues"] = map[string]any{
		"missingResolution": map[string]any{
			"count":    missingRes,
			"examples": noResExamples,
		},
		"missingDuration": map[string]any{
			"count":    missingDur,
			"examples": noDurExamples,
		},
		"missingGenres": map[string]any{
			"count":    missingGen,
			"examples": []exampleItem{},
		},
	}

	jsonResponse(w, 200, audit)
}

func (h *Handler) getSSO(w http.ResponseWriter, r *http.Request) {
	read := func(keys ...string) string { value, _ := config.EnvironmentOverride("", keys...); return value }
	secret := read("OIDC_CLIENT_SECRET")
	auto, _ := config.EnvironmentOverride("true", "OIDC_AUTO_REDIRECT", "OIDC_AUTO_LOGIN")
	jsonResponse(w, 200, map[string]any{
		"enabled":         config.EnvironmentBool(read("OIDC_ENABLED")),
		"url":             read("OIDC_ISSUER", "OIDC_URL", "AUTHENTIK_URL", "JELLYTRACK_AUTHENTIK_URL"),
		"clientId":        first(read("OIDC_CLIENT_ID"), "jellytrack"),
		"hasClientSecret": secret != "", "clientSecretMasked": ternary(secret != "", "••••••••", ""),
		"userGroup": read("OIDC_USER_GROUP"), "adminGroup": read("OIDC_ADMIN_GROUP"),
		"autoRedirect": config.EnvironmentBool(auto), "configurationSource": "environment",
		"isEnvControlled": map[string]bool{"enabled": true, "url": true, "clientId": true, "clientSecret": true, "userGroup": true, "adminGroup": true, "autoRedirect": true},
		"callbackPath":    "/api/auth/callback/oidc",
	})
}

func ternary(cond bool, a, b string) string {
	if cond {
		return a
	}
	return b
}

func (h *Handler) updateSSO(w http.ResponseWriter, r *http.Request) {
	jsonError(w, http.StatusGone, "Le SSO est configuré uniquement par les variables d’environnement.")
}

func (h *Handler) getSessionPolicy(w http.ResponseWriter, r *http.Request) {
	var rem bool
	var rev sql.NullString
	_ = h.db.QueryRowContext(r.Context(), database.Bind(`SELECT "authRememberThirtyDaysEnabled", "authSessionsRevokedAt" FROM "GlobalSettings" WHERE "id"='global'`, h.driver)).Scan(&rem, &rev)

	jsonResponse(w, 200, map[string]any{
		"rememberSessionsExpireAfterDays": rem,
		"sessionsRevokedAt":               nullable(rev),
		"rememberThirtyDays":              rem,
		"revokedAt":                       nullable(rev),
	})
}

func (h *Handler) updateSessionPolicy(w http.ResponseWriter, r *http.Request) {
	var body struct {
		Action                          string `json:"action"`
		RememberSessionsExpireAfterDays *bool  `json:"rememberSessionsExpireAfterDays"`
		RememberThirtyDays              *bool  `json:"rememberThirtyDays"`
		RevokeAllSessions               *bool  `json:"revokeAllSessions"`
	}
	r.Body = http.MaxBytesReader(w, r.Body, 4096)
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, 400, "Payload JSON invalide.")
		return
	}

	nowStr := time.Now().UTC().Format(time.RFC3339Nano)
	tx, err := h.db.BeginTx(r.Context(), nil)
	if err != nil {
		jsonError(w, 500, "Impossible de modifier la politique de session.")
		return
	}
	defer tx.Rollback()
	if _, err = tx.ExecContext(r.Context(), `INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT("id") DO NOTHING`); err != nil {
		jsonError(w, 500, "Impossible de modifier la politique de session.")
		return
	}
	if body.Action == "revoke_all" || (body.RevokeAllSessions != nil && *body.RevokeAllSessions) {
		if _, err = tx.ExecContext(r.Context(), `DELETE FROM "AuthSession"`); err != nil {
			jsonError(w, 500, "Impossible de révoquer les sessions.")
			return
		}
		if _, err = tx.ExecContext(r.Context(), database.Bind(`UPDATE "GlobalSettings" SET "authSessionsRevokedAt"=? WHERE "id"='global'`, h.driver), nowStr); err != nil {
			jsonError(w, 500, "Impossible de révoquer les sessions.")
			return
		}
	}

	remVal := body.RememberSessionsExpireAfterDays
	if remVal == nil {
		remVal = body.RememberThirtyDays
	}
	if remVal != nil {
		if _, err = tx.ExecContext(r.Context(), database.Bind(`UPDATE "GlobalSettings" SET "authRememberThirtyDaysEnabled"=? WHERE "id"='global'`, h.driver), *remVal); err != nil {
			jsonError(w, 500, "Impossible de modifier la politique de session.")
			return
		}
	}
	if err = tx.Commit(); err != nil {
		jsonError(w, 500, "Impossible de modifier la politique de session.")
		return
	}
	if body.Action == "revoke_all" || (body.RevokeAllSessions != nil && *body.RevokeAllSessions) {
		h.audit(r, "Auth sessions revoked", "", map[string]any{"revokedAt": nowStr})
	}
	if remVal != nil {
		h.audit(r, "Auth session policy updated", "", map[string]any{"rememberSessionsExpireAfterDays": *remVal})
	}

	var rem bool
	var rev sql.NullString
	_ = h.db.QueryRowContext(r.Context(), database.Bind(`SELECT "authRememberThirtyDaysEnabled", "authSessionsRevokedAt" FROM "GlobalSettings" WHERE "id"='global'`, h.driver)).Scan(&rem, &rev)

	jsonResponse(w, 200, map[string]any{
		"success":                         true,
		"rememberSessionsExpireAfterDays": rem,
		"sessionsRevokedAt":               nullable(rev),
	})
}

func (h *Handler) getPluginApiKey(w http.ResponseWriter, r *http.Request) {
	h.recoveredPluginKeyInfo(w, r)
}

func (h *Handler) rotatePluginApiKey(w http.ResponseWriter, r *http.Request) {
	h.recoveredRotatePluginKey(w, r)
}

func (h *Handler) revokePluginApiKey(w http.ResponseWriter, r *http.Request) {
	_, _ = h.db.ExecContext(r.Context(), database.Bind(`INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT DO NOTHING`, h.driver))
	_, err := h.db.ExecContext(r.Context(), database.Bind(`UPDATE "GlobalSettings" SET "pluginApiKey"=NULL, "pluginPreviousApiKey"=NULL WHERE "id"='global'`, h.driver))
	if err != nil {
		jsonError(w, 500, "Impossible de révoquer la clé plugin.")
		return
	}

	h.audit(r, "plugin.key.revoked", "", nil)
	jsonResponse(w, 200, map[string]any{"success": true})
}

func (h *Handler) discordPost(w http.ResponseWriter, r *http.Request) {
	var body struct {
		Content string `json:"content"`
	}
	_ = json.NewDecoder(http.MaxBytesReader(w, r.Body, 16384)).Decode(&body)

	var webhookURL sql.NullString
	_ = h.db.QueryRowContext(r.Context(), database.Bind(`SELECT "discordWebhookUrl" FROM "GlobalSettings" WHERE "id"='global'`, h.driver)).Scan(&webhookURL)
	if !webhookURL.Valid || webhookURL.String == "" {
		jsonError(w, 400, "Webhook Discord non configuré ou invalide. Vérifiez les Paramètres > Notifications.")
		return
	}

	if !security.IsValidDiscordWebhook(webhookURL.String) {
		jsonError(w, 400, "Webhook Discord invalide.")
		return
	}

	var payload any
	if strings.TrimSpace(body.Content) != "" {
		payload = map[string]any{"content": body.Content, "allowed_mentions": map[string]any{"parse": []string{}}}
	} else {
		var err error
		payload, err = h.monthlyDiscordPayload(r.Context(), time.Now().UTC())
		if err != nil {
			jsonError(w, 500, "Impossible de calculer le bilan mensuel.")
			return
		}
	}

	jsonBytes, _ := json.Marshal(payload)
	client := security.ServerHTTPClient(10 * time.Second)
	resp, err := client.Post(webhookURL.String, "application/json", bytes.NewReader(jsonBytes))
	if err != nil || resp.StatusCode >= 400 {
		if resp != nil {
			_ = resp.Body.Close()
		}
		jsonError(w, 502, "Échec de l'envoi du webhook Discord.")
		return
	}
	_ = resp.Body.Close()

	jsonResponse(w, 200, map[string]any{
		"success": true,
		"message": "Bilan mensuel diffusé avec succès sur Discord !",
	})
}

func getLogDirectory() string {
	if d := os.Getenv("LOG_DIR"); d != "" {
		return d
	}
	return "./logs"
}

func (h *Handler) getSystemLogs(w http.ResponseWriter, r *http.Request) {
	logDir := getLogDirectory()
	files, totalSize, err := recoveryLogFiles(logDir)
	if err != nil {
		jsonError(w, 500, "Impossible de lire les fichiers de journaux.")
		return
	}

	p := boundedInt(r.URL.Query().Get("page"), 1, 1, 1000)
	ps := boundedInt(r.URL.Query().Get("pageSize"), 50, 1, 200)
	action := strings.TrimSpace(r.URL.Query().Get("action"))
	auditLogs, totalAudit, err := logging.GetSystemLogs(r.Context(), h.db, h.driver, p, ps, action)
	if err != nil {
		jsonError(w, 500, "Impossible de charger le journal d'audit.")
		return
	}

	jsonResponse(w, 200, map[string]any{
		"success":        true,
		"files":          files,
		"totalSizeBytes": totalSize,
		"retentionDays":  h.recoveryLogRetention(r),
		"logs":           auditLogs,
		"total":          totalAudit,
		"page":           p,
		"pageSize":       ps,
	})
}

func (h *Handler) clearSystemLogs(w http.ResponseWriter, r *http.Request) {
	logDir := getLogDirectory()
	fileParam := r.URL.Query().Get("file")

	if fileParam != "" {
		path, err := recoveryLogPath(logDir, fileParam)
		if err != nil || fileParam == "jellytrack.log" {
			jsonError(w, 400, "Fichier de journal invalide ou actif.")
			return
		}
		if err = os.Remove(path); err != nil {
			jsonError(w, 500, "Impossible de supprimer le fichier de journal.")
			return
		}
		h.audit(r, "Delete Log File", fileParam, nil)
		jsonResponse(w, 200, map[string]any{"success": true, "message": fmt.Sprintf("Fichier %s supprimé.", fileParam)})
		return
	}

	entries, err := os.ReadDir(logDir)
	if err != nil && !os.IsNotExist(err) {
		jsonError(w, 500, "Impossible de lire les journaux.")
		return
	}
	for _, e := range entries {
		if e.Type().IsRegular() && strings.HasSuffix(e.Name(), ".log") {
			path := filepath.Join(logDir, e.Name())
			if e.Name() == "jellytrack.log" {
				err = os.Truncate(path, 0)
			} else {
				err = os.Remove(path)
			}
			if err != nil {
				jsonError(w, 500, "Impossible de réinitialiser un fichier de journal.")
				return
			}
		}
	}
	if err = logging.ClearSystemLogs(r.Context(), h.db, h.driver); err != nil {
		jsonError(w, 500, "Impossible de réinitialiser le journal d'audit.")
		return
	}
	// Written after the purge: an emptied log must still name who emptied it.
	h.audit(r, "logs.cleared", "", nil)

	jsonResponse(w, 200, map[string]any{"success": true, "message": "Journaux système effacés avec succès."})
}

func (h *Handler) downloadSystemLogs(w http.ResponseWriter, r *http.Request) {
	fileParam := r.URL.Query().Get("file")
	if fileParam == "" {
		fileParam = "jellytrack.log"
	}
	path, err := recoveryLogPath(getLogDirectory(), fileParam)
	if err != nil {
		jsonError(w, 404, "Fichier de journal introuvable.")
		return
	}
	file, err := os.Open(path)
	if err != nil {
		jsonError(w, 404, "Fichier de journal introuvable.")
		return
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		jsonError(w, 500, "Fichier de journal illisible.")
		return
	}
	w.Header().Set("Content-Type", "text/plain; charset=utf-8")
	w.Header().Set("Content-Disposition", recoveryLogDisposition(fileParam))
	http.ServeContent(w, r, fileParam, info.ModTime(), file)
}

func (h *Handler) exportLogsCSV(w http.ResponseWriter, r *http.Request) {
	h.history(w, r)
}

func (h *Handler) posterRotatorRotate(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	if id == "" {
		jsonError(w, 400, "media id requis.")
		return
	}

	var srvURL, apiKey, jmid sql.NullString
	var body struct {
		ServerID string `json:"serverId"`
	}
	if r.Body != nil {
		_ = json.NewDecoder(http.MaxBytesReader(w, r.Body, 4096)).Decode(&body)
	}
	serverID := strings.TrimSpace(first(body.ServerID, r.URL.Query().Get("serverId")))
	compact := strings.ToLower(strings.ReplaceAll(id, "-", ""))
	query := `
		SELECT s."url", s."jellyfinApiKey", m."jellyfinMediaId"
		FROM "Media" m
		JOIN "Server" s ON s."id" = m."serverId"
		WHERE (m."id" = ? OR m."jellyfinMediaId" = ? OR LOWER(REPLACE(m."jellyfinMediaId",'-','')) = ?)`
	args := []any{id, id, compact}
	if serverID != "" {
		query += ` AND m."serverId" = ?`
		args = append(args, serverID)
	}
	query += ` ORDER BY CASE WHEN m."id"=? THEN 0 ELSE 1 END,m."createdAt" ASC,m."id" ASC LIMIT 1`
	args = append(args, id)
	err := h.db.QueryRowContext(r.Context(), database.Bind(query, h.driver), args...).Scan(&srvURL, &apiKey, &jmid)
	if err != nil && err != sql.ErrNoRows {
		jsonError(w, 500, "Impossible de rechercher le média.")
		return
	}

	if !srvURL.Valid || srvURL.String == "" || !jmid.Valid {
		jsonResponse(w, 404, map[string]any{"success": false, "code": "media_not_found"})
		return
	}

	safeURL, err := security.ValidateSafeServerURL(srvURL.String)
	if err != nil {
		jsonResponse(w, 502, map[string]any{"success": false, "code": "poster_rotator_error", "message": "Server URL invalid"})
		return
	}

	targetURL := fmt.Sprintf("%s/PosterRotator/Pools/%s/RotateNow", strings.TrimRight(safeURL.String(), "/"), url.PathEscape(jmid.String))
	req, err := http.NewRequestWithContext(r.Context(), http.MethodPost, targetURL, nil)
	if err != nil {
		jsonResponse(w, 502, map[string]any{"success": false, "code": "poster_rotator_error"})
		return
	}
	if apiKey.Valid && apiKey.String != "" {
		req.Header.Set("X-Emby-Token", apiKey.String)
	}

	client := security.ServerHTTPClient(10 * time.Second)
	resp, err := client.Do(req)
	if err != nil {
		jsonResponse(w, 502, map[string]any{"success": false, "code": "poster_rotator_error", "message": "Jellyfin unreachable"})
		return
	}
	defer resp.Body.Close()

	responseBody, _ := io.ReadAll(io.LimitReader(resp.Body, 65536))
	var responseData struct {
		Message string `json:"message"`
		Error   string `json:"error"`
	}
	_ = json.Unmarshal(responseBody, &responseData)
	message := first(responseData.Message, responseData.Error, string(responseBody))
	if resp.StatusCode >= 200 && resp.StatusCode < 300 {
		jsonResponse(w, 200, map[string]any{"success": true, "code": "poster_rotated", "mediaId": jmid.String, "message": message})
		return
	}
	haystack := strings.ToLower(message)
	if resp.StatusCode == http.StatusNotFound || strings.Contains(haystack, "pool") || strings.Contains(haystack, "missing") || strings.Contains(haystack, "empty") || strings.Contains(haystack, "not found") {
		jsonResponse(w, 404, map[string]any{"success": false, "code": "pool_missing", "message": message})
		return
	}

	jsonResponse(w, 502, map[string]any{"success": false, "code": "poster_rotator_error", "status": resp.StatusCode, "message": message})
}

// pluginSummary holds the identity of the plugin and the age of its last signal in seconds, nil when unknown.
func (h *Handler) pluginSummary(r *http.Request) (plugin map[string]any, gapSec any) {
	var lastSeen, version, server, apiKey sql.NullString
	_ = h.db.QueryRowContext(r.Context(), `SELECT "pluginLastSeen", "pluginVersion", "pluginServerName", "pluginApiKey" FROM "GlobalSettings" WHERE "id"='global'`).Scan(&lastSeen, &version, &server, &apiKey)
	if seen, err := database.ParseTime(lastSeen.String); err == nil {
		gapSec = math.Round(time.Since(seen).Seconds())
	}
	return map[string]any{
		"connected":  false,
		"lastSeen":   nullable(lastSeen),
		"version":    nullable(version),
		"serverName": nullable(server),
		"hasApiKey":  apiKey.String != "",
		"endpoint":   "/api/plugin/events",
	}, gapSec
}
