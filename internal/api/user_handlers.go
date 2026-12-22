package api

import (
	"database/sql"
	"math"
	"net/http"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/auth"
	"github.com/maelmoreau21/jellytrack/internal/database"
)

func (h *Handler) users(w http.ResponseWriter, r *http.Request) {
	limit, offset := page(r)
	if limit > 200 {
		limit = 200
	}
	where := ""
	scopeArgs := []any{}
	if servers := getServerScope(r); len(servers) > 0 {
		marks := make([]string, len(servers))
		for i, id := range servers {
			marks[i] = "?"
			scopeArgs = append(scopeArgs, id)
		}
		where = ` WHERE u."serverId" IN (` + strings.Join(marks, ",") + `)`
	}
	var total int64
	if err := h.db.QueryRowContext(r.Context(), database.Bind(`SELECT COUNT(*) FROM "User" u`+where, h.driver), scopeArgs...).Scan(&total); err != nil {
		jsonError(w, 500, "Impossible de charger les utilisateurs.")
		return
	}
	// Sort and paginate on the aggregates first: the favourite client and
	// latest activity subqueries then run for the displayed page only.
	query := database.Bind(`
		SELECT x."id", x."username", x."jellyfinUserId", x."lastActive", x."server", x."serverId",
		       x."totalSeconds", x."sessionsCount", x."transcodes", x."directPlays",
		       (SELECT p2."clientName" FROM "PlaybackHistory" p2 WHERE p2."userId"=x."id" AND p2."durationWatched">=60 AND p2."clientName" IS NOT NULL AND p2."clientName"<>'' GROUP BY p2."clientName" ORDER BY COUNT(*) DESC, LOWER(p2."clientName") ASC LIMIT 1) AS "favoriteClient",
		       (SELECT MAX(CASE WHEN p3."endedAt">p3."startedAt" THEN p3."endedAt" ELSE p3."startedAt" END) FROM "PlaybackHistory" p3 WHERE p3."userId"=x."id") AS "latestHistoryDate"
		FROM (
		SELECT u."id", u."username", u."jellyfinUserId", u."lastActive", s."name" AS "server", u."serverId",
		       COALESCE(a."totalSeconds", 0) AS "totalSeconds",
		       COALESCE(a."sessionsCount", 0) AS "sessionsCount",
		       COALESCE(a."transcodes", 0) AS "transcodes",
		       COALESCE(a."directPlays", 0) AS "directPlays"
		FROM "User" u
		LEFT JOIN "Server" s ON s."id"=u."serverId"
		LEFT JOIN (
		SELECT p."userId", p."serverId", SUM(p."durationWatched") AS "totalSeconds", COUNT(*) AS "sessionsCount",
		       SUM(CASE WHEN LOWER(COALESCE(p."playMethod",'')) LIKE '%transcode%' THEN 1 ELSE 0 END) AS "transcodes",
		       SUM(CASE WHEN LOWER(COALESCE(p."playMethod",'')) NOT LIKE '%transcode%' THEN 1 ELSE 0 END) AS "directPlays"
		FROM "PlaybackHistory" p WHERE p."durationWatched">=60
		GROUP BY p."userId", p."serverId"
		) a ON a."userId"=u."id" AND a."serverId"=u."serverId"`+where+`
		ORDER BY "totalSeconds" DESC, LOWER(u."username") ASC
		LIMIT ? OFFSET ?
		) x
		ORDER BY x."totalSeconds" DESC, LOWER(x."username") ASC
	`, h.driver)

	rows, err := h.db.QueryContext(r.Context(), query, append(append([]any{}, scopeArgs...), limit, offset)...)
	if err != nil {
		basicRows, bErr := h.db.QueryContext(r.Context(), database.Bind(`SELECT u."id",u."username",u."jellyfinUserId",u."lastActive",s."name",u."serverId" FROM "User" u LEFT JOIN "Server" s ON s."id"=u."serverId"`+where+` ORDER BY LOWER(u."username") LIMIT ? OFFSET ?`, h.driver), append(append([]any{}, scopeArgs...), limit, offset)...)
		if bErr != nil {
			jsonError(w, 500, "Impossible de charger les utilisateurs.")
			return
		}
		defer basicRows.Close()
		out := []map[string]any{}
		for basicRows.Next() {
			var id, name, jid, serverID string
			var active, server sql.NullString
			if basicRows.Scan(&id, &name, &jid, &active, &server, &serverID) == nil {
				out = append(out, map[string]any{
					"id": id, "username": name, "jellyfinUserId": jid, "lastActive": nil, "server": nullable(server),
					"serverId":   serverID,
					"totalHours": 0.0, "sessionsCount": 0, "favoriteClient": "Inconnu", "transcodeCount": 0, "directPlayCount": 0, "transcodeRatio": 0,
				})
			}
		}
		jsonResponse(w, 200, map[string]any{"items": out, "users": out, "total": total, "limit": limit, "offset": offset})
		return
	}
	defer rows.Close()

	out := []map[string]any{}
	for rows.Next() {
		var id, name, jid, serverID string
		var active, server, favClient, latestHistory sql.NullString
		var totalSec, sessCount, tcCount, dpCount int64
		if err := rows.Scan(&id, &name, &jid, &active, &server, &serverID, &totalSec, &sessCount, &tcCount, &dpCount, &favClient, &latestHistory); err != nil {
			jsonError(w, 500, "Erreur de lecture.")
			return
		}

		totalStreams := tcCount + dpCount
		ratio := 0
		if totalStreams > 0 {
			ratio = int(math.Round(float64(tcCount) * 100 / float64(totalStreams)))
		}

		effLastActive := ""
		if sessCount > 0 && active.Valid {
			effLastActive = active.String
		}
		if sessCount > 0 && latestHistory.Valid && latestHistory.String != "" {
			effLastActive = latestHistory.String
		}

		clientName := "Inconnu"
		if favClient.Valid && favClient.String != "" {
			clientName = favClient.String
		}

		var lastActiveAny any
		if effLastActive != "" {
			lastActiveAny = effLastActive
		}

		out = append(out, map[string]any{
			"id":              id,
			"username":        name,
			"jellyfinUserId":  jid,
			"totalHours":      math.Round((float64(totalSec)/3600.0)*10) / 10,
			"sessionsCount":   sessCount,
			"lastActive":      lastActiveAny,
			"favoriteClient":  clientName,
			"transcodeCount":  tcCount,
			"directPlayCount": dpCount,
			"transcodeRatio":  ratio,
			"server":          nullable(server),
			"serverId":        serverID,
		})
	}
	if rows.Err() != nil {
		jsonError(w, 500, "Erreur de lecture.")
		return
	}
	jsonResponse(w, 200, map[string]any{"items": out, "users": out, "total": total, "limit": limit, "offset": offset})
}

func (h *Handler) userDetail(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	if id == "" {
		jsonError(w, 400, "Identifiant requis.")
		return
	}
	principal, authenticated := auth.PrincipalFromContext(r.Context())
	if !authenticated {
		jsonError(w, 401, "Authentification requise.")
		return
	}
	requestedID := id
	isSelf := !principal.IsAdmin() || id == "me" || id == "@me"
	var authorizedServerID string
	if isSelf {
		identity, err := auth.ResolveAccount(r.Context(), h.db, h.driver, principal)
		if err != nil {
			if principal.IsAdmin() {
				jsonError(w, 404, "Aucun compte Jellyfin lié à cette connexion.")
			} else {
				jsonError(w, 403, "Accès refusé.")
			}
			return
		}
		if !identity.Matches(requestedID) {
			jsonError(w, 403, "Accès refusé.")
			return
		}
		id = identity.ID
		authorizedServerID = identity.ServerID
	}
	var dbUID, username, jid, accountServerID string
	var lastActive, server sql.NullString
	userQuery := `SELECT u."id",u."username",u."jellyfinUserId",u."lastActive",s."name",u."serverId" FROM "User" u LEFT JOIN "Server" s ON s."id"=u."serverId" WHERE `
	var userArgs []any
	if isSelf {
		userQuery += `u."id"=? AND u."serverId"=?`
		userArgs = []any{id, authorizedServerID}
	} else {
		resolved, resolveErr := h.resolveProfileAccount(r, id)
		if resolveErr != nil {
			jsonError(w, 409, "Identifiant ambigu ou introuvable. Sélectionnez un serveur.")
			return
		}
		userQuery += `u."id"=? AND u."serverId"=?`
		userArgs = []any{resolved.ID, resolved.ServerID}

	}
	err := h.db.QueryRowContext(r.Context(), database.Bind(userQuery, h.driver), userArgs...).Scan(&dbUID, &username, &jid, &lastActive, &server, &accountServerID)
	if err != nil {
		jsonError(w, 404, "Utilisateur introuvable.")
		return
	}
	for _, key := range []string{"dateFrom", "dateTo"} {
		if raw := r.URL.Query().Get(key); raw != "" {
			if _, err := time.Parse("2006-01-02", raw); err != nil {
				jsonError(w, 400, "Date invalide.")
				return
			}
		}
	}

	// Recent activity
	r = h.withHistoryLibraryAccess(r)
	profileClause, profileArgs := h.profileLibraryScope(r, dbUID, accountServerID)
	rows, err := h.db.QueryContext(r.Context(), database.Bind(`SELECT p."id",p."startedAt",p."durationWatched",p."playMethod",m."title",m."type",m."libraryName" FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE `+profileClause+` ORDER BY p."startedAt" DESC LIMIT 20`, h.driver), profileArgs...)
	recent := []map[string]any{}
	if err == nil {
		for rows.Next() {
			var pid, started, method, title, kind string
			var lib sql.NullString
			var dur int64
			if rows.Scan(&pid, &started, &dur, &method, &title, &kind, &lib) == nil {
				recent = append(recent, map[string]any{
					"id": pid, "startedAt": started, "durationMs": dur * 1000,
					"playMethod": method, "title": title, "type": kind, "library": nullable(lib),
				})
			}
		}
		rows.Close()
	}

	profile, err := h.userProfileData(r, dbUID, accountServerID)
	if err != nil {
		jsonError(w, 500, "Impossible de charger le profil.")
		return
	}
	profile["id"], profile["username"], profile["jellyfinUserId"] = dbUID, username, jid
	profile["server"], profile["lastActive"] = nullable(server), nullable(lastActive)
	profile["serverId"] = accountServerID
	profile["recentActivity"] = recent
	profile["serverActivity"] = []map[string]any{{"serverId": accountServerID, "name": nullable(server), "stats": profile["stats"]}}
	jsonResponse(w, 200, profile)
}

func (h *Handler) userActiveStream(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	if id == "" {
		jsonError(w, 400, "Identifiant requis.")
		return
	}
	if id == "me" || id == "@me" {
		if p, ok := auth.PrincipalFromContext(r.Context()); ok {
			if p.JellyfinUserID != "" {
				id = p.JellyfinUserID
			} else {
				id = p.Username
			}
		}
	}

	principal, ok := auth.PrincipalFromContext(r.Context())
	var authorizedAccount auth.AccountIdentity
	if ok && !principal.IsAdmin() {
		var err error
		authorizedAccount, err = auth.ResolveAccount(r.Context(), h.db, h.driver, principal)
		if err != nil || !authorizedAccount.Matches(strings.TrimSpace(r.PathValue("id"))) {
			jsonError(w, 403, "Forbidden")
			return
		}
		id = authorizedAccount.ID
	}
	var stream map[string]any
	var sid, playMethod, started string
	var title, kind, client, device, itemID, parentID, artist, streamServer, state sql.NullString
	var posTicks sql.NullInt64
	var runtime sql.NullInt64
	selectStream := `SELECT s."sessionId",s."playMethod",s."startedAt",s."positionTicks",m."title",m."type",s."clientName",s."deviceName",m."jellyfinMediaId",m."durationMs",m."parentId",m."artist",s."serverId",(SELECT t."eventType" FROM "TelemetryEvent" t WHERE t."playbackId"=s."playbackId" AND t."serverId"=s."serverId" AND LOWER(t."eventType") IN ('pause','resume') ORDER BY t."createdAt" DESC,t."id" DESC LIMIT 1) FROM "ActiveStream" s LEFT JOIN "Media" m ON m."id"=s."mediaId" WHERE `
	query := selectStream + `(s."userId"=? OR s."userId" IN (SELECT "id" FROM "User" WHERE "jellyfinUserId"=? OR "id"=?)) ORDER BY s."startedAt" DESC LIMIT 1`
	queryArgs := []any{id, id, id}
	if ok && principal.IsAdmin() {
		account, err := h.resolveProfileAccount(r, id)
		if err != nil {
			jsonError(w, 409, "Identifiant ambigu ou introuvable. Sélectionnez un serveur.")
			return
		}
		query = selectStream + `s."userId"=? AND s."serverId"=? ORDER BY s."startedAt" DESC LIMIT 1`
		queryArgs = []any{account.ID, account.ServerID}
	}

	if ok && !principal.IsAdmin() {
		query = selectStream + `s."userId"=? AND s."serverId"=? ORDER BY s."startedAt" DESC LIMIT 1`
		queryArgs = []any{authorizedAccount.ID, authorizedAccount.ServerID}
	}
	err := h.db.QueryRowContext(r.Context(), database.Bind(query, h.driver), queryArgs...).Scan(&sid, &playMethod, &started, &posTicks, &title, &kind, &client, &device, &itemID, &runtime, &parentID, &artist, &streamServer, &state)
	if err == nil {
		progress := 0.0
		if runtime.Int64 > 0 {
			progress = math.Min(100, math.Max(0, float64(posTicks.Int64)/10000/float64(runtime.Int64)*100))
		}
		stream = map[string]any{
			"sessionId": sid, "serverId": streamServer.String, "playMethod": playMethod, "startedAt": started,
			"mediaTitle": title.String, "mediaType": kind.String, "positionTicks": posTicks.Int64,
			"clientName": client.String, "deviceName": device.String, "itemId": itemID.String,
			"progressPercent": progress, "isPaused": strings.EqualFold(state.String, "pause"),
			"mediaSubtitle": h.profileMediaSubtitle(r, streamServer.String, kind.String, parentID.String, artist.String),
		}
	}
	jsonResponse(w, 200, map[string]any{"stream": stream, "activeStream": stream})
}

func (h *Handler) sessions(w http.ResponseWriter, r *http.Request) { h.remoteSessions(w, r) }

// ---------------------- Utilities ----------------------

func (h *Handler) userWrapped(w http.ResponseWriter, r *http.Request) {
	_, yearErr := wrappedYear(r)
	if yearErr != nil {
		jsonError(w, 400, "Année invalide.")
		return
	}
	id := strings.TrimSpace(r.PathValue("id"))
	if id == "" {
		jsonError(w, 400, "Identifiant requis.")
		return
	}

	principal, ok := auth.PrincipalFromContext(r.Context())
	if !ok {
		jsonError(w, 401, "Authentification requise.")
		return
	}

	if id == "me" || id == "@me" {
		if principal.JellyfinUserID != "" {
			id = principal.JellyfinUserID
		} else {
			id = principal.Username
		}
	}

	// Verify permissions
	isAdmin := principal.IsAdmin()
	if !isAdmin {
		identity, err := auth.ResolveAccount(r.Context(), h.db, h.driver, principal)
		if err != nil || !identity.Matches(strings.TrimSpace(r.PathValue("id"))) {
			jsonError(w, 403, "Accès refusé.")
			return
		}
		id = identity.ID

		if !personalWrappedAvailable(h, w, r, principal) {
			return
		}

	}

	var uid, uname, jid string
	var accountServerID string
	userQuery := `SELECT "id","username","jellyfinUserId","serverId" FROM "User" WHERE `
	var userArgs []any
	if !isAdmin {
		userQuery += `"id"=?`
		userArgs = []any{id}
	} else {
		account, resolveErr := h.resolveProfileAccount(r, id)
		if resolveErr != nil {
			jsonError(w, 409, "Select a server for this account")
			return
		}
		userQuery += `"id"=? AND "serverId"=?`
		userArgs = []any{account.ID, account.ServerID}

	}
	err := h.db.QueryRowContext(r.Context(), database.Bind(userQuery, h.driver), userArgs...).Scan(&uid, &uname, &jid, &accountServerID)
	if err != nil {
		jsonError(w, 404, "Utilisateur introuvable.")
		return
	}

	h.recoveredWrapped(w, r, uid, uname, jid, accountServerID)
}
