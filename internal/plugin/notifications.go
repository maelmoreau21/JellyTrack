package plugin

import (
	"bytes"
	"cmp"
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"mime/multipart"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/pqtls"
	"github.com/maelmoreau21/jellytrack/internal/security"
)

func newNotificationClient() *http.Client {
	transport := http.DefaultTransport.(*http.Transport).Clone()
	pqtls.HardenTransport(transport)
	return &http.Client{Timeout: 10 * time.Second, Transport: transport, CheckRedirect: func(req *http.Request, via []*http.Request) error {
		if len(via) >= 5 || !security.IsValidDiscordWebhook(req.URL.String()) {
			return fmt.Errorf("invalid Discord webhook redirect")
		}
		return nil
	}}
}

type notification struct {
	embed  map[string]any
	poster string // Jellyfin image attached to the message, optional
}

const maxPendingNotifications = 8

// dispatch sends in the background: Discord may be slow, and the plugin waits
// for its answer. A notification failure never affects the stored playback.
func (h *Handler) dispatch(webhook string, messages []notification) {
	if len(messages) == 0 {
		return
	}
	select {
	case h.notificationSlots <- struct{}{}:
	default:
		h.logger.Warn("Discord playback notification dropped: too many are pending")
		return
	}
	h.notifications.Add(1)
	go func() {
		defer h.notifications.Done()
		defer func() { <-h.notificationSlots }()
		for _, message := range messages {
			h.postNotification(context.Background(), webhook, message)
		}
	}()
}

// The HTTP client is injectable so tests never contact Discord.
func (h *Handler) postNotification(ctx context.Context, webhook string, message notification) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	image := fetchPoster(ctx, message.poster)
	if image != nil {
		message.embed["thumbnail"] = map[string]string{"url": "attachment://poster.jpg"}
	}
	payload, err := json.Marshal(map[string]any{"embeds": []map[string]any{message.embed}, "allowed_mentions": map[string]any{"parse": []string{}}})
	if err != nil {
		return
	}
	body, contentType := bytes.NewBuffer(payload), "application/json"
	if image != nil {
		body = &bytes.Buffer{}
		form := multipart.NewWriter(body)
		_ = form.WriteField("payload_json", string(payload))
		if part, err := form.CreateFormFile("files[0]", "poster.jpg"); err == nil {
			_, _ = part.Write(image)
		}
		_ = form.Close()
		contentType = form.FormDataContentType()
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, strings.TrimSpace(webhook), body)
	if err != nil {
		return
	}
	req.Header.Set("Content-Type", contentType)
	client := h.notificationClient
	if client == nil {
		client = newNotificationClient()
	}
	resp, err := client.Do(req)
	if err != nil {
		h.logger.Warn("Discord playback notification failed")
		return
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 4096))
	if resp.StatusCode >= 400 {
		h.logger.Warn("Discord playback notification rejected", "status", resp.StatusCode)
	}
}

// Discord cannot read JellyTrack's images, which require a session: the poster
// is downloaded here and attached to the message.
func fetchPoster(ctx context.Context, address string) []byte {
	if address == "" {
		return nil
	}
	ctx, cancel := context.WithTimeout(ctx, 3*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, address, nil)
	if err != nil {
		return nil
	}
	resp, err := security.ServerHTTPClient(3 * time.Second).Do(req)
	if err != nil {
		return nil
	}
	defer resp.Body.Close()
	const limit = 1 << 20
	data, err := io.ReadAll(io.LimitReader(resp.Body, limit+1))
	if err != nil || resp.StatusCode != http.StatusOK || len(data) == 0 || len(data) > limit || !strings.HasPrefix(resp.Header.Get("Content-Type"), "image/") {
		return nil
	}
	return data
}

var notificationTexts = map[string]map[string]string{
	"en": {"playing": "🎬 Now Playing: ", "user": "👤 User", "device": "📱 Device", "location": "🌍 Location", "unknown": "Unknown",
		"capacity": "⚠️ Capacity Alert: Critical Transcode Usage", "capacityText": "The number of simultaneous transcodes has reached a critical level.",
		"current": "Current Transcodes", "threshold": "Configured Threshold"},
	"fr": {"playing": "🎬 Lecture en cours : ", "user": "👤 Utilisateur", "device": "📱 Appareil", "location": "🌍 Lieu", "unknown": "Inconnu",
		"capacity": "⚠️ Alerte de capacité : trop de transcodages", "capacityText": "Le nombre de transcodages simultanés a atteint un niveau critique.",
		"current": "Transcodages en cours", "threshold": "Seuil configuré"},
}

func notificationField(name, value string) map[string]any {
	return map[string]any{"name": name, "value": value, "inline": true}
}

func (h *Handler) notifyPlaybackStart(ctx context.Context, serverID, userID, playbackID, mediaKey, title, method, client, device string, ip any) {
	var enabled bool
	var webhook, condition, locale sql.NullString
	var capacity int
	if err := h.queryRow(ctx, `SELECT "discordAlertsEnabled","discordWebhookUrl","discordAlertCondition","maxConcurrentTranscodes","defaultLocale" FROM "GlobalSettings" WHERE "id"='global'`).Scan(&enabled, &webhook, &condition, &capacity, &locale); err != nil {
		return
	}
	if !enabled || !webhook.Valid || !security.IsValidDiscordWebhook(webhook.String) {
		return
	}
	texts := notificationTexts["en"]
	if strings.HasPrefix(locale.String, "fr") {
		texts = notificationTexts["fr"]
	}
	var messages []notification
	sendPlayback := true
	switch condition.String {
	case "TRANSCODE_ONLY":
		sendPlayback = method == "Transcode"
	case "NEW_IP_ONLY":
		var count int
		// The current playback was just stored; only prior playbacks count.
		if err := h.queryRow(ctx, `SELECT COUNT(*) FROM "PlaybackHistory" WHERE "serverId"=? AND "userId"=? AND "id"<>? AND COALESCE("ipAddress",'')=COALESCE(CAST(? AS TEXT),'')`, serverID, userID, playbackID, ip).Scan(&count); err != nil {
			return
		}
		sendPlayback = count == 0
	}
	if sendPlayback {
		var username string
		var country, city, serverURL sql.NullString
		_ = h.queryRow(ctx, `SELECT "username" FROM "User" WHERE "id"=?`, userID).Scan(&username)
		_ = h.queryRow(ctx, `SELECT "country","city" FROM "ActiveStream" WHERE "serverId"=? AND "playbackId"=? LIMIT 1`, serverID, playbackID).Scan(&country, &city)
		_ = h.queryRow(ctx, `SELECT "url" FROM "Server" WHERE "id"=?`, serverID).Scan(&serverURL)
		location := texts["unknown"]
		username = cmp.Or(username, texts["unknown"])
		if country.Valid && country.String != "" && country.String != "Unknown" {
			location = country.String
			if city.Valid && city.String != "" {
				location = city.String + ", " + location
			}
		}
		embed := map[string]any{"title": texts["playing"] + title, "color": 10181046, "timestamp": time.Now().UTC().Format(time.RFC3339), "fields": []map[string]any{
			notificationField(texts["user"], username), notificationField(texts["device"], client+" ("+device+")"), notificationField(texts["location"], location),
		}}
		if appURL := firstEnv("JELLYTRACK_URL", "NEXTAUTH_URL", "APP_URL"); appURL != "" {
			embed["url"] = appURL
		}
		poster := ""
		if serverURL.String != "" {
			poster = strings.TrimRight(serverURL.String, "/") + "/Items/" + url.PathEscape(mediaKey) + "/Images/Primary?maxWidth=300&quality=80&format=Jpg"
		}
		messages = append(messages, notification{embed, poster})
	}
	if capacity > 0 {
		var count int
		if err := h.queryRow(ctx, `SELECT COUNT(*) FROM "ActiveStream" WHERE "playMethod"='Transcode'`).Scan(&count); err == nil && count > capacity {
			messages = append(messages, notification{embed: map[string]any{"title": texts["capacity"], "color": 16711680,
				"description": texts["capacityText"], "timestamp": time.Now().UTC().Format(time.RFC3339),
				"fields": []map[string]any{notificationField(texts["current"], strconv.Itoa(count)), notificationField(texts["threshold"], strconv.Itoa(capacity))}}})
		}
	}
	h.dispatch(webhook.String, messages)
}

func transcodeRate(session map[string]any) any {
	for _, key := range []string{"transcodeFps", "TranscodeFps"} {
		if raw, ok := session[key]; ok && raw != nil {
			var value float64
			var err error
			switch number := raw.(type) {
			case json.Number:
				value, err = number.Float64()
			case float64:
				value = number
			case string:
				value, err = strconv.ParseFloat(number, 64)
			default:
				return nil
			}
			if err == nil && !math.IsNaN(value) && !math.IsInf(value, 0) && value >= 0 {
				return value
			}
		}
	}
	return nil
}
