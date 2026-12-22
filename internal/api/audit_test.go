package api

import (
	"context"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/maelmoreau21/jellytrack/internal/auth"
)

func TestSensitiveActionsNameTheirAuthor(t *testing.T) {
	t.Setenv("LOG_DIR", t.TempDir())
	db := apiDB(t)
	h := New(db, "sqlite")
	if _, err := db.Exec(`INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf1','One','http://one:8096')`); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.WithValue(context.Background(), auth.PrincipalContextKey, auth.Principal{Username: "root", JellyfinUserID: "root-id", Role: "super_admin"}))
	defer cancel()

	clear := httptest.NewRequest("DELETE", "/api/admin/logs", nil).WithContext(ctx)
	clear.RemoteAddr = "203.0.113.7:4000"
	w := httptest.NewRecorder()
	h.clearSystemLogs(w, clear)
	if w.Code != 200 {
		t.Fatalf("clear logs: %d %s", w.Code, w.Body)
	}
	w = httptest.NewRecorder()
	h.updateServer(w, httptest.NewRequest("PATCH", "/api/servers", strings.NewReader(`{"id":"s1","name":"Renamed","apiKey":"top-secret-key"}`)).WithContext(ctx))
	if w.Code != 200 {
		t.Fatalf("update server: %d %s", w.Code, w.Body)
	}
	w = httptest.NewRecorder()
	h.updateSettings(w, httptest.NewRequest("POST", "/api/settings", strings.NewReader(`{"wrappedVisible":true}`)).WithContext(ctx))
	if w.Code != 200 {
		t.Fatalf("update settings: %d %s", w.Code, w.Body)
	}
	// The client may leave as soon as the action is done.
	gone := httptest.NewRequest("GET", "/", nil).WithContext(ctx)
	cancel()
	h.audit(gone, "after.disconnect", "", nil)

	for _, action := range []string{"logs.cleared", "server.updated", "settings.updated", "after.disconnect"} {
		var user, id, ip, details string
		err := db.QueryRow(`SELECT "actorUsername","actorUserId","ipAddress",COALESCE("details",'') FROM "AdminAuditLog" WHERE "action"=?`, action).Scan(&user, &id, &ip, &details)
		if err != nil || user != "root" || id != "root-id" || ip == "" {
			t.Fatalf("%s: user=%q id=%q ip=%q err=%v", action, user, id, ip, err)
		}
		if strings.Contains(details, "top-secret-key") {
			t.Fatalf("%s leaked a secret: %s", action, details)
		}
	}
}
