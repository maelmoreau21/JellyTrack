package users

import (
	"context"
	"errors"
	"path/filepath"
	"testing"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/config"
	"github.com/maelmoreau21/jellytrack/internal/database"
)

func TestUserDuplicateDetectionAndMerge(t *testing.T) {
	dbPath := filepath.Join(t.TempDir(), "users_test.db")
	db, err := database.Open(context.Background(), config.Config{
		DatabaseDriver: "sqlite",
		DatabasePath:   dbPath,
	})
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()

	ctx := context.Background()

	// Create 2 servers
	_, _ = db.ExecContext(ctx, `INSERT INTO "Server" ("id","jellyfinServerId","name","url") VALUES ('srv1','jfsrv1','Server A','http://a'), ('srv2','jfsrv2','Server B','http://b')`)
	// Create users with duplicate usernames
	_, _ = db.ExecContext(ctx, `INSERT INTO "User" ("id","serverId","jellyfinUserId","username") VALUES ('u1','srv1','jfu1','Bob'), ('u2','srv2','jfu2','Bob')`)
	// Create media
	_, _ = db.ExecContext(ctx, `INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type") VALUES ('m1','srv1','jfm1','Movie 1','Movie')`)

	// Create history for u1
	now := time.Now().UTC().Format(time.RFC3339Nano)
	_, _ = db.ExecContext(ctx, `INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","eventSource","durationWatched","startedAt") VALUES ('p1','srv1','u1','m1','DirectPlay','playback',300,?)`, now)

	// Create DailyStats for u1 and u2
	today := time.Now().UTC().Format("2006-01-02")
	_, _ = db.ExecContext(ctx, `INSERT INTO "DailyStats" ("id","date","userId","libraryName","mediaType","totalPlays","totalDuration","uniqueMedia") VALUES ('d1',?,'u1','Movies','Movie',2,600,1)`, today)
	_, _ = db.ExecContext(ctx, `INSERT INTO "DailyStats" ("id","date","userId","libraryName","mediaType","totalPlays","totalDuration","uniqueMedia") VALUES ('d2',?,'u2','Movies','Movie',3,900,2)`, today)

	// Detect duplicates
	dups, err := DetectDuplicates(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	if len(dups) != 0 {
		t.Fatalf("unexpected duplicates: %+v", dups)
	}

	// Cross-server names are independent accounts; merging is rejected atomically.
	if _, err := MergeUsers(ctx, db, "sqlite", "u1", "u2", nil, nil); err == nil {
		t.Fatal("cross-server merge accepted")
	}
	var owner string
	if err := db.QueryRow(`SELECT "userId" FROM "PlaybackHistory" WHERE "id"='p1'`).Scan(&owner); err != nil || owner != "u1" {
		t.Fatalf("history changed: %s %v", owner, err)
	}
	// Retain coverage for a deliberate merge within the same server.
	if _, err := db.Exec(`UPDATE "User" SET "serverId"='srv1' WHERE "id"='u2'`); err != nil {
		t.Fatal(err)
	}
	dups, err = DetectDuplicates(ctx, db)
	if err != nil || len(dups) != 1 || dups[0].Count != 2 {
		t.Fatalf("same-server candidates: %+v %v", dups, err)
	}
	// Merge u1 into u2
	actor := "admin"
	res, err := MergeUsers(ctx, db, "sqlite", "u1", "u2", &actor, nil)
	if err != nil {
		t.Fatal(err)
	}
	if res.SessionsMoved != 1 {
		t.Errorf("expected 1 session moved, got %d", res.SessionsMoved)
	}
	if res.DailyStatsUpdated != 1 {
		t.Errorf("expected 1 daily stats merged, got %d", res.DailyStatsUpdated)
	}

	// Verify u1 is deleted
	var remaining int
	_ = db.QueryRowContext(ctx, `SELECT COUNT(*) FROM "User" WHERE "id"='u1'`).Scan(&remaining)
	if remaining != 0 {
		t.Error("expected source user u1 to be deleted")
	}

	// Verify PlaybackHistory now points to u2
	var histUserID string
	_ = db.QueryRowContext(ctx, `SELECT "userId" FROM "PlaybackHistory" WHERE "id"='p1'`).Scan(&histUserID)
	if histUserID != "u2" {
		t.Errorf("expected history to point to u2, got %s", histUserID)
	}

	// Verify merged DailyStats for u2: plays=5, duration=1500, uniqueMedia=2
	var plays, dur, uniq int
	err = db.QueryRowContext(ctx, `SELECT "totalPlays", "totalDuration", "uniqueMedia" FROM "DailyStats" WHERE "userId"='u2'`).Scan(&plays, &dur, &uniq)
	if err != nil {
		t.Fatal(err)
	}
	if plays != 5 || dur != 1500 || uniq != 2 {
		t.Errorf("unexpected merged daily stats: plays=%d, dur=%d, uniq=%d", plays, dur, uniq)
	}
}

func TestDeleteUserNeverReachesAnotherServer(t *testing.T) {
	ctx := context.Background()
	db, err := database.Open(ctx, config.Config{DatabaseDriver: "sqlite", DatabasePath: filepath.Join(t.TempDir(), "delete.db")})
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	for _, query := range []string{
		`INSERT INTO "Server" ("id","jellyfinServerId","name","url") VALUES ('a','ja','A','http://a'),('b','jb','B','http://b')`,
		`INSERT INTO "User" ("id","serverId","jellyfinUserId","username") VALUES ('ua','a','same','X'),('ub','b','same','X'),('uc','b','only','Y')`,
	} {
		if _, err := db.Exec(query); err != nil {
			t.Fatal(err)
		}
	}
	if err := DeleteUser(ctx, db, "sqlite", "same"); !errors.Is(err, ErrAmbiguousUser) {
		t.Fatalf("shared Jellyfin ID: %v", err)
	}
	if err := DeleteUser(ctx, db, "sqlite", "missing"); !errors.Is(err, ErrUserNotFound) {
		t.Fatalf("missing: %v", err)
	}
	if err := DeleteUser(ctx, db, "sqlite", "ua"); err != nil {
		t.Fatal(err)
	}
	if err := DeleteUser(ctx, db, "sqlite", "only"); err != nil {
		t.Fatal(err)
	}
	var left string
	if err := db.QueryRow(`SELECT "id" FROM "User"`).Scan(&left); err != nil || left != "ub" {
		t.Fatalf("left=%q err=%v", left, err)
	}
}
