package api

import (
	"context"
	"log/slog"
	"net/http"

	"github.com/maelmoreau21/jellytrack/internal/auth"
	"github.com/maelmoreau21/jellytrack/internal/requestip"
	"github.com/maelmoreau21/jellytrack/internal/security"
)

// audit records who did what, from where. A client that disconnects right after
// a sensitive action must not prevent it from being recorded.
func (h *Handler) audit(r *http.Request, action, target string, details any) {
	optional := func(value string) *string {
		if value == "" {
			return nil
		}
		return &value
	}
	principal, _ := auth.PrincipalFromContext(r.Context())
	err := security.LogAudit(context.WithoutCancel(r.Context()), h.db, h.driver, action,
		optional(principal.JellyfinUserID), optional(principal.Username), optional(target), optional(requestip.FromRequest(r)), details)
	if err != nil {
		slog.Warn("record audit event", "action", action, "error", err)
	}
}
