package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"os"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (h *Host) hubConnectionDefinitions() []broker.Definition {
	definitions := h.syncMaintenanceDefinitions()
	for _, operation := range []string{"status.read", "connection.read", "connection.write", "connection.join", "connection.rebind.preflight", "connection.rebind", "connection.pause", "connection.check", "devices.list", "authority.enable", "devices.members", "devices.approve", "devices.revoke", "devices.rename"} {
		mode := "write"
		if operation == "status.read" || operation == "connection.read" || operation == "devices.list" || operation == "devices.members" {
			mode = "read"
		}
		definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.sync." + operation, DomainOperationKey: mode}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			return h.syncControlCall(ctx, operation, input)
		}})
	}
	return definitions
}

type syncConnectionInput struct {
	Diagnostics bool    `json:"diagnostics,omitempty"`
	Context     string  `json:"context"`
	DeviceID    string  `json:"deviceId,omitempty"`
	Paused      *bool   `json:"paused,omitempty"`
	Enabled     *bool   `json:"enabled,omitempty"`
	Address     string  `json:"address,omitempty"`
	ServerKey   string  `json:"serverKey,omitempty"`
	DisplayName *string `json:"displayName,omitempty"`
	Generation  string  `json:"generation,omitempty"`
	PlanID      string  `json:"planId,omitempty"`
	SealPending bool    `json:"sealPending,omitempty"`
}

func (h *Host) syncControlCall(ctx context.Context, operation string, input json.RawMessage) (any, error) {
	var request syncConnectionInput
	if len(input) > 2048 || contract.Decode(input, &request) != nil {
		return nil, errors.New("invalid_argument")
	}
	if request.Diagnostics && operation != "status.read" {
		return nil, errors.New("invalid_argument")
	}
	if request.Context != h.catalogContext {
		return nil, storage.ErrConflict
	}
	if err := h.current(ctx); err != nil {
		return nil, err
	}
	if operation == "status.read" {
		if !h.snapshotAccess(ctx) {
			return nil, storage.ErrForbidden
		}
		status, err := h.root.TransactionStatus(ctx)
		if err != nil || !request.Diagnostics {
			return status, err
		}
		progress, err := h.readSyncProgress(ctx)
		if err != nil {
			return nil, err
		}
		return struct {
			storage.TransactionStatus
			Diagnostics map[string]any `json:"diagnostics"`
		}{status, map[string]any{"progress": progress, "metrics": h.syncMetrics.Snapshot()}}, nil
	}
	if operation == "connection.read" {
		return h.syncConnectionResult(ctx)
	}
	if operation != "devices.list" && operation != "devices.members" {
		if err := h.write(ctx); err != nil {
			return nil, err
		}
	}
	if operation == "connection.pause" || operation == "connection.check" {
		h.syncNetworkMu.Lock()
		binding, err := h.root.ReadSyncBinding(ctx)
		if err != nil || binding == nil || binding.Role != "client" {
			h.syncNetworkMu.Unlock()
			return nil, errors.Join(storage.ErrNotFound, err)
		}
		if operation == "connection.pause" {
			if request.Paused == nil {
				h.syncNetworkMu.Unlock()
				return nil, errors.New("invalid_argument")
			}
			binding.Paused = *request.Paused
			err = h.root.ConfigureSyncBinding(ctx, *binding)
			if err == nil && binding.Paused {
				h.syncMetrics.Add("cancel.paused", 1)
				if h.syncLinkCancel != nil {
					h.syncLinkCancel()
				}
				h.syncRoute.Store(nil)
			}
		}
		h.syncNetworkMu.Unlock()
		if err != nil {
			return nil, err
		}
		if !binding.Paused {
			if access, err := h.entitledAccountFor(ctx); err == nil {
				h.resumeAccountSync(access.life)
				h.wakeSync()
			}
		}
		return h.syncConnectionResult(ctx)
	}
	if operation == "connection.write" || operation == "connection.join" || strings.HasPrefix(operation, "connection.rebind") {
		h.spaceJoinMu.Lock()
		defer h.spaceJoinMu.Unlock()
	}
	session, err := h.hubDeviceSession(ctx, false, h.entitledAccountFor)
	if err != nil {
		return nil, err
	}
	switch operation {
	case "connection.rebind.preflight":
		return h.previewSavedHubRebind(ctx, session)
	case "connection.rebind":
		return h.confirmHubRebind(ctx, session, request)
	case "devices.list", "connection.write", "connection.join":
		joining := operation == "connection.join"
		if joining && request.DeviceID == "" && request.Address == "" && request.ServerKey == "" {
			binding, err := h.root.ReadSyncBinding(ctx)
			if err != nil {
				return nil, err
			}
			if binding == nil || binding.Role != "client" || binding.AccountID != session.AccountID() {
				return nil, storage.ErrForbidden
			}
			return h.connectOrJoinSpace(ctx, session, *binding, true)
		}
		if operation != "devices.list" && (request.Address != "" || request.ServerKey != "") {
			if request.DeviceID != "" {
				return nil, errors.New("invalid_argument")
			}
			return h.connectOrJoinSpace(ctx, session, storage.SyncBinding{Role: "client", AccountID: session.AccountID(), Address: strings.TrimSuffix(strings.TrimSpace(request.Address), "/"), ServerKey: strings.ToLower(strings.TrimSpace(request.ServerKey))}, joining)
		}
		devices, err := h.account.HubDevices(ctx, session)
		if err != nil {
			return nil, err
		}
		items := make([]map[string]any, 0, len(devices))
		for _, device := range devices {
			available := device.Location != nil && contract.IsID(device.Location.Identity) && syncv1.ValidDigest(device.Location.ServerKey)
			item := map[string]any{"id": device.ID, "displayName": device.DisplayName, "platform": device.Platform, "lastSeenAt": device.LastSeenAt, "available": available}
			if device.Location != nil {
				item["address"], item["serverKey"], item["remoteAddress"] = device.Location.Address, device.Location.ServerKey, device.RemoteAddress
			}
			items = append(items, item)
			if operation != "devices.list" && request.DeviceID == device.ID && available {
				return h.connectOrJoinSpace(ctx, session, storage.SyncBinding{Role: "client", AccountID: session.AccountID(), Address: strings.TrimSuffix(device.Location.Address, "/"), RemoteAddress: device.RemoteAddress, ServerKey: device.Location.ServerKey, Epoch: device.Location.Identity, DeviceID: device.ID}, joining)
			}
		}
		if operation != "devices.list" {
			return nil, storage.ErrNotFound
		}
		return items, nil
	case "authority.enable":
		return h.configureSyncAuthority(ctx, session, request.Enabled == nil || *request.Enabled)
	case "devices.members", "devices.approve", "devices.revoke", "devices.rename":
		binding, err := h.root.ReadSyncBinding(ctx)
		if err != nil {
			return nil, err
		}
		server := h.syncService.Load()
		if server == nil || binding == nil || binding.Role != "hub" || binding.AccountID != session.AccountID() || server.key != binding.ServerKey {
			return nil, storage.ErrForbidden
		}
		if operation == "devices.members" {
			return h.syncMemberList(ctx, binding)
		}
		if operation == "devices.rename" {
			if request.DisplayName == nil {
				return nil, errors.New("invalid_argument")
			}
			if err := h.root.RenameSyncMember(ctx, binding.Epoch, request.DeviceID, *request.DisplayName); err != nil {
				return nil, err
			}
			return h.syncMemberList(ctx, binding)
		}
		if operation == "devices.approve" {
			if !contract.IsID(request.Generation) {
				return nil, errors.New("invalid_argument")
			}
			err = h.root.ReapproveSyncMember(ctx, binding.Epoch, request.DeviceID, request.Generation)
		} else {
			err = h.root.SetSyncMember(ctx, request.DeviceID, syncv1.ApprovalCandidate{}, true)
		}
		if err != nil {
			return nil, err
		}
		server.Notify()
		return h.syncMemberList(ctx, binding)
	default:
		return nil, storage.ErrNotFound
	}
}
func (h *Host) connectOrJoinSpace(ctx context.Context, session *account.Session, binding storage.SyncBinding, requireProbe bool) (any, error) {
	if h.root.SpaceJoinPending() {
		return h.syncConnectionResult(ctx)
	}
	if !contract.ValidServiceOrigin(binding.Address) || !syncv1.ValidDigest(binding.ServerKey) {
		return nil, errors.New("invalid_argument")
	}
	current, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return nil, err
	}
	if current != nil && (current.Role != "client" || current.AccountID != binding.AccountID) {
		return nil, storage.ErrConflict
	}
	target, found, err := h.probeSyncSpace(ctx, session, binding, current == nil)
	var probeError *syncv1.ProtocolError
	if current != nil && !requireProbe && binding.Epoch != "" && errors.As(err, &probeError) && probeError.Code == "epoch_mismatch" {
		binding.Epoch = ""
		target, found, err = h.probeSyncSpace(ctx, session, binding, false)
	}
	if err != nil {
		var problem *syncv1.ProtocolError
		if errors.As(err, &problem) {
			return h.spaceJoinResult(ctx, problem.Code)
		}
		return nil, err
	}
	if !found && (requireProbe || current != nil && (binding.ServerKey != current.ServerKey || binding.Epoch != "" && binding.Epoch != current.Epoch)) {
		return h.spaceJoinResult(ctx, "protocol_version")
	}
	if !found {
		epoch, err := h.manualSyncEpoch(ctx, session, binding, false)
		if err != nil {
			var problem *syncv1.ProtocolError
			if errors.As(err, &problem) {
				return h.spaceJoinResult(ctx, problem.Code)
			}
			return nil, err
		}
		if binding.Epoch != "" && binding.Epoch != epoch {
			return h.spaceJoinResult(ctx, "epoch_mismatch")
		}
		target = syncv1.SpaceJoinTarget{SpaceID: h.root.SpaceID(), Epoch: epoch}
	}
	if target.SpaceID == h.root.SpaceID() {
		binding.Epoch = target.Epoch
		if current != nil && (current.Epoch != binding.Epoch || current.ServerKey != binding.ServerKey) {
			return h.previewHubRebind(ctx, *current, binding)
		}
		return h.bindSyncConnection(ctx, session, binding.Address, binding.RemoteAddress, binding.ServerKey, binding.Epoch, binding.DeviceID)
	}
	if err := h.root.CheckEmptyForSpaceJoin(ctx); err != nil {
		if errors.Is(err, storage.ErrSpaceNotEmpty) {
			return h.spaceJoinResult(ctx, "space_not_empty")
		}
		return nil, err
	}
	deviceID, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	device := h.syncAccountDevice()
	device.DeviceID, device.DataSpaceID = deviceID, target.SpaceID
	if err := h.account.BindDevice(ctx, session, device); err != nil {
		return nil, err
	}
	binding.Epoch, binding.Paused = target.Epoch, false
	if err := h.root.AdoptEmptySpace(ctx, target.SpaceID, deviceID, h.account.Origin(), binding); err != nil {
		if errors.Is(err, storage.ErrSpaceNotEmpty) {
			return h.spaceJoinResult(ctx, "space_not_empty")
		}
		return nil, err
	}
	h.syncNetworkMu.Lock()
	if h.syncLinkCancel != nil {
		h.syncLinkCancel()
	}
	h.syncNetworkMu.Unlock()
	return h.syncConnectionResult(ctx)
}

func (h *Host) spaceJoinResult(ctx context.Context, code string) (any, error) {
	result, err := h.syncConnectionResult(ctx)
	if err != nil {
		return nil, err
	}
	state := result.(map[string]any)
	state["errorCode"], state["joinRejected"] = code, true
	state["state"] = "needs_attention"
	return state, nil
}

func (h *Host) bindSyncConnection(ctx context.Context, session *account.Session, address, remote, pin, epoch, deviceID string) (any, error) {
	if !contract.ValidServiceOrigin(address) || !syncv1.ValidDigest(pin) {
		return nil, errors.New("invalid_argument")
	}
	binding := storage.SyncBinding{Role: "client", AccountID: session.AccountID(), Epoch: epoch, Address: address, RemoteAddress: remote, ServerKey: pin, DeviceID: deviceID}
	current, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return nil, err
	}
	if current != nil && (current.Role != "client" || current.AccountID != binding.AccountID || current.ServerKey != pin || epoch != "" && current.Epoch != epoch) {
		return nil, storage.ErrConflict
	}
	if epoch == "" {
		binding.Epoch, err = h.manualSyncEpoch(ctx, session, binding, current == nil)
	} else if current == nil {
		err = h.account.BindDevice(ctx, session, h.syncAccountDevice())
	}
	if err != nil {
		return nil, err
	}
	h.syncNetworkMu.Lock()
	current, err = h.root.ReadSyncBinding(ctx)
	if err == nil {
		if current != nil {
			binding.Paused, binding.DeviceID = current.Paused, current.DeviceID
			if binding.RemoteAddress == "" {
				binding.RemoteAddress = current.RemoteAddress
			}
		}
		err = h.root.ConfigureSyncBinding(ctx, binding)
		if err == nil && h.syncLinkCancel != nil {
			h.syncLinkCancel()
			h.syncRoute.Store(nil)
		}
	}
	h.syncNetworkMu.Unlock()
	if err != nil {
		return nil, err
	}
	if access, err := h.entitledAccountFor(ctx); err == nil {
		h.resumeAccountSync(access.life)
		h.wakeSync()
	}
	return h.syncConnectionResult(ctx)
}

func (h *Host) configureSyncAuthority(ctx context.Context, session *account.Session, enabled bool) (any, error) {
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return nil, err
	}
	if binding != nil && (binding.Role != "hub" || binding.AccountID != session.AccountID() || binding.Issuer == "") {
		return nil, storage.ErrConflict
	}
	var pin string
	if h.hubHost != nil {
		if !enabled {
			if binding == nil {
				return nil, storage.ErrNotFound
			}
			if _, err = h.root.EmbeddedHubPreferences(ctx, &enabled, binding.AccountID, false); err != nil {
				return nil, err
			}
			if err = h.refreshEmbeddedHub(ctx); err != nil {
				return nil, err
			}
			return h.syncConnectionResult(ctx)
		}
		preferences, err := h.root.EmbeddedHubPreferences(ctx, nil, "", true)
		if err != nil {
			return nil, err
		}
		pin, err = h.embeddedHubServerKey(ctx, preferences)
		if err != nil {
			return nil, err
		}
	} else {
		authority := h.syncService.Load()
		if !enabled || authority == nil {
			return nil, storage.ErrForbidden
		}
		pin = authority.key
	}
	if binding != nil && binding.ServerKey != pin {
		return nil, storage.ErrConflict
	}
	if binding == nil {
		epoch, err := contract.NewID()
		if err != nil {
			return nil, err
		}
		proof, _, err := h.account.AuthorizeDevice(ctx, session, h.syncAccountDevice(), time.Now())
		if err != nil {
			return nil, err
		}
		current := storage.SyncBinding{Role: "hub", AccountID: session.AccountID(), Epoch: epoch, ServerKey: pin, Issuer: proof.Claims().Issuer}
		if err = h.root.ConfigureSyncBinding(ctx, current); err != nil {
			return nil, err
		}
		key := proof.TrustedKey()
		h.syncSigningKey.Store(&key)
	}
	nonce, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	identity, err := h.root.SyncDeviceIdentity(ctx, h.secrets, nonce, true)
	if err != nil {
		return nil, err
	}
	if err = h.root.SetSyncMember(ctx, h.root.DeviceID(), syncv1.ApprovalCandidate{PublicKey: identity.PublicKey, Platform: h.backend}, false); err != nil {
		return nil, err
	}
	if h.hubHost != nil {
		if _, err = h.root.EmbeddedHubPreferences(ctx, &enabled, session.AccountID(), false); err != nil {
			return nil, err
		}
		if err = h.refreshEmbeddedHub(ctx); err != nil {
			return nil, err
		}
	} else if authority := h.syncService.Load(); authority != nil {
		authority.Notify()
	}
	return h.syncConnectionResult(ctx)
}

func (h *Host) syncAccountDevice() account.Device {
	name, err := os.Hostname()
	if err != nil || name == "" {
		name = "Reeflat"
	}
	return account.Device{DeviceID: h.root.DeviceID(), DataSpaceID: h.root.SpaceID(), DisplayName: name, Platform: h.backend}
}

func (h *Host) syncConnectionResult(ctx context.Context) (any, error) {
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return nil, err
	}
	state := map[string]any{"state": "saved_local", "role": "local", "location": nil, "pendingCount": 0,
		"activeRoute": "offline", "paused": false, "lastConfirmedAt": nil, "address": "", "errorCode": "", "canEnable": h.hubHost != nil && h.account != nil && h.secrets != nil || h.syncService.Load() != nil, "canToggle": h.hubHost != nil, "hostEnabled": false}
	state["platform"] = h.backend
	state["spaceJoinPending"] = h.root.SpaceJoinPending()
	if binding == nil {
		state["canJoinEmptySpace"] = h.root.CheckEmptyForSpaceJoin(ctx) == nil
		return state, nil
	}
	state["role"], state["paused"] = binding.Role, binding.Paused
	if binding.Role == "hub" {
		binding.DeviceID = h.root.DeviceID()
		state["serverKey"] = binding.ServerKey
		state["hostEnabled"] = true
		if h.hubHost != nil {
			preferences, err := h.root.EmbeddedHubPreferences(ctx, nil, "", false)
			if err != nil {
				return nil, err
			}
			state["hostEnabled"] = preferences.Enabled
			if preferences.Enabled {
				if failure := h.hubHost.failure.Load(); failure != nil {
					state["errorCode"] = *failure
				}
			}
		}
		if authority := h.syncService.Load(); authority != nil && authority.key == binding.ServerKey {
			binding.Address = authority.address
			state["address"], state["activeRoute"] = binding.Address, "lan"
			address, err := h.root.ServiceRemoteAddress(ctx, h.device, nil, "")
			if err != nil {
				return nil, err
			}
			binding.RemoteAddress = address
		}
	}
	state["location"] = map[string]string{"address": binding.Address, "remoteAddress": binding.RemoteAddress, "deviceId": binding.DeviceID, "identity": binding.Epoch}
	progress, err := h.root.SyncProgress(ctx, binding.Epoch)
	if err != nil {
		return nil, err
	}
	state["pendingCount"] = progress.Pending
	if progress.LastConfirmed > 0 {
		state["lastConfirmedAt"] = time.UnixMilli(progress.LastConfirmed).UTC()
		state["state"] = "confirmed_hub"
	}
	if binding.Role == "hub" && state["hostEnabled"] == false {
		state["state"] = "saved_local"
	}
	if progress.Pending > 0 {
		state["state"] = "pending_sync"
	}
	if route := h.syncRoute.Load(); binding.Role == "client" && !binding.Paused && route != nil && route.epoch == binding.Epoch {
		state["activeRoute"], state["address"], state["errorCode"] = route.route, route.address, route.issue
		if route.issue != "" && (progress.Pending > 0 || route.issue != "connection_unavailable") {
			state["state"] = "needs_attention"
		}
	}
	if access := h.syncAccount.Load(); access == nil || access.id != binding.AccountID || access.life == nil {
		state["activeRoute"], state["address"], state["errorCode"] = "offline", "", "unauthenticated"
		state["state"] = "needs_attention"
	}
	if progress.Attention || state["errorCode"] != "" {
		state["state"] = "needs_attention"
	}
	state["canJoinEmptySpace"] = state["errorCode"] == "scope_denied" && h.root.CheckEmptyForSpaceJoin(ctx) == nil
	return state, nil
}

func syncMemberLabel(name, platform, id string) string {
	if name != "" {
		return name
	}
	labels := map[string]string{"docker": "Docker", "windows": "Windows", "android": "Android", "linux": "Linux", "darwin": "macOS", "macos": "macOS"}
	label := labels[platform]
	if label == "" {
		label = "Reeflat"
	}
	return label + " · " + id[len(id)-6:]
}

func (h *Host) syncMemberList(ctx context.Context, binding *storage.SyncBinding) (any, error) {
	members, err := h.root.SyncMembers(ctx, binding.Epoch)
	if err != nil {
		return nil, err
	}
	items := make([]map[string]any, 0, len(members))
	for _, member := range members {
		if member.Current {
			member.Platform = h.backend
		}
		status := "approved"
		if member.Revoked {
			status = "revoked"
		}
		item := map[string]any{"id": member.DeviceID, "displayName": syncMemberLabel(member.DisplayName, member.Platform, member.DeviceID), "status": status, "current": member.Current, "name": member.DisplayName}
		if member.Revoked {
			item["generation"] = member.Generation
		}
		items = append(items, item)
	}
	return items, nil
}

type syncAuthority struct {
	*syncv1.Server
	address string
	key     string
	cancel  context.CancelFunc
	done    chan struct{}
}

func (h *Host) EnableSyncAuthority(address, serverKey string) {
	_, _ = h.startSyncAuthority(address, serverKey)
}

func (h *Host) startSyncAuthority(address, serverKey string) (*syncAuthority, error) {
	if h.closed.Load() || h.lanLife.Err() != nil || h.account == nil || h.secrets == nil ||
		!contract.ValidServiceOrigin(address) || !syncv1.ValidDigest(serverKey) {
		return nil, storage.ErrForbidden
	}
	server, err := syncv1.NewServer(h.root, h.syncAuthorityTrust, h.root.SyncHubMember)
	if err != nil {
		return nil, err
	}
	life, cancel := context.WithCancel(context.Background())
	server.Metrics = &h.syncMetrics
	authority := &syncAuthority{Server: server, address: address, key: serverKey, cancel: cancel, done: make(chan struct{})}
	if !h.syncService.CompareAndSwap(nil, authority) {
		cancel()
		return nil, storage.ErrConflict
	}
	go func() {
		defer close(authority.done)
		h.syncAuthorityMaintenance(life, authority)
	}()
	return authority, nil
}

func (h *Host) stopSyncAuthority(authority *syncAuthority) {
	if authority != nil && h.syncService.CompareAndSwap(authority, nil) {
		authority.cancel()
		<-authority.done
	}
}

func (h *Host) ServeSync(w http.ResponseWriter, r *http.Request) {
	authority := h.syncService.Load()
	if authority == nil || h.closed.Load() || h.lanLife.Err() != nil {
		http.NotFound(w, r)
		return
	}
	authority.ServeHTTP(w, r)
}

func (h *Host) syncAuthorityTrust(ctx context.Context) (syncv1.Trust, error) {
	authority := h.syncService.Load()
	if authority == nil || h.account == nil || h.closed.Load() {
		return syncv1.Trust{}, storage.ErrForbidden
	}
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return syncv1.Trust{}, err
	}
	active, err := h.entitledAccountFor(ctx)
	if err != nil || binding == nil || binding.Role != "hub" || binding.Issuer == "" ||
		active.id != binding.AccountID || binding.ServerKey != authority.key {
		return syncv1.Trust{}, storage.ErrForbidden
	}
	key := h.syncSigningKey.Load()
	if key == nil {
		return syncv1.Trust{}, account.ErrUnavailable
	}
	return syncv1.Trust{SpaceID: h.root.SpaceID(), AccountID: binding.AccountID, Epoch: binding.Epoch, ServerKey: binding.ServerKey, Issuer: binding.Issuer, EntitlementKey: *key}, nil
}

func (h *Host) syncAuthorityMaintenance(ctx context.Context, authority *syncAuthority) {
	changes, stop, err := h.root.ObserveState()
	if err != nil {
		return
	}
	defer stop()
	presenceLife, stopPresence := context.WithCancel(ctx)
	presenceDone := make(chan struct{})
	defer func() { stopPresence(); <-presenceDone }()
	go func() {
		defer close(presenceDone)
		timer := time.NewTimer(0)
		defer timer.Stop()
		for presenceLife.Err() == nil {
			select {
			case <-presenceLife.Done():
				return
			case <-timer.C:
				if _, done := h.root.UpdateGate.Enter(presenceLife, false); done != nil {
					h.refreshSyncAuthority(presenceLife, authority)
					done()
				}
				timer.Reset(30 * time.Second)
			}
		}
	}()
	for ctx.Err() == nil {
		select {
		case <-ctx.Done():
			return
		case _, open := <-changes:
			h.syncMetrics.Add("observer.wake", 1)
			if !open {
				return
			}
			done := h.root.UpdateGate.AwaitAdmission(ctx)
			if done == nil {
				return
			}
			binding, err := h.root.ReadSyncBinding(ctx)
			if err == nil && binding != nil && binding.Role == "hub" && binding.ServerKey == authority.key {
				_ = h.root.PublishSyncPending(ctx, binding.Epoch)
				authority.Notify()
			}
			done()
		}
	}
}

func (h *Host) refreshSyncAuthority(ctx context.Context, authority *syncAuthority) {
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil || binding == nil || binding.Role != "hub" || binding.ServerKey != authority.key || h.syncService.Load() != authority {
		return
	}
	call, cancel := context.WithTimeout(ctx, 8*time.Second)
	defer cancel()
	session, err := h.hubDeviceSession(call, true, h.entitledAccountFor)
	if err != nil || session.AccountID() != binding.AccountID {
		return
	}
	if key, err := h.account.EntitlementKey(call); err == nil {
		h.syncSigningKey.Store(&key)
	}
	remote, _ := h.root.ServiceRemoteAddress(call, h.device, nil, "")
	location := contract.HubLocation{Address: authority.address, Identity: binding.Epoch, ServerKey: binding.ServerKey}
	if ctx.Err() == nil && h.lanLife.Err() == nil && h.syncService.Load() == authority && location.ValidateAdvertisement() == nil {
		_ = h.account.PublishHubPresence(call, session, location, remote)
	}
	_ = h.root.PublishSyncPending(ctx, binding.Epoch)
	if err := h.root.ChangeSyncMaintenance(ctx, binding.Epoch, "seal", "", ""); err == nil {
		if review, err := h.root.ReviewSyncMaintenance(ctx); err == nil && review.Stage == "active" {
			_ = h.root.CompactSync(ctx, binding.Epoch, time.Now())
		}
	}
	_ = h.root.ReapSyncBlobs(time.Now())
}
