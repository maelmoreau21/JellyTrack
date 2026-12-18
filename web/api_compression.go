package web

import (
	"compress/gzip"
	"io"
	"net/http"
	"strings"
	"sync"
)

// Successful JSON API responses are compressed. Auth-sensitive status codes,
// downloads, exports and the live event stream keep their own handling.
func compressAPI(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodGet || !compressiblePath(r.URL.Path) {
			next.ServeHTTP(w, r)
			return
		}
		w.Header().Add("Vary", "Accept-Encoding")
		if !acceptsGzip(r.Header.Get("Accept-Encoding")) {
			next.ServeHTTP(w, r)
			return
		}
		response := &apiGzipWriter{ResponseWriter: w}
		defer response.close()
		next.ServeHTTP(response, r)
	})
}

func compressiblePath(path string) bool {
	if !strings.HasPrefix(path, "/api/") || path == "/api/dashboard/live" || path == "/api/health" {
		return false
	}
	for _, prefix := range []string{"/api/logs/export", "/api/logs/system/download", "/api/backup/", "/api/admin/library-repair-backup/", "/api/jellyfin/image", "/api/jellyfin/user-image", "/api/auth/", "/api/plugin/", "/api/webhook/"} {
		if strings.HasPrefix(path, prefix) {
			return false
		}
	}
	return true
}

// gzip.Writer holds large buffers: reuse them instead of allocating per request.
var gzipWriters = sync.Pool{New: func() any {
	writer, _ := gzip.NewWriterLevel(io.Discard, gzip.BestSpeed)
	return writer
}}

type apiGzipWriter struct {
	http.ResponseWriter
	writer      *gzip.Writer
	wroteHeader bool
}

func (w *apiGzipWriter) WriteHeader(status int) {
	if w.wroteHeader {
		return
	}
	w.wroteHeader = true
	if status == http.StatusOK && strings.HasPrefix(w.Header().Get("Content-Type"), "application/json") && w.Header().Get("Content-Encoding") == "" {
		w.Header().Set("Content-Encoding", "gzip")
		w.Header().Del("Content-Length")
		w.writer = gzipWriters.Get().(*gzip.Writer)
		w.writer.Reset(w.ResponseWriter)
	}
	w.ResponseWriter.WriteHeader(status)
}

func (w *apiGzipWriter) Write(data []byte) (int, error) {
	if !w.wroteHeader {
		w.WriteHeader(http.StatusOK)
	}
	if w.writer != nil {
		return w.writer.Write(data)
	}
	return w.ResponseWriter.Write(data)
}

func (w *apiGzipWriter) Flush() {
	if w.writer != nil {
		_ = w.writer.Flush()
	}
	if flusher, ok := w.ResponseWriter.(http.Flusher); ok {
		flusher.Flush()
	}
}

func (w *apiGzipWriter) close() {
	if w.writer != nil {
		_ = w.writer.Close()
		w.writer.Reset(io.Discard)
		gzipWriters.Put(w.writer)
		w.writer = nil
	}
}

func (w *apiGzipWriter) Unwrap() http.ResponseWriter { return w.ResponseWriter }
