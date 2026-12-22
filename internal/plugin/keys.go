package plugin

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"database/sql"
	"encoding/base64"
	"errors"
	"net/http"
	"os"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/config"
	"github.com/maelmoreau21/jellytrack/internal/database"
	"golang.org/x/crypto/scrypt"
)

func (h *Handler) readKeySnapshot(ctx context.Context) (string, string, sql.NullString, error) {
	var current, previous sql.NullString
	var previousExpiry sql.NullString
	err := h.db.QueryRowContext(ctx, `SELECT "pluginApiKey","pluginPreviousApiKey","pluginPreviousApiKeyExpiresAt" FROM "GlobalSettings" WHERE "id"='global'`).Scan(&current, &previous, &previousExpiry)
	if errors.Is(err, sql.ErrNoRows) {
		return "", "", sql.NullString{}, nil
	}
	return current.String, previous.String, previousExpiry, err
}

// keyExpired applies the rotation date only when the operator asks for it: the
// plugin cannot renew its key alone, so events would otherwise stop silently.
func (h *Handler) keyExpired(ctx context.Context) bool {
	if !config.EnvironmentBool(strings.TrimSpace(os.Getenv("PLUGIN_KEY_ENFORCE_EXPIRY"))) {
		return false
	}
	var expiry sql.NullString
	if err := h.queryRow(ctx, `SELECT "pluginKeyExpiresAt" FROM "GlobalSettings" WHERE "id"='global'`).Scan(&expiry); err != nil {
		return true
	}
	return expiry.Valid && !validExpiry(expiry)
}

func extractKey(r *http.Request) string {
	if auth := strings.TrimSpace(r.Header.Get("Authorization")); len(auth) > 7 && strings.EqualFold(auth[:7], "Bearer ") {
		return strings.TrimSpace(auth[7:])
	}
	return strings.TrimSpace(r.Header.Get("X-Api-Key"))
}

func (h *Handler) verifyKey(token, current, previous string, expiry sql.NullString) (bool, string, bool) {
	if token == "" {
		return false, "", false
	}
	parsed, scoped := parseScopedToken(token)
	for _, candidate := range []struct {
		hash string
		old  bool
	}{{current, false}, {previous, true}} {
		if candidate.hash == "" {
			continue
		}
		if scoped {
			if verifyScoped(candidate.hash, parsed.serverID, parsed.signature) {
				if candidate.old && !validExpiry(expiry) {
					continue
				}
				return candidate.old, parsed.serverID, true
			}
			continue
		}
		if h.verifyRepeatedHash(token, candidate.hash) {
			if candidate.old && !validExpiry(expiry) {
				continue
			}
			return candidate.old, "", true
		}
	}
	return false, "", false
}

type scopedToken struct{ serverID, signature string }

func parseScopedToken(token string) (scopedToken, bool) {
	parts := strings.Split(token, ".")
	if len(parts) != 3 || parts[0] != "jts4" {
		return scopedToken{}, false
	}
	decoded, err := base64.RawURLEncoding.DecodeString(parts[1])
	if err != nil || len(decoded) == 0 || len(decoded) > 512 {
		return scopedToken{}, true
	}
	serverID := strings.TrimSpace(string(decoded))
	if serverID == "" {
		return scopedToken{}, true
	}
	return scopedToken{serverID: serverID, signature: parts[2]}, true
}

func verifyScoped(storedHash, serverID, signature string) bool {
	if serverID == "" || signature == "" {
		return false
	}
	mac := hmac.New(sha256.New, []byte(storedHash))
	mac.Write([]byte(keyPepperContext))
	mac.Write([]byte{0})
	mac.Write([]byte(serverID))
	expected := base64.RawURLEncoding.EncodeToString(mac.Sum(nil))
	return constantStringEqual(expected, signature)
}

func verifyHash(rawKey, stored string, peppers []string) bool {
	parts := strings.Split(stored, "$")
	if len(parts) != 3 || parts[0] != "s1" {
		return false
	}
	salt, err := base64.RawURLEncoding.DecodeString(parts[1])
	if err != nil || len(salt) == 0 || len(salt) > 64 {
		return false
	}
	digest, err := base64.RawURLEncoding.DecodeString(parts[2])
	if err != nil || len(digest) != keyHashLength {
		return false
	}
	if len(peppers) == 0 {
		peppers = []string{""}
	}
	matched := 0
	for _, pepper := range uniqueStrings(peppers) {
		input := rawKey
		if pepper != "" {
			input = pepper + ":" + rawKey
		}
		computed, err := scrypt.Key([]byte(input), salt, 1<<14, 8, 1, keyHashLength)
		if err != nil {
			continue
		}
		matched |= subtle.ConstantTimeCompare(computed, digest)
	}
	return matched == 1
}

func validExpiry(value sql.NullString) bool {
	if !value.Valid {
		return false
	}
	date, err := database.ParseTime(value.String)
	return err == nil && date.After(time.Now())
}

func constantStringEqual(a, b string) bool {
	left, right := []byte(a), []byte(b)
	if len(left) != len(right) {
		return false
	}
	return subtle.ConstantTimeCompare(left, right) == 1
}

func uniqueStrings(values []string) []string {
	seen := map[string]struct{}{}
	out := make([]string, 0, len(values))
	for _, value := range values {
		value = strings.TrimSpace(value)
		if _, ok := seen[value]; !ok {
			seen[value] = struct{}{}
			out = append(out, value)
		}
	}
	return out
}
