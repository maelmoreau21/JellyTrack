// Package media provides media catalog queries, library exclusions filtering, and metadata detail.
package media

import (
	"fmt"
)

// ExcludedLibrariesClause returns the SQL fragment filtering out media matching excludedLibraries from GlobalSettings.
func ExcludedLibrariesClause(driver, alias string) string {
	prefix := ""
	if alias != "" {
		prefix = alias + "."
	}
	if driver == "postgres" {
		return fmt.Sprintf(`(%s"libraryName" IS NULL OR NOT (%s"libraryName" = ANY(COALESCE((SELECT "excludedLibraries" FROM "GlobalSettings" WHERE "id"='global'), ARRAY[]::TEXT[]))))`, prefix, prefix)
	}
	// NOT IN with an uncorrelated subquery is evaluated once per statement; a
	// correlated NOT EXISTS re-parsed the settings JSON for every row.
	return fmt.Sprintf(`(%s"libraryName" IS NULL OR %s"libraryName" NOT IN (SELECT value FROM json_each((SELECT COALESCE(NULLIF("excludedLibraries",''), '[]') FROM "GlobalSettings" WHERE "id"='global')) WHERE value IS NOT NULL))`, prefix, prefix)
}

// MediaListResult holds paginated media items.
type MediaListResult struct {
	Media []map[string]any `json:"media"`
	Total int64            `json:"total"`
	Page  int              `json:"page"`
}

// MediaDetailResult holds full media metadata, playback stats, dropoff timeline, and telemetry.
type MediaDetailResult struct {
	Media          map[string]any   `json:"media"`
	TotalPlays     int64            `json:"totalPlays"`
	TotalDurationS int64            `json:"totalDurationS"`
	RecentPlays    []map[string]any `json:"recentPlays"`
}
