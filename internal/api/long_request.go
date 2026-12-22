package api

import (
	"net/http"
	"time"
)

const longRequestTimeout = 30 * time.Minute

// allowLongRequest lifts the server's short default deadlines for transfers and
// maintenance started by an administrator, which depend on the database size.
func allowLongRequest(w http.ResponseWriter) {
	controller := http.NewResponseController(w)
	deadline := time.Now().Add(longRequestTimeout)
	_ = controller.SetReadDeadline(deadline)
	_ = controller.SetWriteDeadline(deadline)
}
