package plugin

import (
	"net/http"
	"testing"
)

func TestExcludedLibraryPlaybackLeavesNoTrace(t *testing.T) {
	db, h := testServer(t)
	count := func(query string) int {
		t.Helper()
		var n int
		if err := db.QueryRow(query).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}
	// The session starts on a tracked film.
	mustStart(t, h, baseEvent("PlaybackStart"))
	if count(`SELECT COUNT(*) FROM "PlaybackHistory"`) != 1 {
		t.Fatal("tracked playback not stored")
	}
	if _, err := db.Exec(`UPDATE "GlobalSettings" SET "excludedLibraries"='["Private"]' WHERE "id"='global'`); err != nil {
		t.Fatal(err)
	}
	for _, event := range []string{"PlaybackStart", "PlaybackProgress"} {
		payload := baseEvent(event)
		media := payload["media"].(map[string]any)
		media["jellyfinMediaId"], media["title"], media["libraryName"] = "private-media", "Private film", "Private"
		if response := send(t, h, testKey, payload); response.Code != http.StatusOK {
			t.Fatalf("%s: %d %s", event, response.Code, response.Body)
		}
	}
	changed := baseEvent("LibraryChanged")
	changed["items"] = []any{map[string]any{"id": "private-2", "title": "Private 2", "type": "Movie", "libraryName": "Private"}}
	if response := send(t, h, testKey, changed); response.Code != http.StatusOK {
		t.Fatalf("library: %s", response.Body)
	}
	if count(`SELECT COUNT(*) FROM "Media" WHERE "libraryName"='Private' OR "title" LIKE 'Private%'`) != 0 || count(`SELECT COUNT(*) FROM "PlaybackHistory"`) != 1 {
		t.Fatal("excluded library was stored")
	}
	// The film played before in the same session is over.
	if count(`SELECT COUNT(*) FROM "ActiveStream"`) != 0 || count(`SELECT COUNT(*) FROM "PlaybackHistory" WHERE "endedAt" IS NULL`) != 0 {
		t.Fatal("previous playback still shown as live")
	}
}

func TestExpiredPluginKeyIsRefusedOnlyOnRequest(t *testing.T) {
	db, h := testServer(t)
	if _, err := db.Exec(`UPDATE "GlobalSettings" SET "pluginKeyExpiresAt"='2020-01-01T00:00:00Z' WHERE "id"='global'`); err != nil {
		t.Fatal(err)
	}
	if response := send(t, h, testKey, baseEvent("Heartbeat")); response.Code != http.StatusOK {
		t.Fatalf("collection stopped by default: %d", response.Code)
	}
	t.Setenv("PLUGIN_KEY_ENFORCE_EXPIRY", "true")
	if response := send(t, h, testKey, baseEvent("Heartbeat")); response.Code != http.StatusUnauthorized {
		t.Fatalf("expired key accepted: %d", response.Code)
	}
}
