// Package requestip resolves client addresses without trusting arbitrary forwarding headers.
package requestip

import (
	"net/http"
	"net/netip"
	"os"
	"strconv"
	"strings"
)

// FromRequest resolves the client address of an HTTP request. Every
// X-Forwarded-For line counts: some proxies append a second header line instead
// of extending the one sent by the client.
func FromRequest(r *http.Request) string {
	return ClientIP(r.RemoteAddr, map[string]string{
		"X-Forwarded-For": strings.Join(r.Header.Values("X-Forwarded-For"), ","),
		"X-Real-IP":       r.Header.Get("X-Real-IP"),
	})
}

// ClientIP only honors forwarding headers when the immediate peer is inside a configured trusted CIDR.
//
// Each proxy appends the address it saw, so only the right end of the chain is
// reliable. By default the chain is read from the right and the first address
// outside TRUSTED_PROXY_CIDRS is the client. TRUSTED_PROXY_HOPS replaces that
// search with a fixed number of proxies located before the immediate peer.
func ClientIP(remote string, headers map[string]string) string {
	peer, ok := parseAddr(remote)
	if !ok {
		return remote
	}
	if !TrustedPeer(remote) {
		return peer.String()
	}
	raw := strings.TrimSpace(headers["X-Forwarded-For"])
	if raw == "" {
		if addr, ok := parseAddr(headers["X-Real-IP"]); ok {
			return addr.String()
		}
		return peer.String()
	}
	parts := strings.Split(raw, ",")
	hops, err := strconv.Atoi(strings.TrimSpace(os.Getenv("TRUSTED_PROXY_HOPS")))
	fixed := err == nil && hops >= 0 && hops <= 10
	client := peer
	for i := len(parts) - 1; i >= 0; i-- {
		addr, ok := parseAddr(parts[i])
		if !ok {
			// Entries left of an unreadable one cannot be attributed to a proxy.
			break
		}
		client = addr
		if fixed && len(parts)-1-i == hops || !fixed && !trustedAddr(addr) {
			break
		}
	}
	return client.String()
}

// RateLimitKey groups an IPv6 /64, the smallest block given to one subscriber,
// so that rotating addresses does not reset a limit.
func RateLimitKey(ip string) string {
	addr, err := netip.ParseAddr(ip)
	if err != nil || !addr.Is6() {
		return ip
	}
	prefix, err := addr.WithZone("").Prefix(64)
	if err != nil {
		return ip
	}
	return prefix.String()
}

// TrustedPeer is shared by address, origin and OIDC redirect handling.
func TrustedPeer(remote string) bool {
	if !enabled(os.Getenv("TRUST_PROXY_HEADERS")) && !enabled(os.Getenv("TRUST_PROXY")) {
		return false
	}
	addr, ok := parseAddr(remote)
	return ok && trustedAddr(addr)
}

func trustedAddr(addr netip.Addr) bool {
	for _, raw := range strings.Split(os.Getenv("TRUSTED_PROXY_CIDRS"), ",") {
		if prefix, err := netip.ParsePrefix(strings.TrimSpace(raw)); err == nil && prefix.Contains(addr) {
			return true
		}
	}
	return false
}

// parseAddr accepts an address with or without a port. IPv4-mapped IPv6 is
// normalized so it matches IPv4 CIDRs and shares the IPv4 rate limit.
func parseAddr(value string) (netip.Addr, bool) {
	value = strings.TrimSpace(value)
	if withPort, err := netip.ParseAddrPort(value); err == nil {
		return withPort.Addr().Unmap(), true
	}
	addr, err := netip.ParseAddr(strings.Trim(value, "[]"))
	return addr.Unmap(), err == nil
}

func enabled(v string) bool {
	switch strings.ToLower(strings.TrimSpace(v)) {
	case "1", "true", "yes", "on":
		return true
	}
	return false
}
