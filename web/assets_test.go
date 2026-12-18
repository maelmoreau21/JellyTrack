package web

import (
	"bytes"
	"compress/gzip"
	"io"
	"io/fs"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestTextAssetsTransferAndRevalidation(t *testing.T) {
	h := NewHandler(slog.New(slog.NewTextHandler(io.Discard, nil)), nil, "sqlite")
	names := []string{"assets/app.css"}
	chunks, err := fs.Glob(frontend, "svelte/_app/immutable/chunks/*.js")
	if err != nil {
		t.Fatal(err)
	}
	for _, chunk := range chunks {
		data, err := fs.ReadFile(frontend, chunk)
		if err != nil {
			t.Fatal(err)
		}
		if len(data) > 20000 && len(names) < 4 {
			names = append(names, chunk[len("svelte/"):])
		}
	}
	if len(names) != 4 {
		t.Fatal("compiled JavaScript chunks missing")
	}
	for _, name := range names {
		t.Run(name, func(t *testing.T) {
			original, err := fs.ReadFile(frontend, "svelte/"+name)
			if err != nil {
				t.Fatal(err)
			}
			request := func(encoding, etag, method, span string) *httptest.ResponseRecorder {
				r := httptest.NewRequest(method, "/"+name, nil)
				r.Header.Set("Accept-Encoding", encoding)
				r.Header.Set("If-None-Match", etag)
				r.Header.Set("Range", span)
				w := httptest.NewRecorder()
				h.ServeHTTP(w, r)
				return w
			}
			compressed := request("gzip", "", "GET", "")
			if compressed.Code != 200 || compressed.Header().Get("Content-Encoding") != "gzip" {
				t.Fatalf("gzip response: %d %v", compressed.Code, compressed.Header())
			}
			reader, err := gzip.NewReader(bytes.NewReader(compressed.Body.Bytes()))
			if err != nil {
				t.Fatal(err)
			}
			decoded, err := io.ReadAll(reader)
			reader.Close()
			if err != nil || !bytes.Equal(decoded, original) {
				t.Fatal("compressed asset differs from source")
			}
			t.Logf("transfer bytes: %d -> %d (%.1f%% less)", len(original), compressed.Body.Len(), 100*(1-float64(compressed.Body.Len())/float64(len(original))))
			etag := compressed.Header().Get("ETag")
			cached := request("gzip", etag, "GET", "")
			if cached.Code != 304 || cached.Body.Len() != 0 {
				t.Fatalf("revalidation: %d, %d bytes", cached.Code, cached.Body.Len())
			}
			plain := request("gzip;q=0, *;q=1", etag, "GET", "")
			if plain.Code != 200 || plain.Header().Get("Content-Encoding") != "" || !bytes.Equal(plain.Body.Bytes(), original) {
				t.Fatal("identity negotiation or variant ETag broken")
			}
			partial := request("gzip", "", "GET", "bytes=0-9")
			if partial.Code != 206 || !bytes.Equal(partial.Body.Bytes(), original[:10]) {
				t.Fatal("range broken")
			}
			head := request("gzip", "", "HEAD", "")
			if head.Code != 200 || head.Body.Len() != 0 {
				t.Fatal("HEAD broken")
			}
		})
	}
	for _, endpoint := range []string{"/", "/users/example", "/api/health"} {
		r := httptest.NewRequest(http.MethodGet, endpoint, nil)
		r.Header.Set("Accept-Encoding", "gzip")
		w := httptest.NewRecorder()
		h.ServeHTTP(w, r)
		if w.Header().Get("Content-Encoding") != "" || w.Header().Get("ETag") != "" {
			t.Fatalf("asset handling leaked to %s", endpoint)
		}
	}
}

func TestAssetCacheControlOnlyCachesFingerprintedFiles(t *testing.T) {
	for path, want := range map[string]string{
		"/_app/immutable/chunks/BLku4npy.js":         "public, max-age=31536000, immutable",
		"/_app/jellytrack-start.6b171fb036635fbb.js": "public, max-age=31536000, immutable",
		"/_app/version.json":                         "public, no-cache",
		"/assets/app.css":                            "public, no-cache",
	} {
		if got := assetCacheControl(path); got != want {
			t.Errorf("%s: got %q, want %q", path, got, want)
		}
	}
}
