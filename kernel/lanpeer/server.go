package lanpeer

import (
	"context"
	"crypto/rand"
	"crypto/tls"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/netip"
	"strings"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

const Prefix = "/api/sync/peer/"
const maxControl = 256 << 10

type offer struct {
	Device    string             `json:"device"`
	Challenge syncpeer.Challenge `json:"challenge"`
}

type proof struct {
	Challenge syncpeer.Challenge `json:"challenge"`
	Signature []byte             `json:"signature"`
}

type acceptance struct {
	Device    string                `json:"device"`
	Nonce     string                `json:"nonce"`
	Signature []byte                `json:"signature"`
	Presence  *syncpeer.LANPresence `json:"presence,omitempty"`
}

type grant struct {
	Token string `json:"token"`
}

type permission struct {
	device  string
	address netip.Addr
	expires int64
	pending *syncpeer.PendingChallenge
	lease   syncpeer.Lease
	life    context.Context
	cancel  context.CancelFunc
}

type Server struct {
	peer     *storage.PeerSync
	allow    func() bool
	sealed   func(string) (io.ReadCloser, error)
	discover func(syncpeer.LANPresence)
	mu       sync.Mutex
	pending  map[string]permission
	sessions map[string]permission
}

func NewServer(peer *storage.PeerSync, allow func() bool, sealed func(string) (io.ReadCloser, error), discover func(syncpeer.LANPresence)) *Server {
	return &Server{peer: peer, allow: allow, sealed: sealed, discover: discover, pending: map[string]permission{}, sessions: map[string]permission{}}
}

func (server *Server) Disconnect(device string) {
	server.mu.Lock()
	defer server.mu.Unlock()
	for token, session := range server.sessions {
		if device == "" || session.device == device {
			session.cancel()
			delete(server.sessions, token)
		}
	}
	for nonce, pending := range server.pending {
		if device == "" || pending.device == device {
			delete(server.pending, nonce)
		}
	}
}

func (server *Server) prune(now time.Time) {
	for nonce, entry := range server.pending {
		if entry.expires <= now.UnixMilli() {
			delete(server.pending, nonce)
		}
	}
	for token, entry := range server.sessions {
		if entry.expires <= now.UnixMilli() {
			entry.cancel()
			delete(server.sessions, token)
		}
	}
}

func Endpoint(request *http.Request) (string, bool) {
	path, matched := strings.CutPrefix(request.URL.Path, Prefix)
	if !matched || request.URL.EscapedPath() != request.URL.Path {
		return "", false
	}
	switch path {
	case "offer", "accept":
		return path, request.Method == http.MethodPost
	case "sealed":
		return path, request.Method == http.MethodGet
	}
	return "", false
}

func (server *Server) ServeHTTP(writer http.ResponseWriter, request *http.Request) {
	path, matched := Endpoint(request)
	if !matched {
		http.NotFound(writer, request)
		return
	}
	remote, err := netip.ParseAddrPort(request.RemoteAddr)
	if err != nil || !remote.Addr().Unmap().IsPrivate() || request.TLS == nil || request.TLS.Version != tls.VersionTLS13 || !server.allow() {
		respondError(writer, syncpeer.ErrDenied)
		return
	}
	remoteIP := remote.Addr().Unmap()
	ctx, now := request.Context(), time.Now()
	if request.Method == http.MethodPost {
		switch path {
		case "offer":
			var input offer
			if !decodeControl(writer, request, &input) {
				return
			}
			if !input.Challenge.Current() || input.Challenge.Audience != input.Device || input.Challenge.Role != "server" {
				respondError(writer, syncpeer.ErrDenied)
				return
			}
			pending, err := server.peer.Challenge(ctx, input.Device, now)
			if err != nil {
				respondError(writer, err)
				return
			}
			signature, err := server.peer.SignChallenge(ctx, input.Challenge, now)
			if err != nil {
				respondError(writer, err)
				return
			}
			challenge := pending.BindLAN(server.peer.LocalMember().DeviceID, "client")
			server.mu.Lock()
			server.prune(now)
			if len(server.pending) >= 2*syncpeer.MaxAuthors {
				server.mu.Unlock()
				http.Error(writer, "peer_busy", 429)
				return
			}
			server.pending[challenge.Nonce] = permission{device: input.Device, address: remoteIP, expires: challenge.ExpiresAt, pending: pending}
			server.mu.Unlock()
			writeJSON(writer, proof{challenge, signature})
		case "accept":
			var input acceptance
			if !decodeControl(writer, request, &input) {
				return
			}
			if input.Presence != nil && !input.Presence.Current() {
				respondError(writer, syncpeer.ErrDenied)
				return
			}
			server.mu.Lock()
			slot, ok := server.pending[input.Nonce]
			if ok && slot.device == input.Device && slot.address == remoteIP {
				delete(server.pending, input.Nonce)
			} else {
				ok = false
			}
			server.mu.Unlock()
			if !ok {
				respondError(writer, syncpeer.ErrDenied)
				return
			}
			lease, err := server.peer.Accept(ctx, input.Device, slot.pending, input.Signature, now)
			if err != nil {
				respondError(writer, err)
				return
			}
			if input.Presence != nil {
				endpoint, err := input.Presence.Endpoint()
				if err != nil || endpoint.Addr() != remoteIP || input.Presence.DeviceID != input.Device || server.peer.VerifyPresence(ctx, *input.Presence, now) != nil {
					respondError(writer, syncpeer.ErrDenied)
					return
				}
				if server.discover != nil {
					server.discover(*input.Presence)
				}
			}
			token := rand.Text()
			server.mu.Lock()
			server.prune(now)
			if len(server.sessions) >= 2*syncpeer.MaxAuthors {
				server.mu.Unlock()
				http.Error(writer, "peer_busy", 429)
				return
			}
			for key, entry := range server.sessions {
				if entry.device == input.Device {
					entry.cancel()
					delete(server.sessions, key)
				}
			}
			slot.life, slot.cancel = context.WithCancel(context.Background())
			slot.lease, slot.pending = lease, nil
			server.sessions[token] = slot
			server.mu.Unlock()
			writeJSON(writer, grant{Token: token})
		default:
			http.NotFound(writer, request)
		}
		return
	}
	token, ok := strings.CutPrefix(request.Header.Get("Authorization"), "Bearer ")
	server.mu.Lock()
	session, found := server.sessions[token]
	server.mu.Unlock()
	if !ok || !found || session.address != remoteIP || session.life.Err() != nil || server.peer.VerifyLease(ctx, session.device, session.lease, now) != nil {
		respondError(writer, syncpeer.ErrDenied)
		return
	}
	ctx, cancel := context.WithDeadline(ctx, time.UnixMilli(session.expires))
	defer cancel()
	stop := context.AfterFunc(session.life, cancel)
	defer stop()
	if server.sealed == nil {
		respondError(writer, storage.ErrNotFound)
		return
	}
	body, err := server.sealed(request.URL.Query().Get("key"))
	if err != nil {
		respondError(writer, err)
		return
	}
	streamResponse(ctx, writer, body)
}

func decodeControl(writer http.ResponseWriter, request *http.Request, result any) bool {
	body, err := io.ReadAll(http.MaxBytesReader(writer, request.Body, maxControl))
	if err != nil || syncv1.Decode(body, result) != nil {
		respondError(writer, syncpeer.ErrInvalid)
		return false
	}
	return true
}

func writeJSON(writer http.ResponseWriter, result any) {
	writer.Header().Set("Content-Type", "application/json")
	writer.Header().Set("Cache-Control", "no-store")
	_ = json.NewEncoder(writer).Encode(result)
}

func streamResponse(ctx context.Context, writer http.ResponseWriter, body io.ReadCloser) {
	closeSource := sync.OnceFunc(func() { body.Close() })
	defer closeSource()
	stop := context.AfterFunc(ctx, closeSource)
	defer stop()
	writer.Header().Set("Content-Type", "application/octet-stream")
	writer.Header().Set("Cache-Control", "no-store")
	buffer := make([]byte, 64<<10)
	for ctx.Err() == nil {
		count, err := body.Read(buffer)
		if count > 0 && syncv1.WriteStreamFrame(ctx, writer, buffer[:count], 3*time.Second) != nil {
			return
		}
		if err != nil && err != io.EOF && ctx.Err() == nil {
			panic(http.ErrAbortHandler)
		}
		if err != nil {
			return
		}
	}
}

func respondError(writer http.ResponseWriter, err error) {
	status, code := http.StatusForbidden, "peer_access_denied"
	switch {
	case errors.Is(err, storage.ErrNotFound), errors.Is(err, syncpeer.ErrWaiting):
		status, code = http.StatusNotFound, "peer_waiting_dependency"
	case errors.Is(err, syncpeer.ErrInvalid):
		status, code = http.StatusBadRequest, "invalid_peer_record"
	case errors.Is(err, syncpeer.ErrEntitlement):
		code = "peer_entitlement_refresh_required"
	}
	http.Error(writer, code, status)
}
