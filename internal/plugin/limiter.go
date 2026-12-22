package plugin

import (
	"math"
	"net/http"
	"os"
	"strconv"
	"sync"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/requestip"
)

type limiterEntry struct {
	count int
	reset time.Time
}

type limiter struct {
	mu      sync.Mutex
	entries map[string]limiterEntry
	max     int
	window  time.Duration
	calls   uint64
}

func newLimiter() *limiter {
	limit, window := 1200, 60*time.Second
	if n, err := strconv.Atoi(os.Getenv("PLUGIN_EVENT_RATE_LIMIT_MAX")); err == nil && n > 0 {
		limit = n
	}
	if n, err := strconv.Atoi(os.Getenv("PLUGIN_EVENT_RATE_LIMIT_WINDOW_SECONDS")); err == nil && n > 0 && n <= 3600 {
		window = time.Duration(n) * time.Second
	}
	return &limiter{entries: map[string]limiterEntry{}, max: limit, window: window}
}

func (l *limiter) consume(key string) (int, bool) {
	l.mu.Lock()
	defer l.mu.Unlock()
	now := time.Now()
	l.calls++
	if l.calls%128 == 0 || len(l.entries) > 20000 {
		for k, v := range l.entries {
			if !v.reset.After(now) {
				delete(l.entries, k)
			}
		}
	}
	entry, ok := l.entries[key]
	if !ok && len(l.entries) >= 50000 {
		return int(math.Ceil(l.window.Seconds())), false
	}
	if !ok || !entry.reset.After(now) {
		entry = limiterEntry{reset: now.Add(l.window)}
	}
	entry.count++
	l.entries[key] = entry
	if entry.count > l.max {
		return max(1, int(math.Ceil(time.Until(entry.reset).Seconds()))), false
	}
	return 0, true
}

func clientIP(r *http.Request) string {
	return requestip.FromRequest(r)
}
