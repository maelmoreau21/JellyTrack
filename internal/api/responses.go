package api

import (
	"database/sql"
	"encoding/json"
	"net/http"
	"strconv"
	"strings"
)

func page(r *http.Request) (int, int) {
	return boundedInt(r.URL.Query().Get("limit"), 50, 1, 200), boundedInt(r.URL.Query().Get("offset"), 0, 0, 10000000)
}

func boundedInt(raw string, def, min, max int) int {
	if strings.TrimSpace(raw) == "" {
		return def
	}
	n, e := strconv.Atoi(raw)
	if e != nil || n < min {
		return min
	}
	if n > max {
		return max
	}
	return n
}

func nullable(v sql.NullString) any {
	if v.Valid {
		return v.String
	}
	return nil
}

func jsonResponse(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func jsonError(w http.ResponseWriter, status int, msg string) {
	jsonResponse(w, status, map[string]string{"error": msg})
}

func first(values ...string) string {
	for _, v := range values {
		if strings.TrimSpace(v) != "" {
			return strings.TrimSpace(v)
		}
	}
	return ""
}

func excludedLibrariesClause(driver, mediaAlias string) string {
	if driver == "postgres" {
		return `NOT (` + mediaAlias + `."libraryName" = ANY(COALESCE((SELECT "excludedLibraries" FROM "GlobalSettings" WHERE "id"='global'),ARRAY[]::TEXT[])))`
	}
	// Uncorrelated NOT IN: SQLite builds the excluded set once per statement.
	return `(` + mediaAlias + `."libraryName" IS NULL OR ` + mediaAlias + `."libraryName" NOT IN (SELECT value FROM json_each(COALESCE((SELECT "excludedLibraries" FROM "GlobalSettings" WHERE "id"='global'),'[]')) WHERE value IS NOT NULL))`
}

func parseStringList(s string) []string {
	var list []string
	if strings.TrimSpace(s) != "" {
		_ = json.Unmarshal([]byte(s), &list)
	}
	if list == nil {
		list = []string{}
	}
	return list
}
