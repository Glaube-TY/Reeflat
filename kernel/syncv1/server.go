package syncv1

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type MaintenancePosition struct {
	DecisionID   string `json:"decisionId,omitempty"`
	SealHash     string `json:"sealHash,omitempty"`
	PositionHash string `json:"positionHash,omitempty"`
	Ready        bool   `json:"ready"`
	RequestID    string `json:"requestId,omitempty"`
	RequestHash  string `json:"requestHash,omitempty"`
}

type MaintenanceSeal struct {
	MemberGeneration string   `json:"memberGeneration,omitempty"`
	DecisionID       string   `json:"decisionId"`
	SealSeq          Sequence `json:"sealSeq"`
	SealHash         string   `json:"sealHash"`
	Stage            string   `json:"stage"`
	Receipt          *Receipt `json:"receipt,omitempty"`
}

type Handshake struct {
	RequiredFeatures RequiredFeatures     `json:"requiredFeatures"`
	Protocol         int                  `json:"protocol"`
	SpaceID          string               `json:"spaceId"`
	DeviceID         string               `json:"deviceId"`
	Platform         string               `json:"platform,omitempty"`
	Epoch            *string              `json:"epoch"`
	AfterSeq         Sequence             `json:"afterSeq"`
	Domains          map[string]int       `json:"domains"`
	Position         *MaintenancePosition `json:"position,omitempty"`
	Entitlement      string               `json:"entitlement"`
	Nonce            string               `json:"nonce"`
	DevicePublicKey  string               `json:"devicePublicKey,omitempty"`
	DeviceSignature  string               `json:"deviceSignature"`
}

func (request Handshake) SigningBytes(serverKey string) ([]byte, error) {
	if request.Protocol != CurrentProtocol || !request.RequiredFeatures.Sparse() {
		return nil, &ProtocolError{Status: 426, Code: "protocol_version"}
	}
	request.DeviceSignature = ""
	source, err := json.Marshal(request)
	if err != nil {
		return nil, err
	}
	fields := map[string]any{}
	if err := contract.Decode(source, &fields); err != nil {
		return nil, err
	}
	message, err := contract.CanonicalJSON(map[string]any{"nasPublicKey": serverKey, "handshake": fields})
	if err != nil {
		return nil, err
	}
	return append([]byte("reeflat-workspace-sync:1:handshake\n"), message...), nil
}

type Welcome struct {
	RequiredFeatures RequiredFeatures `json:"requiredFeatures"`
	Watermark
	Protocol         int             `json:"protocol"`
	SpaceID          string          `json:"spaceId"`
	ServerTimeMs     Sequence        `json:"serverTimeMs"`
	Domains          map[string]int  `json:"domains"`
	Lease            string          `json:"lease"`
	LeaseExpiresAtMs Sequence        `json:"leaseExpiresAtMs"`
	BaselineRequired bool            `json:"baselineRequired"`
	Maintenance      MaintenanceSeal `json:"maintenance"`
}
type Trust struct {
	AccountID, SpaceID, Epoch, ServerKey, Issuer string
	EntitlementKey                               account.EntitlementKey
	EntitlementAuthority                         *account.Client
}

func (trust Trust) verifyEntitlement(ctx context.Context, token, device, space string, now time.Time) (account.EntitlementClaims, error) {
	if trust.EntitlementAuthority != nil {
		return trust.EntitlementAuthority.VerifyIssuerEntitlement(ctx, token, trust.Issuer, trust.AccountID, device, space, now)
	}
	if trust.Issuer == "api.reeflat.cn" {
		return account.EntitlementClaims{}, account.ErrUnavailable
	}
	return account.VerifyEntitlement(token, trust.EntitlementKey, trust.AccountID, device, space, now)
}
func entitlementKeyDenial(err error) error {
	switch {
	case errors.Is(err, account.ErrEntitlementKeyRetired):
		return &ProtocolError{Status: 403, Code: "entitlement_key_retired"}
	case errors.Is(err, account.ErrEntitlementKeyUnknown):
		return &ProtocolError{Status: 403, Code: "entitlement_key_unknown"}
	default:
		return nil
	}
}

type Member struct {
	PublicKey  ed25519.PublicKey
	Generation string
	Platform   string
}

type ApprovalCandidate struct {
	PublicKey string
	Platform  string
}
type Peer struct {
	DeviceID, Epoch, Generation string
	Expires                     int64
	Domains                     map[string]int
}
type Backend interface {
	SealSyncMember(context.Context, string, string, string, Sequence, *MaintenancePosition, bool) (MaintenanceSeal, error)
	AdmitSyncMember(context.Context, string, string, ApprovalCandidate) (Member, error)
	RecordSyncMemberPlatform(context.Context, string, string, string, string) error
	SyncWatermark(context.Context, string) (Watermark, error)
	SyncDomains() map[string]int
	SyncPush(context.Context, Peer, Batch, string) (Receipt, error)
	SyncPull(context.Context, string, Sequence, int) (Page, error)
	SyncCheckpoint(context.Context, string, Sequence, string, int) (BaselinePage, string, error)
	SyncMissing(context.Context, Peer, []BlobRef) ([]BlobRef, error)
	SyncPutBlob(context.Context, Peer, BlobRef, io.Reader) (bool, error)
	SyncGetBlob(context.Context, Peer, string) (io.ReadCloser, int64, error)
}
type Server struct {
	Metrics         *Metrics
	Backend         Backend
	ReadTrust       func(context.Context) (Trust, error)
	ReadMember      func(context.Context, string) (Member, error)
	secret          [32]byte
	wakeMu          sync.Mutex
	wake            chan struct{}
	nonceMu         sync.Mutex
	spaceJoinNonces map[string]time.Time
}

func NewServer(backend Backend, trust func(context.Context) (Trust, error), member func(context.Context, string) (Member, error)) (*Server, error) {
	service := &Server{Backend: backend, ReadTrust: trust, ReadMember: member, wake: make(chan struct{})}
	_, err := rand.Read(service.secret[:])
	return service, err
}

var ErrMemberUnapproved = errors.New("membership_required")
var ErrMemberRevoked = errors.New("device_revoked")
var ErrMemberRetired = errors.New("device_retired")

func (s *Server) Notify() {
	s.wakeMu.Lock()
	close(s.wake)
	s.wake = make(chan struct{})
	s.wakeMu.Unlock()
}

func (s *Server) notified() <-chan struct{} {
	s.wakeMu.Lock()
	defer s.wakeMu.Unlock()
	return s.wake
}

type lease struct {
	ReadOnly   bool           `json:"readOnly"`
	AccountID  string         `json:"accountId"`
	SpaceID    string         `json:"spaceId"`
	Epoch      string         `json:"epoch"`
	DeviceID   string         `json:"deviceId"`
	Generation string         `json:"generation"`
	Domains    map[string]int `json:"domains"`
	Expires    int64          `json:"expires"`
}
type baselineToken struct {
	AccountID string   `json:"accountId"`
	SpaceID   string   `json:"spaceId"`
	DeviceID  string   `json:"deviceId"`
	Epoch     string   `json:"epoch"`
	Sequence  Sequence `json:"sequence"`
	After     string   `json:"after"`
	Expires   int64    `json:"expires"`
}

func (s *Server) token(kind string, value any) (string, error) {
	encoded, err := json.Marshal(value)
	if err != nil {
		return "", err
	}
	mac := hmac.New(sha256.New, s.secret[:])
	mac.Write([]byte("reeflat-workspace-sync:1:" + kind))
	mac.Write(encoded)
	return base64.RawURLEncoding.EncodeToString(encoded) + "." + base64.RawURLEncoding.EncodeToString(mac.Sum(nil)), nil
}
func (s *Server) readToken(kind, token string, value any) error {
	head, tail, ok := strings.Cut(token, ".")
	if !ok || len(token) > 8192 {
		return errors.New("unauthenticated")
	}
	body, err := base64.RawURLEncoding.Strict().DecodeString(head)
	signature, sigErr := base64.RawURLEncoding.Strict().DecodeString(tail)
	if err != nil || sigErr != nil {
		return errors.New("unauthenticated")
	}
	mac := hmac.New(sha256.New, s.secret[:])
	mac.Write([]byte("reeflat-workspace-sync:1:" + kind))
	mac.Write(body)
	if !hmac.Equal(signature, mac.Sum(nil)) {
		return errors.New("unauthenticated")
	}
	return Decode(body, value)
}
func (s *Server) authorize(ctx context.Context, header string, now time.Time) (lease, error) {
	var grant lease
	if !strings.HasPrefix(header, "Bearer ") || s.readToken("lease", strings.TrimPrefix(header, "Bearer "), &grant) != nil || now.UnixMilli() >= grant.Expires {
		return grant, &ProtocolError{Status: 401, Code: "unauthenticated"}
	}
	trust, err := s.ReadTrust(ctx)
	if err != nil || trust.Epoch != grant.Epoch || trust.AccountID != grant.AccountID || trust.SpaceID != grant.SpaceID {
		return grant, &ProtocolError{Status: 403, Code: "scope_denied"}
	}
	member, err := s.ReadMember(ctx, grant.DeviceID)
	if errors.Is(err, ErrMemberRetired) {
		return grant, &ProtocolError{Status: http.StatusForbidden, Code: "device_retired"}
	}
	if err != nil || member.Generation != grant.Generation || len(member.PublicKey) != ed25519.PublicKeySize {
		return grant, &ProtocolError{Status: 403, Code: "device_revoked"}
	}
	return grant, nil
}

func readBody(w http.ResponseWriter, r *http.Request, limit int64) ([]byte, error) {
	if r.Header.Get("Content-Encoding") != "" {
		return nil, &ProtocolError{Status: 400, Code: "invalid_request"}
	}
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, limit))
	var over *http.MaxBytesError
	if errors.As(err, &over) {
		return nil, &ProtocolError{Status: 413, Code: "batch_too_large"}
	}
	if err != nil {
		return nil, &ProtocolError{Status: 400, Code: "invalid_request"}
	}
	return body, nil
}
func writeJSON(w http.ResponseWriter, status int, source any) {
	body, err := Encode(source)
	if err != nil {
		status = http.StatusServiceUnavailable
		body = []byte("{\"error\":\"temporarily_unavailable\"}")
	}
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	_, _ = w.Write(body)
}
func writeError(w http.ResponseWriter, err error) {
	var problem *ProtocolError
	if !errors.As(err, &problem) {
		problem = &ProtocolError{Status: 503, Code: "temporarily_unavailable", Retryable: true}
	}
	if problem.Retryable {
		w.Header().Set("Retry-After", "1")
	}
	writeJSON(w, problem.Status, problem)
}

func Endpoint(r *http.Request) (string, bool) {
	path, ok := strings.CutPrefix(r.URL.Path, CurrentPrefix+"/")
	if !ok || r.URL.EscapedPath() != r.URL.Path {
		return "", false
	}
	switch path {
	case "handshake", "space-join", "push", "blobs/missing", "push-window", "blob-window":
		return path, r.Method == http.MethodPost
	case "pull", "events", "capabilities", "cold-v1", "cold-v1/pack":
		return path, r.Method == http.MethodGet
	}
	digest, blob := strings.CutPrefix(path, "blobs/")
	return path, blob && ValidDigest(digest) && (r.Method == http.MethodGet || r.Method == http.MethodPut)
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	endpoint, ok := Endpoint(r)
	if !ok {
		http.NotFound(w, r)
		return
	}
	if endpoint != "events" && s.Metrics != nil {
		r = r.WithContext(s.Metrics.Work(r.Context()))
		defer Measure(r.Context(), "server")()
	}
	if endpoint == "handshake" {
		if err := s.handshake(w, r, time.Now()); err != nil {
			writeError(w, err)
		}
		return
	}
	if endpoint == "space-join" {
		if err := s.spaceJoin(w, r, time.Now()); err != nil {
			writeError(w, err)
		}
		return
	}
	grant, err := s.authorize(r.Context(), r.Header.Get("Authorization"), time.Now())
	if err != nil {
		writeError(w, err)
		return
	}
	if grant.ReadOnly && r.Method != http.MethodGet {
		writeError(w, &ProtocolError{Status: http.StatusLocked, Code: "sync_switch_pending", Retryable: true})
		return
	}
	peer := Peer{DeviceID: grant.DeviceID, Epoch: grant.Epoch, Generation: grant.Generation, Expires: grant.Expires, Domains: grant.Domains}
	ctx := r.Context()
	switch endpoint {
	case "cold-v1", "cold-v1/pack":
		source, supported := s.Backend.(ColdSource)
		if !supported || grant.ReadOnly || peer.Domains["platform"] != 1 || peer.Domains["content"] != 1 {
			writeError(w, &ProtocolError{Status: 409, Code: "cold_unavailable"})
			return
		}
		cut, err := source.ColdPosition(ctx, peer)
		if err != nil {
			writeError(w, err)
			return
		}
		if endpoint == "cold-v1" {
			writeJSON(w, http.StatusOK, cut)
			return
		}
		if r.URL.Query().Get("cut") != cut.ID() {
			writeError(w, &ProtocolError{Status: 409, Code: "cold_changed", Retryable: true})
			return
		}
		w.Header().Set("Content-Type", ColdMedia)
		w.WriteHeader(http.StatusOK)
		if flush, ok := w.(http.Flusher); ok {
			flush.Flush()
		}
		if err := source.ExportCold(ctx, peer, cut, w); err != nil {
			return
		}
	case "blob-window":
		if err := s.serveBlobWindow(w, r, peer); err != nil {
			writeError(w, err)
		}
	case "capabilities", "push-window":
		if err := s.serveWindow(w, r, peer); err != nil {
			writeError(w, err)
		}
	case "push":
		body, err := readBody(w, r, MaxBatchBytes)
		if err != nil {
			writeError(w, err)
			return
		}
		var batch Batch
		if Timed(ctx, "decode", func() error { return Decode(body, &batch) }) != nil {
			writeError(w, &ProtocolError{Status: 400, Code: "invalid_request"})
			return
		}
		if err = batch.Validate(); err != nil {
			status := 400
			if err.Error() == "batch_too_large" {
				status = 413
			}
			writeError(w, &ProtocolError{Status: status, Code: err.Error()})
			return
		}
		if batch.Epoch != grant.Epoch {
			writeError(w, &ProtocolError{Status: 409, Code: "epoch_mismatch", RequestID: &batch.RequestID})
			return
		}
		hash := sha256.Sum256(body)
		receipt, err := s.Backend.SyncPush(ctx, peer, batch, hex.EncodeToString(hash[:]))
		if err != nil {
			writeError(w, err)
			return
		}
		defer Measure(ctx, "encode")()
		writeJSON(w, http.StatusOK, receipt)
	case "pull":
		if err := s.pull(w, r, grant); err != nil {
			writeError(w, err)
		}
	case "events":
		s.events(w, r, grant)
	case "blobs/missing":
		body, err := readBody(w, r, 16384)
		if err != nil {
			writeError(w, err)
			return
		}
		var requested BlobList
		if Decode(body, &requested) != nil || len(requested.Blobs) > MaxChanges {
			writeError(w, &ProtocolError{Status: 400, Code: "invalid_request"})
			return
		}
		if requested.Epoch != grant.Epoch {
			writeError(w, &ProtocolError{Status: 409, Code: "epoch_mismatch"})
			return
		}
		for _, ref := range requested.Blobs {
			if !ref.Valid() {
				writeError(w, &ProtocolError{Status: 400, Code: "invalid_blob_digest"})
				return
			}
		}
		missing, err := s.Backend.SyncMissing(ctx, peer, requested.Blobs)
		if err != nil {
			writeError(w, err)
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"missing": missing})
	default:
		s.blob(w, r, peer, strings.TrimPrefix(endpoint, "blobs/"))
	}
}

func (s *Server) spaceJoin(w http.ResponseWriter, r *http.Request, now time.Time) error {
	body, err := readBody(w, r, 16384)
	if err != nil {
		return err
	}
	var probe SpaceJoinProbe
	if Decode(body, &probe) != nil {
		return &ProtocolError{Status: 400, Code: "invalid_request"}
	}
	if probe.Protocol != CurrentProtocol || !probe.RequiredFeatures.Sparse() {
		return &ProtocolError{Status: 426, Code: "protocol_version"}
	}
	if !contract.IsID(probe.SpaceID) || !contract.IsID(probe.DeviceID) ||
		!contract.IsID(probe.Nonce) || probe.Platform != "" && !contract.PluginKey(probe.Platform) ||
		probe.Epoch != nil && !contract.IsID(*probe.Epoch) {
		return &ProtocolError{Status: 400, Code: "invalid_request"}
	}
	if r.TLS == nil {
		return &ProtocolError{Status: 401, Code: "unauthenticated"}
	}
	ctx := r.Context()
	trust, err := s.ReadTrust(ctx)
	if err != nil {
		return &ProtocolError{Status: 403, Code: "scope_denied"}
	}
	claims, err := trust.verifyEntitlement(ctx, probe.Entitlement, probe.DeviceID, probe.SpaceID, now)
	if denial := entitlementKeyDenial(err); denial != nil {
		return denial
	}
	if err != nil || claims.Issuer != trust.Issuer || claims.IssuedAt > now.Unix()+5 || claims.IssuedAt+120 <= now.Unix() {
		return &ProtocolError{Status: 403, Code: "membership_required"}
	}
	publicKey, keyErr := base64.RawURLEncoding.Strict().DecodeString(probe.DevicePublicKey)
	signature, signatureErr := base64.RawURLEncoding.Strict().DecodeString(probe.DeviceSignature)
	message, messageErr := probe.SigningBytes(trust.ServerKey)
	if keyErr != nil || signatureErr != nil || messageErr != nil || len(publicKey) != ed25519.PublicKeySize ||
		!ed25519.Verify(ed25519.PublicKey(publicKey), message, signature) {
		return &ProtocolError{Status: 401, Code: "unauthenticated"}
	}
	member, err := s.ReadMember(ctx, probe.DeviceID)
	if errors.Is(err, ErrMemberRetired) {
		return &ProtocolError{Status: http.StatusForbidden, Code: "device_retired"}
	}
	if errors.Is(err, ErrMemberRevoked) {
		return &ProtocolError{Status: 403, Code: "device_revoked"}
	}
	if err == nil && !bytes.Equal(member.PublicKey, publicKey) {
		return &ProtocolError{Status: 401, Code: "unauthenticated"}
	}
	if err != nil && !errors.Is(err, ErrMemberUnapproved) {
		return &ProtocolError{Status: 403, Code: "membership_required"}
	}
	if probe.Epoch != nil && *probe.Epoch != trust.Epoch {
		return &ProtocolError{Status: 409, Code: "epoch_mismatch"}
	}
	if err := s.consumeSpaceJoinNonce(probe.Nonce, now, time.Unix(claims.IssuedAt+120, 0)); err != nil {
		return err
	}
	writeJSON(w, http.StatusOK, SpaceJoinTarget{RequiredFeatures: CurrentFeatures, Protocol: CurrentProtocol, SpaceID: trust.SpaceID, Epoch: trust.Epoch})
	return nil
}

func (s *Server) consumeSpaceJoinNonce(nonce string, now, expiry time.Time) error {
	s.nonceMu.Lock()
	defer s.nonceMu.Unlock()
	for id, until := range s.spaceJoinNonces {
		if !now.Before(until) {
			delete(s.spaceJoinNonces, id)
		}
	}
	if _, used := s.spaceJoinNonces[nonce]; used {
		return &ProtocolError{Status: 401, Code: "unauthenticated"}
	}
	if len(s.spaceJoinNonces) >= 1024 {
		return &ProtocolError{Status: 503, Code: "temporarily_unavailable", Retryable: true}
	}
	if s.spaceJoinNonces == nil {
		s.spaceJoinNonces = make(map[string]time.Time)
	}
	s.spaceJoinNonces[nonce] = expiry
	return nil
}

func (s *Server) handshake(w http.ResponseWriter, r *http.Request, now time.Time) error {
	body, err := readBody(w, r, 16384)
	if err != nil {
		return err
	}
	var request Handshake
	if Decode(body, &request) != nil {
		return &ProtocolError{Status: 400, Code: "invalid_request"}
	}
	if request.Protocol != CurrentProtocol || !request.RequiredFeatures.Sparse() {
		return &ProtocolError{Status: 426, Code: "protocol_version"}
	}
	if !contract.IsID(request.SpaceID) || !contract.IsID(request.DeviceID) || !contract.IsID(request.Nonce) ||
		len(request.Domains) > 128 || request.Epoch != nil && !contract.IsID(*request.Epoch) {
		return &ProtocolError{Status: 400, Code: "invalid_request"}
	}
	if request.Platform != "" && !contract.PluginKey(request.Platform) {
		return &ProtocolError{Status: 400, Code: "invalid_request"}
	}
	for key, version := range request.Domains {
		if !contract.PluginKey(key) || version < 1 {
			return &ProtocolError{Status: 400, Code: "invalid_request"}
		}
	}
	if r.TLS == nil {
		return &ProtocolError{Status: 401, Code: "unauthenticated"}
	}
	ctx := r.Context()
	trust, err := s.ReadTrust(ctx)
	if err != nil || trust.SpaceID != request.SpaceID {
		return &ProtocolError{Status: 403, Code: "scope_denied"}
	}
	if request.Epoch != nil && *request.Epoch != trust.Epoch {
		return &ProtocolError{Status: 409, Code: "epoch_mismatch"}
	}
	claims, err := trust.verifyEntitlement(ctx, request.Entitlement, request.DeviceID, trust.SpaceID, now)
	if denial := entitlementKeyDenial(err); denial != nil {
		return denial
	}
	if err != nil || claims.Issuer != trust.Issuer || claims.IssuedAt > now.Unix()+5 || claims.IssuedAt+120 <= now.Unix() {
		return &ProtocolError{Status: 403, Code: "membership_required"}
	}
	member, err := s.ReadMember(ctx, request.DeviceID)
	retired := errors.Is(err, ErrMemberRetired)
	if retired {
		err = nil
	}
	if errors.Is(err, ErrMemberRevoked) {
		return &ProtocolError{Status: 403, Code: "device_revoked"}
	}
	admitting := errors.Is(err, ErrMemberUnapproved)
	if admitting {
		public, keyErr := base64.RawURLEncoding.Strict().DecodeString(request.DevicePublicKey)
		if keyErr != nil || len(public) != ed25519.PublicKeySize {
			return &ProtocolError{Status: 401, Code: "unauthenticated"}
		}
		member.PublicKey = public
	} else if err != nil || len(member.PublicKey) != ed25519.PublicKeySize {
		return &ProtocolError{Status: 403, Code: "scope_denied"}
	} else if request.DevicePublicKey != "" && request.DevicePublicKey != base64.RawURLEncoding.EncodeToString(member.PublicKey) {
		return &ProtocolError{Status: 401, Code: "unauthenticated"}
	}
	signed, err := request.SigningBytes(trust.ServerKey)
	signature, sigErr := base64.RawURLEncoding.Strict().DecodeString(request.DeviceSignature)
	if err != nil || sigErr != nil || !ed25519.Verify(member.PublicKey, signed, signature) {
		return &ProtocolError{Status: 401, Code: "unauthenticated"}
	}
	if admitting {
		member, err = s.Backend.AdmitSyncMember(ctx, trust.Epoch, request.DeviceID, ApprovalCandidate{PublicKey: request.DevicePublicKey, Platform: request.Platform})
		if errors.Is(err, ErrMemberRevoked) {
			return &ProtocolError{Status: 403, Code: "device_revoked"}
		}
		if err != nil {
			return err
		}
	}
	if !retired && request.Platform != "" && request.Platform != member.Platform {
		if err := s.Backend.RecordSyncMemberPlatform(ctx, trust.Epoch, request.DeviceID, member.Generation, request.Platform); err != nil {
			return err
		}
	}
	seal, err := s.Backend.SealSyncMember(ctx, trust.Epoch, request.DeviceID, member.Generation, request.AfterSeq, request.Position, admitting)
	if err != nil {
		return err
	}
	if retired {
		return &ProtocolError{Status: http.StatusForbidden, Code: "device_retired"}
	}
	mark, err := s.Backend.SyncWatermark(ctx, trust.Epoch)
	if err != nil {
		return err
	}
	domains := s.Backend.SyncDomains()
	eligible := map[string]int{}
	for key, version := range domains {
		if request.Domains[key] == version {
			eligible[key] = version
		}
	}
	expires := (claims.IssuedAt + 120) * 1000
	grant := lease{ReadOnly: seal.Stage != "active", AccountID: trust.AccountID, SpaceID: trust.SpaceID, Epoch: trust.Epoch, DeviceID: request.DeviceID, Generation: member.Generation, Domains: eligible, Expires: expires}
	token, err := s.token("lease", grant)
	if err != nil {
		return err
	}
	writeJSON(w, http.StatusOK, Welcome{RequiredFeatures: CurrentFeatures, Watermark: mark, Protocol: CurrentProtocol, Maintenance: seal, SpaceID: trust.SpaceID, ServerTimeMs: Sequence(now.UnixMilli()), Lease: token, LeaseExpiresAtMs: Sequence(expires), Domains: domains, BaselineRequired: request.AfterSeq < mark.FloorSeq})
	return nil
}

func (s *Server) pull(w http.ResponseWriter, r *http.Request, grant lease) error {
	query := r.URL.Query()
	limit := 32
	if value := query.Get("limit"); value != "" {
		count, err := strconv.Atoi(value)
		if err != nil || count < 1 || count > 128 {
			return &ProtocolError{Status: 400, Code: "invalid_request"}
		}
		limit = count
	}
	ctx := r.Context()
	if token := query.Get("baselineToken"); token != "" {
		var verified baselineToken
		if s.readToken("baseline", token, &verified) != nil || verified.DeviceID != grant.DeviceID || verified.AccountID != grant.AccountID || verified.SpaceID != grant.SpaceID || verified.Epoch != grant.Epoch || verified.Expires <= time.Now().Unix() {
			return &ProtocolError{Status: 410, Code: "baseline_expired"}
		}
		if page := query.Get("pageToken"); page != "" {
			var next baselineToken
			if s.readToken("page", page, &next) != nil || next.DeviceID != verified.DeviceID || next.AccountID != verified.AccountID || next.SpaceID != verified.SpaceID || next.Epoch != verified.Epoch || next.Sequence != verified.Sequence || next.Expires != verified.Expires {
				return &ProtocolError{Status: 410, Code: "baseline_expired"}
			}
			verified.After = next.After
		}
		result, after, err := s.Backend.SyncCheckpoint(ctx, grant.Epoch, verified.Sequence, verified.After, limit)
		if err != nil {
			return err
		}
		if after != "" {
			verified.After = after
			next, err := s.token("page", verified)
			if err != nil {
				return err
			}
			result.NextPageToken = &next
		}
		writeJSON(w, http.StatusOK, result)
		return nil
	}
	after, err := ParseSequence(query.Get("afterSeq"))
	if err != nil {
		return &ProtocolError{Status: 400, Code: "invalid_request"}
	}
	reply, err := s.Backend.SyncPull(ctx, grant.Epoch, after, limit)
	if err != nil {
		return err
	}
	if after < reply.FloorSeq {
		token, err := s.token("baseline", baselineToken{AccountID: grant.AccountID, SpaceID: grant.SpaceID, DeviceID: grant.DeviceID, Epoch: grant.Epoch, Sequence: reply.FloorSeq, Expires: time.Now().Unix() + 600})
		if err != nil {
			return err
		}
		writeJSON(w, http.StatusGone, map[string]any{"error": "baseline_required", "epoch": grant.Epoch, "checkpointSeq": reply.FloorSeq, "baselineToken": token, "expiresInSeconds": 600})
		return nil
	}
	writeJSON(w, http.StatusOK, reply)
	return nil
}

func WriteStreamFrame(ctx context.Context, w http.ResponseWriter, frame []byte, timeout time.Duration) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	deadline := time.Now().Add(timeout)
	if limit, ok := ctx.Deadline(); ok && limit.Before(deadline) {
		deadline = limit
	}
	controller := http.NewResponseController(w)
	if err := controller.SetWriteDeadline(deadline); err != nil && !errors.Is(err, http.ErrNotSupported) {
		return err
	}
	written, err := w.Write(frame)
	if err == nil && written != len(frame) {
		err = io.ErrShortWrite
	}
	if err == nil {
		err = controller.Flush()
	}
	if reset := controller.SetWriteDeadline(time.Time{}); reset != nil && !errors.Is(reset, http.ErrNotSupported) {
		return errors.Join(err, reset)
	}
	return err
}

func (s *Server) events(w http.ResponseWriter, r *http.Request, grant lease) {
	w.Header().Set("Content-Type", "text/event-stream")
	w.Header().Set("X-Accel-Buffering", "no")
	ctx, cancel := context.WithDeadline(r.Context(), time.UnixMilli(grant.Expires))
	defer cancel()
	const interval = 20 * time.Second
	tick := time.NewTimer(interval)
	defer tick.Stop()
	last := Sequence(-1)
	heartbeat := false
	for {
		changed := s.notified()
		if _, err := s.authorize(ctx, r.Header.Get("Authorization"), time.Now()); err != nil {
			return
		}
		mark, err := s.Backend.SyncWatermark(ctx, grant.Epoch)
		if err != nil {
			return
		}
		if mark.LatestSeq > last || heartbeat {
			message := ": heartbeat\n\n"
			if mark.LatestSeq > last {
				body, err := json.Marshal(map[string]any{"epoch": grant.Epoch, "latestSeq": mark.LatestSeq})
				if err != nil {
					return
				}
				message = "id: " + strconv.FormatInt(int64(mark.LatestSeq), 10) + "\nevent: latest\ndata: " + string(body) + "\n\n"
			}
			if WriteStreamFrame(ctx, w, []byte(message), 5*time.Second) != nil {
				return
			}
			last = max(last, mark.LatestSeq)
			heartbeat = false
			tick.Reset(interval)
		}
		select {
		case <-ctx.Done():
			return
		case <-tick.C:
			heartbeat = true
		case <-changed:
		}
	}
}

var servingBlobs = make(chan struct{}, BlobWorkers())

func (s *Server) blob(w http.ResponseWriter, r *http.Request, peer Peer, hash string) {
	select {
	case servingBlobs <- struct{}{}:
		defer func() { <-servingBlobs }()
	case <-r.Context().Done():
		return
	}
	if time.Now().UnixMilli() >= peer.Expires {
		writeError(w, &ProtocolError{Status: 401, Code: "unauthenticated"})
		return
	}
	if !ValidDigest(hash) {
		writeError(w, &ProtocolError{Status: 400, Code: "invalid_blob_digest"})
		return
	}
	if r.Method == http.MethodPut {
		if r.ContentLength < 0 || r.ContentLength > MaxBlobBytes {
			writeError(w, &ProtocolError{Status: 413, Code: "blob_too_large"})
			return
		}
		if r.Header.Get("Content-Type") != "application/octet-stream" {
			writeError(w, &ProtocolError{Status: 400, Code: "invalid_request"})
			return
		}
		created, err := s.Backend.SyncPutBlob(r.Context(), peer, BlobRef{SHA256: hash, Bytes: Sequence(r.ContentLength)}, r.Body)
		if err != nil {
			writeError(w, err)
			return
		}
		if created {
			w.WriteHeader(http.StatusCreated)
		} else {
			w.WriteHeader(http.StatusNoContent)
		}
		return
	}
	reader, size, err := s.Backend.SyncGetBlob(r.Context(), peer, hash)
	if err != nil {
		writeError(w, err)
		return
	}
	defer reader.Close()
	w.Header().Set("Content-Type", "application/octet-stream")
	w.Header().Set("Content-Length", strconv.FormatInt(size, 10))
	w.Header().Set("ETag", strconv.Quote(hash))
	if copied, err := io.CopyN(w, reader, size); err != nil || copied != size {
		panic(http.ErrAbortHandler)
	}
}
