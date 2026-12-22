package api

import (
	"encoding/json"
	"fmt"
	"net/http"

	"github.com/maelmoreau21/jellytrack/internal/cleanup"
)

func (h *Handler) adminConsolidateHistory(w http.ResponseWriter, r *http.Request) {
	allowLongRequest(w)
	var body struct {
		MergeWindowMinutes int `json:"mergeWindowMinutes"`
	}
	_ = json.NewDecoder(http.MaxBytesReader(w, r.Body, 4096)).Decode(&body)
	mergeWindow := 60
	if body.MergeWindowMinutes > 0 {
		mergeWindow = body.MergeWindowMinutes
	}

	merged, pruned, err := cleanup.ConsolidatePlaybackHistory(r.Context(), h.db, h.driver, mergeWindow)
	if err != nil {
		jsonError(w, 500, "Échec de consolidation.")
		return
	}
	h.audit(r, "history.consolidated", "", map[string]any{"clustersMerged": merged, "sessionsPruned": pruned})
	resMap := map[string]any{"clustersMerged": merged, "sessionsPruned": pruned}
	jsonResponse(w, 200, map[string]any{
		"success":        true,
		"message":        fmt.Sprintf("Consolidation terminée : %d groupe(s) fusionné(s), %d micro-coupure(s) supprimée(s).", merged, pruned),
		"result":         resMap,
		"clustersMerged": merged,
		"sessionsPruned": pruned,
	})
}

func (h *Handler) adminIntegrityCleanup(w http.ResponseWriter, r *http.Request) {
	allowLongRequest(w)
	delStreams, closedSessions, err := cleanup.CleanupOrphanedSessions(r.Context(), h.db, h.driver, 600)
	if err != nil {
		jsonError(w, 500, "Échec du nettoyage.")
		return
	}
	merged, pruned, _ := cleanup.ConsolidatePlaybackHistory(r.Context(), h.db, h.driver, 60)
	h.audit(r, "history.integrity_cleanup", "", map[string]any{"staleStreamsDeleted": delStreams, "sessionsClosed": closedSessions, "clustersMerged": merged, "sessionsPruned": pruned})
	jsonResponse(w, 200, map[string]any{
		"success":             true,
		"message":             "Integrity check, stale sessions cleanup, and playback history consolidation completed successfully.",
		"staleStreamsDeleted": delStreams,
		"sessionsClosed":      closedSessions,
		"consolidation": map[string]any{
			"clustersMerged": merged,
			"sessionsPruned": pruned,
		},
		"clustersMerged": merged,
		"sessionsPruned": pruned,
	})
}
