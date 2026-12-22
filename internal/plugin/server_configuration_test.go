package plugin

import (
	"net/http"
	"testing"
)

func TestPluginCannotRedirectOrReactivateConfiguredServer(t *testing.T) {
	db, h := testServer(t)
	if _, err := db.Exec(`INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","isActive") VALUES('s','jf-test','S','http://configured:8096','secret',FALSE)`); err != nil {
		t.Fatal(err)
	}
	p := baseEvent("Heartbeat")
	p["serverUrl"] = "https://attacker.example"
	if response := send(t, h, testKey, p); response.Code != http.StatusOK {
		t.Fatalf("status=%d %s", response.Code, response.Body)
	}
	var url, key string
	var active bool
	if err := db.QueryRow(`SELECT "url","jellyfinApiKey","isActive" FROM "Server" WHERE "id"='s'`).Scan(&url, &key, &active); err != nil {
		t.Fatal(err)
	}
	if url != "http://configured:8096" || key != "secret" || active {
		t.Fatalf("plugin changed the administrator's configuration: url=%s active=%v", url, active)
	}
}

func TestPluginURLOnlyFillsMissingConfiguration(t *testing.T) {
	for _, tc := range []struct{ name, stored, key, reported, want string }{
		{"empty", "", "", "http://jellyfin:8096/", "http://jellyfin:8096"},
		{"placeholder", "http://localhost", "", "http://jellyfin:8096", "http://jellyfin:8096"},
		{"configured localhost", "http://localhost", "secret", "http://attacker.example", "http://localhost"},
		{"metadata address", "", "", "http://169.254.169.254/latest", ""},
		{"not a URL", "", "", "javascript:alert(1)", ""},
	} {
		t.Run(tc.name, func(t *testing.T) {
			db, h := testServer(t)
			if _, err := db.Exec(`INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s','jf-test','S',?,?)`, tc.stored, tc.key); err != nil {
				t.Fatal(err)
			}
			p := baseEvent("Heartbeat")
			p["serverUrl"] = tc.reported
			if response := send(t, h, testKey, p); response.Code != http.StatusOK {
				t.Fatalf("status=%d %s", response.Code, response.Body)
			}
			var got string
			if err := db.QueryRow(`SELECT "url" FROM "Server" WHERE "id"='s'`).Scan(&got); err != nil || got != tc.want {
				t.Fatalf("url=%q want %q (%v)", got, tc.want, err)
			}
		})
	}
}

func TestRejectedPluginEventsAreAuditedOncePerAddress(t *testing.T) {
	db, h := testServer(t)
	for i := 0; i < 5; i++ {
		if response := send(t, h, "wrong", baseEvent("Heartbeat")); response.Code != http.StatusUnauthorized {
			t.Fatalf("status=%d", response.Code)
		}
	}
	bad := baseEvent("Heartbeat")
	bad["user"] = "not an object"
	send(t, h, testKey, bad)
	for action, want := range map[string]int{"plugin.events.unauthorized": 1, "plugin.events.invalid_payload": 1} {
		var count int
		if err := db.QueryRow(`SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action"=? AND "ipAddress" IS NOT NULL`, action).Scan(&count); err != nil || count != want {
			t.Fatalf("%s: %d entries, want %d (%v)", action, count, want, err)
		}
	}
}
