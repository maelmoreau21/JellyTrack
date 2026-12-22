package api

import (
	"encoding/json"
	"io"
	"net/http"
	"net/url"
	"os"
	"strings"
)

func (h *Handler) jellyfinWebhook(w http.ResponseWriter, r *http.Request) {
	allowedHostsEnv := strings.TrimSpace(os.Getenv("ALLOWED_JELLYFIN_HOSTS"))
	if allowedHostsEnv == "" {
		if jfURL := strings.TrimSpace(os.Getenv("JELLYFIN_URL")); jfURL != "" {
			if u, err := url.Parse(jfURL); err == nil && u.Hostname() != "" {
				allowedHostsEnv = u.Hostname()
			}
		}
	}
	if allowedHostsEnv == "" {
		jsonError(w, 503, "Webhook disabled: ALLOWED_JELLYFIN_HOSTS is empty.")
		return
	}

	ct := strings.ToLower(r.Header.Get("Content-Type"))
	if !strings.Contains(ct, "application/json") {
		jsonError(w, 415, "Unsupported content type. Expected application/json.")
		return
	}

	r.Body = http.MaxBytesReader(w, r.Body, 1<<20)
	rawBytes, err := io.ReadAll(r.Body)
	if err != nil {
		jsonError(w, 413, "Payload too large.")
		return
	}

	var payload map[string]any
	if err := json.Unmarshal(rawBytes, &payload); err != nil || payload == nil {
		jsonError(w, 400, "Invalid JSON payload.")
		return
	}

	serverUrlCandidate := resolveWebhookServerURL(payload)
	if serverUrlCandidate == "" {
		jsonError(w, 403, "Forbidden webhook source: missing or invalid payload server URL.")
		return
	}

	parsedU, err := url.Parse(serverUrlCandidate)
	if err != nil || parsedU.Hostname() == "" {
		jsonError(w, 403, "Forbidden webhook source: missing or invalid payload server URL.")
		return
	}

	host := strings.ToLower(parsedU.Hostname())
	allowed := false
	for _, entry := range strings.Split(allowedHostsEnv, ",") {
		if strings.ToLower(strings.TrimSpace(entry)) == host {
			allowed = true
			break
		}
	}
	if !allowed {
		jsonError(w, 403, "Forbidden webhook source host.")
		return
	}

	if h.pluginHandler != nil {
		req := r.Clone(r.Context())
		req.Body = io.NopCloser(strings.NewReader(string(rawBytes)))
		req.ContentLength = int64(len(rawBytes))
		h.pluginHandler.ServeHTTP(w, req)
		return
	}

	jsonResponse(w, 200, map[string]string{"status": "received"})
}

func resolveWebhookServerURL(p map[string]any) string {
	keys := []string{"serverUrl", "ServerUrl", "url", "Url"}
	for _, k := range keys {
		if val, ok := p[k].(string); ok && strings.TrimSpace(val) != "" {
			return strings.TrimSpace(val)
		}
	}
	for _, parentKey := range []string{"server", "Server"} {
		if obj, ok := p[parentKey].(map[string]any); ok {
			for _, k := range keys {
				if val, ok := obj[k].(string); ok && strings.TrimSpace(val) != "" {
					return strings.TrimSpace(val)
				}
			}
		}
	}
	return ""
}

// ---------------------- Backups & Maintenance ----------------------
