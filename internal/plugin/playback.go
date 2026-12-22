package plugin

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"net"
	"net/http"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/settings"
)

func (h *Handler) mediaDownloaded(ctx context.Context, p map[string]any, serverID string) (int, any, error) {
	user, media, session := objectValue(p, "user", "User"), objectValue(p, "media", "Media", "item", "Item"), objectValue(p, "session", "Session", "client", "Client")
	userKey := firstString(user, "jellyfinUserId", "JellyfinUserId", "id", "Id")
	if userKey == "" {
		userKey = firstString(p, "userId", "UserId")
	}
	mediaKey := firstString(media, "jellyfinMediaId", "JellyfinMediaId", "id", "Id")
	if mediaKey == "" {
		mediaKey = firstString(p, "mediaId", "MediaId", "itemId", "ItemId")
	}
	if userKey == "" || mediaKey == "" {
		return http.StatusBadRequest, map[string]string{"error": "Missing userId or mediaId."}, nil
	}
	username := firstString(user, "username", "Username", "name", "Name")
	if username == "" {
		username = "Unknown"
	}
	title := firstString(media, "title", "Title", "name", "Name")
	if title == "" {
		title = "Unknown"
	}
	typeName := firstString(media, "type", "Type")
	if typeName == "" {
		typeName = "Unknown"
	}
	collection := firstString(media, "collectionType", "CollectionType")
	if collection == "" {
		collection = inferLibrary(typeName)
	}
	library := firstString(media, "libraryName", "LibraryName")
	if h.libraryExcluded(ctx, serverID, mediaKey, library, collection, typeName) {
		return ignoredLibrary()
	}
	userDB, err := h.upsertUser(ctx, serverID, userKey, username, true)
	if err != nil {
		return 500, nil, err
	}
	mediaDB, mediaDuration, size, err := h.upsertMedia(ctx, serverID, media, mediaKey, title, typeName, collection)
	if err != nil {
		return 500, nil, err
	}
	durationMs := mediaDuration
	if durationMs <= 0 {
		return http.StatusBadRequest, map[string]string{"error": "Downloaded media requires a positive duration."}, nil
	}
	sourceEventID := firstString(p, "sourceEventId", "SourceEventId", "eventId", "EventId", "downloadId", "DownloadId")
	completed := time.Now().UTC()
	if observed := eventTime(p); !observed.IsZero() {
		completed = observed
	}
	if sourceEventID == "" {
		if observed := eventTime(p); !observed.IsZero() {
			sum := sha256.Sum256([]byte(fmt.Sprintf("%s:%s:%s:%d", serverID, userKey, mediaKey, observed.UnixMilli())))
			sourceEventID = fmt.Sprintf("%x", sum)
		}
	}
	if sourceEventID != "" {
		var existing string
		err = h.queryRow(ctx, `SELECT "id" FROM "PlaybackHistory" WHERE "serverId"=? AND "sourceEventId"=? LIMIT 1`, serverID, sourceEventID).Scan(&existing)
		if err == nil {
			return http.StatusOK, map[string]any{"success": true, "duplicate": true, "playbackId": existing, "message": "MediaDownloaded already processed."}, nil
		}
		if !errors.Is(err, sql.ErrNoRows) {
			return 500, nil, err
		}
	}
	playbackID, err := newID()
	if err != nil {
		return 500, nil, err
	}
	telemetryID, err := newID()
	if err != nil {
		return 500, nil, err
	}
	seconds := int64(math.Ceil(float64(durationMs) / 1000))
	bitrate := any(nil)
	if size > 0 {
		bitrate = int64(math.Round(float64(size) * 8000 / float64(durationMs)))
	}
	var ip any
	rawIP := firstString(session, "ipAddress", "IpAddress")
	if rawIP == "" {
		rawIP = firstString(p, "ipAddress", "IpAddress")
	}
	if clean := net.ParseIP(strings.Split(rawIP, ",")[0]); clean != nil {
		ip = clean.String()
	}
	client := firstString(session, "clientName", "ClientName")
	if client == "" {
		client = firstString(p, "clientName", "ClientName")
	}
	if client == "" {
		client = "Download"
	}
	device := nullableString(firstString(session, "deviceName", "DeviceName"))
	if !hasObjectKey(session, "deviceName", "DeviceName") {
		device = nullableString(firstString(p, "deviceName", "DeviceName"))
	}
	tx, err := h.db.BeginTx(ctx, nil)
	if err != nil {
		return 500, nil, err
	}
	defer tx.Rollback()
	_, err = h.execTx(ctx, tx, `INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","eventSource","sourceEventId","clientName","deviceName","ipAddress","durationWatched","startedAt","endedAt","bitrate","audioLanguage","audioCodec","subtitleLanguage","subtitleCodec") VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)`, playbackID, serverID, userDB, mediaDB, "Download", "download", nullableString(sourceEventID), client, device, ip, seconds, completed.Format(time.RFC3339Nano), completed.Format(time.RFC3339Nano), bitrate, nullableString(firstString(session, "audioLanguage", "AudioLanguage")), nullableString(firstString(session, "audioCodec", "AudioCodec")), nullableString(firstString(session, "subtitleLanguage", "SubtitleLanguage")), nullableString(firstString(session, "subtitleCodec", "SubtitleCodec")))
	if err == nil {
		_, err = h.execTx(ctx, tx, `INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES (?,?,?,?,?,?,?)`, telemetryID, serverID, playbackID, "download", durationMs, jsonText(map[string]any{"sourceEventId": sourceEventID, "fullView": true, "durationMs": durationMs, "event": "MediaDownloaded"}), time.Now().UTC().Format(time.RFC3339Nano))
	}
	if err == nil {
		err = tx.Commit()
	}
	if err != nil {
		if sourceEventID != "" {
			var existing string
			if findErr := h.queryRow(ctx, `SELECT "id" FROM "PlaybackHistory" WHERE "serverId"=? AND "sourceEventId"=?`, serverID, sourceEventID).Scan(&existing); findErr == nil {
				return http.StatusOK, map[string]any{"success": true, "duplicate": true, "playbackId": existing, "message": "MediaDownloaded already processed."}, nil
			}
		}
		return 500, nil, err
	}
	return http.StatusOK, map[string]any{"success": true, "playbackId": playbackID, "message": "MediaDownloaded processed."}, nil
}

func (h *Handler) playbackStart(ctx context.Context, p map[string]any, serverID string) (int, any, error) {
	h.sessionMu.Lock()
	locked := true
	defer func() {
		if locked {
			h.sessionMu.Unlock()
		}
	}()
	user, media, session := objectValue(p, "user", "User"), objectValue(p, "media", "Media"), objectValue(p, "session", "Session")
	userKey := firstString(user, "jellyfinUserId", "JellyfinUserId", "id", "Id")
	mediaKey := firstString(media, "jellyfinMediaId", "JellyfinMediaId", "id", "Id")
	sessionID := firstString(session, "sessionId", "SessionId")
	if sessionID == "" {
		sessionID = firstString(p, "sessionId", "SessionId")
	}
	if userKey == "" || mediaKey == "" {
		return 400, map[string]string{"error": "Missing userId or mediaId."}, nil
	}
	if sessionID == "" {
		return 400, map[string]string{"error": "Missing sessionId."}, nil
	}
	title := firstString(media, "title", "Title", "name", "Name")
	if title == "" {
		title = "Unknown"
	}
	typeName := firstString(media, "type", "Type")
	if typeName == "" {
		typeName = "Unknown"
	}
	collection := firstString(media, "collectionType", "CollectionType")
	if collection == "" {
		collection = inferLibrary(typeName)
	}
	if h.libraryExcluded(ctx, serverID, mediaKey, firstString(media, "libraryName", "LibraryName"), collection, typeName) {
		// The session may have moved on from a tracked media: close that one.
		return h.leaveTrackedSession(ctx, serverID, sessionID)
	}
	var existingStream int
	if err := h.queryRow(ctx, `SELECT COUNT(*) FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?`, serverID, sessionID).Scan(&existingStream); err != nil {
		return 500, nil, err
	}
	if err := h.markMonitorPoll(ctx, 1); err != nil {
		return 500, nil, err
	}
	userID, err := h.upsertUser(ctx, serverID, userKey, firstString(user, "username", "Username", "name", "Name"), true)
	if err != nil {
		return 500, nil, err
	}
	mediaID, mediaDuration, size, err := h.upsertMedia(ctx, serverID, media, mediaKey, title, typeName, collection)
	if err != nil {
		return 500, nil, err
	}
	playbackID, err := h.openSessionPlayback(ctx, serverID, userID, mediaID, sessionID, p, session)
	if err != nil {
		return 500, nil, err
	}
	streamID, err := newID()
	if err != nil {
		return 500, nil, err
	}
	position := integerValue(p, "positionTicks", "PositionTicks")
	if position == 0 {
		position = integerValue(session, "positionTicks", "PositionTicks")
	}
	playMethod := firstString(session, "playMethod", "PlayMethod")
	if playMethod == "" {
		playMethod = "Unknown"
	}
	client := firstString(session, "clientName", "ClientName")
	device := firstString(session, "deviceName", "DeviceName")
	ip := normalizedIP(firstString(session, "ipAddress", "IpAddress"))
	bitrate := integerValue(session, "bitrate", "Bitrate")
	if bitrate <= 0 && size > 0 && mediaDuration > 0 {
		bitrate = int64(math.Round(float64(size) * 8000 / float64(mediaDuration)))
	}
	_, err = h.exec(ctx, `UPDATE "PlaybackHistory" SET "endedAt"=NULL,"playMethod"=?,"clientName"=?,"deviceName"=?,"ipAddress"=?,"bitrate"=COALESCE(?,"bitrate"),"audioLanguage"=?,"audioCodec"=?,"subtitleLanguage"=?,"subtitleCodec"=? WHERE "id"=?`, playMethod, nullableString(client), nullableString(device), ip, nullableInt(bitrate), nullableString(firstWord(firstString(session, "audioLanguage", "AudioLanguage"))), nullableString(firstString(session, "audioCodec", "AudioCodec")), nullableString(firstWord(firstString(session, "subtitleLanguage", "SubtitleLanguage"))), nullableString(firstString(session, "subtitleCodec", "SubtitleCodec")), playbackID)
	if err != nil {
		return 500, nil, err
	}
	playbackRate := parseRate(session, session, nil)
	_, err = h.exec(ctx, `INSERT INTO "ActiveStream" ("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","clientName","deviceName","ipAddress","bitrate","positionTicks","videoCodec","audioCodec","audioLanguage","subtitleLanguage","subtitleCodec","playbackRate","transcodeFps") VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT("sessionId","serverId") DO UPDATE SET "userId"=excluded."userId","mediaId"=excluded."mediaId","playbackId"=excluded."playbackId","playMethod"=excluded."playMethod","clientName"=excluded."clientName","deviceName"=excluded."deviceName","ipAddress"=excluded."ipAddress","positionTicks"=excluded."positionTicks","videoCodec"=excluded."videoCodec","audioCodec"=excluded."audioCodec","audioLanguage"=excluded."audioLanguage","subtitleLanguage"=excluded."subtitleLanguage","subtitleCodec"=excluded."subtitleCodec","playbackRate"=COALESCE(excluded."playbackRate","ActiveStream"."playbackRate"),"transcodeFps"=COALESCE(excluded."transcodeFps","ActiveStream"."transcodeFps"),"lastPingAt"=CURRENT_TIMESTAMP`, streamID, serverID, sessionID, userID, mediaID, playbackID, playMethod, nullableString(client), nullableString(device), ip, nullableInt(bitrate), nullableInt(position), nullableString(firstString(session, "videoCodec", "VideoCodec")), nullableString(firstString(session, "audioCodec", "AudioCodec")), nullableString(firstWord(firstString(session, "audioLanguage", "AudioLanguage"))), nullableString(firstWord(firstString(session, "subtitleLanguage", "SubtitleLanguage"))), nullableString(firstString(session, "subtitleCodec", "SubtitleCodec")), playbackRate, transcodeRate(session))
	if err != nil {
		return 500, nil, err
	}
	if existingStream == 0 {
		h.sessionMu.Unlock()
		locked = false
		h.notifyPlaybackStart(context.WithoutCancel(ctx), serverID, userID, playbackID, mediaKey, title, playMethod, client, device, ip)
	}
	return 200, map[string]any{"success": true, "message": "PlaybackStart processed.", "playbackId": playbackID}, nil
}

// leaveTrackedSession closes what the session was playing before it switched to
// an excluded library, which itself leaves no trace.
func (h *Handler) leaveTrackedSession(ctx context.Context, serverID, sessionID string) (int, any, error) {
	if _, err := h.exec(ctx, `UPDATE "PlaybackHistory" SET "endedAt"=? WHERE "endedAt" IS NULL AND "id" IN (SELECT "playbackId" FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?)`, time.Now().UTC().Format(time.RFC3339Nano), serverID, sessionID); err != nil {
		return 500, nil, err
	}
	if _, err := h.exec(ctx, `DELETE FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?`, serverID, sessionID); err != nil {
		return 500, nil, err
	}
	return ignoredLibrary()
}

func (h *Handler) playbackProgress(ctx context.Context, p map[string]any, serverID string) (int, any, error) {
	h.sessionMu.Lock()
	defer h.sessionMu.Unlock()
	user, media, session := objectValue(p, "user", "User"), objectValue(p, "media", "Media"), objectValue(p, "session", "Session")
	userKey := firstString(user, "jellyfinUserId", "JellyfinUserId", "id", "Id")
	mediaKey := firstString(media, "jellyfinMediaId", "JellyfinMediaId", "id", "Id")
	sessionID := firstString(p, "sessionId", "SessionId")
	if sessionID == "" {
		sessionID = firstString(session, "sessionId", "SessionId")
	}
	if userKey == "" || mediaKey == "" || sessionID == "" {
		return 400, map[string]string{"error": "Missing userId, mediaId, or sessionId."}, nil
	}
	title := firstString(media, "title", "Title", "name", "Name")
	if title == "" {
		title = "Unknown"
	}
	typeName := firstString(media, "type", "Type")
	if typeName == "" {
		typeName = "Unknown"
	}
	collection := firstString(media, "collectionType", "CollectionType")
	if collection == "" {
		collection = inferLibrary(typeName)
	}
	if h.libraryExcluded(ctx, serverID, mediaKey, firstString(media, "libraryName", "LibraryName"), collection, typeName) {
		// The session may have moved on from a tracked media: close that one.
		return h.leaveTrackedSession(ctx, serverID, sessionID)
	}
	if err := h.markMonitorPoll(ctx, 1); err != nil {
		return 500, nil, err
	}
	userID, err := h.upsertUser(ctx, serverID, userKey, firstString(user, "username", "Username", "name", "Name"), true)
	if err != nil {
		return 500, nil, err
	}
	mediaID, duration, size, err := h.upsertMedia(ctx, serverID, media, mediaKey, title, typeName, collection)
	if err != nil {
		return 500, nil, err
	}
	playbackID, err := h.openSessionPlayback(ctx, serverID, userID, mediaID, sessionID, p, session)
	if err != nil {
		return 500, nil, err
	}
	position := integerValue(p, "positionTicks", "PositionTicks")
	if position == 0 {
		position = integerValue(session, "positionTicks", "PositionTicks")
	}
	var priorTicks sql.NullInt64
	var priorPing, priorPlayback sql.NullString
	priorErr := h.queryRow(ctx, `SELECT "positionTicks","lastPingAt","playbackId" FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?`, serverID, sessionID).Scan(&priorTicks, &priorPing, &priorPlayback)
	if priorErr != nil && !errors.Is(priorErr, sql.ErrNoRows) {
		return 500, nil, priorErr
	}
	if priorPlayback.Valid && priorPlayback.String != playbackID {
		priorTicks = sql.NullInt64{}
		priorPing = sql.NullString{}
	}
	paused := boolValue(p, "isPaused", "IsPaused")
	method := firstString(session, "playMethod", "PlayMethod")
	if method == "" {
		method = "Unknown"
	}
	client := firstString(session, "clientName", "ClientName")
	device := firstString(session, "deviceName", "DeviceName")
	ip := normalizedIP(firstString(session, "ipAddress", "IpAddress"))
	streamID, err := newID()
	if err != nil {
		return 500, nil, err
	}
	bitrate := integerValue(session, "bitrate", "Bitrate")
	if bitrate <= 0 && size > 0 && duration > 0 {
		bitrate = int64(math.Round(float64(size) * 8000 / float64(duration)))
	}
	playbackRate := parseRate(p, session, nil)
	_, err = h.exec(ctx, `INSERT INTO "ActiveStream" ("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","clientName","deviceName","ipAddress","bitrate","positionTicks","videoCodec","audioCodec","audioLanguage","subtitleLanguage","subtitleCodec","playbackRate","transcodeFps") VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT("sessionId","serverId") DO UPDATE SET "userId"=excluded."userId","mediaId"=excluded."mediaId","playbackId"=excluded."playbackId","playMethod"=excluded."playMethod","clientName"=excluded."clientName","deviceName"=excluded."deviceName","ipAddress"=excluded."ipAddress","positionTicks"=excluded."positionTicks","videoCodec"=excluded."videoCodec","audioCodec"=excluded."audioCodec","audioLanguage"=excluded."audioLanguage","subtitleLanguage"=excluded."subtitleLanguage","subtitleCodec"=excluded."subtitleCodec","playbackRate"=COALESCE(excluded."playbackRate","ActiveStream"."playbackRate"),"transcodeFps"=COALESCE(excluded."transcodeFps","ActiveStream"."transcodeFps"),"lastPingAt"=CURRENT_TIMESTAMP`, streamID, serverID, sessionID, userID, mediaID, playbackID, method, nullableString(client), nullableString(device), ip, nullableInt(bitrate), nullableInt(position), nullableString(firstString(session, "videoCodec", "VideoCodec")), nullableString(firstString(session, "audioCodec", "AudioCodec")), nullableString(firstWord(firstString(session, "audioLanguage", "AudioLanguage"))), nullableString(firstWord(firstString(session, "subtitleLanguage", "SubtitleLanguage"))), nullableString(firstString(session, "subtitleCodec", "SubtitleCodec")), playbackRate, transcodeRate(session))
	if err != nil {
		return 500, nil, err
	}
	seconds := int64(0)
	if !paused && priorTicks.Valid && position > priorTicks.Int64 {
		delta := (position - priorTicks.Int64) / 10_000_000
		if delta > 0 && delta <= 300 {
			seconds = delta
		}
	}
	if !paused && seconds == 0 && priorPing.Valid {
		if last, parseErr := database.ParseTime(priorPing.String); parseErr == nil {
			wall := int64(time.Since(last).Seconds())
			if wall > 0 && wall <= 60 {
				seconds = wall
			}
		}
	}
	var lastState string
	_ = h.queryRow(ctx, `SELECT "eventType" FROM "TelemetryEvent" WHERE "playbackId"=? AND "eventType" IN ('pause','resume') ORDER BY "createdAt" DESC LIMIT 1`, playbackID).Scan(&lastState)
	if lastState == "pause" {
		seconds = 0
	}
	limitSeconds := int64(86400)
	if duration > 0 {
		limitSeconds = int64(math.Ceil(float64(duration)/1000)) + 10
	}
	_, err = h.exec(ctx, `UPDATE "PlaybackHistory" SET "durationWatched"=CASE WHEN "durationWatched"+?>? THEN ? ELSE "durationWatched"+? END,"playMethod"=?,"clientName"=COALESCE(?,"clientName"),"deviceName"=COALESCE(?,"deviceName"),"ipAddress"=COALESCE(?,"ipAddress"),"audioLanguage"=COALESCE(?,"audioLanguage"),"audioCodec"=COALESCE(?,"audioCodec"),"subtitleLanguage"=COALESCE(?,"subtitleLanguage"),"subtitleCodec"=COALESCE(?,"subtitleCodec"),"endedAt"=NULL,"bitrate"=COALESCE(?,"bitrate") WHERE "id"=?`, seconds, limitSeconds, limitSeconds, seconds, method, nullableString(client), nullableString(device), ip, nullableString(firstWord(firstString(session, "audioLanguage", "AudioLanguage"))), nullableString(firstString(session, "audioCodec", "AudioCodec")), nullableString(firstWord(firstString(session, "subtitleLanguage", "SubtitleLanguage"))), nullableString(firstString(session, "subtitleCodec", "SubtitleCodec")), nullableInt(bitrate), playbackID)
	if err != nil {
		return 500, nil, err
	}
	_ = size
	return 200, map[string]any{"success": true, "message": "PlaybackProgress processed."}, nil
}

func (h *Handler) playbackEnd(ctx context.Context, p map[string]any, event, serverID string) (int, any, error) {
	h.sessionMu.Lock()
	defer h.sessionMu.Unlock()
	user, session := objectValue(p, "user", "User"), objectValue(p, "session", "Session")
	sessionID := firstString(p, "sessionId", "SessionId")
	if sessionID == "" {
		sessionID = firstString(session, "sessionId", "SessionId")
	}
	if sessionID == "" {
		return 400, map[string]string{"error": "Missing sessionId."}, nil
	}
	position := integerValue(p, "positionTicks", "PositionTicks")
	if position == 0 {
		position = integerValue(session, "positionTicks", "PositionTicks")
	}
	var playbackID, userID string
	var previous sql.NullInt64
	var mediaDuration sql.NullInt64
	var alreadyEnded sql.NullString
	var lastPing sql.NullString
	err := h.queryRow(ctx, `SELECT a."playbackId",a."userId",a."positionTicks",a."lastPingAt",m."durationMs",p."endedAt" FROM "ActiveStream" a LEFT JOIN "Media" m ON m."id"=a."mediaId" LEFT JOIN "PlaybackHistory" p ON p."id"=a."playbackId" WHERE a."serverId"=? AND a."sessionId"=?`, serverID, sessionID).Scan(&playbackID, &userID, &previous, &lastPing, &mediaDuration, &alreadyEnded)
	if errors.Is(err, sql.ErrNoRows) {
		return 200, map[string]any{"success": true, "message": event + " processed.", "result": map[string]any{"closed": false, "reason": "no_active_stream"}}, nil
	}
	if err != nil {
		return 500, nil, err
	}
	if playbackID == "" {
		_, err = h.exec(ctx, `DELETE FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?`, serverID, sessionID)
		return 200, map[string]any{"success": true, "message": event + " processed.", "result": map[string]any{"closed": false, "reason": "no_playback"}}, err
	}
	if position <= 0 && previous.Valid {
		position = previous.Int64
	}
	now := time.Now().UTC()
	var oldDuration int64
	err = h.queryRow(ctx, `SELECT "durationWatched" FROM "PlaybackHistory" WHERE "id"=?`, playbackID).Scan(&oldDuration)
	if err != nil {
		return 500, nil, err
	}
	seconds := oldDuration
	if position > previous.Int64 && previous.Valid {
		delta := (position - previous.Int64) / 10_000_000
		if delta > 0 && delta <= 300 {
			seconds += delta
		}
	}
	if lastPing.Valid {
		if last, parseErr := database.ParseTime(lastPing.String); parseErr == nil {
			wall := int64(now.Sub(last).Seconds())
			if wall > 0 && wall <= 60 && position <= previous.Int64 {
				seconds += wall
			}
		}
	}
	if seconds < 0 {
		seconds = 0
	}
	limitSeconds := int64(86400)
	if mediaDuration.Valid && mediaDuration.Int64 > 0 {
		limitSeconds = int64(math.Ceil(float64(mediaDuration.Int64)/1000)) + 10
	}
	seconds = int64(math.Min(float64(seconds), float64(limitSeconds)))
	if !alreadyEnded.Valid {
		tx, txErr := h.db.BeginTx(ctx, nil)
		if txErr != nil {
			return 500, nil, txErr
		}
		defer tx.Rollback()
		var result sql.Result
		result, err = h.execTx(ctx, tx, `UPDATE "PlaybackHistory" SET "endedAt"=?,"durationWatched"=? WHERE "id"=? AND "endedAt" IS NULL`, now.Format(time.RFC3339Nano), seconds, playbackID)
		if err != nil {
			return 500, nil, err
		}
		rowsChanged, _ := result.RowsAffected()
		if rowsChanged > 0 {
			eventType := "stop"
			if event == "SessionEnded" {
				eventType = "session_end"
			}
			telemetryID, e := newID()
			if e != nil {
				return 500, nil, e
			}
			metadata := jsonText(map[string]any{"source": strings.ToLower(strings.ReplaceAll(event, "Playback", "playback")), "clientName": nullableString(firstString(session, "clientName", "ClientName")), "deviceName": nullableString(firstString(session, "deviceName", "DeviceName"))})
			if _, err = h.execTx(ctx, tx, `INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES (?,?,?,?,?,?,?)`, telemetryID, serverID, playbackID, eventType, position/10000, metadata, now.Format(time.RFC3339Nano)); err != nil {
				return 500, nil, err
			}
		}
		if err = tx.Commit(); err != nil {
			return 500, nil, err
		}
	}
	_, err = h.exec(ctx, `DELETE FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?`, serverID, sessionID)
	if err != nil {
		return 500, nil, err
	}
	_ = user
	return 200, map[string]any{"success": true, "message": event + " processed.", "result": map[string]any{"closed": !alreadyEnded.Valid, "playbackId": playbackID, "durationS": seconds}}, nil
}

func (h *Handler) stateChanged(ctx context.Context, p map[string]any, serverID string) (int, any, error) {
	session := objectValue(p, "session", "Session")
	sessionID := firstString(p, "sessionId", "SessionId")
	if sessionID == "" {
		sessionID = firstString(session, "sessionId", "SessionId")
	}
	if sessionID == "" {
		return 400, map[string]string{"error": "Missing sessionId."}, nil
	}
	change := strings.ToLower(firstString(p, "changeType", "ChangeType", "stateChangeType", "StateChangeType"))
	allowed := map[string]bool{"pause": true, "resume": true, "seek": true, "audio_change": true, "subtitle_change": true, "speed_change": true}
	if !allowed[change] {
		return 400, map[string]string{"error": "Unsupported state change: " + change}, nil
	}
	metadata := objectValue(p, "metadata", "Metadata")
	rate := parseRate(p, session, metadata)
	var playbackID string
	err := h.queryRow(ctx, `SELECT COALESCE("playbackId",'') FROM "ActiveStream" WHERE "serverId"=? AND "sessionId"=?`, serverID, sessionID).Scan(&playbackID)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return 500, nil, err
	}
	if playbackID != "" {
		ticks := integerValue(p, "positionTicks", "PositionTicks")
		if ticks == 0 {
			ticks = integerValue(session, "positionTicks", "PositionTicks")
		}
		positionMS := ticks / 10000
		typ := change
		if change == "seek" {
			from := integerValue(metadata, "fromMs", "FromMs")
			if from == 0 {
				from = integerValue(metadata, "fromTicks", "FromTicks") / 10000
			}
			to := integerValue(metadata, "toMs", "ToMs")
			if to == 0 {
				to = integerValue(metadata, "toTicks", "ToTicks") / 10000
			}
			if to == 0 {
				to = positionMS
			}
			delta := to - from
			if hasObjectKey(metadata, "deltaMs", "DeltaMs") {
				delta = integerValue(metadata, "deltaMs", "DeltaMs")
			}
			direction := strings.ToLower(firstString(metadata, "direction", "Direction"))
			if delta < 0 || direction == "backward" {
				typ = "replay"
			}
			if from != 0 || to != 0 {
				metadata["fromMs"] = from
				metadata["toMs"] = to
				metadata["deltaMs"] = delta
				metadata["direction"] = "forward"
				if typ == "replay" {
					metadata["direction"] = "backward"
				}
				low, high := from, to
				if low > high {
					low, high = high, low
				}
				metadata["rangeStartMs"], metadata["rangeEndMs"] = low, high
				metadata["fromLabel"], metadata["toLabel"] = positionLabel(from), positionLabel(to)
				metadata["rangeLabel"] = positionLabel(low) + " -> " + positionLabel(high)
			}
		}
		column := map[string]string{"pause": "pauseCount", "seek": "seekCount", "replay": "rewatchCount", "audio_change": "audioChanges", "subtitle_change": "subtitleChanges", "speed_change": "speedChangeCount"}[typ]
		if column != "" {
			if change == "seek" && typ == "replay" {
				_, err = h.exec(ctx, `UPDATE "PlaybackHistory" SET "seekCount"="seekCount"+1,"rewatchCount"="rewatchCount"+1 WHERE "id"=?`, playbackID)
			} else if typ == "speed_change" && rate != nil {
				_, err = h.exec(ctx, `UPDATE "PlaybackHistory" SET "speedChangeCount"="speedChangeCount"+1,"maxPlaybackRate"=CASE WHEN COALESCE("maxPlaybackRate",0)<? THEN ? ELSE "maxPlaybackRate" END WHERE "id"=?`, *rate, *rate, playbackID)
			} else if _, err = h.exec(ctx, `UPDATE "PlaybackHistory" SET `+`"`+column+`"="`+column+`"+1 WHERE "id"=?`, playbackID); err != nil {
				return 500, nil, err
			}
			if err != nil {
				return 500, nil, err
			}
		}
		if typ == "speed_change" && rate != nil {
			metadata["toRate"] = *rate
			metadata["toRateLabel"] = fmt.Sprintf("x%.2g", *rate)
			metadata["source"] = "jellyfin"
			metadata["confidence"] = 1
		}
		id, e := newID()
		if e != nil {
			return 500, nil, e
		}
		var meta any
		if len(metadata) > 0 {
			meta = jsonText(metadata)
		}
		if _, err = h.exec(ctx, `INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES (?,?,?,?,?,?,?)`, id, serverID, playbackID, typ, positionMS, meta, time.Now().UTC().Format(time.RFC3339Nano)); err != nil {
			return 500, nil, err
		}
	}
	if change == "pause" || change == "resume" || change == "audio_change" || change == "subtitle_change" || change == "speed_change" || change == "seek" {
		ticks := integerValue(p, "positionTicks", "PositionTicks")
		if ticks == 0 {
			ticks = integerValue(session, "positionTicks", "PositionTicks")
		}
		_, err = h.exec(ctx, `UPDATE "ActiveStream" SET "lastPingAt"=CURRENT_TIMESTAMP,"positionTicks"=CASE WHEN ?>0 THEN ? ELSE "positionTicks" END,"playbackRate"=COALESCE(?,"playbackRate"),"audioLanguage"=COALESCE(?,"audioLanguage"),"audioCodec"=COALESCE(?,"audioCodec"),"subtitleLanguage"=COALESCE(?,"subtitleLanguage"),"subtitleCodec"=COALESCE(?,"subtitleCodec") WHERE "serverId"=? AND "sessionId"=?`, ticks, ticks, rate, nullableString(firstString(session, "audioLanguage", "AudioLanguage")), nullableString(firstString(session, "audioCodec", "AudioCodec")), nullableString(firstWord(firstString(session, "subtitleLanguage", "SubtitleLanguage"))), nullableString(firstString(session, "subtitleCodec", "SubtitleCodec")), serverID, sessionID)
		if err != nil {
			return 500, nil, err
		}
	}
	return 200, map[string]any{"success": true, "message": "PlaybackStateChanged processed."}, nil
}

// A session can change media without emitting a stop first. Close its previous
// history row before replacing the stream, preserving the measured watch time.
// Closed rows are resumed only with a non-zero position and matching client
// identity; simultaneous clients and intentional replays remain separate.
func (h *Handler) openSessionPlayback(ctx context.Context, serverID, userID, mediaID, sessionID string, payload, session map[string]any) (string, error) {
	var current, currentUser, currentMedia string
	err := h.queryRow(ctx, `SELECT COALESCE(a."playbackId",''),a."userId",a."mediaId" FROM "ActiveStream" a WHERE a."serverId"=? AND a."sessionId"=?`, serverID, sessionID).Scan(&current, &currentUser, &currentMedia)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return "", err
	}
	if err == nil && current != "" {
		if currentUser == userID && currentMedia == mediaID {
			return current, nil
		}
		if _, err = h.exec(ctx, `UPDATE "PlaybackHistory" SET "endedAt"=? WHERE "id"=? AND "serverId"=? AND "endedAt" IS NULL AND NOT EXISTS(SELECT 1 FROM "ActiveStream" other WHERE other."playbackId"="PlaybackHistory"."id" AND other."serverId"=? AND other."sessionId"<>?)`, time.Now().UTC().Format(time.RFC3339Nano), current, serverID, serverID, sessionID); err != nil {
			return "", err
		}
	}
	client, device := firstString(session, "clientName", "ClientName"), firstString(session, "deviceName", "DeviceName")
	ip := normalizedIP(firstString(session, "ipAddress", "IpAddress"))
	position := integerValue(payload, "positionTicks", "PositionTicks")
	if position == 0 {
		position = integerValue(session, "positionTicks", "PositionTicks")
	}
	var raw sql.NullString
	if err = h.queryRow(ctx, `SELECT "pluginTelemetrySettings" FROM "GlobalSettings" WHERE "id"='global'`).Scan(&raw); err != nil && !errors.Is(err, sql.ErrNoRows) {
		return "", err
	}
	telemetry := map[string]any{}
	_ = json.Unmarshal([]byte(raw.String), &telemetry)
	window := settings.NormalizeTelemetry(telemetry)["mergeWindowSeconds"].(int)
	if window > 0 && position > 0 && client != "" && device != "" {
		var candidate, ended, started string
		err = h.queryRow(ctx, `SELECT p."id",COALESCE(p."endedAt",''),p."startedAt" FROM "PlaybackHistory" p WHERE p."serverId"=? AND p."userId"=? AND p."mediaId"=? AND COALESCE(p."clientName",'')=? AND COALESCE(p."deviceName",'')=? AND COALESCE(p."ipAddress",'')=COALESCE(?,'') AND NOT EXISTS(SELECT 1 FROM "ActiveStream" a WHERE a."playbackId"=p."id") ORDER BY p."startedAt" DESC LIMIT 1`, serverID, userID, mediaID, client, device, ip).Scan(&candidate, &ended, &started)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return "", err
		}
		if err == nil {
			last := ended
			if last == "" {
				last = started
			}
			if at, parseErr := database.ParseTime(last); parseErr == nil {
				age := time.Since(at)
				if age >= 0 && age <= time.Duration(window)*time.Second {
					_, err = h.exec(ctx, `UPDATE "PlaybackHistory" SET "endedAt"=NULL WHERE "id"=?`, candidate)
					return candidate, err
				}
			}
		}
	}
	return h.createPlayback(ctx, serverID, userID, mediaID)
}

func (h *Handler) createPlayback(ctx context.Context, serverID, userID, mediaID string) (string, error) {
	created, err := newID()
	if err != nil {
		return "", err
	}
	_, err = h.exec(ctx, `INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod") VALUES (?,?,?,?,?)`, created, serverID, userID, mediaID, "Unknown")
	return created, err
}
