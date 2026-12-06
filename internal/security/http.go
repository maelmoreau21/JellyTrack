package security

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/http"
	"os"
	"strings"
	"time"

	"github.com/maelmoreau21/jellytrack/internal/pqtls"
)

// ServerHTTPClient allows LAN servers, but never follows redirects carrying
// credentials. Resolve and validate at dial time, then dial the checked IP
// directly so a second DNS lookup cannot change the destination.
func ServerHTTPClient(timeout time.Duration) *http.Client {
	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.Proxy = nil
	transport.DialContext = safeServerDial
	pqtls.HardenTransport(transport)
	return &http.Client{Timeout: timeout, Transport: upstreamPolicy{transport}, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
}

func safeServerDial(ctx context.Context, network, address string) (net.Conn, error) {
	host, port, err := net.SplitHostPort(address)
	if err != nil || IsCloudMetadataHost(host) {
		return nil, fmt.Errorf("unsafe server address")
	}
	addresses, err := net.DefaultResolver.LookupIPAddr(ctx, host)
	if err != nil {
		return nil, err
	}
	if len(addresses) == 0 {
		return nil, fmt.Errorf("server has no addresses")
	}
	plaintext, _ := ctx.Value(plaintextKey{}).(bool)
	for _, a := range addresses {
		if unsafeServerIP(a.IP) {
			return nil, fmt.Errorf("server resolves to a prohibited address")
		}
		if plaintext && RequireTLSUpstream() && !a.IP.IsPrivate() && !a.IP.IsLoopback() {
			return nil, ErrPlaintextUpstream
		}
	}
	dialer := net.Dialer{Timeout: 10 * time.Second, KeepAlive: 30 * time.Second}
	for _, a := range addresses {
		ip := a.IP.String()
		if a.Zone != "" {
			ip += "%" + a.Zone
		}
		conn, dialErr := dialer.DialContext(ctx, network, net.JoinHostPort(ip, port))
		if dialErr == nil {
			return conn, nil
		}
		err = dialErr
	}
	return nil, err
}

func unsafeServerIP(ip net.IP) bool {
	return ip == nil || ip.IsUnspecified() || ip.IsMulticast() || ip.IsLinkLocalUnicast() || ip.IsLinkLocalMulticast() || IsCloudMetadataHost(ip.String())
}

// ErrPlaintextUpstream is returned when an http:// server URL resolves to a
// public address while REQUIRE_TLS_UPSTREAM is on.
var ErrPlaintextUpstream = errors.New("unencrypted http:// to a public address is refused: use https:// (or REQUIRE_TLS_UPSTREAM=false)")

// RequireTLSUpstream is on by default: plain HTTP stays allowed on private
// networks (Docker, LAN), where the Jellyfin API key never crosses the
// Internet, and is refused toward public addresses.
func RequireTLSUpstream() bool {
	switch strings.ToLower(strings.TrimSpace(os.Getenv("REQUIRE_TLS_UPSTREAM"))) {
	case "false", "0", "no", "off":
		return false
	}
	return true
}

type plaintextKey struct{}

// upstreamPolicy tells the dialer which requests are plaintext, so the check
// uses the addresses that are actually dialed (no second DNS lookup).
type upstreamPolicy struct{ next http.RoundTripper }

func (p upstreamPolicy) RoundTrip(req *http.Request) (*http.Response, error) {
	if req.URL.Scheme == "http" {
		req = req.WithContext(context.WithValue(req.Context(), plaintextKey{}, true))
	}
	return p.next.RoundTrip(req)
}
