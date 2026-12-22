package stats

import (
	"fmt"
	"math"
	"strconv"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/config"
)

// timeBounds is shared by dashboards and analytics so a selected period has the
// same meaning everywhere. Days are calendar days in the zone of now, and custom
// end dates include the entire selected day.
func timeBounds(filter DashboardFilter, now time.Time) (start, end *time.Time, days int, err error) {
	rangeName := strings.ToLower(strings.TrimSpace(filter.TimeRange))
	days = filter.Days
	if days <= 0 {
		days = 30
	}
	switch rangeName {
	case "all":
		return nil, nil, 0, nil
	case "custom":
		from, e := time.ParseInLocation("2006-01-02", filter.From, now.Location())
		if e != nil {
			return nil, nil, 0, fmt.Errorf("invalid start date")
		}
		to, e := time.ParseInLocation("2006-01-02", filter.To, now.Location())
		if e != nil || to.Before(from) {
			return nil, nil, 0, fmt.Errorf("invalid end date")
		}
		to = to.AddDate(0, 0, 1)
		return &from, &to, int(math.Round(to.Sub(from).Hours() / 24)), nil
	case "24h", "1d":
		days = 1
	case "1y":
		days = 365
	case "":
	default:
		if parsed, e := strconv.Atoi(strings.TrimSuffix(rangeName, "d")); e == nil && parsed > 0 && parsed <= 36500 {
			days = parsed
		} else {
			return nil, nil, 0, fmt.Errorf("invalid time range")
		}
	}
	from := now.AddDate(0, 0, -days)
	if days > 1 {
		from = time.Date(from.Year(), from.Month(), from.Day(), 0, 0, 0, 0, now.Location())
	}
	return &from, nil, days, nil
}

func mediaTypeCondition(kind, alias string) string {
	switch strings.ToLower(strings.TrimSpace(kind)) {
	case "movie":
		return alias + `."type" = 'Movie'`
	case "series", "episode", "season":
		return alias + `."type" IN ('Series','Episode','Season')`
	case "audio", "music", "musicalbum", "track":
		return alias + `."type" IN ('Audio','Track','MusicAlbum')`
	case "book", "audiobook":
		return alias + `."type" IN ('Book','AudioBook')`
	default:
		return ""
	}
}

func analyticsConditions(filter DashboardFilter, now time.Time) ([]string, []any, *time.Time, int, error) {
	start, end, days, err := timeBounds(filter, now)
	if err != nil {
		return nil, nil, nil, 0, err
	}
	clauses := []string{}
	args := []any{}
	if start != nil {
		clauses = append(clauses, `p."startedAt" >= ?`)
		args = append(args, start.UTC().Format(time.RFC3339Nano))
	}
	if end != nil {
		clauses = append(clauses, `p."startedAt" < ?`)
		args = append(args, end.UTC().Format(time.RFC3339Nano))
	}
	if clause := mediaTypeCondition(filter.MediaType, "m"); clause != "" {
		clauses = append(clauses, clause)
	}
	extraClauses, extraArgs := filterExclusionConditions(filter)
	clauses = append(clauses, extraClauses...)
	args = append(args, extraArgs...)
	if len(filter.ServerIDs) > 0 {
		marks := make([]string, len(filter.ServerIDs))
		for i, id := range filter.ServerIDs {
			marks[i] = "?"
			args = append(args, id)
		}
		clauses = append(clauses, `p."serverId" IN (`+strings.Join(marks, ",")+`)`)
	}
	return clauses, args, start, days, nil
}

func filterExclusionConditions(filter DashboardFilter) ([]string, []any) {
	clauses := []string{}
	args := []any{}
	for _, kind := range filter.ExcludedTypes {
		if clause := mediaTypeCondition(kind, "m"); clause != "" {
			clauses = append(clauses, "NOT ("+clause+")")
		}
	}
	for _, library := range filter.ExcludedLibraries {
		clauses = append(clauses, `(m."libraryName" IS NULL OR m."libraryName"<>?)`)
		args = append(args, library)
	}
	return clauses, args
}

// PlaybackConditions supplies the same period/media/server clauses to chart
// drilldowns as their aggregate dataset. Aliases must be p (history), m (media).
func PlaybackConditions(filter DashboardFilter) ([]string, []any, error) {
	clauses, args, _, _, err := analyticsConditions(filter, time.Now().In(config.Location()))
	return clauses, args, err
}
