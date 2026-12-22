package api

import (
	"net/http"

	"github.com/maelmoreau21/jellytrack/internal/backup"
)

func (h *Handler) backupExportFull(w http.ResponseWriter, r *http.Request) {
	allowLongRequest(w)
	data, err := backup.CreateEncryptedBackup(r.Context(), h.db, h.driver)
	if err != nil {
		jsonError(w, 503, "Configurez BACKUP_ENCRYPTION_KEY (32 octets aléatoires encodés en base64) avant l’export complet.")
		return
	}
	h.audit(r, "backup.export_full", "", nil)
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("Content-Type", "application/octet-stream")
	w.Header().Set("Content-Disposition", `attachment; filename="JellyTrack-complete.jtb"`)
	_, _ = w.Write(data)
}
