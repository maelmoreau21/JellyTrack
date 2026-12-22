// Package api contains the authenticated application endpoints.
package api

import (
	"database/sql"
	"net/http"
	"sync"
)

type Handler struct {
	db               *sql.DB
	driver           string
	pluginHandler    http.Handler
	libraryRepairMu  sync.Mutex
	libraryCacheMu   sync.Mutex
	libraryCache     map[string]libraryAccessEntry
	dashboardCacheMu sync.Mutex
	dashboardCache   map[string]dashboardCacheEntry
}

func New(db *sql.DB, driver string, pluginHandler ...http.Handler) *Handler {
	var ph http.Handler
	if len(pluginHandler) > 0 {
		ph = pluginHandler[0]
	}
	return &Handler{db: db, driver: driver, pluginHandler: ph}
}

func (h *Handler) Register(mux *http.ServeMux, protect, adminProtect func(http.Handler) http.Handler) {
	mux.Handle("GET /api/dashboard/live", adminProtect(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { h.dashboardLive(w, r, adminProtect) })))
	// Standard user session protected routes
	userRoutes := map[string]http.HandlerFunc{
		"GET /api/me/wrapped":               h.personalWrapped,
		"GET /api/me/server":                h.ownServer,
		"POST /api/me/server/sync":          h.ownServer,
		"GET /api/navigation":               h.navigation,
		"GET /api/users/{id}":               h.userDetail,
		"GET /api/users/{id}/active-stream": h.userActiveStream,
		"GET /api/wrapped/{id}":             h.userWrapped,
		"GET /api/media":                    h.mediaList,
		"GET /api/media/popular":            h.recoveredMediaPopular,
		"GET /api/media/server-options":     h.recoveredMediaServerOptions,
		"GET /api/media/artist/{name}":      h.recoveredMediaArtist,
		"GET /api/media/collections":        h.mediaCollections,
		"GET /api/media/{id}":               h.mediaDetail,
		"GET /api/media-metadata/{id}":      h.recoveredMediaMetadata,
		"GET /api/history":                  h.history,
		"GET /api/search":                   h.search,
		"GET /api/jellyfin/sessions":        h.sessions,
		"GET /api/jellyfin/image":           h.jellyfinImageProxy,
		"GET /api/jellyfin/user-image":      h.jellyfinUserImageProxy,
	}
	for path, fn := range userRoutes {
		mux.Handle(path, protect(fn))
	}

	// Admin protected routes
	adminRoutes := map[string]http.HandlerFunc{
		"GET /api/newsletter":                            h.newsletterData,
		"GET /api/dashboard":                             h.dashboard,
		"GET /api/media/analysis":                        h.recoveredMediaAnalysis,
		"GET /api/admin/cleanup":                         h.adminCleanup,
		"GET /api/users":                                 h.users,
		"GET /api/hardware":                              h.hardware,
		"GET /api/admin/health":                          h.adminHealth,
		"GET /api/admin/security/overview":               h.securityOverview,
		"GET /api/admin/security/audit":                  h.securityAudit,
		"GET /api/admin/security/smart-settings":         h.getSmartSettings,
		"PATCH /api/admin/security/smart-settings":       h.updateSmartSettings,
		"GET /api/admin/users/duplicates":                h.adminUserDuplicates,
		"POST /api/admin/users/duplicates":               h.adminUserDuplicates,
		"POST /api/admin/users/merge":                    h.adminUserMerge,
		"POST /api/admin/users/sync-deleted":             h.adminUserSyncDeleted,
		"DELETE /api/admin/users/{id}":                   h.adminDeleteUser,
		"POST /api/admin/cleanup/delete-stale-movies":    h.recoveredDeleteStaleMovies,
		"GET /api/predictions":                           h.predictions,
		"GET /api/metadata-audit":                        h.metadataAudit,
		"GET /api/settings/sso":                          h.getSSO,
		"PUT /api/settings/sso":                          h.updateSSO,
		"GET /api/admin/auth/session-policy":             h.getSessionPolicy,
		"PATCH /api/admin/auth/session-policy":           h.updateSessionPolicy,
		"POST /api/admin/auth/session-policy":            h.updateSessionPolicy,
		"GET /api/plugin/api-key":                        h.getPluginApiKey,
		"POST /api/plugin/api-key":                       h.rotatePluginApiKey,
		"DELETE /api/plugin/api-key":                     h.revokePluginApiKey,
		"POST /api/newsletter/discord-post":              h.discordPost,
		"GET /api/logs/system":                           h.getSystemLogs,
		"DELETE /api/logs/system":                        h.clearSystemLogs,
		"GET /api/logs/system/download":                  h.downloadSystemLogs,
		"GET /api/logs/export":                           h.exportLogsCSV,
		"POST /api/media/{id}/poster-rotator/rotate":     h.posterRotatorRotate,
		"GET /api/admin/plugin/health":                   h.adminPluginHealth,
		"POST /api/admin/plugin/health":                  h.adminPluginHealth,
		"POST /api/sync":                                 h.sync,
		"GET /api/stats/deep":                            h.deepStats,
		"GET /api/stats/granular":                        h.granularStats,
		"GET /api/stats/analysis":                        h.analysisStats,
		"GET /api/stats/network":                         h.networkStats,
		"GET /api/geo-stats":                             h.geoStats,
		"GET /api/heatmap-detail":                        h.heatmapDetail,
		"GET /api/streams":                               h.streams,
		"GET /api/streams/telemetry":                     h.streamsTelemetry,
		"POST /api/jellyfin/kill-stream":                 h.killStream,
		"POST /api/jellyfin/send-message":                h.sendMessage,
		"GET /api/settings":                              h.getSettings,
		"POST /api/settings":                             h.updateSettings,
		"GET /api/settings/jellyfin-servers":             h.recoveredServers,
		"POST /api/settings/jellyfin-servers":            h.saveServer,
		"PATCH /api/settings/jellyfin-servers":           h.updateServer,
		"DELETE /api/settings/jellyfin-servers":          h.deleteServer,
		"DELETE /api/settings/jellyfin-servers/{id}":     h.deleteServer,
		"POST /api/settings/jellyfin-servers/plugin-key": h.recoveredServerPluginKey,
		"GET /api/backup/export":                         h.backupExport,
		"POST /api/backup/export/full":                   h.backupExportFull,
		"POST /api/backup/import":                        h.backupImport,
		"GET /api/backup/auto":                           h.backupAutoList,
		"POST /api/backup/auto/trigger":                  h.backupAutoTrigger,
		"GET /api/backup/auto/download":                  h.backupAutoDownload,
		"POST /api/backup/auto/restore":                  h.backupAutoRestore,
		"POST /api/backup/auto/delete":                   h.backupAutoDelete,
		"GET /api/admin/server-compare":                  h.recoveredServerCompare,
		"POST /api/admin/consolidate-history":            h.adminConsolidateHistory,
		"POST /api/admin/integrity-cleanup":              h.adminIntegrityCleanup,
		"POST /api/admin/repair-library-names":           h.repairLibraryNames,
		"POST /api/admin/cleanup-unassigned-history":     h.cleanupUnassignedHistory,
		"GET /api/admin/library-repair-backup/{name}":    h.downloadLibraryRepairBackup,
	}
	for path, fn := range adminRoutes {
		mux.Handle(path, adminProtect(fn))
	}

	// Webhook endpoint (protected by allowed hosts check, no cookie session)
	mux.HandleFunc("POST /api/webhook/jellyfin", h.jellyfinWebhook)
	mux.HandleFunc("GET /api/webhook/jellyfin", func(w http.ResponseWriter, r *http.Request) {
		if h.pluginHandler != nil {
			h.pluginHandler.ServeHTTP(w, r)
			return
		}
		w.Header().Set("Content-Type", "application/json; charset=utf-8")
		_, _ = w.Write([]byte(`{"status":"ready"}`))
	})
	mux.HandleFunc("OPTIONS /api/webhook/jellyfin", func(w http.ResponseWriter, r *http.Request) {
		if h.pluginHandler != nil {
			h.pluginHandler.ServeHTTP(w, r)
			return
		}
		w.Header().Set("Access-Control-Allow-Origin", "*")
		w.Header().Set("Access-Control-Allow-Methods", "POST, GET, OPTIONS")
		w.Header().Set("Access-Control-Allow-Headers", "Content-Type, X-Api-Key, Authorization")
		w.WriteHeader(http.StatusNoContent)
	})
}

// ---------------------- Dashboard & Analytics ----------------------
