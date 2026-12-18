package platform

import (
	"context"
	"crypto/tls"
	"errors"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"strings"
	"sync"
	"syscall"
	"time"

	"golang.org/x/sync/singleflight"
)

const ConnectBudget = 1800 * time.Millisecond

var ErrProxyAuthentication = errors.New("proxy_authentication_required")

type proxyHTTPStatus int

func (status proxyHTTPStatus) Error() string {
	return http.StatusText(int(status))
}

type NetworkProxy struct {
	Resolve    func(context.Context, *url.URL) (*url.URL, error)
	Generation func() string
}

type Route struct {
	Proxy *url.URL
}

func (route Route) Name() string {
	if route.Proxy != nil {
		return "proxy"
	}
	return "direct"
}

type routeHealth struct {
	route  Route
	until  time.Time
	failed bool
}

type NetworkRouter struct {
	system     NetworkProxy
	direct     *http.Transport
	mu         sync.Mutex
	health     map[string]routeHealth
	transports map[string]*http.Transport
	probes     singleflight.Group
	preview    previewDiscovery
}

var nativeNetworkProxy NetworkProxy

func SystemNetworkProxy() NetworkProxy {
	return nativeNetworkProxy
}

func NewNetworkRouter(system NetworkProxy) *NetworkRouter {
	direct := http.DefaultTransport.(*http.Transport).Clone()
	direct.Proxy = nil
	return &NetworkRouter{system: system, direct: direct, health: make(map[string]routeHealth), transports: make(map[string]*http.Transport)}
}

func ProxyDestination(target *url.URL) bool {
	host := strings.TrimSuffix(strings.ToLower(target.Hostname()), ".")
	// The retired Reeflat service remains ineligible for proxy routing.
	label, zone, _ := strings.Cut(host, ".")
	if target.Scheme != "https" || target.User != nil || host == "" ||
		(label == "reeflat" && zone == "glaube-ty.top") || host == "api.reeflat.cn" || strings.HasSuffix(host, ".local") ||
		strings.HasSuffix(host, ".localhost") || strings.HasSuffix(host, ".internal") || strings.HasSuffix(host, ".home.arpa") {
		return false
	}
	if ip, err := netip.ParseAddr(host); err == nil {
		return publicIconIP(ip)
	}
	return strings.Contains(host, ".")
}

func ProxyForTarget(ctx context.Context, system NetworkProxy, target *url.URL) (*url.URL, error) {
	if !ProxyDestination(target) {
		return nil, nil
	}
	if _, err := netip.ParseAddr(target.Hostname()); err != nil {
		resolve, cancel := context.WithTimeout(ctx, 350*time.Millisecond)
		addresses, _ := net.DefaultResolver.LookupNetIP(resolve, "ip", target.Hostname())
		cancel()
		for _, address := range addresses {
			if !publicIconIP(address) {
				return nil, nil
			}
		}
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if system.Resolve != nil {
		return system.Resolve(ctx, target)
	}
	return http.ProxyFromEnvironment(&http.Request{URL: target})
}

func ConnectionFailure(err error) bool {
	if errors.Is(err, context.Canceled) {
		return false
	}
	var certificate *tls.CertificateVerificationError
	if errors.As(err, &certificate) {
		return false
	}
	var dns *net.DNSError
	var network net.Error
	return errors.As(err, &dns) || errors.As(err, &network) && network.Timeout() ||
		errors.Is(err, syscall.ECONNREFUSED) || errors.Is(err, syscall.ECONNRESET) ||
		errors.Is(err, syscall.ENETUNREACH) || errors.Is(err, syscall.EHOSTUNREACH)
}

func (router *NetworkRouter) DirectTransport() *http.Transport {
	return router.direct
}

func (router *NetworkRouter) Transport(route Route) *http.Transport {
	if route.Proxy == nil {
		return router.direct
	}
	router.mu.Lock()
	defer router.mu.Unlock()
	key := route.Proxy.String()
	if transport := router.transports[key]; transport != nil {
		return transport
	}
	if len(router.transports) >= 8 {
		for previous, transport := range router.transports {
			transport.CloseIdleConnections()
			delete(router.transports, previous)
		}
	}
	transport := router.direct.Clone()
	transport.Proxy = http.ProxyURL(route.Proxy)
	transport.OnProxyConnectResponse = func(_ context.Context, _ *url.URL, _ *http.Request, response *http.Response) error {
		if response.StatusCode == http.StatusProxyAuthRequired {
			return ErrProxyAuthentication
		}
		if response.StatusCode != http.StatusOK {
			return proxyHTTPStatus(response.StatusCode)
		}
		return nil
	}
	router.transports[key] = transport
	return transport
}

func (router *NetworkRouter) Close() {
	router.mu.Lock()
	defer router.mu.Unlock()
	router.direct.CloseIdleConnections()
	for _, transport := range router.transports {
		transport.CloseIdleConnections()
	}
}

func (router *NetworkRouter) Key(target *url.URL, purpose string) string {
	generation := ""
	if router.system.Generation != nil {
		generation = router.system.Generation()
	}
	port := target.Port()
	if port == "" {
		port = "443"
	}
	return target.Scheme + "://" + net.JoinHostPort(strings.TrimSuffix(strings.ToLower(target.Hostname()), "."), port) + "|" + purpose + "|" + generation
}

func (router *NetworkRouter) Known(key string) (Route, bool) {
	router.mu.Lock()
	defer router.mu.Unlock()
	entry, present := router.health[key]
	if present && time.Now().Before(entry.until) {
		return entry.route, !entry.failed
	}
	delete(router.health, key)
	return Route{}, false
}

func (router *NetworkRouter) Remember(key string, route Route) {
	router.mu.Lock()
	defer router.mu.Unlock()
	if len(router.health) >= 128 {
		clear(router.health)
	}
	lifetime := time.Minute
	if route.Proxy != nil {
		previous := router.health[key]
		if previous.route.Proxy != nil && previous.route.Proxy.String() == route.Proxy.String() && time.Now().Before(previous.until) {
			return
		}
		lifetime = 2 * time.Minute
	}
	router.health[key] = routeHealth{route: route, until: time.Now().Add(lifetime)}
}

func (router *NetworkRouter) Forget(key string) {
	router.mu.Lock()
	defer router.mu.Unlock()
	delete(router.health, key)
}

func (router *NetworkRouter) DirectFailed(key string) bool {
	router.mu.Lock()
	defer router.mu.Unlock()
	entry := router.health[key]
	return time.Now().Before(entry.until) && (entry.failed || entry.route.Proxy != nil)
}

func (router *NetworkRouter) RememberFailure(key string) {
	router.mu.Lock()
	defer router.mu.Unlock()
	if len(router.health) >= 128 {
		clear(router.health)
	}
	router.health[key] = routeHealth{until: time.Now().Add(45 * time.Second), failed: true}
}

func (router *NetworkRouter) Proxy(ctx context.Context, target *url.URL) (Route, error) {
	proxy, err := ProxyForTarget(ctx, router.system, target)
	return Route{Proxy: proxy}, err
}

func (router *NetworkRouter) Probe(ctx context.Context, target *url.URL, key string) error {
	result := router.probes.DoChan(key, func() (any, error) {
		probe, cancel := context.WithTimeout(ctx, ConnectBudget)
		defer cancel()
		port := target.Port()
		if port == "" {
			port = "443"
		}
		dialer := tls.Dialer{Config: &tls.Config{MinVersion: tls.VersionTLS12}}
		connection, err := dialer.DialContext(probe, "tcp", net.JoinHostPort(target.Hostname(), port))
		if err == nil {
			connection.Close()
			router.Remember(key, Route{})
		}
		return nil, err
	})
	select {
	case <-ctx.Done():
		return ctx.Err()
	case outcome := <-result:
		return outcome.Err
	}
}
