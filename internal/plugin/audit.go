package plugin

import (
	"net/http"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/security"
)

const (
	auditInterval = 10 * time.Minute
	auditMaxKeys  = 100
)

// audit records a security event for the administrator. Unauthenticated callers
// can trigger it, so each action is written at most once per address every ten
// minutes, and the number of tracked addresses is bounded.
func (h *Handler) audit(r *http.Request, action, ip string, details map[string]any) {
	now := time.Now()
	key := action + "\x00" + ip
	h.auditMu.Lock()
	for k, until := range h.audited {
		if !now.Before(until) {
			delete(h.audited, k)
		}
	}
	_, recent := h.audited[key]
	if recent || len(h.audited) >= auditMaxKeys {
		h.auditMu.Unlock()
		return
	}
	if h.audited == nil {
		h.audited = make(map[string]time.Time)
	}
	h.audited[key] = now.Add(auditInterval)
	h.auditMu.Unlock()
	if err := security.LogAudit(r.Context(), h.db, h.driver, action, nil, nil, nil, &ip, details); err != nil {
		h.logger.Warn("record plugin security event", "action", action, "error", err)
	}
}
