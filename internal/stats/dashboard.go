// Package stats provides analytics, dashboard aggregations, deep statistics, heatmaps, and predictions.
package stats

import (
	"context"
	"database/sql"
	"fmt"
	"math"
	"slices"
	"sort"
	"strconv"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/config"
	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/history"
	"github.com/maelmoreau21/jellytrack/internal/media"
)

// DashboardFilter configures scope and time bounds for dashboard aggregations.
type DashboardFilter struct {
	TimeRange         string // "24h", "7d", "30d", "90d", "365d", "all", "custom"
	Days              int    // fallback integer days
	From              string // ISO date string e.g. "2026-10-01"
	To                string // ISO date string e.g. "2026-10-08"
	MediaType         string // "Movie", "Series", "Audio", "Book"
	ServerIDs         []string
	ExcludedLibraries []string
	ExcludedTypes     []string
}

// DashboardNamedValue represents a key-value pair for charts.
type DashboardNamedValue struct {
	Name  string  `json:"name"`
	Value float64 `json:"value"`
}

// DashboardHourlyPoint represents activity in an hour of day.
type DashboardHourlyPoint struct {
	Hour  string `json:"hour"`
	Count int64  `json:"count"`
}

// DashboardDayPoint represents activity by day of the week.
type DashboardDayPoint struct {
	Day      string `json:"day"`
	DayIndex int    `json:"dayIndex"`
	Count    int64  `json:"count"`
}

// DashboardTrendPoint represents volume and play counts over time.
type DashboardTrendPoint struct {
	Time         string  `json:"time"`
	MovieVolume  float64 `json:"movieVolume"`
	SeriesVolume float64 `json:"seriesVolume"`
	MusicVolume  float64 `json:"musicVolume"`
	BooksVolume  float64 `json:"booksVolume"`
	TotalViews   int64   `json:"totalViews"`
	MoviePlays   int64   `json:"moviePlays"`
	SeriesPlays  int64   `json:"seriesPlays"`
	MusicPlays   int64   `json:"musicPlays"`
	BooksPlays   int64   `json:"booksPlays"`
}

// DashboardServerLoad represents concurrent server load over time.
type DashboardServerLoad struct {
	Time        string `json:"time"`
	PeakStreams int    `json:"peakStreams"`
}

// DashboardTopUser represents a high-activity user.
type DashboardTopUser struct {
	ID             string  `json:"id"`
	JellyfinUserID string  `json:"jellyfinUserId"`
	Username       string  `json:"username"`
	Hours          float64 `json:"hours"`
}

// DashboardMonthlyPoint represents watch time in a month.
type DashboardMonthlyPoint struct {
	Month string  `json:"month"` // e.g. "2026_0"
	Hours float64 `json:"hours"`
}

// DashboardClientCat represents plays aggregated by device family.
type DashboardClientCat struct {
	Category string `json:"category"`
	Count    int64  `json:"count"`
}

// HeatmapDayPoint represents a single day cell in a contribution heatmap.
type HeatmapDayPoint struct {
	Date  string `json:"date"`
	Count int64  `json:"count"`
	Level int    `json:"level"`
}

// DashboardYearlyHeatmap represents GitHub-style contribution heatmaps.
type DashboardYearlyHeatmap struct {
	DataByType     map[string][]HeatmapDayPoint `json:"dataByType"`
	AvailableYears []int                        `json:"availableYears"`
	LibraryTypes   []string                     `json:"libraryTypes"`
}

// DashboardBreakdown represents media type breakdown stats.
type DashboardBreakdown struct {
	MovieViews  int64   `json:"movieViews"`
	MovieHours  float64 `json:"movieHours"`
	SeriesViews int64   `json:"seriesViews"`
	SeriesHours float64 `json:"seriesHours"`
	MusicViews  int64   `json:"musicViews"`
	MusicHours  float64 `json:"musicHours"`
	BooksViews  int64   `json:"booksViews"`
	BooksHours  float64 `json:"booksHours"`
}

// FullDashboardResult holds the comprehensive dashboard dataset for full parity.
type FullDashboardResult struct {
	// Backward-compatible fields
	PeriodDays int              `json:"periodDays"`
	Views      int64            `json:"views"`
	DurationMs int64            `json:"durationMs"`
	Users      int64            `json:"users"`
	Media      int64            `json:"media"`
	Activity   []map[string]any `json:"activity"`

	// Rich dashboard metrics
	TotalUsers            int64                   `json:"totalUsers"`
	HoursWatched          float64                 `json:"hoursWatched"`
	HoursGrowth           float64                 `json:"hoursGrowth"`
	PreviousHoursWatched  float64                 `json:"previousHoursWatched"`
	DirectPlayPercent     int                     `json:"directPlayPercent"`
	PeakConcurrentStreams int                     `json:"peakConcurrentStreams"`
	TotalPlays            int64                   `json:"totalPlays"`
	PlaysGrowth           float64                 `json:"playsGrowth"`
	PreviousPlays         int64                   `json:"previousPlays"`
	CurrentActiveUsers    int                     `json:"currentActiveUsers"`
	ActiveUsersGrowth     float64                 `json:"activeUsersGrowth"`
	PreviousActiveUsers   int                     `json:"previousActiveUsers"`
	TodayPlays            int64                   `json:"todayPlays"`
	TodayHours            string                  `json:"todayHours"`
	TodayActiveUsers      int64                   `json:"todayActiveUsers"`
	Breakdown             DashboardBreakdown      `json:"breakdown"`
	TrendData             []DashboardTrendPoint   `json:"trendData"`
	CategoryPieData       []DashboardNamedValue   `json:"categoryPieData"`
	HourlyChartData       []DashboardHourlyPoint  `json:"hourlyChartData"`
	DayOfWeekChartData    []DashboardDayPoint     `json:"dayOfWeekChartData"`
	PlatformChartData     []DashboardNamedValue   `json:"platformChartData"`
	ServerActivity        []map[string]any        `json:"serverActivity"`
	ServerLoadData        []DashboardServerLoad   `json:"serverLoadData"`
	TopUsers              []DashboardTopUser      `json:"topUsers"`
	MonthlyWatchData      []DashboardMonthlyPoint `json:"monthlyWatchData"`
	CompletionData        []DashboardNamedValue   `json:"completionData"`
	ClientCategoryData    []DashboardClientCat    `json:"clientCategoryData"`
	YearlyHeatmap         DashboardYearlyHeatmap  `json:"yearlyHeatmap"`
}

// CategorizeClient categorizes client application strings into ecosystem families.
func CategorizeClient(clientName string) string {
	lower := strings.ToLower(clientName)
	if strings.Contains(lower, "feishin") {
		return "Desktop"
	}
	if strings.Contains(lower, "finamp") {
		return "Mobile"
	}
	if strings.Contains(lower, "tv") || strings.Contains(lower, "androidtv") || strings.Contains(lower, "firestick") ||
		strings.Contains(lower, "roku") || strings.Contains(lower, "chromecast") || strings.Contains(lower, "apple tv") ||
		strings.Contains(lower, "kodi") || strings.Contains(lower, "swiftfin") || strings.Contains(lower, "infuse") {
		return "TV"
	}
	if strings.Contains(lower, "web") || strings.Contains(lower, "jellyfin web") || strings.Contains(lower, "browser") ||
		strings.Contains(lower, "chrome") || strings.Contains(lower, "firefox") || strings.Contains(lower, "safari") ||
		strings.Contains(lower, "edge") {
		return "Web"
	}
	if strings.Contains(lower, "mobile") || strings.Contains(lower, "android") || strings.Contains(lower, "ios") ||
		strings.Contains(lower, "iphone") || strings.Contains(lower, "ipad") || strings.Contains(lower, "findroid") {
		return "Mobile"
	}
	if strings.Contains(lower, "desktop") || strings.Contains(lower, "jellyfin media player") || strings.Contains(lower, "mpv") ||
		strings.Contains(lower, "vlc") || strings.Contains(lower, "windows") || strings.Contains(lower, "macos") ||
		strings.Contains(lower, "linux") {
		return "Desktop"
	}
	return "Autre"
}

// NormalizeResolution formats resolution values into standard labels.
func NormalizeResolution(raw string) string {
	trimmed := strings.TrimSpace(raw)
	if trimmed == "" {
		return "Unknown"
	}
	lower := strings.ToLower(trimmed)
	if lower == "directplay" || lower == "transcode" || lower == "remux" || lower == "unknown" {
		return "Unknown"
	}
	if strings.Contains(lower, "4k") || strings.Contains(lower, "2160") || strings.Contains(lower, "3840") || strings.Contains(lower, "uhd") {
		return "4K"
	}
	if strings.Contains(lower, "1080p") || strings.Contains(lower, "1080") || strings.Contains(lower, "fhd") {
		return "1080p"
	}
	if strings.Contains(lower, "1440p") || strings.Contains(lower, "2560x1440") || strings.Contains(lower, "2k") {
		return "1440p"
	}
	if strings.Contains(lower, "720p") || strings.Contains(lower, "720") || strings.Contains(lower, "hd") {
		return "720p"
	}
	if strings.Contains(lower, "480p") || strings.Contains(lower, "480") || strings.Contains(lower, "sd") {
		return "SD"
	}
	return trimmed
}

type playbackRawItem struct {
	startedAt       time.Time
	durationWatched int64
	playMethod      string
	clientName      string
	userId          string
	username        string
	jellyfinUserId  string
	mediaType       string
	parentId        string
}

// GetFullDashboard aggregates all necessary data for the comprehensive JellyTrack dashboard.
func GetFullDashboard(ctx context.Context, db *sql.DB, driver string, filter DashboardFilter) (FullDashboardResult, error) {
	location := config.Location()
	now := time.Now().In(location)
	timeRange := strings.ToLower(strings.TrimSpace(filter.TimeRange))
	if filter.Days <= 0 {
		filter.Days = 7
	}
	currentStart, currentEnd, daysCount, err := timeBounds(filter, now)
	if err != nil {
		return FullDashboardResult{}, err
	}
	var previousStart, previousEnd *time.Time
	hasPrev := currentStart != nil
	if hasPrev {
		periodEnd := now
		if currentEnd != nil {
			periodEnd = *currentEnd
		}
		previous := currentStart.Add(-periodEnd.Sub(*currentStart))
		previousStart, previousEnd = &previous, currentStart
	} else {
		daysCount = 365
	}
	// 1. Total counts of users and media
	var totalUsers, totalMedia int64
	userWhere := `WHERE "isActive"=TRUE`
	var userArgs []any
	if len(filter.ServerIDs) > 0 {
		placeholders := make([]string, len(filter.ServerIDs))
		for i, sid := range filter.ServerIDs {
			placeholders[i] = "?"
			userArgs = append(userArgs, sid)
		}
		userWhere += ` AND "serverId" IN (` + strings.Join(placeholders, ",") + `)`
	}
	_ = db.QueryRowContext(ctx, database.Bind(`SELECT COUNT(*) FROM "User" `+userWhere, driver), userArgs...).Scan(&totalUsers)
	mediaWhere := []string{media.ExcludedLibrariesClause(driver, "m"), `m."isAvailable"=1`}
	mediaArgs := []any{}
	extraClauses, extraArgs := filterExclusionConditions(filter)
	mediaWhere = append(mediaWhere, extraClauses...)
	mediaArgs = append(mediaArgs, extraArgs...)
	if clause := mediaTypeCondition(filter.MediaType, "m"); clause != "" {
		mediaWhere = append(mediaWhere, clause)
	}
	if len(filter.ServerIDs) > 0 {
		marks := make([]string, len(filter.ServerIDs))
		for i, id := range filter.ServerIDs {
			marks[i] = "?"
			mediaArgs = append(mediaArgs, id)
		}
		mediaWhere = append(mediaWhere, `m."serverId" IN (`+strings.Join(marks, ",")+`)`)
	}
	if err := db.QueryRowContext(ctx, database.Bind(`SELECT COUNT(*) FROM "Media" m WHERE `+strings.Join(mediaWhere, " AND "), driver), mediaArgs...).Scan(&totalMedia); err != nil {
		return FullDashboardResult{}, err
	}

	// 2. Fetch Playback History with Media and User joins
	var whereClauses []string
	var args []any

	excludedLibClause := media.ExcludedLibrariesClause(driver, "m")
	if excludedLibClause != "" {
		whereClauses = append(whereClauses, excludedLibClause)
	}
	whereClauses = append(whereClauses, history.ZappingClause("p"))

	if currentStart != nil {
		whereClauses = append(whereClauses, `p."startedAt" >= ?`)
		args = append(args, currentStart.UTC().Format(time.RFC3339Nano))
	}
	if currentEnd != nil {
		whereClauses = append(whereClauses, `p."startedAt" < ?`)
		args = append(args, currentEnd.UTC().Format(time.RFC3339Nano))
	}
	whereClauses = append(whereClauses, extraClauses...)
	args = append(args, extraArgs...)

	if filter.MediaType != "" {
		mType := strings.ToLower(filter.MediaType)
		if mType == "movie" {
			whereClauses = append(whereClauses, `m."type" = 'Movie'`)
		} else if mType == "series" {
			whereClauses = append(whereClauses, `m."type" IN ('Series', 'Episode', 'Season')`)
		} else if mType == "audio" || mType == "music" {
			whereClauses = append(whereClauses, `m."type" IN ('Audio', 'Track', 'MusicAlbum')`)
		} else if mType == "book" {
			whereClauses = append(whereClauses, `m."type" IN ('Book', 'AudioBook')`)
		}
	}

	if len(filter.ServerIDs) > 0 {
		placeholders := make([]string, len(filter.ServerIDs))
		for i, sid := range filter.ServerIDs {
			placeholders[i] = "?"
			args = append(args, sid)
		}
		whereClauses = append(whereClauses, `p."serverId" IN (`+strings.Join(placeholders, ",")+`)`)
	}

	historyQuery := fmt.Sprintf(`
		SELECT p."startedAt", p."durationWatched", COALESCE(p."playMethod", 'DirectPlay'),
		       COALESCE(p."clientName", '?'), COALESCE(p."userId", ''),
		       COALESCE(u."username", ''), COALESCE(u."jellyfinUserId", ''),
		       COALESCE(m."type", 'Unknown'), COALESCE(m."parentId", '')
		FROM "PlaybackHistory" p
		LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
		LEFT JOIN "User" u ON u."id" = p."userId" AND u."serverId"=p."serverId"
		WHERE %s
		ORDER BY p."startedAt" ASC
	`, strings.Join(whereClauses, " AND "))

	getBucketKey := func(t time.Time) string {
		if timeRange == "24h" || timeRange == "1d" {
			return fmt.Sprintf("%02d:00", t.Hour())
		}
		if timeRange == "all" || daysCount > 90 {
			return fmt.Sprintf("%02d/%d", t.Month(), t.Year())
		}
		return fmt.Sprintf("%02d/%02d", t.Day(), t.Month())
	}

	// 6. Datasets: TrendData, Breakdown, Hourly, DayOfWeek, Platforms, ClientFamilies, etc.
	var movieViews, seriesViews, musicViews, booksViews int64
	var movieSec, seriesSec, musicSec, booksSec int64

	trendMap := make(map[string]*DashboardTrendPoint)
	var trendKeys []string
	hourlyMap := make([]int64, 24)
	dayOfWeekMap := make([]int64, 7)
	platformMap := make(map[string]int64)
	clientCatMap := make(map[string]int64)
	monthlyWatchMap := make(map[string]float64)
	seriesTracker := map[string]map[string]bool{}
	userDurationMap := make(map[string]struct {
		uname, jid string
		sec        int64
	})

	// Pre-populate chronological time buckets so charts always have full axes and gridlines
	if currentStart != nil {
		if timeRange == "24h" || timeRange == "1d" {
			for h := 0; h < 24; h++ {
				k := fmt.Sprintf("%02d:00", h)
				tp := &DashboardTrendPoint{Time: k}
				trendMap[k] = tp
				trendKeys = append(trendKeys, k)
			}
		} else if daysCount > 0 && daysCount <= 90 {
			for d := 0; d < daysCount; d++ {
				dayTime := currentStart.AddDate(0, 0, d)
				k := fmt.Sprintf("%02d/%02d", dayTime.Day(), dayTime.Month())
				if _, exists := trendMap[k]; !exists {
					tp := &DashboardTrendPoint{Time: k}
					trendMap[k] = tp
					trendKeys = append(trendKeys, k)
				}
			}
		}
	}

	// Completion counts
	var completedCount, partialCount, abandonedCount int64

	// Encode the boundary kind in the low bit: starts sort before ends at
	// the same second, preserving the historical inclusive concurrency count.
	// One integer halves storage and permits the faster typed integer sort.
	var events []int64
	rows, err := db.QueryContext(ctx, database.Bind(historyQuery, driver), args...)
	if err != nil {
		return FullDashboardResult{}, err
	}
	defer rows.Close()

	var totalPlays int64
	var totalDurationSec int64
	var directPlayCount int64
	activeUserSet := make(map[string]bool)

	for rows.Next() {
		var item playbackRawItem
		var startedStr string
		if err := rows.Scan(
			&startedStr, &item.durationWatched, &item.playMethod,
			&item.clientName, &item.userId,
			&item.username, &item.jellyfinUserId,
			&item.mediaType, &item.parentId,
		); err == nil {
			t, pErr := database.ParseTime(startedStr)
			if pErr == nil {
				item.startedAt = t.In(location)
				totalPlays++
				h := item

				startUnix := h.startedAt.Unix()
				endUnix := startUnix + h.durationWatched
				if endUnix <= startUnix {
					endUnix = startUnix + 60
				}
				events = append(events, startUnix*2, endUnix*2+1)

				// Category breakdown
				mType := strings.ToLower(h.mediaType)
				hHours := float64(h.durationWatched) / 3600.0

				bucketKey := getBucketKey(h.startedAt)
				tp, exists := trendMap[bucketKey]
				if !exists {
					tp = &DashboardTrendPoint{Time: bucketKey}
					trendMap[bucketKey] = tp
					trendKeys = append(trendKeys, bucketKey)
				}
				tp.TotalViews++

				if strings.Contains(mType, "movie") {
					movieViews++
					movieSec += h.durationWatched
					tp.MovieVolume = tp.MovieVolume + hHours
					tp.MoviePlays++
				} else if strings.Contains(mType, "series") || strings.Contains(mType, "episode") {
					seriesViews++
					seriesSec += h.durationWatched
					tp.SeriesVolume = tp.SeriesVolume + hHours
					if seriesTracker[bucketKey] == nil {
						seriesTracker[bucketKey] = map[string]bool{}
					}
					seriesKey := h.parentId
					if seriesKey == "" {
						seriesKey = "unknown"
					}
					if !seriesTracker[bucketKey][seriesKey] {
						tp.SeriesPlays++
						seriesTracker[bucketKey][seriesKey] = true
					}
				} else if strings.Contains(mType, "audio") || strings.Contains(mType, "track") {
					musicViews++
					musicSec += h.durationWatched
					tp.MusicVolume = tp.MusicVolume + hHours
					tp.MusicPlays++
				} else if strings.Contains(mType, "book") {
					booksViews++
					booksSec += h.durationWatched
					tp.BooksVolume = tp.BooksVolume + hHours
					tp.BooksPlays++
				}

				// Hourly & Day of Week
				hr := h.startedAt.Hour()
				if hr >= 0 && hr < 24 {
					hourlyMap[hr]++
				}
				dow := int(h.startedAt.Weekday())
				if dow >= 0 && dow < 7 {
					dayOfWeekMap[dow]++
				}

				// Platform / Client Ecosystem
				platformMap[h.clientName]++
				clientCatMap[CategorizeClient(h.clientName)]++

				// Monthly watch time: "YYYY_M" (0-indexed month)
				mKey := fmt.Sprintf("%d_%d", h.startedAt.Year(), int(h.startedAt.Month())-1)
				monthlyWatchMap[mKey] = monthlyWatchMap[mKey] + hHours

				// Top users
				if h.userId != "" {
					uEntry := userDurationMap[h.userId]
					uEntry.uname = h.username
					uEntry.jid = h.jellyfinUserId
					uEntry.sec += h.durationWatched
					userDurationMap[h.userId] = uEntry
				}

				totalDurationSec += item.durationWatched
				if strings.EqualFold(item.playMethod, "DirectPlay") {
					directPlayCount++
				}
				if item.userId != "" {
					activeUserSet[item.userId] = true
				}
			}
		}
	}

	if err := rows.Err(); err != nil {
		return FullDashboardResult{}, err
	}
	rows.Close()
	hoursWatched := math.Round((float64(totalDurationSec)/3600.0)*10) / 10
	currentActiveUsers := len(activeUserSet)
	directPlayPercent := 100
	if totalPlays > 0 {
		directPlayPercent = int((float64(directPlayCount) / float64(totalPlays)) * 100)
	}

	// 3. Previous period comparisons for growths
	var previousPlays, previousDurationSec, previousActiveUsers int64
	var playsGrowth, hoursGrowth, activeUsersGrowth float64
	if hasPrev && previousStart != nil && previousEnd != nil {
		prevWhere := []string{
			excludedLibClause,
			history.ZappingClause("p"),
			`p."startedAt" >= ?`,
			`p."startedAt" < ?`,
		}
		prevArgs := []any{previousStart.UTC().Format(time.RFC3339Nano), previousEnd.UTC().Format(time.RFC3339Nano)}
		prevWhere = append(prevWhere, extraClauses...)
		prevArgs = append(prevArgs, extraArgs...)
		if filter.MediaType != "" {
			mType := strings.ToLower(filter.MediaType)
			if mType == "movie" {
				prevWhere = append(prevWhere, `m."type" = 'Movie'`)
			} else if mType == "series" {
				prevWhere = append(prevWhere, `m."type" IN ('Series', 'Episode', 'Season')`)
			} else if mType == "audio" || mType == "music" {
				prevWhere = append(prevWhere, `m."type" IN ('Audio', 'Track', 'MusicAlbum')`)
			} else if mType == "book" {
				prevWhere = append(prevWhere, `m."type" IN ('Book', 'AudioBook')`)
			}
		}
		if len(filter.ServerIDs) > 0 {
			placeholders := make([]string, len(filter.ServerIDs))
			for i, sid := range filter.ServerIDs {
				placeholders[i] = "?"
				prevArgs = append(prevArgs, sid)
			}
			prevWhere = append(prevWhere, `p."serverId" IN (`+strings.Join(placeholders, ",")+`)`)
		}

		prevQ := database.Bind(fmt.Sprintf(`
			SELECT COUNT(*), COALESCE(SUM(p."durationWatched"), 0), COUNT(DISTINCT p."userId")
			FROM "PlaybackHistory" p
			LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
			WHERE %s
		`, strings.Join(prevWhere, " AND ")), driver)
		_ = db.QueryRowContext(ctx, prevQ, prevArgs...).Scan(&previousPlays, &previousDurationSec, &previousActiveUsers)

		prevHours := math.Round((float64(previousDurationSec)/3600.0)*10) / 10
		if previousPlays > 0 {
			playsGrowth = math.Round(((float64(totalPlays)-float64(previousPlays))/float64(previousPlays))*1000) / 10
		}
		if prevHours > 0 {
			hoursGrowth = math.Round(((hoursWatched-prevHours)/prevHours)*1000) / 10
		}
		if previousActiveUsers > 0 {
			activeUsersGrowth = math.Round(((float64(currentActiveUsers)-float64(previousActiveUsers))/float64(previousActiveUsers))*1000) / 10
		}
	}

	// 4. Today statistics
	todayScope := filter
	todayScope.TimeRange = "custom"
	todayScope.From = now.Format("2006-01-02")
	todayScope.To = todayScope.From
	todayWhere, todayArgs, _, _, err := analyticsConditions(todayScope, now)
	if err != nil {
		return FullDashboardResult{}, err
	}
	// SQLite imports/defaults may use a space instead of ISO's T separator.
	if driver == "sqlite" {
		for i, clause := range todayWhere {
			if clause == `p."startedAt" >= ?` {
				todayWhere[i] = `datetime(p."startedAt") >= datetime(?)`
			}
			if clause == `p."startedAt" < ?` {
				todayWhere[i] = `datetime(p."startedAt") < datetime(?)`
			}
		}
	}
	todayWhere = append(todayWhere, excludedLibClause, history.ZappingClause("p"))
	var todayPlays, todayDurationSec, todayActiveUsers int64
	todayQ := database.Bind(fmt.Sprintf(`
		SELECT COUNT(*), COALESCE(SUM(p."durationWatched"), 0), COUNT(DISTINCT p."userId")
		FROM "PlaybackHistory" p
		LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
		WHERE %s
	`, strings.Join(todayWhere, " AND ")), driver)
	if err := db.QueryRowContext(ctx, todayQ, todayArgs...).Scan(&todayPlays, &todayDurationSec, &todayActiveUsers); err != nil {
		return FullDashboardResult{}, err
	}
	todayHoursFloat := float64(todayDurationSec) / 3600.0
	todayHoursStr := fmt.Sprintf("%.1f", todayHoursFloat)

	// 5. Sweep-line for Peak Concurrent Streams & Server Load Timeline

	slices.Sort(events)

	var peakConcurrentStreams, currentStreams int
	serverLoadMap := make(map[string]int)

	for _, evt := range events {
		if evt&1 == 0 {
			currentStreams++
		} else {
			currentStreams--
		}
		if currentStreams > peakConcurrentStreams {
			peakConcurrentStreams = currentStreams
		}
		k := getBucketKey(time.Unix(evt>>1, 0).In(location))
		if currentStreams > serverLoadMap[k] {
			serverLoadMap[k] = currentStreams
		}
	}

	completions, err := getCumulativeCompletion(ctx, db, driver, filter, true)
	if err != nil {
		return FullDashboardResult{}, err
	}
	for _, entry := range completions {
		switch entry.Bucket {
		case "completed":
			completedCount++
		case "partial":
			partialCount++
		case "abandoned":
			abandonedCount++
		}
	}
	// Prepare ordered trend points
	var trendData []DashboardTrendPoint
	var serverLoadData []DashboardServerLoad
	for _, k := range trendKeys {
		p := *trendMap[k]
		p.MovieVolume = math.Round(p.MovieVolume*100) / 100
		p.SeriesVolume = math.Round(p.SeriesVolume*100) / 100
		p.MusicVolume = math.Round(p.MusicVolume*100) / 100
		p.BooksVolume = math.Round(p.BooksVolume*100) / 100
		trendData = append(trendData, p)
		serverLoadData = append(serverLoadData, DashboardServerLoad{
			Time:        k,
			PeakStreams: serverLoadMap[k],
		})
	}

	// Hourly chart (24 buckets)
	hourlyChartData := make([]DashboardHourlyPoint, 24)
	for i := 0; i < 24; i++ {
		hourlyChartData[i] = DashboardHourlyPoint{
			Hour:  fmt.Sprintf("%02d:00", i),
			Count: hourlyMap[i],
		}
	}

	// Day of week chart (7 buckets: Dim=0, Lun=1, ... Sam=6)
	dayNames := []string{"Dim", "Lun", "Mar", "Mer", "Jeu", "Ven", "Sam"}
	dayOfWeekChartData := make([]DashboardDayPoint, 7)
	for i := 0; i < 7; i++ {
		dayOfWeekChartData[i] = DashboardDayPoint{
			Day:      dayNames[i],
			DayIndex: i,
			Count:    dayOfWeekMap[i],
		}
	}

	// Platform chart data
	type pair struct {
		k string
		v int64
	}
	var platPairs []pair
	for k, v := range platformMap {
		platPairs = append(platPairs, pair{k, v})
	}
	sort.Slice(platPairs, func(i, j int) bool {
		return platPairs[i].v > platPairs[j].v || platPairs[i].v == platPairs[j].v && platPairs[i].k < platPairs[j].k
	})
	if len(platPairs) > 8 {
		platPairs = platPairs[:8]
	}
	var platformChartData []DashboardNamedValue
	for _, p := range platPairs {
		platformChartData = append(platformChartData, DashboardNamedValue{
			Name:  p.k,
			Value: float64(p.v),
		})
	}

	// Client family chart data
	var clientCategoryData []DashboardClientCat
	orderFamilies := []string{"TV", "Web", "Mobile", "Desktop", "Autre"}
	for _, fam := range orderFamilies {
		if cnt := clientCatMap[fam]; cnt > 0 {
			clientCategoryData = append(clientCategoryData, DashboardClientCat{
				Category: fam,
				Count:    cnt,
			})
		}
	}

	// Monthly watch data
	var monthlyWatchData []DashboardMonthlyPoint
	for mKey, hrs := range monthlyWatchMap {
		monthlyWatchData = append(monthlyWatchData, DashboardMonthlyPoint{
			Month: mKey,
			Hours: math.Round(hrs*10) / 10,
		})
	}
	sort.Slice(monthlyWatchData, func(i, j int) bool { return monthlyWatchData[i].Month < monthlyWatchData[j].Month })

	// Category Pie Data
	movieHours := math.Round((float64(movieSec)/3600.0)*10) / 10
	seriesHours := math.Round((float64(seriesSec)/3600.0)*10) / 10
	musicHours := math.Round((float64(musicSec)/3600.0)*10) / 10
	booksHours := math.Round((float64(booksSec)/3600.0)*10) / 10

	var categoryPieData []DashboardNamedValue
	if movieHours > 0 {
		categoryPieData = append(categoryPieData, DashboardNamedValue{Name: "movies", Value: math.Round(float64(movieSec)*100/3600) / 100})
	}
	if seriesHours > 0 {
		categoryPieData = append(categoryPieData, DashboardNamedValue{Name: "series", Value: math.Round(float64(seriesSec)*100/3600) / 100})
	}
	if musicHours > 0 {
		categoryPieData = append(categoryPieData, DashboardNamedValue{Name: "music", Value: math.Round(float64(musicSec)*100/3600) / 100})
	}
	if booksHours > 0 {
		categoryPieData = append(categoryPieData, DashboardNamedValue{Name: "books", Value: math.Round(float64(booksSec)*100/3600) / 100})
	}

	// Completion Data
	var completionData []DashboardNamedValue
	if completedCount > 0 {
		completionData = append(completionData, DashboardNamedValue{Name: "completed", Value: float64(completedCount)})
	}
	if partialCount > 0 {
		completionData = append(completionData, DashboardNamedValue{Name: "partial", Value: float64(partialCount)})
	}
	if abandonedCount > 0 {
		completionData = append(completionData, DashboardNamedValue{Name: "abandoned", Value: float64(abandonedCount)})
	}

	// Top Users
	var userList []DashboardTopUser
	for id, u := range userDurationMap {
		userList = append(userList, DashboardTopUser{
			ID:             id,
			JellyfinUserID: u.jid,
			Username:       u.uname,
			Hours:          math.Round((float64(u.sec)/3600.0)*10) / 10,
		})
	}
	sort.Slice(userList, func(i, j int) bool {
		return userList[i].Hours > userList[j].Hours || userList[i].Hours == userList[j].Hours && userList[i].ID < userList[j].ID
	})
	if len(userList) > 5 {
		userList = userList[:5]
	}

	// Activity daily array for backward-compatibility (active days only)
	var activityCompat []map[string]any
	for _, tp := range trendData {
		if tp.TotalViews > 0 {
			activityCompat = append(activityCompat, map[string]any{
				"day":   tp.Time,
				"views": tp.TotalViews,
			})
		}
	}

	// 7. Yearly Heatmap Matrix Data (Full Year history)
	heatmapDataByType := make(map[string]map[string]int64)
	heatmapDataByType["_total"] = make(map[string]int64)
	yearSet := make(map[int]bool)
	libTypeSet := make(map[string]bool)

	heatmapFilter := filter
	heatmapFilter.TimeRange, heatmapFilter.From, heatmapFilter.To = "all", "", ""
	heatmapWhere, heatmapArgs, _, _, _ := analyticsConditions(heatmapFilter, now)
	heatmapWhere = append(heatmapWhere, history.ZappingClause("p"), excludedLibClause)
	// Grouped by UTC hour in SQL, then attributed to the local calendar day. Zones
	// that are not whole hours away from UTC need the minute.
	precision := 13
	if _, offset := now.Zone(); offset%3600 != 0 {
		precision = 16
	}
	hmRows, hmErr := db.QueryContext(ctx, database.Bind(`
		SELECT substr(CAST(p."startedAt" AS TEXT), 1, `+strconv.Itoa(precision)+`) AS dt,
		       CASE WHEN m."type"='Movie' THEN 'Movie'
		            WHEN m."type" IN ('Series','Season','Episode') THEN 'Series'
		            WHEN m."type" IN ('Audio','Track','MusicAlbum') THEN 'Audio'
		            WHEN m."type" IN ('Book','AudioBook') THEN 'Book'
		            ELSE COALESCE(m."type", 'Unknown') END AS lib,
		       COUNT(*)
		FROM "PlaybackHistory" p
		LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
		WHERE `+strings.Join(heatmapWhere, " AND ")+`
		GROUP BY dt, lib
	`, driver), heatmapArgs...)
	if hmErr == nil {
		defer hmRows.Close()
		for hmRows.Next() {
			var dt, lib string
			var cnt int64
			if hmRows.Scan(&dt, &lib, &cnt) == nil && len(dt) >= precision {
				at, err := time.Parse("2006-01-02 15:04"[:precision], strings.Replace(dt, "T", " ", 1))
				if err != nil {
					continue
				}
				dt = at.In(location).Format("2006-01-02")
				if y, err := strconv.Atoi(dt[0:4]); err == nil {
					yearSet[y] = true
				}
				libTypeSet[lib] = true
				if _, ok := heatmapDataByType[lib]; !ok {
					heatmapDataByType[lib] = make(map[string]int64)
				}
				heatmapDataByType[lib][dt] += cnt
				heatmapDataByType["_total"][dt] += cnt
			}
		}
	}

	var availableYears []int
	for y := range yearSet {
		availableYears = append(availableYears, y)
	}
	if len(availableYears) == 0 {
		availableYears = append(availableYears, now.Year())
	}
	sort.Slice(availableYears, func(i, j int) bool { return availableYears[i] > availableYears[j] })

	var libraryTypes []string
	for lt := range libTypeSet {
		libraryTypes = append(libraryTypes, lt)
	}
	sort.Strings(libraryTypes)

	finalYearlyHeatmap := DashboardYearlyHeatmap{
		DataByType:     make(map[string][]HeatmapDayPoint),
		AvailableYears: availableYears,
		LibraryTypes:   libraryTypes,
	}

	for k, dateMap := range heatmapDataByType {
		var list []HeatmapDayPoint
		for d, count := range dateMap {
			lvl := 0
			if count > 0 {
				if count > 10 {
					lvl = 4
				} else if count > 5 {
					lvl = 3
				} else if count > 2 {
					lvl = 2
				} else {
					lvl = 1
				}
			}
			list = append(list, HeatmapDayPoint{
				Date:  d,
				Count: count,
				Level: lvl,
			})
		}
		sort.Slice(list, func(i, j int) bool { return list[i].Date < list[j].Date })
		finalYearlyHeatmap.DataByType[k] = list
	}

	return FullDashboardResult{
		PeriodDays:            daysCount,
		Views:                 totalPlays,
		DurationMs:            totalDurationSec * 1000,
		Users:                 totalUsers,
		Media:                 totalMedia,
		Activity:              activityCompat,
		TotalUsers:            totalUsers,
		HoursWatched:          hoursWatched,
		HoursGrowth:           hoursGrowth,
		PreviousHoursWatched:  math.Round((float64(previousDurationSec)/3600.0)*10) / 10,
		DirectPlayPercent:     directPlayPercent,
		PeakConcurrentStreams: peakConcurrentStreams,
		TotalPlays:            totalPlays,
		PlaysGrowth:           playsGrowth,
		PreviousPlays:         previousPlays,
		CurrentActiveUsers:    currentActiveUsers,
		ActiveUsersGrowth:     activeUsersGrowth,
		PreviousActiveUsers:   int(previousActiveUsers),
		TodayPlays:            todayPlays,
		TodayHours:            todayHoursStr,
		TodayActiveUsers:      todayActiveUsers,
		Breakdown: DashboardBreakdown{
			MovieViews:  movieViews,
			MovieHours:  movieHours,
			SeriesViews: seriesViews,
			SeriesHours: seriesHours,
			MusicViews:  musicViews,
			MusicHours:  musicHours,
			BooksViews:  booksViews,
			BooksHours:  booksHours,
		},
		TrendData:          trendData,
		CategoryPieData:    categoryPieData,
		HourlyChartData:    hourlyChartData,
		DayOfWeekChartData: dayOfWeekChartData,
		PlatformChartData:  platformChartData,
		ServerLoadData:     serverLoadData,
		TopUsers:           userList,
		MonthlyWatchData:   monthlyWatchData,
		CompletionData:     completionData,
		ClientCategoryData: clientCategoryData,
		YearlyHeatmap:      finalYearlyHeatmap,
	}, nil
}
