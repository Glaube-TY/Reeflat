package catalog

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/hex"
	"encoding/json"
	"errors"
	"math/big"
	"net"
	"net/http"
	"net/netip"
	"strconv"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type embeddedHubHost struct {
	agents  http.Handler
	peer    http.Handler
	address func() (netip.Addr, error)
	refresh chan chan struct{}
	done    chan struct{}
	failure atomic.Pointer[string]
}

type embeddedHubListener struct {
	endpoint netip.AddrPort
	remote   bool
	hosting  bool
	done     chan struct{}
	shutdown func()
}

func (h *Host) EnableHubHosting(agents http.Handler) {
	h.enableHubHosting(agents, embeddedHubIP)
}

func (h *Host) enableHubHosting(agents http.Handler, address func() (netip.Addr, error)) {
	if h.hubHost != nil {
		return
	}
	host := &embeddedHubHost{agents: agents, address: address, refresh: make(chan chan struct{}), done: make(chan struct{})}
	h.hubHost = host
	go h.runEmbeddedHub(host)
}

func (h *Host) hubHostDefinitions() []broker.Definition {
	definitions := []broker.Definition{}
	if h.backend == "windows" || h.backend == "docker" {
		definitions = append(definitions,
			broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.local-api.remote-address.read", DomainOperationKey: "read", Description: "Read this device's HTTPS remote access address.", InputSchema: json.RawMessage(contextInputSchema)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				return h.serviceRemoteAddress(ctx, input, false)
			}},
			broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.local-api.remote-address.write", DomainOperationKey: "write", Description: "Set or clear this device's HTTPS remote access address.", InputSchema: json.RawMessage(`{"type":"object","properties":{"context":{"type":"string","format":"uuid"},"expected":{"type":"string","maxLength":512},"address":{"type":"string","maxLength":512}},"required":["context","expected","address"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
				return h.serviceRemoteAddress(ctx, input, true)
			}},
		)
	}
	return definitions
}

func (h *Host) serviceRemoteAddress(ctx context.Context, input json.RawMessage, change bool) (any, error) {
	var request struct {
		Context  string  `json:"context"`
		Expected *string `json:"expected"`
		Address  *string `json:"address"`
	}
	if len(input) > 2048 || contract.Decode(input, &request) != nil || !contract.IsID(request.Context) || change != (request.Address != nil) || change != (request.Expected != nil) {
		return nil, errors.New("invalid_argument")
	}
	if request.Context != h.catalogContext {
		return nil, storage.ErrConflict
	}
	if err := h.current(ctx); err != nil {
		return nil, err
	}
	if !change {
		return h.root.ServiceRemoteAddress(ctx, h.device, nil, "")
	}
	if err := h.write(ctx); err != nil {
		return nil, err
	}
	return h.root.ServiceRemoteAddress(ctx, h.device, request.Expected, *request.Address)
}

func (h *Host) refreshEmbeddedHub(ctx context.Context) error {
	host := h.hubHost
	if host == nil {
		return storage.ErrForbidden
	}
	ready := make(chan struct{})
	select {
	case host.refresh <- ready:
	case <-host.done:
		return storage.ErrForbidden
	case <-ctx.Done():
		return ctx.Err()
	}
	select {
	case <-ready:
		return nil
	case <-host.done:
		return storage.ErrForbidden
	case <-ctx.Done():
		return ctx.Err()
	}
}

func (h *Host) configureServiceNetwork(ctx context.Context, state string, enabled bool, port int, rotate bool, remoteEnabled *bool) (storage.LocalAPISettings, error) {
	host := h.hubHost
	if host == nil {
		if remoteEnabled != nil && *remoteEnabled {
			return storage.LocalAPISettings{}, storage.ErrForbidden
		}
		return h.root.SetLocalAPI(ctx, h.device, state, enabled, port, rotate, remoteEnabled)
	}
	previous, err := h.root.ServiceNetwork(ctx, h.device)
	if err != nil {
		return storage.LocalAPISettings{}, err
	}
	if port == 0 {
		port = storage.DefaultServicePort
	}
	if port < 1024 || port > 65535 {
		return storage.LocalAPISettings{}, errors.New("invalid_argument")
	}
	if port != previous.Port {
		addresses := []string{"127.0.0.1"}
		if ip, err := host.address(); err == nil {
			addresses = append(addresses, ip.String())
		}
		for _, address := range addresses {
			listener, err := net.Listen("tcp4", net.JoinHostPort(address, strconv.Itoa(port)))
			if err != nil {
				return storage.LocalAPISettings{}, errServicePortUnavailable
			}
			_ = listener.Close()
		}
	}
	next, err := h.root.SetLocalAPI(ctx, h.device, state, enabled, port, rotate, remoteEnabled)
	if err == nil && previous != next.ServiceNetwork {
		err = h.refreshEmbeddedHub(ctx)
		if failure := host.failure.Load(); err == nil && failure != nil && *failure == "port_unavailable" {
			err = errServicePortUnavailable
		}
	}
	return next, err
}

func (h *Host) runEmbeddedHub(host *embeddedHubHost) {
	defer close(host.done)
	var running *embeddedHubListener
	defer func() {
		if running != nil {
			running.shutdown()
		}
	}()
	timer := time.NewTicker(2 * time.Second)
	defer timer.Stop()
	var ready chan struct{}
	for h.lanLife.Err() == nil {
		network, err := h.root.ServiceNetwork(h.lanLife, h.device)
		var preferences storage.HubHostPreferences
		if err == nil {
			preferences, err = h.root.EmbeddedHubPreferences(h.lanLife, nil, "", network.RemoteEnabled)
		}
		if err == nil && preferences.Enabled {
			var binding *storage.SyncBinding
			binding, err = h.root.ReadSyncBinding(h.lanLife)
			preferences.Enabled = binding != nil && binding.Role == "hub"
		}
		requested := network.RemoteEnabled || preferences.Enabled
		var endpoint netip.AddrPort
		if err == nil && requested {
			var ip netip.Addr
			ip, err = host.address()
			if err == nil {
				endpoint = netip.AddrPortFrom(ip, uint16(network.Port))
			}
		}
		if running != nil && (err != nil || !requested || running.endpoint != endpoint ||
			running.remote != network.RemoteEnabled || running.hosting != preferences.Enabled) {
			running.shutdown()
			running = nil
		}
		if err == nil && requested && running == nil {
			running, err = h.serveEmbeddedHub(host, endpoint, preferences, network.RemoteEnabled)
		}
		switch {
		case errors.Is(err, errServicePortUnavailable):
			code := "port_unavailable"
			host.failure.Store(&code)
		case err != nil:
			code := "hub_unreachable"
			host.failure.Store(&code)
		default:
			host.failure.Store(nil)
		}
		if ready != nil {
			close(ready)
			ready = nil
		}
		var exited <-chan struct{}
		var recheck <-chan time.Time
		if running != nil {
			exited = running.done
		}
		if requested || err != nil {
			recheck = timer.C
		}
		select {
		case <-h.lanLife.Done():
			return
		case ready = <-host.refresh:
		case <-recheck:
		case <-exited:
			running.shutdown()
			running = nil
		}
	}
}

func embeddedHubIP() (netip.Addr, error) {
	route, routeErr := net.DialUDP("udp4", nil, &net.UDPAddr{IP: net.IPv4(192, 0, 2, 1), Port: 9})
	if routeErr == nil {
		address := route.LocalAddr().(*net.UDPAddr).AddrPort().Addr().Unmap()
		route.Close()
		if address.Is4() && address.IsPrivate() {
			return address, nil
		}
	}
	addresses, err := lanAddresses()
	if err != nil {
		return netip.Addr{}, err
	}
	var fallback netip.Addr
	for _, address := range addresses {
		ip, err := netip.ParseAddr(address)
		if err != nil || !ip.Is4() || !ip.IsPrivate() {
			continue
		}
		if raw := ip.As4(); raw[0] == 192 && raw[1] == 168 {
			return ip, nil
		}
		if !fallback.IsValid() {
			fallback = ip
		}
	}
	if !fallback.IsValid() {
		return netip.Addr{}, errors.New("hub_unreachable")
	}
	return fallback, nil
}

func embeddedHubCertificate(key ed25519.PrivateKey, ip netip.Addr, now time.Time) (tls.Certificate, error) {
	serial, err := rand.Int(rand.Reader, new(big.Int).Lsh(big.NewInt(1), 128))
	if err != nil {
		return tls.Certificate{}, err
	}
	identity := &x509.Certificate{
		SerialNumber: serial, NotBefore: now.Add(-5 * time.Minute), NotAfter: now.AddDate(10, 0, 0),
		IPAddresses: []net.IP{ip.AsSlice()}, KeyUsage: x509.KeyUsageDigitalSignature,
		ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}, BasicConstraintsValid: true,
	}
	encoded, err := x509.CreateCertificate(rand.Reader, identity, identity, key.Public(), key)
	if err != nil {
		return tls.Certificate{}, err
	}
	leaf, err := x509.ParseCertificate(encoded)
	if err != nil {
		return tls.Certificate{}, err
	}
	return tls.Certificate{Certificate: [][]byte{encoded}, PrivateKey: key, Leaf: leaf}, nil
}

var errServicePortUnavailable = errors.New("port_unavailable")

func (h *Host) embeddedHubServerKey(ctx context.Context, preferences storage.HubHostPreferences) (string, error) {
	key, err := h.root.EmbeddedHubKey(ctx, preferences)
	if err != nil {
		return "", err
	}
	defer clear(key)
	public, err := x509.MarshalPKIXPublicKey(key.Public())
	if err != nil {
		return "", err
	}
	pin := sha256.Sum256(public)
	return hex.EncodeToString(pin[:]), nil
}

func (h *Host) serveEmbeddedHub(host *embeddedHubHost, endpoint netip.AddrPort, preferences storage.HubHostPreferences, remote bool) (*embeddedHubListener, error) {
	key, err := h.root.EmbeddedHubKey(h.lanLife, preferences)
	if err != nil {
		return nil, err
	}
	certificate, err := embeddedHubCertificate(key, endpoint.Addr(), time.Now())
	if err != nil {
		clear(key)
		return nil, err
	}
	listener, err := net.Listen("tcp4", endpoint.String())
	if err != nil {
		clear(key)
		return nil, errServicePortUnavailable
	}
	requestLife, stopRequests := context.WithCancel(h.lanLife)
	var authority *syncAuthority
	routes := http.NewServeMux()
	if host.peer != nil {
		routes.Handle("/api/sync/peer/v1/", host.peer)
	}
	if preferences.Enabled {
		pin := sha256.Sum256(certificate.Leaf.RawSubjectPublicKeyInfo)
		authority, err = h.startSyncAuthority("https://"+listener.Addr().String(), hex.EncodeToString(pin[:]))
		if err != nil {
			stopRequests()
			_ = listener.Close()
			clear(key)
			return nil, err
		}
		routes.HandleFunc(syncv1.Prefix+"/", h.ServeSync)
		routes.HandleFunc(syncv1.CurrentPrefix+"/", h.ServeSync)
	}
	if remote && host.agents != nil {
		for _, path := range []string{"/api", "/mcp", "/api/agent", "/mcp/agent"} {
			routes.Handle(path, host.agents)
		}
	}
	var requestGate sync.Mutex
	var active sync.WaitGroup
	draining := false
	server := &http.Server{
		TLSConfig:         &tls.Config{MinVersion: tls.VersionTLS13, Certificates: []tls.Certificate{certificate}},
		ReadHeaderTimeout: 5 * time.Second,
		IdleTimeout:       time.Minute,
		BaseContext:       func(net.Listener) context.Context { return requestLife },
		Handler: http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
			peer, err := netip.ParseAddrPort(request.RemoteAddr)
			if err != nil || !peer.Addr().Unmap().IsPrivate() {
				http.Error(writer, "forbidden", http.StatusForbidden)
				return
			}
			requestGate.Lock()
			if draining || requestLife.Err() != nil {
				requestGate.Unlock()
				http.Error(writer, "unavailable", http.StatusServiceUnavailable)
				return
			}
			active.Add(1)
			requestGate.Unlock()
			defer active.Done()
			ctx, done := h.root.UpdateGate.Enter(request.Context(), request.Method == http.MethodGet)
			if done == nil {
				http.Error(writer, "unavailable", http.StatusServiceUnavailable)
				return
			}
			defer done()
			routes.ServeHTTP(writer, request.WithContext(ctx))
		}),
	}
	done := make(chan struct{})
	go func() {
		defer close(done)
		_ = server.ServeTLS(listener, "", "")
	}()
	return &embeddedHubListener{endpoint: listener.Addr().(*net.TCPAddr).AddrPort(), remote: remote, hosting: preferences.Enabled, done: done, shutdown: func() {
		requestGate.Lock()
		draining = true
		requestGate.Unlock()
		stopRequests()
		shutdown, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		defer cancel()
		if err := server.Shutdown(shutdown); err != nil {
			_ = server.Close()
		}
		<-done
		active.Wait()
		h.stopSyncAuthority(authority)
	}}, nil
}
