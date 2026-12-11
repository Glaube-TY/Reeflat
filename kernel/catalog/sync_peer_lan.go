package catalog

import (
	"bytes"
	"context"
	"io"
	"net/http"
	"net/netip"
	"net/url"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/lanpeer"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
)

type peerLAN struct {
	address     syncpeer.LANAddress
	accountLife context.Context
	server      *lanpeer.Server
	stop        func()
	discovery   *lanpeer.Discovery
	notice      atomic.Pointer[string]
	mu          sync.Mutex
	discovered  map[string]syncpeer.LANPresence
}

func (h *Host) wakePeerSync() {
	select {
	case h.relay.wake <- struct{}{}:
	default:
	}
}

func (h *Host) SetHostedPeerAddress(address, key string) {
	endpoint, err := url.Parse(address)
	if err != nil || endpoint.Scheme != "https" {
		return
	}
	location := syncpeer.LANAddress{Address: endpoint.Host, ServerKey: key}
	if _, err := location.Endpoint(); err == nil {
		h.peerAddress.Store(&location)
	}
}

func (h *Host) startPeerLAN(ctx context.Context) error {
	if h.relay.lan != nil {
		if h.relay.lan.accountLife.Err() == nil {
			return nil
		}
		h.relay.stopLAN()
	}
	peer := h.relay.peer
	if peer == nil {
		return storage.ErrForbidden
	}
	access, err := h.entitledAccountFor(ctx)
	if err != nil {
		return err
	}
	now := time.Now()
	if err = peer.Authorize(ctx, now); err != nil {
		return err
	}
	lan := &peerLAN{discovered: map[string]syncpeer.LANPresence{}, accountLife: access.life}
	lan.server = lanpeer.NewServer(peer, func() bool { return !h.relay.paused.Load() && access.life.Err() == nil && h.lanLife.Err() == nil }, h.relay.current.CachedCiphertext,
		func(presence syncpeer.LANPresence) {
			if lan.remember(presence) {
				h.wakePeerSync()
			}
		})
	readAccountEnd := context.AfterFunc(access.life, func() { lan.server.Disconnect("") })
	var listenerStop func()
	if location := h.peerAddress.Load(); location != nil {
		lan.address = *location
		h.peerHandler.Store(lan.server)
		listenerStop = func() { h.peerHandler.CompareAndSwap(lan.server, nil) }
	} else {
		ip, err := embeddedHubIP()
		if err != nil {
			readAccountEnd()
			return err
		}
		prefs, err := h.root.EmbeddedHubPreferences(ctx, nil, "", true)
		if err != nil {
			readAccountEnd()
			return err
		}
		prefs.Enabled = false
		key, err := h.embeddedHubServerKey(ctx, prefs)
		if err != nil {
			readAccountEnd()
			return err
		}
		listener, err := h.serveEmbeddedHub(&embeddedHubHost{peer: lan.server}, netip.AddrPortFrom(ip, 0), prefs, false)
		if err != nil {
			readAccountEnd()
			return err
		}
		lan.address = syncpeer.LANAddress{Address: listener.endpoint.String(), ServerKey: key}
		listenerStop = listener.shutdown
	}
	endpoint, _ := lan.address.Endpoint()
	lan.discovery, _ = lanpeer.StartDiscovery(h.lanLife, endpoint.Addr(), func(ctx context.Context) (syncpeer.LANPresence, error) {
		if h.relay.paused.Load() || access.life.Err() != nil {
			return syncpeer.LANPresence{}, syncpeer.ErrDenied
		}
		return lan.presence(ctx, peer)
	}, func(ctx context.Context, presence syncpeer.LANPresence) {
		if presence.DeviceID != peer.LocalMember().DeviceID && peer.VerifyPresence(ctx, presence, time.Now()) == nil && lan.remember(presence) {
			h.wakePeerSync()
		}
	})
	lan.stop = func() {
		readAccountEnd()
		if lan.discovery != nil {
			lan.discovery.Close()
		}
		lan.server.Disconnect("")
		listenerStop()
	}
	h.relay.lan = lan
	return nil
}

func (lan *peerLAN) presence(ctx context.Context, peer *storage.PeerSync) (syncpeer.LANPresence, error) {
	notice := ""
	if hint := lan.notice.Load(); hint != nil {
		notice = *hint
	}
	return peer.Presence(ctx, lan.address, notice, time.Now())
}

func (lan *peerLAN) remember(presence syncpeer.LANPresence) bool {
	lan.mu.Lock()
	defer lan.mu.Unlock()
	old := lan.discovered[presence.DeviceID]
	if old.ExpiresAt > presence.ExpiresAt || old.ExpiresAt == 0 && len(lan.discovered) >= syncpeer.MaxAuthors {
		return false
	}
	lan.discovered[presence.DeviceID] = presence
	return old.LANAddress != presence.LANAddress || old.Notice != presence.Notice
}

func (lan *peerLAN) addresses(pinned map[string]syncpeer.LANAddress) map[string]syncpeer.LANAddress {
	lan.mu.Lock()
	defer lan.mu.Unlock()
	hosts := map[string]syncpeer.LANAddress{}
	for id, endpoint := range pinned {
		hosts[id] = endpoint
	}
	for id, presence := range lan.discovered {
		if presence.ExpiresAt <= time.Now().UnixMilli() {
			delete(lan.discovered, id)
			continue
		}
		hosts[id] = presence.LANAddress
	}
	return hosts
}

func (h *Host) ServePeerSync(writer http.ResponseWriter, request *http.Request) {
	if handler := h.peerHandler.Load(); handler != nil {
		handler.ServeHTTP(writer, request)
		return
	}
	http.NotFound(writer, request)
}

func (h *Host) serveS3ThroughLAN(settings relaySettings) func() {
	manager := h.relay
	lan := manager.lan
	contacts := map[string]*lanpeer.Client{}
	attempted := map[string]bool{}
	manager.current.UseLAN(func(ctx context.Context, key string) (io.ReadCloser, error) {
		for id, endpoint := range lan.addresses(settings.PeerAddresses) {
			if !attempted[id] {
				attempted[id] = true
				presence, err := lan.presence(ctx, manager.peer)
				if err != nil {
					return nil, err
				}
				client, err := lanpeer.Connect(ctx, manager.peer, id, endpoint, &presence)
				if err == nil {
					contacts[id] = client
				}
			}
			if client := contacts[id]; client != nil {
				if body, err := client.Sealed(ctx, key); err == nil {
					return body, nil
				}
			}
		}
		return nil, lanpeer.ErrUnreachable
	}, func(digest string) {
		lan.notice.Store(&digest)
		if lan.discovery != nil {
			lan.discovery.Wake()
		}
	})
	return func() {
		for _, contact := range contacts {
			contact.Close()
		}
		manager.current.UseLAN(nil, nil)
	}
}

func (h *Host) peerMemberSettings(ctx context.Context) (any, error) {
	manager := h.relay
	items := []map[string]any{}
	result := map[string]any{"items": items}
	if manager.peer == nil {
		return result, nil
	}
	now := time.Now()
	records, err := manager.peer.Membership(ctx, now)
	if err != nil {
		return nil, err
	}
	pins := manager.settings.PeerAddresses
	if manager.lan != nil {
		result["address"] = manager.lan.address
		pins = manager.lan.addresses(pins)
	}
	for index, record := range records {
		if index+1 < len(records) && records[index+1].DeviceID == record.DeviceID {
			continue
		}
		current := record.DeviceID == h.root.DeviceID()
		state := "approved"
		if record.Revoked {
			state = "revoked"
		}
		items = append(items, map[string]any{"id": record.DeviceID, "displayName": syncMemberLabel("", "", record.DeviceID), "status": state, "current": current, "address": pins[record.DeviceID]})
	}
	result["items"] = items
	return result, nil
}

func (h *Host) revokeRelayDevice(ctx context.Context, device string) error {
	manager := h.relay
	if manager.peer == nil || device == h.root.DeviceID() {
		return storage.ErrForbidden
	}
	settings := manager.settings
	trust := settings.Admission.Trust
	if !bytes.Equal(trust.Administrator, settings.Admission.Member.PublicKey) {
		return storage.ErrForbidden
	}
	record, err := manager.peer.Member(ctx, device)
	if err != nil {
		return err
	}
	if !record.Revoked {
		member := record.Member
		member.Revoked = true
		member.Revision++
		record, err = h.root.SignPeerMember(ctx, trust, member, nil, time.Now())
		if err != nil {
			return err
		}
		if err := manager.peer.SetMember(ctx, record, time.Now()); err != nil {
			return err
		}
	}
	if manager.lan != nil {
		manager.lan.server.Disconnect(device)
	}
	if manager.current != nil {
		return manager.current.PublishMember(ctx, record)
	}
	h.wakePeerSync()
	return nil
}
