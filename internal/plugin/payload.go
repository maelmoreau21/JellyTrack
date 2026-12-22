package plugin

import (
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"net"
	"regexp"
	"strconv"
	"strings"
	"time"
)

func validatePayload(p map[string]any) error {
	if err := validateJSONValue(p, 0); err != nil {
		return err
	}
	for _, key := range []string{"user", "User", "media", "Media", "session", "Session", "server", "Server", "metadata", "Metadata", "pluginMetrics", "PluginMetrics"} {
		if value, ok := p[key]; ok && value != nil {
			if _, valid := value.(map[string]any); !valid {
				return fmt.Errorf("Field %q must be an object.", key)
			}
		}
	}
	for _, key := range []string{"users", "Users", "items", "Items"} {
		if value, ok := p[key]; ok && value != nil {
			items, valid := value.([]any)
			if !valid || len(items) > maxCollectionBatchSize {
				return fmt.Errorf("Field %q must be an array of at most %d items.", key, maxCollectionBatchSize)
			}
		}
	}
	return nil
}

func validateJSONValue(value any, depth int) error {
	if depth > 32 {
		return errors.New("Event JSON is nested too deeply.")
	}
	switch typed := value.(type) {
	case map[string]any:
		if len(typed) > 100 {
			return errors.New("Too many event fields.")
		}
		for key, item := range typed {
			if len(key) > 128 {
				return errors.New("Invalid field name.")
			}
			if err := validateJSONValue(item, depth+1); err != nil {
				return fmt.Errorf("Field %q: %w", key, err)
			}
		}
	case []any:
		if len(typed) > maxCollectionBatchSize {
			return fmt.Errorf("Event arrays may contain at most %d items.", maxCollectionBatchSize)
		}
		for _, item := range typed {
			if err := validateJSONValue(item, depth+1); err != nil {
				return err
			}
		}
	case string:
		if len(typed) > 8192 {
			return errors.New("Event strings may contain at most 8192 bytes.")
		}
	}
	return nil
}

func objectValue(p map[string]any, keys ...string) map[string]any {
	for _, key := range keys {
		if value, ok := p[key].(map[string]any); ok {
			return value
		}
	}
	return map[string]any{}
}

func arrayValue(p map[string]any, keys ...string) []any {
	for _, key := range keys {
		if value, ok := p[key].([]any); ok {
			return value
		}
	}
	return nil
}

func stringValue(p map[string]any, keys ...string) string {
	for _, key := range keys {
		if value, ok := p[key].(string); ok {
			return strings.TrimSpace(value)
		}
	}
	return ""
}

func firstString(p map[string]any, keys ...string) string { return stringValue(p, keys...) }

func hasObjectKey(p map[string]any, keys ...string) bool {
	for _, key := range keys {
		if _, ok := p[key]; ok {
			return true
		}
	}
	return false
}

func integerValue(p map[string]any, keys ...string) int64 {
	for _, key := range keys {
		switch value := p[key].(type) {
		case json.Number:
			n, _ := value.Int64()
			if n == 0 {
				f, _ := value.Float64()
				if !math.IsInf(f, 0) && !math.IsNaN(f) {
					return int64(math.Round(f))
				}
			}
			return n
		case float64:
			if !math.IsInf(value, 0) && !math.IsNaN(value) && value >= math.MinInt64 && value <= math.MaxInt64 {
				return int64(math.Round(value))
			}
		case int64:
			return value
		case string:
			n, _ := strconv.ParseInt(strings.TrimSpace(value), 10, 64)
			return n
		}
	}
	return 0
}

func boolValue(p map[string]any, keys ...string) bool {
	for _, key := range keys {
		if v, ok := p[key].(bool); ok {
			return v
		}
	}
	return false
}

func parseRate(payload, session, metadata map[string]any) *float64 {
	for _, source := range []map[string]any{metadata, payload, session} {
		for _, key := range []string{"toRate", "rate", "playbackRate", "PlaybackRate", "playbackSpeed", "PlaybackSpeed", "speed", "Speed"} {
			var value float64
			switch raw := source[key].(type) {
			case json.Number:
				value, _ = raw.Float64()
			case float64:
				value = raw
			case string:
				value, _ = strconv.ParseFloat(strings.TrimPrefix(strings.TrimSpace(raw), "x"), 64)
			}
			if value >= 0.25 && value <= 4 && !math.IsNaN(value) && !math.IsInf(value, 0) {
				return &value
			}
		}
	}
	return nil
}

func positionLabel(ms int64) string {
	if ms < 0 {
		ms = 0
	}
	total := ms / 1000
	hours := total / 3600
	minutes := (total % 3600) / 60
	seconds := total % 60
	if hours > 0 {
		return fmt.Sprintf("%d:%02d:%02d", hours, minutes, seconds)
	}
	return fmt.Sprintf("%d:%02d", minutes, seconds)
}

func nullableString(v string) any {
	if strings.TrimSpace(v) == "" {
		return nil
	}
	return strings.TrimSpace(v)
}

func firstWord(v string) string {
	fields := strings.Fields(v)
	if len(fields) == 0 {
		return ""
	}
	return fields[0]
}

func nullableInt(v int64) any {
	if v == 0 {
		return nil
	}
	return v
}

func jsonText(v any) string {
	raw, err := json.Marshal(v)
	if err != nil {
		return "{}"
	}
	return string(raw)
}

var compactJellyfinUUID = regexp.MustCompile(`^[a-fA-F0-9]{32}$`)

var dashedJellyfinUUID = regexp.MustCompile(`^[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}$`)

var invalidServerIDCharacter = regexp.MustCompile(`[^a-z0-9._-]`)

func normalizeID(raw string) string {
	value := strings.TrimSpace(raw)
	if compactJellyfinUUID.MatchString(value) {
		value = strings.ToLower(value)
		return value[:8] + "-" + value[8:12] + "-" + value[12:16] + "-" + value[16:20] + "-" + value[20:]
	}
	if dashedJellyfinUUID.MatchString(value) {
		return strings.ToLower(value)
	}
	return value
}

func jellyfinIDForms(value string) [2]string {
	compact := strings.ReplaceAll(strings.ToLower(value), "-", "")
	if compact == value {
		return [2]string{value, ""}
	}
	return [2]string{value, compact}
}

func normalizedIP(raw string) any {
	ip := net.ParseIP(strings.TrimSpace(strings.Split(raw, ",")[0]))
	if ip == nil {
		return nil
	}
	return ip.String()
}

func stringArray(p map[string]any, keys ...string) []string {
	for _, key := range keys {
		if values, ok := p[key].([]any); ok {
			out := make([]string, 0, len(values))
			for _, value := range values {
				if text, ok := value.(string); ok && strings.TrimSpace(text) != "" {
					out = append(out, strings.TrimSpace(text))
				}
			}
			return out
		}
	}
	return nil
}

func nullableTime(v time.Time) any {
	if v.IsZero() {
		return nil
	}
	return v.UTC().Format(time.RFC3339Nano)
}

func eventTime(p map[string]any) time.Time {
	for _, key := range []string{"observedAtUtc", "ObservedAtUtc", "timestamp", "Timestamp"} {
		switch value := p[key].(type) {
		case string:
			if t, err := time.Parse(time.RFC3339Nano, strings.TrimSpace(value)); err == nil {
				return t.UTC()
			}
		case json.Number:
			n, err := value.Float64()
			if err == nil {
				return unixTime(n)
			}
		case float64:
			return unixTime(value)
		}
	}
	return time.Time{}
}

func eventDate(p map[string]any) time.Time {
	for _, key := range []string{"dateAdded", "DateAdded"} {
		if text, ok := p[key].(string); ok {
			t, _ := time.Parse(time.RFC3339Nano, text)
			return t.UTC()
		}
	}
	return time.Time{}
}

func unixTime(raw float64) time.Time {
	if raw > 1e10 {
		return time.UnixMilli(int64(raw)).UTC()
	}
	return time.Unix(int64(raw), int64((raw-math.Trunc(raw))*1e9)).UTC()
}

func schemaVersion(p map[string]any) (int, bool, bool) {
	for _, key := range []string{"eventSchemaVersion", "EventSchemaVersion", "schemaVersion", "SchemaVersion"} {
		v, exists := p[key]
		if !exists || v == nil {
			continue
		}
		switch raw := v.(type) {
		case json.Number:
			n, err := raw.Int64()
			return int(n), true, err == nil && n > 0 && int64(int(n)) == n
		case string:
			n, err := strconv.Atoi(strings.TrimSpace(raw))
			return n, true, err == nil && n > 0
		default:
			return 0, true, false
		}
	}
	return 0, false, false
}

func nonNegativeInteger(p map[string]any, keys ...string) any {
	v := integerValue(p, keys...)
	if !hasObjectKey(p, keys...) {
		return nil
	}
	if v < 0 {
		return int64(0)
	}
	return v
}
