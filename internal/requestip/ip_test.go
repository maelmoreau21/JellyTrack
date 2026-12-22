package requestip

import (
	"net/http/httptest"
	"testing"
)

func TestForwardedIPRequiresTrustedPeer(t *testing.T) {
	t.Setenv("TRUST_PROXY_HEADERS", "true")
	t.Setenv("TRUSTED_PROXY_CIDRS", "10.0.0.0/8")
	t.Setenv("TRUSTED_PROXY_HOPS", "1")
	headers := map[string]string{"X-Forwarded-For": "198.51.100.9, 10.1.2.3"}
	if got := ClientIP("192.0.2.5:4000", headers); got != "192.0.2.5" {
		t.Fatalf("untrusted forwarded IP=%s", got)
	}
	if got := ClientIP("10.1.2.4:4000", headers); got != "198.51.100.9" {
		t.Fatalf("trusted forwarded IP=%s", got)
	}
}
func TestRemoteAddrDefault(t *testing.T) {
	t.Setenv("TRUST_PROXY_HEADERS", "false")
	r := httptest.NewRequest("GET", "/", nil)
	if got := ClientIP(r.RemoteAddr, nil); got == "" {
		t.Fatal("missing remote IP")
	}
}

func TestSpoofedForwardedForDoesNotChangeClient(t *testing.T) {
	t.Setenv("TRUST_PROXY_HEADERS", "true")
	t.Setenv("TRUSTED_PROXY_CIDRS", "10.0.0.0/8")
	for _, tc := range []struct{ name, hops, forwarded, want string }{
		{"single proxy appends the real client", "", "1.2.3.4, 203.0.113.7", "203.0.113.7"},
		{"trusted intermediate proxy", "", "1.2.3.4, 203.0.113.7, 10.0.0.9", "203.0.113.7"},
		{"address with port", "", "1.2.3.4, 203.0.113.7:51000", "203.0.113.7"},
		{"unreadable entry hides what precedes it", "", "1.2.3.4, unknown, 10.0.0.9", "10.0.0.9"},
		{"only unreadable entries", "", "unknown", "10.0.0.1"},
		{"fixed zero hops", "0", "1.2.3.4, 203.0.113.7", "203.0.113.7"},
		{"fixed one hop before the peer", "1", "1.2.3.4, 203.0.113.7, 198.51.100.1", "203.0.113.7"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			t.Setenv("TRUSTED_PROXY_HOPS", tc.hops)
			for _, peer := range []string{"10.0.0.1:4000", "[::ffff:10.0.0.1]:4000"} {
				if got := ClientIP(peer, map[string]string{"X-Forwarded-For": tc.forwarded}); got != tc.want {
					t.Fatalf("peer %s: got %s, want %s", peer, got, tc.want)
				}
			}
		})
	}
	// A proxy may append its own header line instead of extending the client's.
	r := httptest.NewRequest("GET", "/", nil)
	r.RemoteAddr = "10.0.0.1:4000"
	r.Header.Add("X-Forwarded-For", "1.2.3.4")
	r.Header.Add("X-Forwarded-For", "203.0.113.7")
	if got := FromRequest(r); got != "203.0.113.7" {
		t.Fatalf("second header line ignored: %s", got)
	}
}

func TestRateLimitKeyGroupsIPv6Subscribers(t *testing.T) {
	if RateLimitKey("2001:db8::1") != RateLimitKey("2001:db8::ffff:2") || RateLimitKey("2001:db8::1") == RateLimitKey("2001:db8:0:1::1") {
		t.Fatal("IPv6 /64 grouping is wrong")
	}
	if RateLimitKey("203.0.113.7") != "203.0.113.7" || RateLimitKey("bad") != "bad" {
		t.Fatal("other values must be unchanged")
	}
}
