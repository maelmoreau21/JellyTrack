package api

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/backup"
)

func (h *Handler) backupExport(w http.ResponseWriter, r *http.Request) {
	allowLongRequest(w)
	w.Header().Set("Cache-Control", "private, no-store")
	zipData, err := backup.CreateZipBackup(r.Context(), h.db, h.driver)
	if err != nil {
		jsonError(w, 500, "Échec de génération de la sauvegarde.")
		return
	}
	h.audit(r, "backup.export", "", nil)
	fileName := fmt.Sprintf("JellyTrack-backup-%s.zip", time.Now().UTC().Format("2006-01-02"))
	w.Header().Set("Content-Type", "application/zip")
	w.Header().Set("Content-Disposition", fmt.Sprintf(`attachment; filename="%s"`, fileName))
	w.WriteHeader(200)
	_, _ = w.Write(zipData)
}

func (h *Handler) backupImport(w http.ResponseWriter, r *http.Request) {
	allowLongRequest(w)
	defer h.clearLibraryAccessCache()
	r.Body = http.MaxBytesReader(w, r.Body, backup.MaxBackupUploadBytes)
	buf, err := io.ReadAll(r.Body)
	if err != nil {
		jsonError(w, 413, "Fichier trop volumineux.")
		return
	}

	mode, err := backup.RestoreBackupBuffer(r.Context(), h.db, h.driver, buf, backup.DefaultMaxBackupImportBytes)
	if err != nil {
		jsonError(w, 400, fmt.Sprintf("Restauration échouée: %v", err))
		return
	}
	h.audit(r, "backup.import", "", map[string]any{"mode": mode})
	jsonResponse(w, 200, map[string]any{"success": true, "mode": mode})
}

func (h *Handler) backupAutoList(w http.ResponseWriter, r *http.Request) {
	bDir, err := backup.GetBackupDirectory()
	if err != nil {
		jsonResponse(w, 200, map[string]any{"backups": []any{}})
		return
	}
	items, err := backup.ListAutoBackups(bDir)
	if err != nil {
		jsonError(w, 500, "Impossible de lister les sauvegardes.")
		return
	}
	jsonResponse(w, 200, map[string]any{"backups": items})
}

func (h *Handler) backupAutoTrigger(w http.ResponseWriter, r *http.Request) {
	allowLongRequest(w)
	bDir, err := backup.GetBackupDirectory()
	if err != nil {
		jsonError(w, 500, "Dossier de sauvegarde inaccessible.")
		return
	}
	fileName, err := backup.TriggerAutoBackup(r.Context(), h.db, h.driver, bDir, "manuelle")
	if errors.Is(err, backup.ErrTooLarge) {
		jsonError(w, 507, "La sauvegarde dépasse la taille restaurable. Réduisez la rétention de la télémétrie ou sauvegardez directement la base de données.")
		return
	}
	if err != nil {
		jsonError(w, 500, "Échec de la sauvegarde.")
		return
	}
	h.audit(r, "backup.created", fileName, nil)
	jsonResponse(w, 200, map[string]any{"success": true, "fileName": fileName})
}

func (h *Handler) backupAutoDownload(w http.ResponseWriter, r *http.Request) {
	allowLongRequest(w)
	fileName := r.URL.Query().Get("fileName")
	bDir, err := backup.GetBackupDirectory()
	if err != nil {
		jsonError(w, 500, "Dossier de sauvegarde inaccessible.")
		return
	}
	safePath, err := backup.ResolveAutoBackupFile(bDir, fileName)
	if err != nil {
		jsonError(w, 400, "Nom de fichier invalide.")
		return
	}
	fileBytes, err := os.ReadFile(safePath)
	if err != nil {
		jsonError(w, 404, "Fichier introuvable.")
		return
	}
	h.audit(r, "backup.download", fileName, nil)
	w.Header().Set("Cache-Control", "private, no-store")
	contentType := "application/zip"
	if strings.HasSuffix(safePath, ".jtb") {
		contentType = "application/octet-stream"
	}
	w.Header().Set("Content-Type", contentType)
	w.Header().Set("Content-Disposition", fmt.Sprintf(`attachment; filename="%s"`, fileName))
	w.WriteHeader(200)
	_, _ = w.Write(fileBytes)
}

func (h *Handler) backupAutoRestore(w http.ResponseWriter, r *http.Request) {
	allowLongRequest(w)
	defer h.clearLibraryAccessCache()
	var body struct {
		FileName string `json:"fileName"`
	}
	r.Body = http.MaxBytesReader(w, r.Body, 4096)
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.FileName == "" {
		jsonError(w, 400, "fileName requis.")
		return
	}
	bDir, err := backup.GetBackupDirectory()
	if err != nil {
		jsonError(w, 500, "Dossier de sauvegarde inaccessible.")
		return
	}
	safePath, err := backup.ResolveAutoBackupFile(bDir, body.FileName)
	if err != nil {
		jsonError(w, 400, "Nom de fichier invalide.")
		return
	}
	fileBytes, err := os.ReadFile(safePath)
	if err != nil {
		jsonError(w, 404, "Fichier introuvable.")
		return
	}
	mode, err := backup.RestoreBackupBuffer(r.Context(), h.db, h.driver, fileBytes, backup.DefaultMaxBackupImportBytes)
	if err != nil {
		jsonError(w, 500, fmt.Sprintf("Restauration échouée: %v", err))
		return
	}
	h.audit(r, "backup.restore", body.FileName, map[string]any{"mode": mode})
	jsonResponse(w, 200, map[string]any{"success": true, "mode": mode})
}

func (h *Handler) backupAutoDelete(w http.ResponseWriter, r *http.Request) {
	var body struct {
		FileName string `json:"fileName"`
	}
	r.Body = http.MaxBytesReader(w, r.Body, 4096)
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.FileName == "" {
		jsonError(w, 400, "fileName requis.")
		return
	}
	bDir, err := backup.GetBackupDirectory()
	if err != nil {
		jsonError(w, 500, "Dossier de sauvegarde inaccessible.")
		return
	}
	safePath, err := backup.ResolveAutoBackupFile(bDir, body.FileName)
	if err != nil {
		jsonError(w, 400, "Nom de fichier invalide.")
		return
	}
	if err := os.Remove(safePath); err != nil && !os.IsNotExist(err) {
		jsonError(w, 500, "Impossible de supprimer la sauvegarde.")
		return
	}
	h.audit(r, "backup.delete", body.FileName, nil)
	jsonResponse(w, 200, map[string]bool{"ok": true})
}
