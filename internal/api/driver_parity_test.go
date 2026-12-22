package api

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"math"
	"net/http"
	"net/http/httptest"
	"reflect"
	"sort"
	"strings"
	"testing"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/auth"
	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/testdb"
)

// PostgreSQL is the default installation, SQLite the default test database.
// Every endpoint must answer the same thing on both: booleans, arrays and JSON
// columns are stored differently, and a query valid on one may fail on the other.

func parityList(driver string, values ...string) string {
	if driver == "postgres" {
		return `{"` + strings.Join(values, `","`) + `"}`
	}
	raw, _ := json.Marshal(values)
	return string(raw)
}

func seedParity(t *testing.T, db *sql.DB, driver, jellyfinURL string, now time.Time) {
	t.Helper()
	exec := func(query string, args ...any) {
		t.Helper()
		if _, err := db.Exec(database.Bind(query, driver), args...); err != nil {
			t.Fatalf("%s seed: %v\n%s", driver, err, query)
		}
	}
	at := func(d time.Duration) string { return now.Add(-d).Format(time.RFC3339Nano) }
	exec(`INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","isActive","createdAt","updatedAt") VALUES('s1','jf1','One',?,'key',TRUE,?,?)`, jellyfinURL, at(2000*time.Hour), at(2000*time.Hour))
	exec(`INSERT INTO "Server"("id","jellyfinServerId","name","url","isActive","createdAt","updatedAt") VALUES('s2','jf2','Two','http://127.0.0.1:1',FALSE,?,?)`, at(1999*time.Hour), at(1999*time.Hour))
	for i, name := range []string{"Alice", "Bob", "alice"} {
		exec(`INSERT INTO "User"("id","serverId","jellyfinUserId","username","isActive","lastActive","createdAt","updatedAt") VALUES(?,'s1',?,?,TRUE,?,?,?)`, fmt.Sprintf("u%d", i+1), fmt.Sprintf("ju%d", i+1), name, at(time.Duration(i+1)*time.Hour), at(1000*time.Hour), at(1000*time.Hour))
	}
	type item struct {
		id, title, kind, library, parent, artist, resolution string
		genres                                               []string
	}
	items := []item{
		{"m1", "Interstellar", "Movie", "Films", "", "", "4K", []string{"Science-Fiction", "Drama, epic"}},
		{"m2", "Old Film", "Movie", "Films", "", "", "1080p", []string{"Drama"}},
		{"ser", "Show", "Series", "Series", "", "", "", []string{"Comedy"}},
		{"sea", "Season 1", "Season", "Series", "jser", "", "", nil},
		{"ep1", "Pilot", "Episode", "Series", "jsea", "", "1080p", []string{"Comedy"}},
		{"alb", "Album", "MusicAlbum", "Music", "", "Artist", "", []string{"Rock"}},
		{"tr1", "Track", "Audio", "Music", "jalb", "Artist", "", []string{"Rock"}},
		{"hid", "Hidden", "Movie", "Secret", "", "", "720p", []string{"Drama"}},
	}
	for i, m := range items {
		genres := parityList(driver, m.genres...)
		if len(m.genres) == 0 {
			genres = map[string]string{"postgres": "{}", "sqlite": "[]"}[driver]
		}
		exec(`INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","collectionType","libraryName","genres","resolution","durationMs","size","directors","actors","studios","parentId","artist","dateAdded","createdAt","updatedAt") VALUES(?,'s1',?,?,?,'movies',?,?,?,?,?,?,?,?,?,?,?,?,?)`,
			m.id, "j"+m.id, m.title, m.kind, m.library, genres, nullString(m.resolution), 3600000+i, 1000000*(i+1), parityList(driver, "Christopher Nolan"), parityList(driver, "Actor "+m.id, "Shared"), parityList(driver, "Studio"), nullString(m.parent), nullString(m.artist), at(time.Duration(2000+i)*time.Hour), at(time.Duration(2000+i)*time.Hour), at(time.Hour))
	}
	for i, media := range []string{"m1", "ep1", "tr1", "m1", "m2", "ep1", "hid"} {
		start := time.Duration(24*i+5) * time.Hour
		method := []string{"DirectPlay", "Transcode"}[i%2]
		exec(`INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","clientName","deviceName","ipAddress","country","city","durationWatched","startedAt","endedAt","audioLanguage","audioCodec","subtitleLanguage","subtitleCodec","bitrate","pauseCount") VALUES(?,'s1',?,?,?,'Web','Chrome','203.0.113.9','France','Paris',?,?,?,'fra','aac','eng','srt',8000,1)`,
			fmt.Sprintf("p%d", i), fmt.Sprintf("u%d", i%2+1), media, method, 1800+i, at(start), at(start-time.Hour))
		exec(`INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES(?,'s1',?,'pause',1000,'{"x":1}',?)`, fmt.Sprintf("t%d", i), fmt.Sprintf("p%d", i), at(start-time.Minute))
	}
	exec(`INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt") VALUES('live','s1','u1','m1','Transcode',10,?)`, at(time.Minute))
	exec(`INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","clientName","deviceName","ipAddress","country","city","bitrate","positionTicks","startedAt","lastPingAt") VALUES('a1','s1','sess','u1','m1','live','Transcode','Web','Chrome','203.0.113.9','France','Paris',8000,600000000,?,?)`, at(time.Minute), at(time.Second))
	exec(`INSERT INTO "DailyStats"("id","date","userId","libraryName","mediaType","totalPlays","totalDuration","updatedAt") VALUES('d1',?,'u1','Films','Movie',2,3600,?)`, now.AddDate(0, 0, -1).Format("2006-01-02"), at(time.Hour))
	exec(`INSERT INTO "GlobalSettings"("id","excludedLibraries","discordAlertsEnabled","resolutionThresholds","pluginLastSeen","pluginVersion","updatedAt") VALUES('global',?,TRUE,'{"schedulerIntervals":{"backupEveryHours":12},"ipAttemptThreshold":5}',?,'1.0',?)`, parityList(driver, "Secret"), at(time.Hour), at(time.Hour))
	exec(`INSERT INTO "AdminAuditLog"("id","action","actorUsername","ipAddress","details","createdAt") VALUES('l1','plugin.events.unauthorized','x','203.0.113.9','{"a":1}',?)`, at(time.Hour))
	exec(`INSERT INTO "SystemHealthState"("id","monitor","sync","backup","updatedAt") VALUES('global','{}','{}','{}',?) ON CONFLICT("id") DO UPDATE SET "updatedAt"=excluded."updatedAt"`, at(time.Hour))
	exec(`INSERT INTO "SystemHealthEvent"("id","source","kind","message","details","createdAt") VALUES('h1','plugin','error','failed','{"a":1}',?)`, at(time.Hour))
}

func nullString(value string) any {
	if value == "" {
		return nil
	}
	return value
}

func parityJellyfin(t *testing.T) *httptest.Server {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		switch {
		case strings.HasPrefix(r.URL.Path, "/System/Info"):
			fmt.Fprint(w, `{"Id":"jf1","ServerName":"One","Version":"10.11.0"}`)
		case r.URL.Path == "/Users":
			fmt.Fprint(w, `[{"Id":"ju1","Name":"Alice","Policy":{}},{"Id":"ju2","Name":"Bob","Policy":{}},{"Id":"ju3","Name":"alice","Policy":{}}]`)
		case r.URL.Path == "/Sessions":
			fmt.Fprint(w, `[]`)
		case r.URL.Path == "/Library/VirtualFolders":
			fmt.Fprint(w, `[{"ItemId":"films","Name":"Films","CollectionType":"movies"}]`)
		case r.URL.Path == "/Items":
			fmt.Fprint(w, `{"Items":[],"TotalRecordCount":0}`)
		default:
			w.WriteHeader(404)
			fmt.Fprint(w, `{}`)
		}
	}))
	t.Cleanup(server.Close)
	return server
}

func normalizeParity(value any, path string, ignored map[string]bool) any {
	switch v := value.(type) {
	case map[string]any:
		out := map[string]any{}
		for key, child := range v {
			if !ignored[key] {
				out[key] = normalizeParity(child, path+"."+key, ignored)
			}
		}
		return out
	case []any:
		out := make([]any, len(v))
		for i, child := range v {
			out[i] = normalizeParity(child, path, ignored)
		}
		return out
	case string:
		for _, layout := range []string{time.RFC3339Nano, "2006-01-02 15:04:05.999999999-07:00", "2006-01-02 15:04:05"} {
			if parsed, err := time.Parse(layout, v); err == nil {
				return parsed.UTC().Truncate(time.Second).Format(time.RFC3339)
			}
		}
	}
	return value
}

// Both databases are queried one after the other, so values taken from the
// current time differ by the delay between the two calls. The fixture dates are
// 59 seconds apart or more, so this tolerance cannot hide a wrong one.
func sameClockReading(path string, a, b any) bool {
	const tolerance = 10 * time.Second
	if strings.HasSuffix(path, ".gapSec") {
		x, xok := a.(float64)
		y, yok := b.(float64)
		return xok && yok && math.Abs(x-y) <= tolerance.Seconds()
	}
	x, xok := a.(string)
	y, yok := b.(string)
	if !xok || !yok {
		return false
	}
	first, err := time.Parse(time.RFC3339, x)
	if err != nil {
		return false
	}
	second, err := time.Parse(time.RFC3339, y)
	return err == nil && first.Sub(second).Abs() <= tolerance
}

func diffParity(path string, a, b any, out *[]string) {
	if reflect.DeepEqual(a, b) || sameClockReading(path, a, b) || len(*out) > 12 {
		return
	}
	am, aok := a.(map[string]any)
	bm, bok := b.(map[string]any)
	if aok && bok {
		keys := map[string]bool{}
		for k := range am {
			keys[k] = true
		}
		for k := range bm {
			keys[k] = true
		}
		sorted := make([]string, 0, len(keys))
		for k := range keys {
			sorted = append(sorted, k)
		}
		sort.Strings(sorted)
		for _, k := range sorted {
			diffParity(path+"."+k, am[k], bm[k], out)
		}
		return
	}
	al, aok := a.([]any)
	bl, bok := b.([]any)
	if aok && bok && len(al) == len(bl) {
		for i := range al {
			diffParity(fmt.Sprintf("%s[%d]", path, i), al[i], bl[i], out)
		}
		return
	}
	short := func(v any) string {
		raw, _ := json.Marshal(v)
		if len(raw) > 200 {
			raw = raw[:200]
		}
		return string(raw)
	}
	*out = append(*out, fmt.Sprintf("%s: sqlite=%s postgres=%s", path, short(a), short(b)))
}

func TestEndpointsAnswerTheSameOnBothDatabases(t *testing.T) {
	t.Setenv("BACKUP_ENCRYPTION_KEY", "KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=")
	t.Setenv("JELLYFIN_URL", "")
	t.Setenv("JELLYFIN_API_KEY", "")
	t.Setenv("LOG_DIR", t.TempDir())
	t.Setenv("BACKUP_DIR", t.TempDir())
	now := time.Now().UTC().Truncate(time.Hour).Add(-time.Hour)
	fake := parityJellyfin(t)

	muxes := map[string]*http.ServeMux{}
	databases := map[string]*sql.DB{}
	for _, driver := range []string{"sqlite", "postgres"} {
		db := testdb.Open(t, driver)
		seedParity(t, db, driver, fake.URL, now)
		mux := http.NewServeMux()
		admin := func(next http.Handler) http.Handler {
			return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				p := auth.Principal{Username: "root", Role: "super_admin", JellyfinUserID: "local-admin", AuthMethod: "local-admin"}
				next.ServeHTTP(w, r.WithContext(context.WithValue(r.Context(), auth.PrincipalContextKey, p)))
			})
		}
		New(db, driver).Register(mux, admin, admin)
		muxes[driver], databases[driver] = mux, db
	}
	ignored := map[string]bool{}
	for _, key := range strings.Fields("latencyMs generatedAt uptimeSeconds memory checkedAt serverTime databaseSizeBytes databaseSize dbSize databaseType database driver databaseMode databaseDriver now timestamp keyCreatedAt previousKeyGraceUntil keyExpiresAt pluginApiKey apiKey sessionsRevokedAt") {
		ignored[key] = true
	}
	call := func(driver, method, target, body string) (int, any) {
		request := httptest.NewRequest(method, target, strings.NewReader(body))
		request.Header.Set("Origin", "http://example.com")
		request.Header.Set("Content-Type", "application/json")
		w := httptest.NewRecorder()
		muxes[driver].ServeHTTP(w, request)
		var decoded any
		if json.Unmarshal(w.Body.Bytes(), &decoded) != nil {
			return w.Code, w.Header().Get("Content-Type")
		}
		return w.Code, normalizeParity(decoded, "", ignored)
	}
	compare := func(method, target, body string) {
		t.Run(method+" "+target, func(t *testing.T) {
			sqliteCode, want := call("sqlite", method, target, body)
			postgresCode, got := call("postgres", method, target, body)
			if sqliteCode >= 500 || postgresCode != sqliteCode {
				t.Errorf("status sqlite=%d postgres=%d (%v)", sqliteCode, postgresCode, got)
				return
			}
			var differences []string
			diffParity("$", want, got, &differences)
			if len(differences) > 0 {
				t.Errorf("%s", strings.Join(differences, "\n"))
			}
		})
	}
	for _, target := range strings.Fields(`
		/api/navigation /api/users /api/users?search=ali /api/users/u1 /api/users/u1/active-stream /api/wrapped/u1
		/api/media /api/media?genre=Drama /api/media?search=nolan /api/media/popular /api/media/server-options /api/media/artist/Artist /api/media/collections
		/api/media/m1 /api/media/ser /api/media/alb /api/media-metadata/m1 /api/media/analysis
		/api/history /api/history?search=inter /api/search?q=inter /api/search?q=nolan /api/search?q=ALICE /api/search?q=50%25 /api/jellyfin/sessions
		/api/newsletter /api/dashboard /api/admin/cleanup /api/hardware /api/admin/health /api/admin/security/overview /api/admin/security/audit
		/api/admin/security/smart-settings /api/admin/users/duplicates /api/predictions /api/metadata-audit /api/settings/sso
		/api/admin/auth/session-policy /api/plugin/api-key /api/logs/system /api/logs/export /api/admin/plugin/health
		/api/stats/deep /api/stats/granular /api/stats/analysis /api/stats/network /api/geo-stats /api/heatmap-detail /api/heatmap-detail?day=1&hour=10
		/api/streams /api/streams/telemetry /api/settings /api/settings/jellyfin-servers /api/backup/auto /api/admin/server-compare`) {
		compare("GET", target, "")
	}
	for _, m := range [][3]string{
		{"POST", "/api/settings", `{"excludedLibraries":["Secret","Mus,ic \"x\""],"wrappedVisible":false,"discordAlertsEnabled":false,"pluginTelemetrySettings":{},"schedulerIntervals":{"backupEveryHours":24},"defaultLocale":"fr"}`},
		{"GET", "/api/settings", ""},
		{"POST", "/api/settings", `{"excludedLibraries":[]}`},
		{"GET", "/api/search?q=hidden", ""},
		{"PATCH", "/api/admin/security/smart-settings", `{"thresholds":{"ipAttemptThreshold":7}}`},
		{"POST", "/api/admin/auth/session-policy", `{"action":"revoke_all","rememberSessionsExpireAfterDays":false}`},
		{"GET", "/api/admin/auth/session-policy", ""},
		{"POST", "/api/plugin/api-key", ""},
		{"POST", "/api/settings/jellyfin-servers/plugin-key", `{"id":"s1"}`},
		{"DELETE", "/api/plugin/api-key", ""},
		{"PATCH", "/api/settings/jellyfin-servers", `{"id":"s2","name":"Second","isActive":true}`},
		{"POST", "/api/sync", `{"mode":"full"}`},
		{"POST", "/api/admin/users/duplicates", ""},
		{"POST", "/api/admin/users/merge", `{"sourceUserId":"u3","targetUserId":"u1"}`},
		{"POST", "/api/admin/users/sync-deleted", ""},
		{"POST", "/api/admin/consolidate-history", `{}`},
		{"POST", "/api/admin/integrity-cleanup", ""},
		{"GET", "/api/backup/export", ""},
		{"POST", "/api/backup/export/full", ""},
		{"POST", "/api/backup/auto/trigger", ""},
		{"DELETE", "/api/admin/users/u2", ""},
		{"DELETE", "/api/settings/jellyfin-servers/s2", ""},
		{"DELETE", "/api/logs/system", ""},
		{"GET", "/api/users", ""},
		{"GET", "/api/dashboard", ""},
	} {
		if m[1] == "/api/backup/auto/trigger" {
			ignored["fileName"] = true
		}
		compare(m[0], m[1], m[2])
	}
}
