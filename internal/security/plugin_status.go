package security

import (
	"context"
	"database/sql"
	"encoding/json"
	"os"
	"strconv"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/database"
)

// defaultHeartbeatInterval is the plugin's default (PluginConfiguration.cs).
const defaultHeartbeatInterval = 600

// PluginTimeout is how long the plugin may stay silent before it is shown
// offline: two missed heartbeats and a margin, at the interval the plugin
// reports. PLUGIN_HEARTBEAT_TIMEOUT_SEC replaces it.
func PluginTimeout(ctx context.Context, db *sql.DB, driver string) time.Duration {
	if seconds, err := strconv.Atoi(strings.TrimSpace(os.Getenv("PLUGIN_HEARTBEAT_TIMEOUT_SEC"))); err == nil && seconds > 0 {
		return time.Duration(seconds) * time.Second
	}
	interval := reportedHeartbeatInterval(ctx, db, driver)
	return time.Duration(interval) * time.Second * 5 / 2
}

// reportedHeartbeatInterval reads a few heartbeats because connection tests made
// from JellyTrack, and plugins before 2.2.3, do not report an interval.
func reportedHeartbeatInterval(ctx context.Context, db *sql.DB, driver string) int {
	rows, err := db.QueryContext(ctx, database.Bind(`SELECT COALESCE("details",'{}') FROM "SystemHealthEvent" WHERE "kind"=? ORDER BY "createdAt" DESC LIMIT 5`, driver), "monitor_ping")
	if err != nil {
		return defaultHeartbeatInterval
	}
	defer rows.Close()
	for rows.Next() {
		var raw string
		var details struct {
			Interval int `json:"heartbeatIntervalSeconds"`
		}
		if rows.Scan(&raw) != nil || json.Unmarshal([]byte(raw), &details) != nil {
			continue
		}
		if details.Interval > 0 && details.Interval <= 86400 {
			return details.Interval
		}
	}
	return defaultHeartbeatInterval
}

// PluginOnline reports whether the last plugin signal is recent enough.
func PluginOnline(lastSeen string, timeout time.Duration) bool {
	seen, err := database.ParseTime(lastSeen)
	if err != nil {
		return false
	}
	gap := time.Since(seen)
	return gap >= 0 && gap <= timeout
}
