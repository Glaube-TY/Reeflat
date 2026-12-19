package catalog

import (
	"bufio"
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/sha256"
	"crypto/tls"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"math/rand/v2"
	"net"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type syncLink struct {
	boot              *bootRun
	window, bulk      bool
	deadline, renewAt time.Time
	base              string
	client            *http.Client
	grant             syncv1.Welcome
	binding           storage.SyncBinding
}

func syncHTTP(address, key string, pinned bool) (*http.Client, error) {
	if !contract.ValidServiceOrigin(address) {
		return nil, storage.ErrForbidden
	}
	target, err := url.Parse(address)
	if err != nil {
		return nil, err
	}
	policy := &tls.Config{MinVersion: tls.VersionTLS12}
	if !syncv1.ValidDigest(key) {
		return nil, storage.ErrForbidden
	}
	policy.InsecureSkipVerify = pinned && net.ParseIP(target.Hostname()).IsPrivate()
	{
		policy.VerifyConnection = func(connection tls.ConnectionState) error {
			if len(connection.PeerCertificates) == 0 {
				return storage.ErrForbidden
			}
			certificate := connection.PeerCertificates[0]
			hash := sha256.Sum256(certificate.RawSubjectPublicKeyInfo)
			now := time.Now()
			if hex.EncodeToString(hash[:]) != key || now.Before(certificate.NotBefore) || now.After(certificate.NotAfter) || certificate.VerifyHostname(target.Hostname()) != nil {
				return storage.ErrForbidden
			}
			return nil
		}
	}
	transport := &http.Transport{DialContext: (&net.Dialer{Timeout: 4 * time.Second}).DialContext, TLSClientConfig: policy, TLSHandshakeTimeout: 4 * time.Second, ResponseHeaderTimeout: 8 * time.Second, IdleConnTimeout: 30 * time.Second}
	return &http.Client{Transport: transport, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}, nil
}

func (link *syncLink) request(ctx context.Context, method, path string, source io.Reader, length int64, kind string) (*http.Response, error) {
	request, err := http.NewRequestWithContext(ctx, method, link.base+syncv1.CurrentPrefix+path, source)
	if err != nil {
		return nil, err
	}
	if link.grant.Lease != "" {
		request.Header.Set("Authorization", "Bearer "+link.grant.Lease)
	}
	if source != nil {
		request.Header.Set("Content-Type", kind)
		request.ContentLength = length
	}
	response, err := syncv1.Request(link.client, request)
	if err == nil && link.boot != nil && response.StatusCode == http.StatusOK && (strings.HasPrefix(path, "/pull?") || strings.HasPrefix(path, "/blobs/") || strings.HasPrefix(path, "/cold-v1/pack") || strings.HasPrefix(path, "/baseline")) {
		response.Body = bootReader{response.Body, link.boot.task}
	}
	return response, err
}

func (link *syncLink) json(ctx context.Context, method, path string, body []byte, value any) (int, error) {
	return link.exchange(ctx, method, path, body, value, false)
}

func (link *syncLink) exchange(ctx context.Context, method, path string, body []byte, value any, transfer bool) (int, error) {
	ctx, cancel := context.WithTimeout(ctx, 20*time.Second)
	defer cancel()
	var input io.Reader
	if body != nil {
		input = bytes.NewReader(body)
	}
	response, err := link.request(ctx, method, path, input, int64(len(body)), "application/json")
	if err != nil {
		return 0, err
	}
	defer response.Body.Close()
	if response.StatusCode == 429 {
		return response.StatusCode, responseFailure(response)
	}
	raw, err := io.ReadAll(io.LimitReader(response.Body, syncv1.MaxPullBytes+1))
	if err != nil {
		return response.StatusCode, err
	}
	if len(raw) > syncv1.MaxPullBytes {
		return response.StatusCode, storage.ErrBodyTooLarge
	}
	if transfer && response.StatusCode >= 400 && response.StatusCode != http.StatusGone {
		problem := &syncv1.ProtocolError{}
		if json.Unmarshal(raw, problem) != nil {
			problem = &syncv1.ProtocolError{}
		}
		problem.Status = response.StatusCode
		return response.StatusCode, problem
	}
	if value != nil && len(raw) > 0 {
		if err = syncv1.Timed(ctx, "decode", func() error { return json.Unmarshal(raw, value) }); err != nil {
			return response.StatusCode, errors.Join(storage.ErrIncompatible, err)
		}
	}
	return response.StatusCode, nil
}

type syncRouteStatus struct {
	epoch, route, address, issue string
}

func (h *Host) wakeSync() {
	select {
	case h.syncWake <- struct{}{}:
	default:
	}
}

func (h *Host) resumeAccountSync(ctx context.Context) {
	if h.coldPending.Load() || !h.syncClientRunning.CompareAndSwap(false, true) {
		return
	}
	go func() {
		defer func() {
			h.syncClientRunning.Store(false)
			if next := h.syncAccount.Load(); next != nil && next.life != nil && next.life != ctx && next.life.Err() == nil {
				h.resumeAccountSync(next.life)
			}
		}()
		h.startup.mu.Lock()
		wait := time.Until(h.startup.retryAt)
		h.startup.mu.Unlock()
		if wait > 0 {
			select {
			case <-ctx.Done():
				return
			case <-time.After(wait):
			}
		}
		var backoff syncBackoff
		for ctx.Err() == nil {
			h.syncNetworkMu.Lock()
			binding, err := h.root.ReadSyncBinding(ctx)
			if err != nil || binding == nil || binding.Role != "client" || binding.Paused || h.root.SpaceJoinPending() {
				h.syncNetworkMu.Unlock()
				h.syncRoute.Store(nil)
				select {
				case <-ctx.Done():
					return
				case <-h.syncWake:
					backoff = syncBackoff{}
					continue
				}
			}
			linkLife, cancel := context.WithCancel(ctx)
			h.syncLinkCancel = cancel
			h.syncNetworkMu.Unlock()
			call, done := h.root.UpdateGate.Enter(linkLife, true)
			if done == nil {
				err = storage.ErrConflict
			} else {
				err = h.runSyncLink(call, *binding, &backoff)
				if call.Err() != nil && linkLife.Err() == nil {
					h.syncMetrics.Add("cancel.drain", 1)
				}
				done()
			}
			interrupted := linkLife.Err() != nil
			cancel()
			h.syncNetworkMu.Lock()
			h.syncLinkCancel = nil
			h.syncNetworkMu.Unlock()
			if interrupted {
				h.syncMetrics.Add("cancel.interrupted", 1)
				h.syncRoute.Store(nil)
				backoff = syncBackoff{}
				continue
			}
			h.syncRoute.Store(&syncRouteStatus{epoch: binding.Epoch, route: "offline", issue: syncLinkError(err)})
			kind := failureKind(err)
			h.syncMetrics.Add("cancel."+kind, 1)
			h.setSyncProgress(binding.Epoch, kind, nil, false)
			delay := backoff.delay(err)
			var retry <-chan time.Time
			if delay > 0 {
				retry = time.After(delay + time.Duration(rand.Int64N(int64(delay/4)+1)))
			}
			select {
			case <-ctx.Done():
				return
			case <-h.syncWake:
				if kind == "limited" {
					current, readErr := h.root.ReadSyncBinding(ctx)
					if readErr == nil && current != nil && !current.Paused && current.Epoch == binding.Epoch {
						select {
						case <-ctx.Done():
							return
						case <-retry:
						}
					}
				}
			case <-retry:
			}
		}
	}()
}

func syncLinkError(err error) string {
	var problem *syncv1.ProtocolError
	if errors.As(err, &problem) && problem.Code != "" {
		return problem.Code
	}
	switch {
	case errors.Is(err, account.ErrAuthentication):
		return "unauthenticated"
	case errors.Is(err, account.ErrEntitlement):
		return "not_entitled"
	default:
		return "connection_unavailable"
	}
}

func (h *Host) discoverSyncRoutes(ctx context.Context, binding storage.SyncBinding) (storage.SyncBinding, bool) {
	call, cancel := context.WithTimeout(ctx, 4*time.Second)
	defer cancel()
	session, err := h.hubDeviceSession(call, true, h.entitledAccountFor)
	if err != nil || session.AccountID() != binding.AccountID {
		return binding, false
	}
	devices, err := h.account.HubDevices(call, session)
	if err != nil {
		return binding, false
	}
	for _, device := range devices {
		if device.Location == nil || binding.DeviceID != "" && device.ID != binding.DeviceID {
			continue
		}
		if device.Location.ServerKey == binding.ServerKey && device.Location.Identity == binding.Epoch {
			binding.Address, binding.RemoteAddress = device.Location.Address, device.RemoteAddress
			return binding, false
		}
		if binding.DeviceID != "" {
			return binding, true
		}
	}
	return binding, false
}

type syncHandshakeResult struct {
	syncv1.Welcome
	Code    string                 `json:"error"`
	Details syncv1.MaintenanceSeal `json:"details"`
}

func (h *Host) probeSyncSpace(ctx context.Context, session *account.Session, binding storage.SyncBinding, initialize bool) (syncv1.SpaceJoinTarget, bool, error) {
	device := h.syncAccountDevice()
	var proof *account.Proof
	var err error
	if initialize {
		proof, _, err = h.account.AuthorizeDevice(ctx, session, device, time.Now())
	} else {
		proof, _, err = h.account.AuthorizeBoundDevice(ctx, session, device, time.Now())
	}
	if err != nil {
		return syncv1.SpaceJoinTarget{}, false, err
	}
	credential, err := proof.EncodeCredential()
	if err != nil {
		return syncv1.SpaceJoinTarget{}, false, err
	}
	defer clear(credential)
	var signed struct{ Token string }
	if err := json.Unmarshal(credential, &signed); err != nil {
		return syncv1.SpaceJoinTarget{}, false, err
	}
	nonce, err := contract.NewID()
	if err != nil {
		return syncv1.SpaceJoinTarget{}, false, err
	}
	probe := syncv1.SpaceJoinProbe{RequiredFeatures: syncv1.CurrentFeatures, Protocol: syncv1.CurrentProtocol, SpaceID: device.DataSpaceID, DeviceID: device.DeviceID, Platform: h.backend, Entitlement: signed.Token, Nonce: nonce}
	if binding.Epoch != "" {
		probe.Epoch = &binding.Epoch
	}
	identity, err := h.root.SyncDeviceIdentity(ctx, h.secrets, nonce, false)
	if err != nil && !errors.Is(err, storage.ErrNotFound) {
		return syncv1.SpaceJoinTarget{}, false, err
	}
	if identity == nil {
		publicKey, signingKey, err := ed25519.GenerateKey(nil)
		if err != nil {
			return syncv1.SpaceJoinTarget{}, false, err
		}
		defer clear(signingKey)
		probe.DevicePublicKey = base64.RawURLEncoding.EncodeToString(publicKey)
		message, err := probe.SigningBytes(binding.ServerKey)
		if err != nil {
			return syncv1.SpaceJoinTarget{}, false, err
		}
		probe.DeviceSignature = base64.RawURLEncoding.EncodeToString(ed25519.Sign(signingKey, message))
	} else {
		probe.DevicePublicKey = identity.PublicKey
		probe.DeviceSignature, err = h.root.SignSpaceJoinProbe(ctx, probe, binding.ServerKey)
		if err != nil {
			return syncv1.SpaceJoinTarget{}, false, err
		}
	}
	request, err := json.Marshal(probe)
	if err != nil {
		return syncv1.SpaceJoinTarget{}, false, err
	}
	var reply struct {
		syncv1.SpaceJoinTarget
		Code string `json:"error"`
	}
	var status int
	var networkError error
	for _, route := range []struct {
		address string
		lan     bool
	}{{binding.Address, true}, {binding.RemoteAddress, false}} {
		address := strings.TrimSuffix(route.address, "/")
		if address == "" || !route.lan && address == binding.Address {
			continue
		}
		client, err := syncHTTP(address, binding.ServerKey, route.lan)
		if err != nil {
			networkError = err
			continue
		}
		link := &syncLink{base: address, client: client}
		status, networkError = link.json(ctx, http.MethodPost, "/space-join", request, &reply)
		client.CloseIdleConnections()
		if networkError == nil {
			break
		}
	}
	if networkError != nil || status == 0 {
		return syncv1.SpaceJoinTarget{}, false, errors.Join(account.ErrUnavailable, networkError)
	}
	if status == http.StatusNotFound {
		return syncv1.SpaceJoinTarget{}, false, nil
	}
	if status != http.StatusOK {
		switch reply.Code {
		case "entitlement_key_retired", "entitlement_key_unknown", "membership_required", "scope_denied", "protocol_version", "device_revoked", "epoch_mismatch", "unauthenticated", "clock_skew":
			return syncv1.SpaceJoinTarget{}, false, &syncv1.ProtocolError{Status: status, Code: reply.Code}
		default:
			return syncv1.SpaceJoinTarget{}, false, errors.New("hub_unreachable")
		}
	}
	if reply.Protocol != syncv1.CurrentProtocol || !reply.RequiredFeatures.Sparse() || !contract.IsID(reply.SpaceID) || !contract.IsID(reply.Epoch) ||
		binding.Epoch != "" && binding.Epoch != reply.Epoch {
		return syncv1.SpaceJoinTarget{}, false, errors.New("hub_invalid_response")
	}
	return reply.SpaceJoinTarget, true, nil
}

func (h *Host) manualSyncEpoch(ctx context.Context, session *account.Session, binding storage.SyncBinding, initialize bool) (string, error) {
	client, err := syncHTTP(binding.Address, binding.ServerKey, true)
	if err != nil {
		return "", err
	}
	defer client.CloseIdleConnections()
	link := &syncLink{base: binding.Address, client: client, binding: binding}
	status, err := link.json(ctx, http.MethodGet, "/pull?afterSeq=0", nil, nil)
	if err != nil || status != http.StatusUnauthorized {
		return "", errors.Join(errors.New("hub_unreachable"), err)
	}
	if initialize {
		if err = h.account.BindDevice(ctx, session, h.syncAccountDevice()); err != nil {
			return "", err
		}
	}
	body, _, err := h.signedSyncHandshake(ctx, binding)
	if err != nil {
		return "", err
	}
	var reply syncHandshakeResult
	status, err = link.json(ctx, http.MethodPost, "/handshake", body, &reply)
	if err != nil {
		return "", err
	}
	if status == http.StatusOK && reply.Protocol == syncv1.CurrentProtocol && reply.RequiredFeatures.Sparse() && reply.SpaceID == h.root.SpaceID() && contract.IsID(reply.Epoch) && reply.Lease != "" {
		return reply.Epoch, nil
	}
	return "", &syncv1.ProtocolError{Status: status, Code: reply.Code}
}

func (h *Host) authenticateSyncLink(ctx context.Context, link *syncLink) (map[string]int, error) {
	body, domains, err := h.signedSyncHandshake(ctx, link.binding)
	if err != nil {
		return nil, err
	}
	var result syncHandshakeResult
	sent := time.Now()
	status, err := link.json(ctx, http.MethodPost, "/handshake", body, &result)
	if err != nil {
		return nil, err
	}
	if status != http.StatusOK {
		if status == http.StatusForbidden && result.Code == "device_retired" {
			if err := h.root.MarkSyncRetired(ctx, link.binding.Epoch, result.Details); err != nil {
				return nil, err
			}
		}
		return nil, &syncv1.ProtocolError{Status: status, Code: result.Code}
	}
	grant := result.Welcome
	if grant.Protocol != syncv1.CurrentProtocol || !grant.RequiredFeatures.Sparse() || grant.SpaceID != h.root.SpaceID() || grant.Epoch != link.binding.Epoch || grant.Lease == "" {
		return nil, storage.ErrIncompatible
	}
	if err := h.leaseWindow(link, grant, sent); err != nil {
		return nil, err
	}
	if grant.Maintenance.Receipt != nil {
		if err := h.root.ConfirmSyncOutgoing(ctx, *grant.Maintenance.Receipt); err != nil {
			return nil, err
		}
	}
	if err := h.root.AcceptSyncSeal(ctx, link.binding.Epoch, grant.Maintenance); err != nil {
		return nil, err
	}
	link.grant = grant
	if grant.Maintenance.Stage == "active" {
		if err := link.negotiate(ctx); err != nil {
			return nil, err
		}
	}
	for domain, version := range domains {
		if grant.Domains[domain] != version {
			delete(domains, domain)
		}
	}
	return domains, nil
}

func (h *Host) runSyncLink(ctx context.Context, binding storage.SyncBinding, backoff *syncBackoff) error {
	boot, _ := ctx.Value(bootKey{}).(*bootRun)
	if !h.relay.noAcceleration.Load() && boot == nil {
		var changed bool
		binding, changed = h.discoverSyncRoutes(ctx, binding)
		if changed {
			return &syncv1.ProtocolError{Status: http.StatusConflict, Code: "epoch_mismatch"}
		}
	} else if h.relay.noAcceleration.Load() {
		binding.Address = ""
	}
	var lastError error
	for _, candidate := range []struct{ address, route string }{{binding.Address, "lan"}, {binding.RemoteAddress, "remote"}} {
		address := strings.TrimSuffix(candidate.address, "/")
		if address == "" || ctx.Err() != nil || candidate.route == "remote" && address == strings.TrimSuffix(binding.Address, "/") {
			continue
		}
		client, err := syncHTTP(address, binding.ServerKey, candidate.route == "lan")
		if err != nil {
			lastError = err
			continue
		}
		link := &syncLink{base: address, client: client, binding: binding}
		timeout := 4 * time.Second
		if boot != nil {
			timeout = 30 * time.Second
		}
		probe, cancel := context.WithTimeout(ctx, timeout)
		status, err := link.json(probe, http.MethodGet, "/pull?afterSeq=0", nil, nil)
		cancel()
		if err != nil || status != http.StatusUnauthorized {
			client.CloseIdleConnections()
			if failureKind(err) == "limited" {
				return err
			}
			lastError = err
			continue
		}
		if boot != nil {
			if !boot.task.claim() {
				client.CloseIdleConnections()
				return context.Canceled
			}
			link.boot = boot
		}
		work := h.syncMetrics.Work(ctx)
		end := syncv1.Measure(work, "handshake")
		domains, err := h.authenticateSyncLink(work, link)
		end()
		if err != nil {
			client.CloseIdleConnections()
			return err
		}
		defer client.CloseIdleConnections()
		if boot != nil {
			return h.bootPull(work, link, domains)
		}
		backoff.authenticated()
		h.setSyncProgress(binding.Epoch, "connected", &link.grant.LatestSeq, false)
		if err := h.root.ReplayHeldSyncEntries(ctx, binding.Epoch, domains); err != nil {
			return err
		}
		h.syncRoute.Store(&syncRouteStatus{epoch: binding.Epoch, route: candidate.route, address: address})
		if link.grant.Maintenance.Stage != "active" {
			if err := h.syncPull(ctx, link, domains, nil); err != nil {
				return err
			}
			return &syncv1.ProtocolError{Status: http.StatusLocked, Code: "sync_switch_pending", Retryable: true}
		}
		return h.syncConnected(ctx, link, domains, backoff)
	}
	return errors.Join(account.ErrUnavailable, lastError)
}

func (h *Host) signedSyncHandshake(ctx context.Context, binding storage.SyncBinding) ([]byte, map[string]int, error) {
	session, err := h.hubDeviceSession(ctx, true, h.entitledAccountFor)
	if err != nil {
		return nil, nil, err
	}
	if binding.AccountID != session.AccountID() {
		return nil, nil, storage.ErrForbidden
	}
	proof, _, err := h.account.AuthorizeBoundDevice(ctx, session, h.syncAccountDevice(), time.Now())
	if err != nil {
		return nil, nil, err
	}
	credential, err := proof.EncodeCredential()
	if err != nil {
		return nil, nil, err
	}
	defer clear(credential)
	var signed struct{ Token string }
	if err = json.Unmarshal(credential, &signed); err != nil {
		return nil, nil, err
	}
	var after syncv1.Sequence
	var epoch *string
	if binding.Epoch != "" {
		epoch = &binding.Epoch
		after, err = h.root.SyncAfterSeq(ctx, binding.Epoch)
		if err != nil {
			return nil, nil, err
		}
	}
	nonce, err := contract.NewID()
	if err != nil {
		return nil, nil, err
	}
	domains := h.root.SyncDomains()
	position, err := h.root.SyncMaintenancePosition(ctx, binding.Epoch, after)
	if err != nil {
		return nil, nil, err
	}
	request := syncv1.Handshake{RequiredFeatures: syncv1.CurrentFeatures, Protocol: syncv1.CurrentProtocol, Position: position, SpaceID: h.root.SpaceID(), DeviceID: h.root.DeviceID(), Platform: h.backend, Epoch: epoch, AfterSeq: after, Domains: domains, Entitlement: signed.Token, Nonce: nonce}
	identity, err := h.root.SyncDeviceIdentity(ctx, h.secrets, nonce, true)
	if err != nil {
		return nil, nil, err
	}
	request.DevicePublicKey = identity.PublicKey
	request.DeviceSignature, err = h.root.SignSyncHandshake(ctx, request, binding.ServerKey)
	if err != nil {
		return nil, nil, err
	}
	body, err := json.Marshal(request)
	if err != nil {
		return nil, nil, err
	}
	return body, domains, nil
}

func openSyncFeed(ctx context.Context, link *syncLink, notify chan<- struct{}) (context.CancelFunc, <-chan struct{}, error) {
	life, cancel := context.WithDeadline(ctx, link.deadline)
	response, err := link.request(life, http.MethodGet, "/events", nil, 0, "")
	if err != nil {
		cancel()
		return nil, nil, err
	}
	if response.StatusCode != http.StatusOK {
		response.Body.Close()
		cancel()
		return nil, nil, responseFailure(response)
	}
	closed := make(chan struct{})
	go func() {
		defer close(closed)
		defer response.Body.Close()
		scanner := bufio.NewScanner(response.Body)
		scanner.Buffer(make([]byte, 1024), 4096)
		for scanner.Scan() {
			if strings.HasPrefix(scanner.Text(), "data: ") {
				select {
				case notify <- struct{}{}:
				default:
				}
			}
		}
	}()
	return cancel, closed, nil
}

func (h *Host) syncPush(ctx context.Context, link *syncLink) (bool, error) {
	n, err := h.sendWindow(ctx, link, syncv1.MaxPushFrames)
	return n > 0, err
}

func (h *Host) uploadSyncBlob(ctx context.Context, link *syncLink, peer syncv1.Peer, ref syncv1.BlobRef) error {
	stream, size, err := h.root.SyncGetBlob(ctx, peer, ref.SHA256)
	if err != nil {
		return err
	}
	defer stream.Close()
	if size != int64(ref.Bytes) {
		return storage.ErrExternal
	}
	call, cancel := context.WithTimeout(ctx, 45*time.Second)
	defer cancel()
	reply, err := link.request(call, http.MethodPut, "/blobs/"+ref.SHA256, stream, size, "application/octet-stream")
	if err != nil {
		return err
	}
	reply.Body.Close()
	if reply.StatusCode != http.StatusCreated && reply.StatusCode != http.StatusNoContent {
		return responseFailure(reply)
	}
	return nil
}

func (h *Host) syncPull(ctx context.Context, link *syncLink, domains map[string]int, turn *syncSlice) error {
	continuing := false
	defer func() {
		if !continuing || ctx.Err() != nil {
			h.background.setRemotePull(false)
		}
	}()
	after, err := h.root.SyncAfterSeq(ctx, link.binding.Epoch)
	if err != nil {
		return err
	}
	peer := syncv1.Peer{DeviceID: h.root.DeviceID(), Epoch: link.binding.Epoch}
	for ctx.Err() == nil {
		var reply struct {
			syncv1.Page
			BaselineToken string `json:"baselineToken"`
			Code          string `json:"error"`
		}
		status := http.StatusOK
		var prefetched storage.SyncPage
		if turn != nil && turn.remainder != nil && turn.remainder.link == link && turn.remainder.after == after {
			reply.Page = turn.remainder.page
			prefetched = turn.remainder.prefetched
		} else {
			limit := 64
			if link.boot != nil {
				if after >= link.boot.target {
					return nil
				}
				limit = int(min(64, link.boot.target-after))
			}
			status, err = link.exchange(ctx, http.MethodGet, "/pull?afterSeq="+strconv.FormatInt(int64(after), 10)+"&limit="+strconv.Itoa(limit), nil, &reply, true)
		}
		if turn != nil && turn.remainder != nil {
			*turn.remainder = syncRemainder{}
		}
		if err != nil {
			return err
		}
		if status == http.StatusGone && reply.BaselineToken != "" {
			if link.boot != nil && !link.boot.required {
				return errBootBackground
			}
			if err := h.syncBaseline(ctx, link, peer, reply.BaselineToken, domains); err != nil {
				return err
			}
			next, err := h.root.SyncAfterSeq(ctx, link.binding.Epoch)
			if err != nil || next <= after {
				return errors.Join(storage.ErrIncompatible, err)
			}
			after = next
			if turn.advance(ctx) {
				return ctx.Err()
			}
			continue
		}
		if status != http.StatusOK || reply.Epoch != peer.Epoch {
			if reply.Code != "" {
				return &syncv1.ProtocolError{Status: status, Code: reply.Code}
			}
			return account.ErrUnavailable
		}
		if link.boot != nil && reply.NextAfterSeq > link.boot.target {
			return storage.ErrIncompatible
		}
		if reply.HasMore && len(reply.Entries) == 0 || reply.NextAfterSeq != after+syncv1.Sequence(len(reply.Entries)) {
			return storage.ErrIncompatible
		}
		h.setSyncProgress(peer.Epoch, "pull", &reply.LatestSeq, false)
		if reply.HasMore || len(reply.Entries) > 1 {
			h.background.setRemotePull(true)
		}
		for index := 0; index < len(reply.Entries); {
			if len(prefetched) == 0 {
				page, refs, err := storage.DecodeSyncPage(ctx, reply.Entries[index:], after+1)
				if err != nil {
					return err
				}
				if link.boot != nil && !link.boot.required {
					for _, ref := range refs {
						link.boot.bytes += int64(ref.Bytes)
						if link.boot.bytes > 1<<20 {
							return errBootBackground
						}
					}
				}
				if err := h.downloadSyncBlobs(ctx, link, peer, refs); err != nil {
					return err
				}
				prefetched = page
			}
			end := len(prefetched)
			if turn != nil {
				end = min(end, max(1, 16-turn.count))
			}
			n, err := h.root.ApplySyncPage(ctx, peer.Epoch, prefetched[:end], domains, nil)
			if err != nil {
				return err
			}
			prefetched = prefetched[n:]
			index += n
			after += syncv1.Sequence(n)
			if link.boot != nil {
				link.boot.task.advance("", 0, int64(n))
			}
			if turn != nil {
				turn.count += n - 1
			}
			if turn.advance(ctx) {
				continuing = index < len(reply.Entries) || reply.HasMore
				if turn.remainder != nil && index < len(reply.Entries) {
					reply.Entries = reply.Entries[index:]
					*turn.remainder = syncRemainder{link, after, reply.Page, prefetched}
				}
				return ctx.Err()
			}
		}
		if after != reply.NextAfterSeq {
			return storage.ErrIncompatible
		}
		if !reply.HasMore {
			return nil
		}
	}
	return ctx.Err()
}

func (h *Host) syncBaseline(ctx context.Context, link *syncLink, peer syncv1.Peer, baseline string, domains map[string]int) error {
	var sequence syncv1.Sequence
	var all []syncv1.Entity
	path := "/pull?baselineToken=" + url.QueryEscape(baseline)
	request := path
	for {
		var reply syncv1.BaselinePage
		status, err := link.exchange(ctx, http.MethodGet, request, nil, &reply, true)
		if err != nil || status != http.StatusOK || reply.Epoch != peer.Epoch || sequence != 0 && sequence != reply.CheckpointSeq {
			return errors.Join(account.ErrUnavailable, err)
		}
		sequence = reply.CheckpointSeq
		if len(all)+len(reply.Entities) > 100000 {
			return storage.ErrBodyTooLarge
		}
		for _, entity := range reply.Entities {
			if err := h.downloadSyncBlobs(ctx, link, peer, entity.References()); err != nil {
				return err
			}
		}
		if err := h.root.StageSyncBaseline(ctx, peer.Epoch, reply.Entities); err != nil {
			return err
		}
		all = append(all, reply.Entities...)
		if reply.NextPageToken == nil {
			return h.root.ApplySyncBaseline(ctx, peer.Epoch, sequence, all, domains)
		}
		request = path + "&pageToken=" + url.QueryEscape(*reply.NextPageToken)
	}
}

func (h *Host) downloadSyncBlobs(ctx context.Context, link *syncLink, peer syncv1.Peer, refs []syncv1.BlobRef) error {
	if len(refs) == 0 {
		return nil
	}
	refs, err := uniqueBlobs(refs)
	if err != nil {
		return err
	}
	missing, err := h.root.SyncMissing(ctx, peer, refs)
	if err != nil {
		return err
	}
	if err := transferBlobs(ctx, missing, func(ctx context.Context, ref syncv1.BlobRef) error {
		call, cancel := context.WithTimeout(ctx, 45*time.Second)
		response, err := link.request(call, http.MethodGet, "/blobs/"+ref.SHA256, nil, 0, "")
		if err != nil {
			cancel()
			return err
		}
		if response.StatusCode != http.StatusOK || response.ContentLength != int64(ref.Bytes) {
			response.Body.Close()
			cancel()
			if response.StatusCode != http.StatusOK {
				return responseFailure(response)
			}
			return storage.ErrIncompatible
		}
		err = h.root.StageSyncDownload(call, peer, ref, response.Body)
		response.Body.Close()
		cancel()
		return err
	}); err != nil {
		return err
	}
	return h.root.PromoteReceivedSyncBlobs(ctx, peer, refs)
}
