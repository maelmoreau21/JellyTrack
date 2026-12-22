// Package stats provides analytics, dashboard aggregations, deep statistics, heatmaps, and predictions.
package stats

import (
	"context"
	"database/sql"
	"encoding/json"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/database"
)

// DashboardResult holds dashboard KPIs and trends.
type DashboardResult struct {
	PeriodDays int              `json:"periodDays"`
	Views      int64            `json:"views"`
	DurationMs int64            `json:"durationMs"`
	Users      int64            `json:"users"`
	Media      int64            `json:"media"`
	Activity   []map[string]any `json:"activity"`
}

// DeepStatsResult holds top directors, actors, and studios from the media catalog.
type DeepStatsResult struct {
	Directors []map[string]any `json:"directors"`
	Actors    []map[string]any `json:"actors"`
	Studios   []map[string]any `json:"studios"`
}

// HeatmapCell represents activity during a specific day of the week and hour.
type HeatmapCell struct {
	DayOfWeek int   `json:"dayOfWeek"` // 0=Sunday, 6=Saturday
	Day       int   `json:"day"`       // Alias for frontend compatibility
	Hour      int   `json:"hour"`      // 0-23
	Views     int64 `json:"views"`
	Value     int64 `json:"value"` // Alias for frontend compatibility
	Duration  int64 `json:"duration"`
}

// GetPredictions estimates future watch volume based on 30-day historical trend.
func GetPredictions(ctx context.Context, db *sql.DB, driver string) (map[string]any, error) {
	since := time.Now().UTC().AddDate(0, 0, -30).Format(time.RFC3339Nano)

	var count30d, dur30d int64
	q := database.Bind(`SELECT COUNT(*), COALESCE(SUM("durationWatched"), 0) FROM "PlaybackHistory" WHERE "startedAt" >= ?`, driver)
	_ = db.QueryRowContext(ctx, q, since).Scan(&count30d, &dur30d)

	dailyAvgViews := float64(count30d) / 30.0
	dailyAvgDur := float64(dur30d) / 30.0

	return map[string]any{
		"dailyEstimatedViews":     mathRound(dailyAvgViews, 1),
		"weeklyEstimatedViews":    mathRound(dailyAvgViews*7, 1),
		"monthlyEstimatedViews":   mathRound(dailyAvgViews*30, 0),
		"dailyEstimatedDurationS": mathRound(dailyAvgDur, 0),
	}, nil
}

// GetMetadataAudit identifies media items missing posters, resolutions, genres, or duration.
func GetMetadataAudit(ctx context.Context, db *sql.DB, driver string) (map[string]any, error) {
	var missingRes, missingDur, missingGenres int64
	_ = db.QueryRowContext(ctx, `SELECT COUNT(*) FROM "Media" WHERE "isAvailable"=1 AND LOWER("type") IN ('movie','episode','video','musicvideo','trailer') AND ("resolution" IS NULL OR TRIM("resolution")='' OR LOWER(TRIM("resolution")) IN ('unknown','undefined','n/a'))`).Scan(&missingRes)
	_ = db.QueryRowContext(ctx, `SELECT COUNT(*) FROM "Media" WHERE "isAvailable"=1 AND ("durationMs" IS NULL OR "durationMs" <= 0)`).Scan(&missingDur)
	_ = db.QueryRowContext(ctx, `SELECT COUNT(*) FROM "Media" WHERE "isAvailable"=1 AND `+database.ListText(driver, `"genres"`)+` IN ('[]','{}')`).Scan(&missingGenres)

	var totalMedia int64
	_ = db.QueryRowContext(ctx, `SELECT COUNT(*) FROM "Media" WHERE "isAvailable"=1`).Scan(&totalMedia)

	return map[string]any{
		"totalMedia":        totalMedia,
		"missingResolution": missingRes,
		"missingDuration":   missingDur,
		"missingGenres":     missingGenres,
	}, nil
}

func parseList(val any) []string {
	if val == nil {
		return nil
	}
	switch v := val.(type) {
	case string:
		var list []string
		if json.Unmarshal([]byte(v), &list) == nil {
			return list
		}
		// Try comma-separated or postgres array format "{A,B}"
		trimmed := strings.Trim(v, "{}")
		if trimmed != "" {
			return strings.Split(trimmed, ",")
		}
	case []string:
		return v
	case []byte:
		var list []string
		if json.Unmarshal(v, &list) == nil {
			return list
		}
	}
	return nil
}

func mathRound(val float64, precision int) float64 {
	pow := 1.0
	for i := 0; i < precision; i++ {
		pow *= 10.0
	}
	return float64(int64(val*pow+0.5)) / pow
}
