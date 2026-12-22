package api

import (
	"encoding/json"
	"fmt"
	"math"
	"net/http"
	"sort"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/auth"
	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/history"
	"github.com/maelmoreau21/jellytrack/internal/stats"
)

func getServerScope(r *http.Request) []string {
	serversParam := strings.TrimSpace(r.URL.Query().Get("servers"))
	if serversParam == "" {
		serversParam = strings.TrimSpace(r.URL.Query().Get("serverId"))
	}
	if serversParam == "" {
		if c, err := r.Cookie("jellytrack_server_scope"); err == nil {
			serversParam = strings.TrimSpace(c.Value)
		}
	}
	if serversParam == "" || strings.EqualFold(serversParam, "all") {
		return nil
	}
	var serverIDs []string
	for _, s := range strings.Split(serversParam, ",") {
		if trimmed := strings.TrimSpace(s); trimmed != "" {
			serverIDs = append(serverIDs, trimmed)
		}
	}
	return serverIDs
}

func (h *Handler) dashboard(w http.ResponseWriter, r *http.Request) {
	filter, err := dashboardFilter(r, 7)
	if err != nil {
		jsonError(w, 400, err.Error())
		return
	}
	cacheKey := ""
	if p, ok := auth.PrincipalFromContext(r.Context()); ok && p.IsAdmin() {
		key, _ := json.Marshal(filter)
		cacheKey = string(key)
		if data := h.cachedDashboard(cacheKey); data != nil {
			writeDashboardJSON(w, data)
			return
		}
	}

	res, err := stats.GetFullDashboard(r.Context(), h.db, h.driver, filter)
	if err != nil {
		jsonError(w, 500, "Impossible de charger les statistiques.")
		return
	}

	clauses, args, err := stats.PlaybackConditions(filter)
	if err != nil {
		jsonError(w, 400, err.Error())
		return
	}
	clauses = append(clauses, history.ZappingClause("p"))
	res.ServerActivity, err = h.recoveredRows(r, `SELECT p."serverId",s."name",COUNT(*) AS "plays",COALESCE(SUM(p."durationWatched"),0)/3600.0 AS "hours" FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" JOIN "Server" s ON s."id"=p."serverId" WHERE `+strings.Join(clauses, " AND ")+` GROUP BY p."serverId",s."name" ORDER BY s."name",p."serverId"`, args...)
	if err != nil {
		jsonError(w, 500, "Cannot compare server activity")
		return
	}
	if cacheKey != "" {
		data, err := json.Marshal(res)
		if err != nil {
			jsonError(w, 500, "Statistiques illisibles.")
			return
		}
		h.storeDashboard(cacheKey, data)
		writeDashboardJSON(w, data)
		return
	}
	jsonResponse(w, 200, res)
}

func (h *Handler) deepStats(w http.ResponseWriter, r *http.Request) {
	if r.URL.Query().Get("catalogue") == "true" {
		h.catalogueDeepStats(w, r)
		return
	}
	filter, err := dashboardFilter(r, 30)
	if err != nil {
		jsonError(w, 400, err.Error())
		return
	}

	res, err := stats.GetDetailedDeepInsights(r.Context(), h.db, h.driver, filter)
	if err != nil {
		jsonError(w, 500, "Erreur de lecture.")
		return
	}

	jsonResponse(w, 200, res)
}

func (h *Handler) granularStats(w http.ResponseWriter, r *http.Request) {
	filter, err := dashboardFilter(r, 30)
	if err != nil {
		jsonError(w, 400, err.Error())
		return
	}

	res, err := stats.GetGranularAnalysis(r.Context(), h.db, h.driver, filter)
	if err != nil {
		jsonError(w, 500, "Erreur de lecture.")
		return
	}

	jsonResponse(w, 200, res)
}

func (h *Handler) analysisStats(w http.ResponseWriter, r *http.Request) {
	ctx := r.Context()
	excluded := excludedLibrariesClause(h.driver, "m")

	mediaRows, err := h.db.QueryContext(ctx, database.Bind(`
		SELECT m."id", COALESCE(m."type",''), COALESCE(m."resolution",''), COALESCE(m."durationMs",0), COALESCE(m."libraryName",'Uncategorized'), `+database.ListText(h.driver, `m."genres"`)+`
		FROM "Media" m
		WHERE `+excluded, h.driver))
	if err != nil {
		jsonError(w, 500, "Erreur lors de l'analyse des médias.")
		return
	}
	defer mediaRows.Close()

	totalMedia := 0
	uniqueGenresSet := make(map[string]struct{})
	var durationSum int64
	var durationCount int64

	res4K := 0
	res1440p := 0
	res1080p := 0
	res720p := 0
	resSD := 0

	libraryCounts := make(map[string]int)

	for mediaRows.Next() {
		var id, mType, res, lib, genresRaw string
		var dur int64
		if err := mediaRows.Scan(&id, &mType, &res, &dur, &lib, &genresRaw); err == nil {
			if mType == "Movie" || mType == "Series" || mType == "MusicAlbum" {
				totalMedia++
			}
			for _, g := range parseStringList(genresRaw) {
				if g != "" {
					uniqueGenresSet[g] = struct{}{}
				}
			}
			if dur > 0 {
				durationSum += dur
				durationCount++
			}
			if lib != "" {
				libraryCounts[lib]++
			}

			if mType == "Movie" || mType == "Series" || mType == "Episode" {
				rLow := strings.ToLower(res)
				if strings.Contains(rLow, "4k") || strings.Contains(rLow, "2160") || strings.Contains(rLow, "uhd") {
					res4K++
				} else if strings.Contains(rLow, "1440") || strings.Contains(rLow, "2k") || strings.Contains(rLow, "qhd") {
					res1440p++
				} else if strings.Contains(rLow, "1080") || strings.Contains(rLow, "fhd") {
					res1080p++
				} else if strings.Contains(rLow, "720") || strings.Contains(rLow, "hd") {
					res720p++
				} else if len(rLow) > 0 && rLow != "unknown" {
					resSD++
				}
			}
		}
	}

	avgMinutes := 0
	if durationCount > 0 {
		avgMinutes = int((durationSum / durationCount) / 60000)
	}

	type LibItem struct {
		Name  string `json:"name"`
		Count int    `json:"count"`
	}
	var topLibraries []LibItem
	for name, count := range libraryCounts {
		topLibraries = append(topLibraries, LibItem{Name: name, Count: count})
	}
	sort.Slice(topLibraries, func(i, j int) bool {
		return topLibraries[i].Count > topLibraries[j].Count || topLibraries[i].Count == topLibraries[j].Count && topLibraries[i].Name < topLibraries[j].Name
	})
	if len(topLibraries) > 8 {
		topLibraries = topLibraries[:8]
	}

	// Binge watching analysis (30 days)
	since30 := time.Now().UTC().AddDate(0, 0, -30).Format(time.RFC3339Nano)
	epRows, err := h.db.QueryContext(ctx, database.Bind(`
		SELECT p."userId", p."startedAt", p."durationWatched", m."title", COALESCE(m."parentId",'')
		FROM "PlaybackHistory" p
		JOIN "Media" m ON m."id" = p."mediaId"
		WHERE p."startedAt" >= ? AND m."type" = 'Episode' AND p."durationWatched" >= 60
		ORDER BY p."userId", p."startedAt" ASC
	`, h.driver), since30)

	type bingeRun struct {
		seriesTitle string
		episodes    int
		durationSec int64
	}
	var runs []bingeRun

	if err == nil {
		defer epRows.Close()

		var currentUserId string
		var currentParentId string
		var currentTitle string
		var runCount int
		var runDur int64
		var lastEnd int64

		flushRun := func() {
			if runCount >= 3 {
				runs = append(runs, bingeRun{
					seriesTitle: currentTitle,
					episodes:    runCount,
					durationSec: runDur,
				})
			}
		}

		for epRows.Next() {
			var uId, started, title, parentId string
			var dur int64
			if err := epRows.Scan(&uId, &started, &dur, &title, &parentId); err == nil {
				startTime := parseTimeMs(started)
				endTime := startTime + dur*1000

				seriesKey := parentId
				if seriesKey == "" {
					seriesKey = title
				}

				if uId == currentUserId && seriesKey == currentParentId && (startTime-lastEnd) <= 45*60*1000 {
					runCount++
					runDur += dur
					lastEnd = endTime
				} else {
					flushRun()
					currentUserId = uId
					currentParentId = seriesKey
					currentTitle = title
					runCount = 1
					runDur = dur
					lastEnd = endTime
				}
			}
		}
		flushRun()
	}

	totalBingeSessions := len(runs)
	totalBingeEp := 0
	maxEp := 0
	type seriesAgg struct {
		title       string
		sessions    int
		totalHours  float64
		maxEpisodes int
		totalEp     int
	}
	seriesMap := make(map[string]*seriesAgg)

	for _, r := range runs {
		totalBingeEp += r.episodes
		if r.episodes > maxEp {
			maxEp = r.episodes
		}
		entry, ok := seriesMap[r.seriesTitle]
		if !ok {
			entry = &seriesAgg{title: r.seriesTitle}
			seriesMap[r.seriesTitle] = entry
		}
		entry.sessions++
		entry.totalHours += float64(r.durationSec) / 3600.0
		entry.totalEp += r.episodes
		if r.episodes > entry.maxEpisodes {
			entry.maxEpisodes = r.episodes
		}
	}

	avgEpPerSession := 0.0
	if totalBingeSessions > 0 {
		avgEpPerSession = math.Round((float64(totalBingeEp)/float64(totalBingeSessions))*10) / 10
	}

	type SeriesItem struct {
		SeriesTitle            string  `json:"seriesTitle"`
		TotalBingeSessions     int     `json:"totalBingeSessions"`
		AvgEpisodesPerSession  float64 `json:"avgEpisodesPerSession"`
		MaxEpisodesInSingleRun int     `json:"maxEpisodesInSingleRun"`
		TotalHoursBunged       float64 `json:"totalHoursBunged"`
	}
	var allBingedSeries []SeriesItem
	for _, s := range seriesMap {
		avgEp := 0.0
		if s.sessions > 0 {
			avgEp = math.Round((float64(s.totalEp)/float64(s.sessions))*10) / 10
		}
		allBingedSeries = append(allBingedSeries, SeriesItem{
			SeriesTitle:            s.title,
			TotalBingeSessions:     s.sessions,
			AvgEpisodesPerSession:  avgEp,
			MaxEpisodesInSingleRun: s.maxEpisodes,
			TotalHoursBunged:       math.Round(s.totalHours*10) / 10,
		})
	}
	sort.Slice(allBingedSeries, func(i, j int) bool {
		a, b := allBingedSeries[i], allBingedSeries[j]
		return a.TotalBingeSessions > b.TotalBingeSessions || a.TotalBingeSessions == b.TotalBingeSessions && a.SeriesTitle < b.SeriesTitle
	})
	if len(allBingedSeries) > 6 {
		allBingedSeries = allBingedSeries[:6]
	}

	// Taste insights (30 days)
	tasteRows, err := h.db.QueryContext(ctx, database.Bind(`
		SELECT `+database.ListText(h.driver, `m."genres"`)+`, COALESCE(p."durationWatched",0)
		FROM "PlaybackHistory" p
		JOIN "Media" m ON m."id" = p."mediaId"
		WHERE p."startedAt" >= ? AND p."durationWatched" >= 60
	`, h.driver), since30)

	genreHours := make(map[string]float64)
	var totalTasteHours float64
	if err == nil {
		defer tasteRows.Close()
		for tasteRows.Next() {
			var genresRaw string
			var dur int64
			if err := tasteRows.Scan(&genresRaw, &dur); err == nil {
				h := float64(dur) / 3600.0
				totalTasteHours += h
				for _, g := range parseStringList(genresRaw) {
					if g != "" {
						genreHours[g] += h
					}
				}
			}
		}
	}

	type GenreBreakdown struct {
		Name       string  `json:"name"`
		TotalHours float64 `json:"totalHours"`
		Percentage int     `json:"percentage"`
	}
	var topGenresBreakdown []GenreBreakdown
	for g, h := range genreHours {
		pct := 0
		if totalTasteHours > 0 {
			pct = int(math.Round((h / totalTasteHours) * 100))
		}
		topGenresBreakdown = append(topGenresBreakdown, GenreBreakdown{
			Name:       g,
			TotalHours: math.Round(h*10) / 10,
			Percentage: pct,
		})
	}
	sort.Slice(topGenresBreakdown, func(i, j int) bool {
		a, b := topGenresBreakdown[i], topGenresBreakdown[j]
		return a.TotalHours > b.TotalHours || a.TotalHours == b.TotalHours && a.Name < b.Name
	})
	if len(topGenresBreakdown) > 6 {
		topGenresBreakdown = topGenresBreakdown[:6]
	}

	type AcquisitionSuggestion struct {
		Category     string `json:"category"`
		Title        string `json:"title"`
		Reason       string `json:"reason"`
		ScorePercent int    `json:"scorePercent"`
		Badge        string `json:"badge"`
	}
	// Only what the history shows: the score is the share of the time watched.
	suggestions := []AcquisitionSuggestion{}
	for i, genre := range topGenresBreakdown[:min(2, len(topGenresBreakdown))] {
		suggestions = append(suggestions, AcquisitionSuggestion{
			Category:     "Genre",
			Title:        genre.Name,
			Reason:       fmt.Sprintf("%.1fh visionnées, soit %d%% du temps total.", genre.TotalHours, genre.Percentage),
			ScorePercent: genre.Percentage,
			Badge:        fmt.Sprintf("N° %d", i+1),
		})
	}

	deep, _ := stats.GetDetailedDeepInsights(ctx, h.db, h.driver, stats.DashboardFilter{Days: 30})

	jsonResponse(w, 200, map[string]any{
		"content": map[string]any{
			"totalMedia":         totalMedia,
			"uniqueGenres":       len(uniqueGenresSet),
			"avgDurationMinutes": avgMinutes,
		},
		"resolutions": map[string]int{
			"res4K":    res4K,
			"res1440p": res1440p,
			"res1080p": res1080p,
			"res720p":  res720p,
			"resSD":    resSD,
		},
		"topLibraries": topLibraries,
		"binge": map[string]any{
			"totalBingeSessionsMonth": totalBingeSessions,
			"avgEpisodesPerSession":   avgEpPerSession,
			"maxEpisodesInSingleRun":  maxEp,
			"allBingedSeries":         allBingedSeries,
		},
		"smartInsights": map[string]any{
			"acquisitionSuggestions": suggestions,
			"topGenres":              topGenresBreakdown,
		},
		"deep": map[string]any{
			"topDirectors": deep.TopDirectors,
			"topActors":    deep.TopActors,
			"topStudios":   deep.TopStudios,
		},
	})
}

func parseTimeMs(s string) int64 {
	t, err := database.ParseTime(s)
	if err != nil {
		return 0
	}
	return t.UnixMilli()
}

func (h *Handler) networkStats(w http.ResponseWriter, r *http.Request) {
	filter, err := dashboardFilter(r, 30)
	if err != nil {
		jsonError(w, 400, err.Error())
		return
	}

	res, err := stats.GetNetworkAnalysis(r.Context(), h.db, h.driver, filter)
	if err != nil {
		jsonError(w, 500, "Erreur de lecture.")
		return
	}

	jsonResponse(w, 200, res)
}

func (h *Handler) geoStats(w http.ResponseWriter, r *http.Request) { h.recoveredGeoStats(w, r) }
