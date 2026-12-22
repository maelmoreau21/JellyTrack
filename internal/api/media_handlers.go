package api

import (
	"database/sql"
	"log/slog"
	"net/http"
	"strings"

	"github.com/maelmoreau21/jellytrack/internal/auth"
	"github.com/maelmoreau21/jellytrack/internal/database"
)

func (h *Handler) mediaList(w http.ResponseWriter, r *http.Request) {
	h.recoveredMediaList(w, r)
}

func (h *Handler) mediaDetail(w http.ResponseWriter, r *http.Request) {
	h.recoveredMediaDetail(w, r)
}

func (h *Handler) search(w http.ResponseWriter, r *http.Request) {
	q := strings.TrimSpace(r.URL.Query().Get("q"))
	if len(q) < 2 {
		jsonResponse(w, 200, map[string]any{"media": []any{}, "users": []any{}})
		return
	}

	searchPattern := database.ContainsPattern(q)
	contains := func(expression string) string { return database.ContainsFold(h.driver, expression) }
	excluded := excludedLibrariesClause(h.driver, "m")
	access, accessArgs := h.libraryAccessClause(r, "m")
	searchArgs := append([]any{searchPattern, searchPattern, searchPattern}, accessArgs...)
	rows, err := h.db.QueryContext(r.Context(), database.Bind(`SELECT m."id",m."jellyfinMediaId",m."title",m."type",m."libraryName",m."parentId",m."artist" FROM "Media" m WHERE m."isAvailable"=1 AND (`+contains(`m."title"`)+` OR `+contains(database.ListText(h.driver, `m."directors"`))+` OR `+contains(database.ListText(h.driver, `m."actors"`))+`) AND `+excluded+` AND (`+access+`) ORDER BY m."title" ASC LIMIT 10`, h.driver), searchArgs...)
	if err != nil {
		slog.Error("search media", "error", err)
		jsonError(w, 500, "Recherche impossible.")
		return
	}
	mediaList := []map[string]any{}
	for rows.Next() {
		var id, jid, title, kind string
		var lib, pid, artist sql.NullString
		if rows.Scan(&id, &jid, &title, &kind, &lib, &pid, &artist) == nil {
			mediaList = append(mediaList, map[string]any{
				"id":              id,
				"jellyfinMediaId": jid,
				"title":           title,
				"type":            kind,
				"library":         nullable(lib),
				"parentId":        nullable(pid),
				"subtitle":        artist.String,
			})
		}
	}
	rows.Close()

	userList := []map[string]any{}
	principal, ok := auth.PrincipalFromContext(r.Context())
	if ok && principal.IsAdmin() {
		uRows, err := h.db.QueryContext(r.Context(), database.Bind(`SELECT "id","jellyfinUserId","username" FROM "User" WHERE `+contains(`"username"`)+` ORDER BY "username" ASC LIMIT 5`, h.driver), searchPattern)
		if err == nil {
			for uRows.Next() {
				var uid, juid, uname string
				if uRows.Scan(&uid, &juid, &uname) == nil {
					userList = append(userList, map[string]any{
						"id":             uid,
						"jellyfinUserId": juid,
						"username":       uname,
					})
				}
			}
			uRows.Close()
		}
	}

	jsonResponse(w, 200, map[string]any{"media": mediaList, "users": userList})
}

// ---------------------- Streams & Telemetry ----------------------

func (h *Handler) mediaCollections(w http.ResponseWriter, r *http.Request) {
	h.recoveredMediaCollections(w, r)
}

func (h *Handler) newsletterData(w http.ResponseWriter, r *http.Request) { h.recoveredNewsletter(w, r) }
