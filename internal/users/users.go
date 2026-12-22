// Package users provides user management, analytics, duplicate detection, and merging.
package users

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/security"
)

var (
	ErrUserNotFound  = errors.New("user not found")
	ErrAmbiguousUser = errors.New("this Jellyfin user exists on several servers")
)

// DuplicateGroup represents same-name candidates within one server.
type DuplicateGroup struct {
	Username string           `json:"username"`
	Count    int              `json:"count"`
	Users    []map[string]any `json:"users"`
}

// DetectDuplicates keeps independent accounts from different servers separate.
func DetectDuplicates(ctx context.Context, db *sql.DB) ([]DuplicateGroup, error) {
	rows, err := db.QueryContext(ctx, `
		SELECT u."id", u."serverId", u."jellyfinUserId", u."username", u."isActive", s."name" AS "serverName"
		FROM "User" u
		JOIN "Server" s ON s."id" = u."serverId"
		WHERE EXISTS (SELECT 1 FROM "User" duplicate WHERE duplicate."serverId"=u."serverId" AND duplicate."username"=u."username" AND duplicate."id"<>u."id")
		ORDER BY u."username", u."serverId", u."createdAt", u."id"
	`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	result := []DuplicateGroup{}
	groups := map[string]int{} // server and name -> position in result
	for rows.Next() {
		var id, srvID, jID, uname, srvName string
		var isActive bool
		if err := rows.Scan(&id, &srvID, &jID, &uname, &isActive, &srvName); err != nil {
			return nil, err
		}
		key := srvID + "\x00" + uname
		position, known := groups[key]
		if !known {
			position = len(result)
			groups[key] = position
			result = append(result, DuplicateGroup{Username: uname})
		}
		group := &result[position]
		group.Count++
		group.Users = append(group.Users, map[string]any{
			"id":             id,
			"serverId":       srvID,
			"serverName":     srvName,
			"jellyfinUserId": jID,
			"username":       uname,
			"isActive":       isActive,
		})
	}
	return result, rows.Err()
}

// MergeResult provides details about a user merge operation.
type MergeResult struct {
	SourceUserID      string `json:"sourceUserId"`
	TargetUserID      string `json:"targetUserId"`
	SessionsMoved     int64  `json:"sessionsMoved"`
	StreamsMoved      int64  `json:"streamsMoved"`
	DailyStatsUpdated int    `json:"dailyStatsUpdated"`
}

// MergeUsers merges source user into target user:
// 1. Reassigns PlaybackHistory rows
// 2. Reassigns ActiveStream rows
// 3. Merges DailyStats rows safely without collision
// 4. Deletes the source user
// 5. Records an audit log
func MergeUsers(ctx context.Context, db *sql.DB, driver, sourceUserID, targetUserID string, actorUsername, actorUserID *string) (MergeResult, error) {
	if sourceUserID == targetUserID {
		return MergeResult{}, errors.New("cannot merge user into itself")
	}

	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return MergeResult{}, err
	}
	defer tx.Rollback()

	// Verify both users exist
	var srcName, tgtName, srcServer, tgtServer string
	if err := tx.QueryRowContext(ctx, database.Bind(`SELECT "username","serverId" FROM "User" WHERE "id"=?`, driver), sourceUserID).Scan(&srcName, &srcServer); err != nil {
		return MergeResult{}, fmt.Errorf("source user not found: %w", err)
	}
	if err := tx.QueryRowContext(ctx, database.Bind(`SELECT "username","serverId" FROM "User" WHERE "id"=?`, driver), targetUserID).Scan(&tgtName, &tgtServer); err != nil {
		return MergeResult{}, fmt.Errorf("target user not found: %w", err)
	}

	if srcServer != tgtServer {
		return MergeResult{}, errors.New("cannot merge accounts from different servers")
	}
	// 1. Reassign PlaybackHistory
	histRes, err := tx.ExecContext(ctx, database.Bind(`UPDATE "PlaybackHistory" SET "userId"=? WHERE "userId"=?`, driver), targetUserID, sourceUserID)
	if err != nil {
		return MergeResult{}, fmt.Errorf("reassign history: %w", err)
	}
	sessionsMoved, _ := histRes.RowsAffected()

	// 2. Reassign ActiveStream
	streamRes, err := tx.ExecContext(ctx, database.Bind(`UPDATE "ActiveStream" SET "userId"=? WHERE "userId"=?`, driver), targetUserID, sourceUserID)
	if err != nil {
		return MergeResult{}, fmt.Errorf("reassign streams: %w", err)
	}
	streamsMoved, _ := streamRes.RowsAffected()

	// 3. Merge DailyStats
	dailyRows, err := tx.QueryContext(ctx, database.Bind(`
		SELECT "id", "date", "libraryName", "mediaType", "totalPlays", "totalDuration", "directPlays", "transcodes", "uniqueMedia"
		FROM "DailyStats"
		WHERE "userId"=?
	`, driver), sourceUserID)
	if err != nil {
		return MergeResult{}, fmt.Errorf("query source daily stats: %w", err)
	}

	type dailyStat struct {
		id, date, libName, mType string
		plays, dur, dp, tc, uniq int
	}
	var srcStats []dailyStat
	for dailyRows.Next() {
		var s dailyStat
		var lib, mt sql.NullString
		if err := dailyRows.Scan(&s.id, &s.date, &lib, &mt, &s.plays, &s.dur, &s.dp, &s.tc, &s.uniq); err == nil {
			s.libName = lib.String
			s.mType = mt.String
			srcStats = append(srcStats, s)
		}
	}
	dailyRows.Close()

	dailyStatsUpdated := 0
	for _, stat := range srcStats {
		var existingID string
		var ePlays, eDur, eDP, eTC, eUniq int

		findQ := database.Bind(`
			SELECT "id", "totalPlays", "totalDuration", "directPlays", "transcodes", "uniqueMedia"
			FROM "DailyStats"
			WHERE "date"=? AND "userId"=? AND COALESCE("libraryName",'')=? AND COALESCE("mediaType",'')=?
		`, driver)

		err := tx.QueryRowContext(ctx, findQ, stat.date, targetUserID, stat.libName, stat.mType).Scan(&existingID, &ePlays, &eDur, &eDP, &eTC, &eUniq)
		if err == nil {
			// Update existing record with sum/max
			maxUniq := eUniq
			if stat.uniq > maxUniq {
				maxUniq = stat.uniq
			}
			updateQ := database.Bind(`
				UPDATE "DailyStats"
				SET "totalPlays"=?, "totalDuration"=?, "directPlays"=?, "transcodes"=?, "uniqueMedia"=?, "updatedAt"=?
				WHERE "id"=?
			`, driver)
			_, _ = tx.ExecContext(ctx, updateQ, ePlays+stat.plays, eDur+stat.dur, eDP+stat.dp, eTC+stat.tc, maxUniq, time.Now().UTC().Format(time.RFC3339Nano), existingID)
			// Delete source record
			_, _ = tx.ExecContext(ctx, database.Bind(`DELETE FROM "DailyStats" WHERE "id"=?`, driver), stat.id)
		} else {
			// Reassign record to target user
			_, _ = tx.ExecContext(ctx, database.Bind(`UPDATE "DailyStats" SET "userId"=? WHERE "id"=?`, driver), targetUserID, stat.id)
		}
		dailyStatsUpdated++
	}

	// 4. Delete source user
	if _, err := tx.ExecContext(ctx, database.Bind(`DELETE FROM "User" WHERE "id"=?`, driver), sourceUserID); err != nil {
		return MergeResult{}, fmt.Errorf("delete source user: %w", err)
	}

	if err := tx.Commit(); err != nil {
		return MergeResult{}, err
	}

	// 5. Audit log
	details := map[string]any{
		"sourceUserId":      sourceUserID,
		"sourceUsername":    srcName,
		"targetUserId":      targetUserID,
		"targetUsername":    tgtName,
		"sessionsMoved":     sessionsMoved,
		"streamsMoved":      streamsMoved,
		"dailyStatsUpdated": dailyStatsUpdated,
	}
	_ = security.LogAudit(ctx, db, driver, "admin.users.merge", actorUserID, actorUsername, &targetUserID, nil, details)

	return MergeResult{
		SourceUserID:      sourceUserID,
		TargetUserID:      targetUserID,
		SessionsMoved:     sessionsMoved,
		StreamsMoved:      streamsMoved,
		DailyStatsUpdated: dailyStatsUpdated,
	}, nil
}

// DeleteUser removes one account and its history. A Jellyfin user ID can exist on
// several servers: it is accepted only when it designates a single account.
func DeleteUser(ctx context.Context, db *sql.DB, driver, userID string) error {
	rows, err := db.QueryContext(ctx, database.Bind(`SELECT "id" FROM "User" WHERE "id"=? OR "jellyfinUserId"=?`, driver), userID, userID)
	if err != nil {
		return err
	}
	var matches []string
	for rows.Next() {
		var id string
		if err = rows.Scan(&id); err != nil {
			break
		}
		if id == userID {
			matches = []string{id}
			break
		}
		matches = append(matches, id)
	}
	if err == nil {
		err = rows.Err()
	}
	rows.Close()
	if err != nil {
		return err
	}
	switch len(matches) {
	case 0:
		return ErrUserNotFound
	case 1:
		_, err = db.ExecContext(ctx, database.Bind(`DELETE FROM "User" WHERE "id"=?`, driver), matches[0])
		return err
	}
	return ErrAmbiguousUser
}
