package api

import (
	"database/sql"
	"encoding/json"
	"net/http"

	"github.com/maelmoreau21/jellytrack/internal/database"
	"github.com/maelmoreau21/jellytrack/internal/settings"
)

func (h *Handler) getSettings(w http.ResponseWriter, r *http.Request) {
	var discordUrl, discordCond, defLocale, timeFmt, exclLibs sql.NullString
	var resThresholds, plugTelemetry sql.NullString
	var maxTranscodes, syncH, syncM, bH, bM, wrapSM, wrapSD, wrapEM, wrapED int
	var alertsEnabled, wrapVis, wrapPer, rememberThirty bool
	err := h.db.QueryRowContext(r.Context(), `SELECT "discordWebhookUrl","discordAlertCondition","discordAlertsEnabled","maxConcurrentTranscodes",`+database.ListText(h.driver, `"excludedLibraries"`)+`,"syncCronHour","syncCronMinute","backupCronHour","backupCronMinute","defaultLocale","timeFormat","wrappedVisible","wrappedPeriodEnabled","wrappedStartMonth","wrappedStartDay","wrappedEndMonth","wrappedEndDay","authRememberThirtyDaysEnabled","resolutionThresholds","pluginTelemetrySettings" FROM "GlobalSettings" WHERE "id"='global'`).Scan(
		&discordUrl, &discordCond, &alertsEnabled, &maxTranscodes, &exclLibs, &syncH, &syncM, &bH, &bM, &defLocale, &timeFmt, &wrapVis, &wrapPer, &wrapSM, &wrapSD, &wrapEM, &wrapED, &rememberThirty, &resThresholds, &plugTelemetry)
	if err == sql.ErrNoRows {
		if _, err = h.db.ExecContext(r.Context(), `INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT DO NOTHING`); err != nil {
			jsonError(w, 500, "Impossible d'initialiser les réglages.")
			return
		}
		h.getSettings(w, r)
		return
	}
	if err != nil {
		jsonError(w, 500, "Impossible de lire les réglages.")
		return
	}

	availLibs := []string{}
	type libScope struct {
		ServerID    string `json:"serverId"`
		LibraryName string `json:"libraryName"`
	}
	availScopes := []libScope{}

	libRows, lErr := h.db.QueryContext(r.Context(), `SELECT DISTINCT "libraryName" FROM "Media" WHERE "libraryName" IS NOT NULL AND "libraryName" != '' ORDER BY "libraryName" ASC`)
	if lErr == nil {
		defer libRows.Close()
		for libRows.Next() {
			var ln string
			if libRows.Scan(&ln) == nil {
				availLibs = append(availLibs, ln)
			}
		}
	}

	scopeRows, sErr := h.db.QueryContext(r.Context(), `SELECT DISTINCT "serverId", "libraryName" FROM "Media" WHERE "libraryName" IS NOT NULL AND "libraryName" != '' ORDER BY "libraryName" ASC`)
	if sErr == nil {
		defer scopeRows.Close()
		for scopeRows.Next() {
			var sid, ln string
			if scopeRows.Scan(&sid, &ln) == nil {
				availScopes = append(availScopes, libScope{ServerID: sid, LibraryName: ln})
			}
		}
	}

	schedulerIntervals := map[string]any{
		"recentSyncEveryHours":     6,
		"fullSyncEveryHours":       48,
		"backupEveryHours":         24,
		"integrityCheckEveryHours": 6,
		"logRetentionDays":         30,
	}
	var resObj map[string]any
	if resThresholds.Valid && resThresholds.String != "" {
		if json.Unmarshal([]byte(resThresholds.String), &resObj) == nil {
			if si, ok := resObj["schedulerIntervals"].(map[string]any); ok {
				for k, v := range si {
					schedulerIntervals[k] = v
				}
			}
		}
	}

	var plugObj map[string]any
	if plugTelemetry.Valid && plugTelemetry.String != "" {
		_ = json.Unmarshal([]byte(plugTelemetry.String), &plugObj)
	}

	jsonResponse(w, 200, map[string]any{
		"discordWebhookUrl":             discordUrl.String,
		"discordAlertCondition":         discordCond.String,
		"discordAlertsEnabled":          alertsEnabled,
		"maxConcurrentTranscodes":       maxTranscodes,
		"excludedLibraries":             parseStringList(exclLibs.String),
		"syncCronHour":                  syncH,
		"syncCronMinute":                syncM,
		"backupCronHour":                bH,
		"backupCronMinute":              bM,
		"defaultLocale":                 defLocale.String,
		"timeFormat":                    timeFmt.String,
		"wrappedVisible":                wrapVis,
		"wrappedPeriodEnabled":          wrapPer,
		"wrappedStartMonth":             wrapSM,
		"wrappedStartDay":               wrapSD,
		"wrappedEndMonth":               wrapEM,
		"wrappedEndDay":                 wrapED,
		"authRememberThirtyDaysEnabled": rememberThirty,
		"resolutionThresholds":          resObj,
		"schedulerIntervals":            schedulerIntervals,
		"pluginTelemetrySettings":       settings.NormalizeTelemetry(plugObj),
		"availableLibraries":            availLibs,
		"availableLibraryScopes":        availScopes,
	})
}

func (h *Handler) updateSettings(w http.ResponseWriter, r *http.Request) {
	h.saveRecoveredSettings(w, r)
}
