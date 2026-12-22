package api

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"net/http"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/auth"
	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/jellyfin"
	"github.com/maelmoreau21/jellytrack/internal/security"
)

func (h *Handler) saveServer(w http.ResponseWriter, r *http.Request) {
	defer h.clearLibraryAccessCache()
	var input struct {
		ID                string `json:"id"`
		Name              string `json:"name"`
		URL               string `json:"url"`
		ApiKey            string `json:"apiKey"`
		JellyfinApiKey    string `json:"jellyfinApiKey"`
		AllowAuthFallback *bool  `json:"allowAuthFallback"`
		IsActive          *bool  `json:"isActive"`
	}
	r.Body = http.MaxBytesReader(w, r.Body, 16384)
	if err := json.NewDecoder(r.Body).Decode(&input); err != nil || strings.TrimSpace(input.URL) == "" {
		jsonError(w, 400, "URL requise.")
		return
	}

	urlClean := strings.TrimRight(strings.TrimSpace(input.URL), "/")
	if _, err := security.ValidateSafeServerURL(urlClean); err != nil {
		jsonError(w, 400, "Jellyfin URL cannot target cloud metadata services.")
		return
	}

	rawApiKey := first(input.ApiKey, input.JellyfinApiKey)
	var detectedServerID string
	if input.ID == "" {
		if strings.TrimSpace(rawApiKey) == "" {
			jsonError(w, 400, "Clé API requise.")
			return
		}
		probeCtx, cancel := context.WithTimeout(r.Context(), 5*time.Second)
		defer cancel()
		client, probeErr := jellyfin.New(urlClean, rawApiKey)
		if probeErr != nil {
			jsonError(w, 400, "Connexion Jellyfin invalide.")
			return
		}
		info, probeErr := client.SystemInfo(probeCtx)
		if probeErr != nil || strings.TrimSpace(info.ID) == "" {
			jsonError(w, 502, "Impossible de vérifier la connexion Jellyfin.")
			return
		}
		detectedServerID = info.ID
	}
	name := strings.TrimSpace(input.Name)
	if name == "" {
		name = "Jellyfin"
	}

	activeInt := true
	if input.IsActive != nil && !*input.IsActive {
		activeInt = false
	}

	allowFallbackInt := true
	if input.AllowAuthFallback != nil && !*input.AllowAuthFallback {
		allowFallbackInt = false
	}

	serverAction := "server.updated"
	if input.ID == "" {
		serverAction = "server.created"
		idBytes := make([]byte, 16)
		rand.Read(idBytes)
		input.ID = hex.EncodeToString(idBytes)
		inserted, err := h.db.ExecContext(r.Context(), database.Bind(`INSERT INTO "Server" ("id","jellyfinServerId","name","url","jellyfinApiKey","allowAuthFallback","isActive") VALUES (?,?,?,?,?,?,?) ON CONFLICT("jellyfinServerId") DO NOTHING`, h.driver), input.ID, detectedServerID, name, urlClean, rawApiKey, allowFallbackInt, activeInt)
		if err != nil {
			jsonError(w, 500, "Échec de création du serveur.")
			return
		}
		if count, err := inserted.RowsAffected(); err != nil || count == 0 {
			jsonError(w, 409, "Server already configured")
			return
		}
	} else {
		if err := h.db.QueryRowContext(r.Context(), database.Bind(`SELECT "jellyfinServerId" FROM "Server" WHERE "id"=?`, h.driver), input.ID).Scan(&detectedServerID); err != nil {
			jsonError(w, 404, "Serveur introuvable.")
			return
		}
		var oldURL, oldKey string
		if err := h.db.QueryRowContext(r.Context(), database.Bind(`SELECT "url",COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "id"=?`, h.driver), input.ID).Scan(&oldURL, &oldKey); err != nil {
			jsonError(w, 500, "Cannot read server")
			return
		}
		if urlClean != strings.TrimRight(oldURL, "/") {
			if err := verifyConfiguredServer(r, urlClean, first(rawApiKey, oldKey), detectedServerID); err != nil {
				jsonError(w, 409, "URL belongs to another server or cannot be verified")
				return
			}
		}
		var savedKey any
		if strings.TrimSpace(rawApiKey) != "" {
			savedKey = rawApiKey
		}
		_, err := h.db.ExecContext(r.Context(), database.Bind(`UPDATE "Server" SET "name"=?, "url"=?, "jellyfinApiKey"=COALESCE(?,"jellyfinApiKey"), "allowAuthFallback"=?, "isActive"=? WHERE "id"=?`, h.driver), name, urlClean, savedKey, allowFallbackInt, activeInt, input.ID)
		if err != nil {
			jsonError(w, 500, "Échec de mise à jour du serveur.")
			return
		}
	}

	h.audit(r, serverAction, name, map[string]any{"id": input.ID, "url": urlClean, "isActive": activeInt, "allowAuthFallback": allowFallbackInt, "apiKeyChanged": strings.TrimSpace(rawApiKey) != ""})
	jsonResponse(w, 200, map[string]any{
		"id": input.ID,
		"ok": true,
		"server": map[string]any{
			"id":                input.ID,
			"jellyfinServerId":  detectedServerID,
			"name":              name,
			"url":               urlClean,
			"allowAuthFallback": allowFallbackInt,
			"isActive":          activeInt,
		},
	})
}

func (h *Handler) updateServer(w http.ResponseWriter, r *http.Request) {
	defer h.clearLibraryAccessCache()
	var input struct {
		ID                string  `json:"id"`
		Name              *string `json:"name"`
		URL               *string `json:"url"`
		ApiKey            *string `json:"apiKey"`
		JellyfinApiKey    *string `json:"jellyfinApiKey"`
		AllowAuthFallback *bool   `json:"allowAuthFallback"`
		IsActive          *bool   `json:"isActive"`
	}
	r.Body = http.MaxBytesReader(w, r.Body, 16384)
	if err := json.NewDecoder(r.Body).Decode(&input); err != nil || strings.TrimSpace(input.ID) == "" {
		jsonError(w, 400, "Identifiant requis.")
		return
	}

	var curName, curURL, curKey string
	var curFallback, curActive bool
	err := h.db.QueryRowContext(r.Context(), database.Bind(`SELECT "name","url",COALESCE("jellyfinApiKey",''),"allowAuthFallback","isActive" FROM "Server" WHERE "id"=?`, h.driver), input.ID).Scan(&curName, &curURL, &curKey, &curFallback, &curActive)
	if err != nil {
		jsonError(w, 404, "Serveur introuvable.")
		return
	}

	nextName := curName
	if input.Name != nil && strings.TrimSpace(*input.Name) != "" {
		nextName = strings.TrimSpace(*input.Name)
	}

	nextURL := curURL
	if input.URL != nil {
		cleaned := strings.TrimRight(strings.TrimSpace(*input.URL), "/")
		if cleaned == "" {
			jsonError(w, 400, "URL requise.")
			return
		}
		if _, err := security.ValidateSafeServerURL(cleaned); err != nil {
			jsonError(w, 400, "Jellyfin URL cannot target cloud metadata services.")
			return
		}
		nextURL = cleaned
	}

	nextKey := curKey
	effectiveApiKey := input.ApiKey
	if effectiveApiKey == nil {
		effectiveApiKey = input.JellyfinApiKey
	}
	if effectiveApiKey != nil && strings.TrimSpace(*effectiveApiKey) != "" {
		nextKey = strings.TrimSpace(*effectiveApiKey)
	}

	nextFallback := curFallback
	if input.AllowAuthFallback != nil {
		if *input.AllowAuthFallback {
			nextFallback = true
		} else {
			nextFallback = false
		}
	}

	nextActive := curActive
	if input.IsActive != nil {
		if *input.IsActive {
			nextActive = true
		} else {
			nextActive = false
		}
	}

	if nextURL != strings.TrimRight(curURL, "/") {
		var expected string
		if err := h.db.QueryRowContext(r.Context(), database.Bind(`SELECT "jellyfinServerId" FROM "Server" WHERE "id"=?`, h.driver), input.ID).Scan(&expected); err != nil {
			jsonError(w, 500, "Cannot read server identity")
			return
		}
		if err := verifyConfiguredServer(r, nextURL, nextKey, expected); err != nil {
			jsonError(w, 409, "URL belongs to another server or cannot be verified")
			return
		}
	}
	_, err = h.db.ExecContext(r.Context(), database.Bind(`UPDATE "Server" SET "name"=?, "url"=?, "jellyfinApiKey"=?, "allowAuthFallback"=?, "isActive"=? WHERE "id"=?`, h.driver), nextName, nextURL, nextKey, nextFallback, nextActive, input.ID)
	if err != nil {
		jsonError(w, 500, "Impossible de mettre à jour le serveur.")
		return
	}

	h.audit(r, "server.updated", nextName, map[string]any{"id": input.ID, "url": nextURL, "isActive": nextActive, "allowAuthFallback": nextFallback, "apiKeyChanged": nextKey != curKey})
	jsonResponse(w, 200, map[string]any{
		"ok": true,
		"server": map[string]any{
			"id":                input.ID,
			"name":              nextName,
			"url":               nextURL,
			"allowAuthFallback": nextFallback,
			"isActive":          nextActive,
		},
	})
}

func (h *Handler) deleteServer(w http.ResponseWriter, r *http.Request) {
	defer h.clearLibraryAccessCache()
	id := strings.TrimSpace(r.PathValue("id"))
	if id == "" {
		var body struct {
			ID string `json:"id"`
		}
		_ = json.NewDecoder(http.MaxBytesReader(w, r.Body, 4096)).Decode(&body)
		id = strings.TrimSpace(body.ID)
	}
	if id == "" {
		jsonError(w, 400, "Identifiant requis.")
		return
	}
	_, err := h.db.ExecContext(r.Context(), database.Bind(`DELETE FROM "Server" WHERE "id"=?`, h.driver), id)
	if err != nil {
		jsonError(w, 500, "Impossible de supprimer le serveur.")
		return
	}
	h.audit(r, "server.deleted", id, nil)
	jsonResponse(w, 200, map[string]any{"ok": true, "server": map[string]any{"id": id}})
}

func (h *Handler) sync(w http.ResponseWriter, r *http.Request) {
	defer h.clearLibraryAccessCache()
	var input struct {
		Mode       string `json:"mode"`
		RecentOnly bool   `json:"recentOnly"`
	}
	r.Body = http.MaxBytesReader(w, r.Body, 4096)
	_ = json.NewDecoder(r.Body).Decode(&input)

	recentOnly := input.Mode == "recent" || input.RecentOnly

	if !auth.SameOrigin(r) {
		jsonError(w, 403, "Origine refusée.")
		return
	}

	allowLongRequest(w)
	ctx, cancel := context.WithTimeout(r.Context(), 30*time.Minute)
	defer cancel()
	result, err := jellyfin.SyncAllServers(ctx, h.db, h.driver, recentOnly)
	if err != nil {
		jsonError(w, 502, fmt.Sprintf("La synchronisation Jellyfin a échoué: %v", err))
		return
	}
	jsonResponse(w, 200, map[string]any{
		"status":   "success",
		"success":  true,
		"message":  syncResultMessage(result),
		"warnings": result.Warnings,
		"users":    result.Users,
		"media":    result.Media,
	})
}
