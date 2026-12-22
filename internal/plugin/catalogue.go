package plugin

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/security"
)

type serverInfo struct{ id, name, url string }

func serverIdentity(p map[string]any) serverInfo {
	node := objectValue(p, "server", "Server")
	serverID := firstString(node, "serverId", "ServerId", "jellyfinServerId", "JellyfinServerId")
	if serverID == "" {
		serverID = firstString(p, "serverId", "ServerId", "jellyfinServerId", "JellyfinServerId", "serverUniqueId", "ServerUniqueId")
	}
	serverURL := firstString(node, "serverUrl", "ServerUrl", "url", "Url")
	if serverURL == "" {
		serverURL = firstString(p, "serverUrl", "ServerUrl", "url", "Url")
	}
	if serverID == "" {
		serverID = firstEnv("JELLYFIN_SERVER_ID")
	}
	if serverURL == "" {
		serverURL = firstEnv("JELLYFIN_URL")
	}
	if serverURL == "" {
		serverURL = "http://localhost"
	}
	parsed, err := url.Parse(serverURL)
	if serverID == "" {
		if err == nil && parsed.Host != "" {
			host := strings.ToLower(parsed.Host)
			host = invalidServerIDCharacter.ReplaceAllString(host, "_")
			serverID = "srv:" + host
		} else {
			serverID = "master"
		}
	}
	name := firstString(node, "serverName", "ServerName", "name", "Name")
	if name == "" {
		name = firstString(p, "serverName", "ServerName", "pluginServerName", "PluginServerName", "server", "Server")
	}
	if name == "" && err == nil {
		name = parsed.Hostname()
	}
	if name == "" {
		name = firstEnv("JELLYFIN_SERVER_NAME")
	}
	if name == "" {
		name = "Master Jellyfin"
	}
	return serverInfo{id: serverID, name: name, url: strings.TrimRight(serverURL, "/")}
}

// The stored URL receives the Jellyfin API key and login passwords. A plugin key
// must therefore never redirect an existing server, nor enable one again: both
// belong to the administrator. Only a URL that was never configured is filled.
func (h *Handler) upsertServer(ctx context.Context, server serverInfo) (string, error) {
	id, err := newID()
	if err != nil {
		return "", err
	}
	reported := strings.TrimRight(strings.TrimSpace(server.url), "/")
	if _, err := security.ValidateSafeServerURL(reported); err != nil {
		h.logger.Warn("ignored unsafe server URL reported by the plugin", "server_id", server.id, "error", err)
		reported = ""
	}
	var serverDBID string
	err = h.queryRow(ctx, `INSERT INTO "Server" ("id","jellyfinServerId","name","url","isActive") VALUES (?,?,?,?,?)
		ON CONFLICT("jellyfinServerId") DO UPDATE SET "name"=excluded."name","updatedAt"=CURRENT_TIMESTAMP,
		"url"=CASE WHEN "Server"."url"='' OR ("Server"."url"='http://localhost' AND COALESCE("Server"."jellyfinApiKey",'')='') THEN excluded."url" ELSE "Server"."url" END
		RETURNING "id"`, id, server.id, server.name, reported, true).Scan(&serverDBID)
	return serverDBID, err
}

func (h *Handler) libraryChanged(ctx context.Context, p map[string]any, serverID string) (int, any, error) {
	items := arrayValue(p, "items", "Items")
	synced := 0
	for _, raw := range items {
		item, ok := raw.(map[string]any)
		if !ok {
			continue
		}
		mediaKey := firstString(item, "jellyfinMediaId", "JellyfinMediaId", "id", "Id")
		if mediaKey == "" {
			continue
		}
		title := firstString(item, "title", "Title", "name", "Name")
		if title == "" {
			title = "Unknown"
		}
		typ := firstString(item, "type", "Type")
		if typ == "" {
			typ = "Unknown"
		}
		collection := firstString(item, "collectionType", "CollectionType")
		if collection == "" {
			collection = inferLibrary(typ)
		}
		if h.libraryExcluded(ctx, serverID, mediaKey, firstString(item, "libraryName", "LibraryName"), collection, typ) {
			continue
		}
		if _, _, _, err := h.upsertMedia(ctx, serverID, item, mediaKey, title, typ, collection); err != nil {
			return 500, nil, err
		}
		synced++
	}
	return 200, map[string]any{"success": true, "message": fmt.Sprintf("%d items synced.", synced)}, nil
}

func (h *Handler) upsertUser(ctx context.Context, serverID, key, name string, bump bool) (string, error) {
	key = normalizeID(key)
	if key == "" {
		return "", errors.New("empty Jellyfin user id")
	}
	name = strings.TrimSpace(name)
	if name == "" || name == "Unknown" {
		name = key
	}
	id, err := newID()
	if err != nil {
		return "", err
	}
	var userID string
	lastActive := any(nil)
	if bump {
		lastActive = time.Now().UTC().Format(time.RFC3339Nano)
	}
	ids := jellyfinIDForms(key)
	uuidKey := ""
	if dashedJellyfinUUID.MatchString(key) {
		uuidKey = strings.ReplaceAll(key, "-", "")
	}
	rows, err := h.db.QueryContext(ctx, database.Bind(`SELECT "id","jellyfinUserId" FROM "User" WHERE "serverId"=? AND ("jellyfinUserId" IN (?,?) OR (?<>'' AND LOWER(REPLACE("jellyfinUserId",'-',''))=?)) ORDER BY CASE WHEN "jellyfinUserId"=? THEN 0 ELSE 1 END,"createdAt"`, h.driver), serverID, ids[0], ids[1], uuidKey, uuidKey, key)
	if err != nil {
		return "", err
	}
	type foundUser struct{ id, jellyfinID string }
	var found []foundUser
	for rows.Next() {
		var item foundUser
		if err := rows.Scan(&item.id, &item.jellyfinID); err != nil {
			rows.Close()
			return "", err
		}
		found = append(found, item)
	}
	if err := rows.Err(); err != nil {
		rows.Close()
		return "", err
	}
	if err := rows.Close(); err != nil {
		return "", err
	}
	if len(found) == 0 {
		err = h.queryRow(ctx, `INSERT INTO "User" ("id","serverId","jellyfinUserId","username","lastActive") VALUES (?,?,?,?,?) ON CONFLICT("jellyfinUserId","serverId") DO UPDATE SET "username"=excluded."username","lastActive"=CASE WHEN excluded."lastActive" IS NULL THEN "User"."lastActive" ELSE excluded."lastActive" END,"updatedAt"=CURRENT_TIMESTAMP RETURNING "id"`, id, serverID, key, name, lastActive).Scan(&userID)
		return userID, err
	}
	userID = found[0].id
	tx, err := h.db.BeginTx(ctx, nil)
	if err != nil {
		return "", err
	}
	defer tx.Rollback()
	if _, err = h.execTx(ctx, tx, `UPDATE "User" SET "jellyfinUserId"=?,"username"=?,"lastActive"=COALESCE(?,"lastActive"),"updatedAt"=CURRENT_TIMESTAMP WHERE "id"=?`, key, name, lastActive, userID); err != nil {
		return "", err
	}
	for _, duplicate := range found[1:] {
		if _, err = h.execTx(ctx, tx, `UPDATE "PlaybackHistory" SET "userId"=? WHERE "userId"=?`, userID, duplicate.id); err != nil {
			return "", err
		}
		if _, err = h.execTx(ctx, tx, `UPDATE "ActiveStream" SET "userId"=? WHERE "userId"=?`, userID, duplicate.id); err != nil {
			return "", err
		}
		if _, err = h.execTx(ctx, tx, `DELETE FROM "User" WHERE "id"=?`, duplicate.id); err != nil {
			return "", err
		}
	}
	return userID, tx.Commit()
}

func (h *Handler) upsertMedia(ctx context.Context, serverID string, p map[string]any, key, title, typ, collection string) (string, int64, int64, error) {
	key = normalizeID(key)
	if key == "" {
		return "", 0, 0, errors.New("empty Jellyfin media id")
	}
	duration := integerValue(p, "durationMs", "DurationMs")
	if duration <= 0 {
		ticks := integerValue(p, "runTimeTicks", "RunTimeTicks")
		if ticks > 0 {
			duration = ticks / 10000
		}
	}
	size := integerValue(p, "size", "Size")
	genres := stringArray(p, "genres", "Genres")
	directors := peopleNames(p, "people", "People", "Director")
	actors := peopleNames(p, "people", "People", "Actor")
	studios := stringArray(p, "studios", "Studios")
	id, err := newID()
	if err != nil {
		return "", 0, 0, err
	}
	var mediaID string
	arrayGenres, arrayDirectors, arrayActors, arrayStudios := database.ListValue(h.driver, genres), database.ListValue(h.driver, directors), database.ListValue(h.driver, actors), database.ListValue(h.driver, studios)
	var durValue, sizeValue any
	if duration > 0 {
		durValue = duration
	}
	if size > 0 {
		sizeValue = size
	}
	ids := jellyfinIDForms(key)
	uuidKey := ""
	if dashedJellyfinUUID.MatchString(key) {
		uuidKey = strings.ReplaceAll(key, "-", "")
	}
	rows, err := h.db.QueryContext(ctx, database.Bind(`SELECT "id","jellyfinMediaId" FROM "Media" WHERE "serverId"=? AND ("jellyfinMediaId" IN (?,?) OR (?<>'' AND LOWER(REPLACE("jellyfinMediaId",'-',''))=?)) ORDER BY CASE WHEN "jellyfinMediaId"=? THEN 0 ELSE 1 END,"createdAt"`, h.driver), serverID, ids[0], ids[1], uuidKey, uuidKey, key)
	if err != nil {
		return "", 0, 0, err
	}
	type foundMedia struct{ id, jellyfinID string }
	var found []foundMedia
	for rows.Next() {
		var item foundMedia
		if err := rows.Scan(&item.id, &item.jellyfinID); err != nil {
			rows.Close()
			return "", 0, 0, err
		}
		found = append(found, item)
	}
	if err := rows.Err(); err != nil {
		rows.Close()
		return "", 0, 0, err
	}
	if err := rows.Close(); err != nil {
		return "", 0, 0, err
	}
	args := []any{serverID, key, title, typ, nullableString(collection), nullableString(firstString(p, "libraryName", "LibraryName")), arrayGenres, nullableString(mediaResolution(p)), durValue, sizeValue, arrayDirectors, arrayActors, arrayStudios, nullableString(normalizeID(firstString(p, "parentId", "ParentId"))), nullableString(firstString(p, "artist", "Artist", "albumArtist", "AlbumArtist")), nullableTime(eventDate(p))}
	if len(found) == 0 {
		err = h.queryRow(ctx, `INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","collectionType","libraryName","genres","resolution","durationMs","size","directors","actors","studios","parentId","artist","dateAdded") VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT("jellyfinMediaId","serverId") DO UPDATE SET "title"=excluded."title","type"=excluded."type","collectionType"=excluded."collectionType","libraryName"=COALESCE(excluded."libraryName","Media"."libraryName"),"genres"=excluded."genres","resolution"=COALESCE(excluded."resolution","Media"."resolution"),"durationMs"=COALESCE(excluded."durationMs","Media"."durationMs"),"size"=COALESCE(excluded."size","Media"."size"),"directors"=excluded."directors","actors"=excluded."actors","studios"=excluded."studios","parentId"=COALESCE(excluded."parentId","Media"."parentId"),"artist"=excluded."artist","dateAdded"=COALESCE(excluded."dateAdded","Media"."dateAdded"),"updatedAt"=CURRENT_TIMESTAMP RETURNING "id"`, append([]any{id}, args...)...).Scan(&mediaID)
		return mediaID, duration, size, err
	}
	mediaID = found[0].id
	tx, err := h.db.BeginTx(ctx, nil)
	if err != nil {
		return "", 0, 0, err
	}
	defer tx.Rollback()
	if _, err = h.execTx(ctx, tx, `UPDATE "Media" SET "jellyfinMediaId"=?,"title"=?,"type"=?,"collectionType"=?,"libraryName"=COALESCE(?,"libraryName"),"genres"=?,"resolution"=COALESCE(?,"resolution"),"durationMs"=COALESCE(?,"durationMs"),"size"=COALESCE(?,"size"),"directors"=?,"actors"=?,"studios"=?,"parentId"=COALESCE(?,"parentId"),"artist"=?,"dateAdded"=COALESCE(?,"dateAdded"),"updatedAt"=CURRENT_TIMESTAMP WHERE "id"=?`, append(args[1:], mediaID)...); err != nil {
		return "", 0, 0, err
	}
	for _, original := range found {
		if original.jellyfinID != key {
			if _, err = h.execTx(ctx, tx, `UPDATE "Media" SET "parentId"=? WHERE "serverId"=? AND "parentId"=?`, key, serverID, original.jellyfinID); err != nil {
				return "", 0, 0, err
			}
		}
	}
	for _, duplicate := range found[1:] {
		if _, err = h.execTx(ctx, tx, `UPDATE "PlaybackHistory" SET "mediaId"=? WHERE "mediaId"=?`, mediaID, duplicate.id); err != nil {
			return "", 0, 0, err
		}
		if _, err = h.execTx(ctx, tx, `UPDATE "ActiveStream" SET "mediaId"=? WHERE "mediaId"=?`, mediaID, duplicate.id); err != nil {
			return "", 0, 0, err
		}
		if _, err = h.execTx(ctx, tx, `DELETE FROM "Media" WHERE "id"=?`, duplicate.id); err != nil {
			return "", 0, 0, err
		}
	}
	return mediaID, duration, size, tx.Commit()
}

func ignoredLibrary() (int, any, error) {
	return http.StatusOK, map[string]any{"success": true, "ignored": true, "message": "Library excluded."}, nil
}

func (h *Handler) libraryExcluded(ctx context.Context, serverID, mediaKey, library, collection, typ string) bool {
	var raw string
	query := `SELECT "excludedLibraries" FROM "GlobalSettings" WHERE "id"='global'`
	if h.driver == "postgres" {
		query = `SELECT COALESCE(to_json("excludedLibraries")::text,'[]') FROM "GlobalSettings" WHERE "id"='global'`
	}
	err := h.queryRow(ctx, query).Scan(&raw)
	if err != nil {
		return false
	}
	var excluded []string
	_ = json.Unmarshal([]byte(raw), &excluded)
	if len(excluded) == 0 {
		return false
	}
	if library == "" {
		// Playback events may omit the library known from the synchronisation.
		forms := jellyfinIDForms(normalizeID(mediaKey))
		_ = h.queryRow(ctx, `SELECT COALESCE("libraryName",'') FROM "Media" WHERE "serverId"=? AND "jellyfinMediaId" IN (?,?) LIMIT 1`, serverID, forms[0], forms[1]).Scan(&library)
	}
	normalizedLibrary := normalizeLibraryIdentity(library)
	normalizedCollection := normalizeLibraryKey(collection)
	inferred := normalizeLibraryKey(inferLibrary(typ))
	for _, item := range excluded {
		if strings.HasPrefix(item, "srvlib|") {
			parts := strings.SplitN(strings.TrimPrefix(item, "srvlib|"), "|", 2)
			if len(parts) == 2 && strings.TrimSpace(parts[0]) != "" && len(parts[1]) > 0 {
				if scopedName, decodeErr := url.QueryUnescape(parts[1]); decodeErr == nil && strings.EqualFold(strings.TrimSpace(parts[0]), serverID) && normalizedLibrary != "" && normalizeLibraryIdentity(scopedName) == normalizedLibrary {
					return true
				}
			}
			continue
		}
		key := normalizeLibraryKey(item)
		if normalizedLibrary != "" && normalizedLibrary == normalizeLibraryIdentity(item) {
			return true
		}
		if key != "" && (key == normalizedCollection || key == inferred || key == normalizeLibraryKey(typ)) {
			return true
		}
	}
	return false
}

func inferLibrary(typ string) string {
	switch normalizeLibraryKey(typ) {
	case "movie", "film", "films", "movies":
		return "movies"
	case "episode", "season", "series", "tv", "tvshows", "tvshow":
		return "tvshows"
	case "audio", "track", "musicalbum", "music":
		return "music"
	case "book", "audiobook", "comic", "comicbook":
		return "books"
	case "photo", "photos":
		return "photos"
	case "video", "homevideo", "homevideos":
		return "homevideos"
	default:
		return normalizeLibraryKey(typ)
	}
}

func normalizeLibraryIdentity(value string) string {
	return strings.Join(strings.Fields(strings.ToLower(strings.TrimSpace(value))), " ")
}

func normalizeResolution(value string) string {
	trimmed := strings.TrimSpace(value)
	lower := strings.ToLower(trimmed)
	if trimmed == "" || lower == "directplay" || lower == "transcode" || lower == "remux" || lower == "unknown" {
		return "Unknown"
	}
	switch {
	case resolution4K.MatchString(lower):
		return "4K"
	case resolution1080.MatchString(lower):
		return "1080p"
	case resolution1440.MatchString(lower):
		return "1440p"
	case resolution720.MatchString(lower):
		return "720p"
	case resolutionSD.MatchString(lower):
		return "SD"
	default:
		return trimmed
	}
}

func normalizeLibraryKey(value string) string {
	cleaned := strings.ToLower(strings.Map(func(r rune) rune {
		if r >= 'a' && r <= 'z' || r >= '0' && r <= '9' {
			return r
		}
		return -1
	}, value))
	aliases := map[string]string{
		"movie": "movies", "film": "movies", "films": "movies", "filmsuhd": "filmsuhd", "moviesuhd": "filmsuhd", "film4k": "filmsuhd", "movie4k": "filmsuhd",
		"tv": "tvshows", "tvshow": "tvshows", "tvshows": "tvshows", "series": "tvshows", "show": "tvshows", "shows": "tvshows", "seriestv": "tvshows", "seriesuhd": "seriesuhd", "tvshowsuhd": "seriesuhd", "series4k": "seriesuhd", "tv4k": "seriesuhd",
		"music": "music", "musics": "music", "musique": "music", "musiques": "music", "album": "music", "albums": "music",
		"book": "books", "books": "books", "audiobook": "books", "audiobooks": "books", "comic": "books", "comics": "books", "comicbook": "books", "comicbooks": "books",
		"photo": "photos", "photos": "photos", "homevideo": "homevideos", "homevideos": "homevideos", "livetv": "livetv",
	}
	if alias, ok := aliases[cleaned]; ok {
		return alias
	}
	return cleaned
}

var resolution4K = regexp.MustCompile(`(?i)(4k|2160|3840|ultra[-\s]?hd|uhd)`)

var resolution1080 = regexp.MustCompile(`(?i)(1080p|1080|full[-\s]?hd|fhd)`)

var resolution1440 = regexp.MustCompile(`(?i)(1440p|2560x1440|qhd|2k)`)

var resolution720 = regexp.MustCompile(`(?i)(720p|720|\bhd\b)`)

var resolutionSD = regexp.MustCompile(`(?i)(480p|480|\bsd\b)`)

func peopleNames(p map[string]any, keys ...string) []string {
	people := arrayValue(p, keys[:len(keys)-1]...)
	role := keys[len(keys)-1]
	out := []string{}
	for _, raw := range people {
		person, ok := raw.(map[string]any)
		if !ok {
			continue
		}
		typ := firstString(person, "type", "Type")
		if strings.EqualFold(typ, role) {
			if name := firstString(person, "name", "Name"); name != "" {
				out = append(out, name)
			}
		}
	}
	return out
}

func mediaResolution(p map[string]any) string {
	value := normalizeResolution(firstString(p, "resolution", "Resolution"))
	if value == "Unknown" {
		return ""
	}
	return value
}
