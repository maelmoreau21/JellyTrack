package api

import (
	"database/sql"
	"net/http"
	"strings"

	"github.com/maelmoreau21/jellytrack/internal/auth"
	"github.com/maelmoreau21/jellytrack/internal/database"
)

func (h *Handler) streams(w http.ResponseWriter, r *http.Request) {
	selectedServers := getServerScope(r)

	baseQuery := `SELECT s."id",s."serverId",s."sessionId",s."playMethod",s."clientName",s."deviceName",s."ipAddress",s."country",s."city",s."bitrate",s."positionTicks",s."startedAt",u."username",m."title",m."type",m."durationMs",m."jellyfinMediaId",m."parentId",m."artist",s."videoCodec",s."audioCodec",s."audioLanguage",s."subtitleLanguage",s."subtitleCodec",s."transcodeFps",s."playbackRate",s."playbackId",s."userId",m."id",m."resolution",(SELECT e."eventType" FROM "TelemetryEvent" e WHERE e."playbackId"=s."playbackId" AND e."serverId"=s."serverId" AND e."eventType" IN ('pause','resume') ORDER BY e."createdAt" DESC,e."id" DESC LIMIT 1) FROM "ActiveStream" s LEFT JOIN "User" u ON u."id"=s."userId" LEFT JOIN "Media" m ON m."id"=s."mediaId"`
	var rows *sql.Rows
	var err error

	clauses := []string{}
	args := []any{}
	if len(selectedServers) > 0 {
		marks := make([]string, len(selectedServers))
		for i, id := range selectedServers {
			marks[i] = "?"
			args = append(args, id)
		}
		clauses = append(clauses, `s."serverId" IN (`+strings.Join(marks, ",")+`)`)
	}
	if p, ok := auth.PrincipalFromContext(r.Context()); ok && !p.IsAdmin() {
		identity, resolveErr := auth.ResolveAccount(r.Context(), h.db, h.driver, p)
		if resolveErr != nil {
			jsonError(w, 403, "Forbidden")
			return
		}
		clauses = append(clauses, `s."userId"=? AND s."serverId"=?`)
		args = append(args, identity.ID, identity.ServerID)
	}
	if len(clauses) > 0 {
		baseQuery += ` WHERE ` + strings.Join(clauses, " AND ")
	}
	rows, err = h.db.QueryContext(r.Context(), database.Bind(baseQuery, h.driver), args...)

	if err != nil {
		jsonError(w, 500, "Impossible de charger les flux en direct.")
		return
	}
	defer rows.Close()

	var streams []map[string]any
	var totalBandwidthMbps float64
	var bandwidthMeasuredStreams int

	for rows.Next() {
		var id, srvId, sessId, playMethod, started string
		var client, device, ip, country, city, user, title, mType, jmid, parentId, artist sql.NullString
		var bitrate, posTicks, durMs sql.NullInt64
		var videoCodec, audioCodec, audioLanguage, subtitleLanguage, subtitleCodec, playbackID, userID, mediaID, resolution, pauseState sql.NullString
		var transcodeFps, playbackRate sql.NullFloat64

		if rows.Scan(&id, &srvId, &sessId, &playMethod, &client, &device, &ip, &country, &city, &bitrate, &posTicks, &started, &user, &title, &mType, &durMs, &jmid, &parentId, &artist, &videoCodec, &audioCodec, &audioLanguage, &subtitleLanguage, &subtitleCodec, &transcodeFps, &playbackRate, &playbackID, &userID, &mediaID, &resolution, &pauseState) == nil {
			var progressPercent int
			if posTicks.Int64 > 0 && durMs.Int64 > 0 {
				runTicks := durMs.Int64 * 10000
				progressPercent = int((posTicks.Int64 * 100) / runTicks)
				if progressPercent > 100 {
					progressPercent = 100
				}
			}

			streamBitrate := bitrate.Int64
			if streamBitrate > 0 {
				totalBandwidthMbps += float64(streamBitrate) / 1000000.0
				bandwidthMeasuredStreams++
			}

			posterItemId := jmid.String
			if (mType.String == "Audio" || mType.String == "Track") && parentId.String != "" {
				posterItemId = parentId.String
			}

			mediaSubtitle := ""
			if (mType.String == "Audio" || mType.String == "Track") && artist.String != "" {
				mediaSubtitle = artist.String
			}

			streams = append(streams, map[string]any{
				"id":              id,
				"serverId":        srvId,
				"sessionId":       sessId,
				"itemId":          jmid.String,
				"jellyfinMediaId": jmid.String,
				"parentItemId":    parentId.String,
				"playMethod":      playMethod,
				"clientName":      client.String,
				"deviceName":      device.String,
				"device":          device.String,
				"ipAddress":       ip.String,
				"country":         country.String,
				"city":            city.String,
				"user":            user.String,
				"mediaTitle":      title.String,
				"mediaSubtitle":   mediaSubtitle,
				"mediaType":       mType.String,
				"albumArtist":     nullable(artist),
				"progressPercent": progressPercent,
				"isPaused":        pauseState.String == "pause",
				"pauseStateKnown": pauseState.Valid,
				"bitrate":         nullableIntValue(bitrate),
				"videoCodec":      nullable(videoCodec), "audioCodec": nullable(audioCodec),
				"audioLanguage": nullable(audioLanguage), "subtitleLanguage": nullable(subtitleLanguage),
				"subtitleCodec": nullable(subtitleCodec), "resolution": nullable(resolution),
				"transcodeFps": nullableFloatValue(transcodeFps), "playbackRate": nullableFloatValue(playbackRate),
				"playbackId": nullable(playbackID), "userId": nullable(userID), "mediaId": nullable(mediaID),
				"posterItemId": posterItemId,
				"startedAt":    started,
			})
		}
	}

	if rows.Err() != nil {
		jsonError(w, 500, "Impossible de charger les flux en direct.")
		return
	}
	// Parent lookups need the connection released first on SQLite.
	rows.Close()
	names, nameErr := h.serverNames(r)
	if nameErr != nil {
		jsonError(w, 500, "Cannot read servers")
		return
	}
	connections, connectionErr := h.serverConnectionInfo(r)
	if connectionErr != nil {
		jsonError(w, 500, "Cannot read server health")
		return
	}
	states := map[string]any{}
	for _, connection := range connections {
		states[firstStringValue(connection["id"])] = connection["status"]
	}
	for _, stream := range streams {
		stream["serverName"] = names[firstStringValue(stream["serverId"])]
		stream["serverStatus"] = states[firstStringValue(stream["serverId"])]
		stream["mediaSubtitle"] = h.profileMediaSubtitle(r, stream["serverId"].(string), stream["mediaType"].(string), firstStringValue(stream["parentItemId"]), firstStringValue(stream["albumArtist"]))
	}
	if streams == nil {
		streams = []map[string]any{}
	}

	jsonResponse(w, 200, map[string]any{
		"streams":                  streams,
		"count":                    len(streams),
		"totalBandwidthMbps":       totalBandwidthMbps,
		"bandwidthKnown":           len(streams) == bandwidthMeasuredStreams,
		"bandwidthMeasuredStreams": bandwidthMeasuredStreams,
	})
}

func (h *Handler) streamsTelemetry(w http.ResponseWriter, r *http.Request) {
	mediaId := strings.TrimSpace(r.URL.Query().Get("mediaId"))
	serverId := strings.TrimSpace(r.URL.Query().Get("serverId"))
	playbackId := strings.TrimSpace(r.URL.Query().Get("playbackId"))

	if mediaId != "" {
		var internalMediaId, srvId string
		var durationMs sql.NullInt64
		var err error
		if serverId != "" {
			err = h.db.QueryRowContext(r.Context(), database.Bind(`SELECT m."id",m."serverId",m."durationMs" FROM "Media" m LEFT JOIN "Server" s ON s."id"=m."serverId" WHERE m."jellyfinMediaId"=? AND (m."serverId"=? OR s."jellyfinServerId"=?) LIMIT 1`, h.driver), mediaId, serverId, serverId).Scan(&internalMediaId, &srvId, &durationMs)
		} else {
			err = h.db.QueryRowContext(r.Context(), database.Bind(`SELECT m."id",m."serverId",m."durationMs" FROM "Media" m WHERE m."jellyfinMediaId"=? LIMIT 1`, h.driver), mediaId).Scan(&internalMediaId, &srvId, &durationMs)
		}
		if err != nil {
			jsonError(w, 404, "Media not found")
			return
		}

		sRows, err := h.db.QueryContext(r.Context(), database.Bind(`SELECT p."id",p."userId",p."eventSource",p."sourceEventId",p."durationWatched",p."startedAt",p."endedAt",u."username",u."jellyfinUserId" FROM "PlaybackHistory" p LEFT JOIN "User" u ON u."id"=p."userId" WHERE p."mediaId"=? ORDER BY p."startedAt" DESC`, h.driver), internalMediaId)
		if err != nil {
			jsonError(w, 500, "Erreur de lecture.")
			return
		}
		defer sRows.Close()

		type sessionItem struct {
			ID              string           `json:"id"`
			UserID          string           `json:"userId"`
			EventSource     string           `json:"eventSource"`
			SourceEventID   any              `json:"sourceEventId"`
			DurationWatched int64            `json:"durationWatched"`
			StartedAt       string           `json:"startedAt"`
			EndedAt         any              `json:"endedAt"`
			User            map[string]any   `json:"user"`
			TelemetryEvents []map[string]any `json:"telemetryEvents"`
		}

		sessions := []sessionItem{}
		var pids []string
		for sRows.Next() {
			var id, es, started string
			var uid, seid, ended, uname, juid sql.NullString
			var dur int64
			if sRows.Scan(&id, &uid, &es, &seid, &dur, &started, &ended, &uname, &juid) == nil {
				pids = append(pids, id)
				sessions = append(sessions, sessionItem{
					ID:              id,
					UserID:          uid.String,
					EventSource:     es,
					SourceEventID:   nullable(seid),
					DurationWatched: dur,
					StartedAt:       started,
					EndedAt:         nullable(ended),
					User: map[string]any{
						"username":       uname.String,
						"jellyfinUserId": juid.String,
					},
					TelemetryEvents: []map[string]any{},
				})
			}
		}

		if len(pids) > 0 {
			placeholders := make([]string, len(pids))
			args := make([]any, len(pids))
			for i, pid := range pids {
				placeholders[i] = "?"
				args[i] = pid
			}
			tQuery := `SELECT "id","playbackId","eventType","positionMs","metadata","createdAt" FROM "TelemetryEvent" WHERE "playbackId" IN (` + strings.Join(placeholders, ",") + `) ORDER BY "positionMs" ASC`
			tRows, tErr := h.db.QueryContext(r.Context(), database.Bind(tQuery, h.driver), args...)
			if tErr == nil {
				defer tRows.Close()
				eventMap := make(map[string][]map[string]any)
				for tRows.Next() {
					var tid, pid, kind, created string
					var pos int64
					var meta sql.NullString
					if tRows.Scan(&tid, &pid, &kind, &pos, &meta, &created) == nil {
						eventMap[pid] = append(eventMap[pid], map[string]any{
							"id":         tid,
							"playbackId": pid,
							"eventType":  kind,
							"positionMs": pos,
							"metadata":   nullable(meta),
							"createdAt":  created,
						})
					}
				}
				for i := range sessions {
					if evts, ok := eventMap[sessions[i].ID]; ok {
						sessions[i].TelemetryEvents = evts
					}
				}
			}
		}

		var durVal any = nil
		if durationMs.Valid {
			durVal = durationMs.Int64
		}

		jsonResponse(w, 200, map[string]any{
			"mediaId":    mediaId,
			"serverId":   srvId,
			"durationMs": durVal,
			"sessions":   sessions,
		})
		return
	}

	if playbackId != "" {
		rows, err := h.db.QueryContext(r.Context(), database.Bind(`SELECT "id","eventType","positionMs","metadata","createdAt" FROM "TelemetryEvent" WHERE "playbackId"=? ORDER BY "positionMs" ASC LIMIT 500`, h.driver), playbackId)
		if err != nil {
			jsonError(w, 500, "Erreur de lecture.")
			return
		}
		defer rows.Close()

		events := []map[string]any{}
		for rows.Next() {
			var id, kind, created string
			var pos int64
			var meta sql.NullString
			if rows.Scan(&id, &kind, &pos, &meta, &created) == nil {
				events = append(events, map[string]any{
					"id": id, "eventType": kind, "positionMs": pos, "metadata": nullable(meta), "createdAt": created,
				})
			}
		}
		jsonResponse(w, 200, map[string]any{"events": events})
		return
	}

	jsonError(w, 400, "mediaId ou playbackId requis.")
}

func (h *Handler) killStream(w http.ResponseWriter, r *http.Request) {
	h.streamCommand(w, r, true)
}

func (h *Handler) sendMessage(w http.ResponseWriter, r *http.Request) {
	h.streamCommand(w, r, false)
}

// ---------------------- Settings & Servers ----------------------
