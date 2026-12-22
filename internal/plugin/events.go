// Package plugin receives and stores Jellyfin plugin events.
package plugin

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"os"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/pqtls"
	"github.com/maelmoreau21/jellytrack/internal/requestip"
)

const (
	maxEventBytes          = 1 << 20
	currentSchemaVersion   = 3
	minSchemaVersion       = 3
	keyHashLength          = 64
	keyPepperContext       = "JellyTrack scoped plugin key v1"
	maxCollectionBatchSize = 10000
)

var downloadAliases = map[string]struct{}{"ItemDownloaded": {}, "DownloadCompleted": {}}

var allowedEvents = map[string]struct{}{
	"Heartbeat": {}, "MediaDownloaded": {}, "PlaybackStart": {}, "PlaybackProgress": {},
	"PlaybackStop": {}, "PlaybackStateChanged": {}, "SessionEnded": {}, "LibraryChanged": {},
}

type Handler struct {
	db                 *sql.DB
	driver             string
	logger             *slog.Logger
	rate               *limiter
	pepper             string
	peppers            []string
	maxBytes           int64
	monitorMu          sync.Mutex
	sessionMu          sync.Mutex
	lastMonitorWrite   time.Time
	notificationClient *http.Client
	notifications      sync.WaitGroup
	notificationSlots  chan struct{}
	keyMu              sync.Mutex
	verifiedKeys       map[[32]byte]verifiedPluginKey
	identityMu         sync.Mutex
	verifiedIdentities map[legacyIdentityKey]time.Time
	auditMu            sync.Mutex
	audited            map[string]time.Time
}

func NewHandler(db *sql.DB, driver string, logger *slog.Logger) *Handler {
	maxBytes := int64(maxEventBytes)
	if raw := strings.TrimSpace(os.Getenv("PLUGIN_EVENT_MAX_BYTES")); raw != "" {
		if n, err := strconv.ParseInt(raw, 10, 64); err == nil && n >= 1024 && n <= 16<<20 {
			maxBytes = n
		}
	}
	pepper := firstEnv("PLUGIN_KEY_PEPPER", "JELLYTRACK_SECRET", "AUTH_SECRET")
	legacy := strings.Split(os.Getenv("PLUGIN_KEY_PREVIOUS_PEPPERS"), ",")
	return &Handler{
		db: db, driver: driver, logger: logger, rate: newLimiter(), pepper: pepper,
		peppers: append([]string{pepper}, legacy...), maxBytes: maxBytes,
		notificationClient: newNotificationClient(), notificationSlots: make(chan struct{}, maxPendingNotifications),
	}
}

func (h *Handler) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	setCORS(w)
	if r.Method == http.MethodOptions {
		w.WriteHeader(http.StatusNoContent)
		return
	}
	if r.Method == http.MethodGet {
		writeJSON(w, http.StatusOK, map[string]any{"ok": true, "endpoint": "/api/plugin/events", "method": "POST", "message": "Endpoint reachable. Send plugin events with POST and API key headers."})
		return
	}
	if r.Method != http.MethodPost {
		w.Header().Set("Allow", "GET, POST, OPTIONS")
		writeJSON(w, http.StatusMethodNotAllowed, map[string]string{"error": "Method not allowed."})
		return
	}
	ip := clientIP(r)
	limitKey := requestip.RateLimitKey(ip)
	contentType := strings.ToLower(strings.TrimSpace(strings.Split(r.Header.Get("Content-Type"), ";")[0]))
	if contentType != "application/json" {
		h.audit(r, "plugin.events.invalid_content_type", ip, nil)
		writeJSON(w, http.StatusUnsupportedMediaType, map[string]string{"error": "Unsupported content type. Expected application/json."})
		return
	}
	if r.ContentLength > h.maxBytes {
		h.audit(r, "plugin.events.payload_too_large", ip, nil)
		writeJSON(w, http.StatusRequestEntityTooLarge, map[string]string{"error": "Payload too large."})
		return
	}
	if retry, ok := h.rate.consume("preauth:" + limitKey); !ok {
		h.audit(r, "plugin.events.rate_limited", ip, nil)
		w.Header().Set("Retry-After", strconv.Itoa(retry))
		writeJSON(w, http.StatusTooManyRequests, map[string]any{"error": "Too many plugin events. Please retry later.", "retryAfterSeconds": retry})
		return
	}
	key := extractKey(r)
	current, previous, previousExpiry, err := h.readKeySnapshot(r.Context())
	if err != nil {
		h.logger.Error("read plugin authentication settings", "error", err)
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "Internal Server Error"})
		return
	}
	usedPrevious, scopedServer, authorized := h.verifyKey(key, current, previous, previousExpiry)
	if authorized && !usedPrevious && h.keyExpired(r.Context()) {
		h.audit(r, "plugin.key.expired", ip, nil)
		writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "Unauthorized — the plugin API key has expired. Rotate it in JellyTrack."})
		return
	}
	if !authorized {
		h.audit(r, "plugin.events.unauthorized", ip, map[string]any{"keyPresent": key != ""})
		writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "Unauthorized — invalid or missing API key."})
		return
	}
	keyDigest := sha256.Sum256([]byte(key))
	if retry, ok := h.rate.consume(limitKey + ":" + base64.RawURLEncoding.EncodeToString(keyDigest[:12])); !ok {
		h.audit(r, "plugin.events.rate_limited", ip, nil)
		w.Header().Set("Retry-After", strconv.Itoa(retry))
		writeJSON(w, http.StatusTooManyRequests, map[string]any{"error": "Too many plugin events. Please retry later.", "retryAfterSeconds": retry})
		return
	}
	reader := http.MaxBytesReader(w, r.Body, h.maxBytes)
	defer reader.Close()
	decoder := json.NewDecoder(reader)
	decoder.UseNumber()
	var payload map[string]any
	if err := decoder.Decode(&payload); err != nil || payload == nil {
		var maxErr *http.MaxBytesError
		if errors.As(err, &maxErr) {
			h.audit(r, "plugin.events.payload_too_large", ip, nil)
			writeJSON(w, http.StatusRequestEntityTooLarge, map[string]string{"error": "Payload too large."})
		} else {
			h.audit(r, "plugin.events.invalid_payload", ip, map[string]any{"reason": "invalid JSON"})
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "Invalid JSON payload."})
		}
		return
	}
	var extra any
	if err := decoder.Decode(&extra); !errors.Is(err, io.EOF) {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "Invalid JSON payload."})
		return
	}
	if err := validatePayload(payload); err != nil {
		h.audit(r, "plugin.events.invalid_payload", ip, map[string]any{"reason": err.Error()})
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": err.Error()})
		return
	}
	event := stringValue(payload, "event", "Event")
	if event == "" {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "Missing 'event' field."})
		return
	}
	if _, ok := downloadAliases[event]; ok {
		event = "MediaDownloaded"
	}
	if _, ok := allowedEvents[event]; !ok {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "Unknown event: " + event})
		return
	}
	version, present, valid := schemaVersion(payload)
	if !present || !valid {
		writeJSON(w, http.StatusBadRequest, map[string]any{"error": "Invalid or missing eventSchemaVersion. Expected a positive integer.", "minSupported": minSchemaVersion, "maxSupported": currentSchemaVersion})
		return
	}
	if version < minSchemaVersion || version > currentSchemaVersion {
		writeJSON(w, http.StatusBadRequest, map[string]any{"error": "Unsupported eventSchemaVersion.", "schemaVersion": version, "minSupported": minSchemaVersion, "maxSupported": currentSchemaVersion})
		return
	}
	node := objectValue(payload, "server", "Server")
	explicitServer := firstString(node, "serverId", "ServerId", "jellyfinServerId", "JellyfinServerId")
	if explicitServer == "" {
		explicitServer = firstString(payload, "serverId", "ServerId", "jellyfinServerId", "JellyfinServerId", "serverUniqueId", "ServerUniqueId")
	}
	var configuredCount int
	if err := h.queryRow(r.Context(), `SELECT COUNT(*) FROM "Server"`).Scan(&configuredCount); err != nil {
		h.fail(w, "read servers", err)
		return
	}
	if configuredCount >= 2 && explicitServer == "" {
		writeJSON(w, 400, map[string]string{"error": "An explicit serverId is required with multiple servers."})
		return
	}
	server := serverIdentity(payload)
	if scopedServer != "" && normalizeID(scopedServer) != normalizeID(server.id) {
		configured, ok := h.verifiedLegacyServer(r.Context(), scopedServer, server.id)
		if !ok {
			writeJSON(w, http.StatusForbidden, map[string]any{"error": "Forbidden — scoped plugin key does not match payload server.", "tokenServerId": scopedServer, "payloadServerId": server.id})
			return
		}
		// Keep the existing row and its histories. Only the configured URL can
		// establish this alias; a URL supplied by the plugin is never trusted.
		server = configured
	}
	if scopedServer != "" {
		// The signature covers the original token spelling. Compare UUID identities
		// canonically, then reuse the configured spelling to preserve foreign keys.
		server.id = scopedServer
		if compactJellyfinUUID.MatchString(scopedServer) || dashedJellyfinUUID.MatchString(scopedServer) {
			rows, err := h.db.QueryContext(r.Context(), `SELECT "jellyfinServerId" FROM "Server"`)
			if err != nil {
				h.fail(w, "read server identities", err)
				return
			}
			var matches []string
			for rows.Next() {
				var id string
				if err := rows.Scan(&id); err != nil {
					rows.Close()
					h.fail(w, "read server identity", err)
					return
				}
				if normalizeID(id) == normalizeID(scopedServer) {
					matches = append(matches, id)
				}
			}
			err = rows.Err()
			rows.Close()
			if err != nil {
				h.fail(w, "read server identities", err)
				return
			}
			if len(matches) > 1 {
				writeJSON(w, http.StatusConflict, map[string]string{"error": "Ambiguous Jellyfin server identity: multiple configured servers have the same UUID."})
				return
			}
			if len(matches) == 1 {
				server.id = matches[0]
			}
		}
	}
	var storedName, storedURL string
	if err := h.queryRow(r.Context(), `SELECT "name","url" FROM "Server" WHERE "jellyfinServerId"=?`, server.id).Scan(&storedName, &storedURL); err == nil {
		if firstString(node, "serverUrl", "ServerUrl", "url", "Url") == "" && firstString(payload, "serverUrl", "ServerUrl", "url", "Url") == "" {
			server.url = storedURL
		}
		if firstString(node, "serverName", "ServerName", "name", "Name") == "" && firstString(payload, "serverName", "ServerName", "pluginServerName", "PluginServerName") == "" {
			server.name = storedName
		}
	} else if !errors.Is(err, sql.ErrNoRows) {
		h.fail(w, "read server", err)
		return
	}
	serverID, err := h.upsertServer(r.Context(), server)
	if err != nil {
		h.fail(w, "upsert server", err)
		return
	}
	if err := database.RecordServerConnection(r.Context(), h.db, h.driver, serverID, true, nil); err != nil {
		h.fail(w, "record server connection", err)
		return
	}
	if event != "Heartbeat" && event != "PlaybackProgress" {
		_, _ = h.exec(r.Context(), `INSERT INTO "GlobalSettings" ("id","pluginLastSeen") VALUES ('global',?) ON CONFLICT("id") DO UPDATE SET "pluginLastSeen"=excluded."pluginLastSeen"`, time.Now().UTC().Format(time.RFC3339Nano))
	}
	ctx := context.WithValue(r.Context(), transportKey{}, requestTransport(r))
	status, result, err := h.handleEvent(ctx, event, payload, serverID, server.id, version)
	if err != nil {
		h.fail(w, "handle plugin event", err)
		return
	}
	if usedPrevious {
		h.logger.Warn("plugin event used previous key", "server_id", server.id)
		h.audit(r, "plugin.key.previous_key_used", ip, map[string]any{"serverId": server.id})
	}
	writeJSON(w, status, result)
}

func (h *Handler) handleEvent(ctx context.Context, event string, p map[string]any, serverID, jellyfinServerID string, schemaVersion int) (int, any, error) {
	switch event {
	case "MediaDownloaded":
		return h.mediaDownloaded(ctx, p, serverID)
	case "Heartbeat":
		return h.heartbeat(ctx, p, serverID, schemaVersion)
	case "PlaybackStart":
		return h.playbackStart(ctx, p, serverID)
	case "PlaybackProgress":
		return h.playbackProgress(ctx, p, serverID)
	case "PlaybackStop", "SessionEnded":
		return h.playbackEnd(ctx, p, event, serverID)
	case "PlaybackStateChanged":
		return h.stateChanged(ctx, p, serverID)
	case "LibraryChanged":
		return h.libraryChanged(ctx, p, serverID)
	default:
		return http.StatusBadRequest, map[string]string{"error": "Unknown event: " + event}, nil
	}
}

func (h *Handler) heartbeat(ctx context.Context, p map[string]any, serverID string, schema int) (int, any, error) {
	users := arrayValue(p, "users", "Users")
	synced := 0
	for _, raw := range users {
		user, ok := raw.(map[string]any)
		if !ok {
			continue
		}
		id := firstString(user, "jellyfinUserId", "JellyfinUserId", "id", "Id")
		name := firstString(user, "username", "Username", "name", "Name")
		if id == "" || name == "" {
			continue
		}
		if _, err := h.upsertUser(ctx, serverID, id, name, false); err != nil {
			return 500, nil, err
		}
		synced++
	}
	metrics := objectValue(p, "pluginMetrics", "PluginMetrics")
	if err := h.markMonitorPoll(ctx, len(users)); err != nil {
		return 500, nil, err
	}
	details := map[string]any{"sessions": len(users), "version": firstString(p, "pluginVersion", "PluginVersion"), "jellyfinVersion": firstString(p, "jellyfinVersion", "JellyfinVersion"), "eventSchemaVersion": schema, "heartbeatIntervalSeconds": nonNegativeInteger(p, "heartbeatIntervalSeconds", "HeartbeatIntervalSeconds"), "queueDepth": nonNegativeInteger(metrics, "queueDepth", "QueueDepth"), "retries": nonNegativeInteger(metrics, "retries", "Retries", "retryCount", "RetryCount"), "lastHttpCode": nonNegativeInteger(metrics, "lastHttpCode", "LastHttpCode", "lastHttpStatusCode", "LastHttpStatusCode"), "coalescedProgressEvents": nonNegativeInteger(metrics, "coalescedProgressEvents", "CoalescedProgressEvents")}
	if transport, ok := ctx.Value(transportKey{}).(pqtls.Transport); ok {
		details["transport"] = transport
	}
	_, err := h.exec(ctx, `INSERT INTO "GlobalSettings" ("id","pluginLastSeen","pluginVersion","pluginServerName") VALUES ('global',?,?,?) ON CONFLICT("id") DO UPDATE SET "pluginLastSeen"=excluded."pluginLastSeen","pluginVersion"=excluded."pluginVersion","pluginServerName"=excluded."pluginServerName"`, time.Now().UTC().Format(time.RFC3339Nano), nullableString(firstString(p, "pluginVersion", "PluginVersion")), firstString(p, "serverName", "ServerName"))
	if err == nil {
		_, err = h.exec(ctx, `INSERT INTO "SystemHealthState" ("id") VALUES ('global') ON CONFLICT("id") DO NOTHING`)
	}
	if err == nil {
		id, e := newID()
		if e != nil {
			return 500, nil, e
		}
		_, err = h.exec(ctx, `INSERT INTO "SystemHealthEvent" ("id","source","kind","message","details","createdAt") VALUES (?,'monitor','monitor_ping',?,?,?)`, id, fmt.Sprintf("Monitor heartbeat received (%d sessions)", len(users)), jsonText(details), time.Now().UTC().Format(time.RFC3339Nano))
	}
	if err != nil {
		return 500, nil, err
	}
	return http.StatusOK, map[string]any{"success": true, "message": fmt.Sprintf("Heartbeat OK, %d users synced.", synced)}, nil
}

func (h *Handler) markMonitorPoll(ctx context.Context, sessionCount int) error {
	h.monitorMu.Lock()
	defer h.monitorMu.Unlock()
	now := time.Now().UTC()
	if now.Sub(h.lastMonitorWrite) < 10*time.Second {
		return nil
	}
	if _, err := h.exec(ctx, `INSERT INTO "SystemHealthState" ("id") VALUES ('global') ON CONFLICT("id") DO NOTHING`); err != nil {
		return err
	}
	var raw []byte
	if err := h.queryRow(ctx, `SELECT "monitor" FROM "SystemHealthState" WHERE "id"='global'`).Scan(&raw); err != nil {
		return err
	}
	state := map[string]any{}
	_ = json.Unmarshal(raw, &state)
	state["active"] = true
	state["sessionCount"] = sessionCount
	state["consecutiveErrors"] = 0
	state["lastPollAt"] = now.Format(time.RFC3339Nano)
	state["status"] = "ok"
	state["lastSuccessAt"] = now.Format(time.RFC3339Nano)
	state["lastError"] = nil
	state["lastErrorAt"] = nil
	if _, err := h.exec(ctx, `UPDATE "SystemHealthState" SET "monitor"=?,"updatedAt"=? WHERE "id"='global'`, jsonText(state), now.Format(time.RFC3339Nano)); err != nil {
		return err
	}
	if _, err := h.exec(ctx, `INSERT INTO "GlobalSettings"("id","pluginLastSeen") VALUES('global',?) ON CONFLICT("id") DO UPDATE SET "pluginLastSeen"=excluded."pluginLastSeen"`, now.Format(time.RFC3339Nano)); err != nil {
		return err
	}
	h.lastMonitorWrite = now
	return nil
}

func (h *Handler) queryRow(ctx context.Context, q string, args ...any) *sql.Row {
	return h.db.QueryRowContext(ctx, database.Bind(q, h.driver), args...)
}

func (h *Handler) exec(ctx context.Context, q string, args ...any) (sql.Result, error) {
	return h.db.ExecContext(ctx, database.Bind(q, h.driver), args...)
}

func (h *Handler) execTx(ctx context.Context, tx *sql.Tx, q string, args ...any) (sql.Result, error) {
	return tx.ExecContext(ctx, database.Bind(q, h.driver), args...)
}

func (h *Handler) fail(w http.ResponseWriter, operation string, err error) {
	h.logger.Error(operation, "error", err)
	writeJSON(w, 500, map[string]string{"error": "Internal Server Error"})
}

func setCORS(w http.ResponseWriter) {
	w.Header().Set("Access-Control-Allow-Origin", "*")
	w.Header().Set("Access-Control-Allow-Methods", "POST, OPTIONS")
	w.Header().Set("Access-Control-Allow-Headers", "Content-Type, Authorization, X-Api-Key")
}

func writeJSON(w http.ResponseWriter, status int, value any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(value)
}

func newID() (string, error) {
	var b [16]byte
	if _, err := rand.Read(b[:]); err != nil {
		return "", err
	}
	b[6] = (b[6] & 0x0f) | 0x40
	b[8] = (b[8] & 0x3f) | 0x80
	return fmt.Sprintf("%08x-%04x-%04x-%04x-%012x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:16]), nil
}

func firstEnv(keys ...string) string {
	for _, key := range keys {
		if value := strings.TrimSpace(os.Getenv(key)); value != "" {
			return value
		}
	}
	return ""
}

func max(a, b int) int {
	if a > b {
		return a
	}
	return b
}

type transportKey struct{}

// requestTransport records how the plugin reached JellyTrack so the admin view
// can flag deliveries that are not protected by post-quantum key exchange.
func requestTransport(r *http.Request) pqtls.Transport {
	forwarded := false
	if requestip.TrustedPeer(r.RemoteAddr) {
		proto := strings.TrimSpace(strings.Split(r.Header.Get("X-Forwarded-Proto"), ",")[0])
		forwarded = strings.EqualFold(proto, "https")
	}
	return pqtls.TransportOf(r.TLS, forwarded)
}
