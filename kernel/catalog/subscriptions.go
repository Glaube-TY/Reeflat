package catalog

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"slices"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const entityEventOperation = "platform.events.entities"

// An authorized read projection shares the Host's commit invalidation, not a second event log.
type readSubscription struct {
	hub                      *backgroundHub
	mu                       sync.Mutex
	id, operation, transport string
	provider                 *binding
	input, value             json.RawMessage
	entities                 []storage.SyncStateEvent
	sequence                 int64
	dirty                    bool
	lastUsed                 time.Time
	signal                   chan struct{}
	closed                   bool
}

func (hub *backgroundHub) signalSubscriptionsLocked(provider *binding, operation string) {
	for _, item := range hub.subscriptions {
		if (provider == nil || item.provider == provider) && (operation == "" || item.operation == operation) {
			if item.operation != entityEventOperation {
				item.notifyLocked()
			}
		}
	}
}

func (w *readSubscription) notifyLocked() {
	w.dirty = true
	select {
	case w.signal <- struct{}{}:
	default:
	}
}

func (hub *backgroundHub) publishEntities(changes []storage.SyncStateEvent) {
	if len(changes) == 0 {
		return
	}
	hub.mu.Lock()
	defer hub.mu.Unlock()
	for _, item := range hub.subscriptions {
		if item.operation == entityEventOperation {
			item.entities = storage.MergeSyncStateEvents(item.entities, changes)
			item.notifyLocked()
		}
	}
}

func (h *Host) CloseSubscriptions() {
	hub := h.background
	hub.mu.Lock()
	defer hub.mu.Unlock()
	for _, item := range hub.subscriptions {
		item.closed = true
		select {
		case item.signal <- struct{}{}:
		default:
		}
	}
	clear(hub.subscriptions)
}
func (h *Host) subscriptionTarget(ctx context.Context, operation string) (*binding, error) {
	if operation == entityEventOperation {
		switch h.environment(ctx).Frontend {
		case "desktop", "mobile", "browser-desktop", "browser-mobile":
			return nil, h.root.RequireRuntime()
		default:
			return nil, storage.ErrForbidden
		}
	}
	for _, op := range h.API(nil, true).Discover(contract.WithReadOnly(ctx)) {
		if op.OperationID != operation || op.DomainOperationKey != "read" || !op.Watchable {
			continue
		}
		if op.Provider == "" {
			if operation == "platform.notifications.list" {
				return nil, nil
			}
			return nil, storage.ErrForbidden
		}
		if op.APIContractKey == "" {
			return nil, storage.ErrForbidden
		}
		h.mu.Lock()
		source := h.bindings[op.Provider]
		h.mu.Unlock()
		if source != nil && slices.Contains(source.declaration.RequiredCapabilities, "api.changes.publish") {
			return source, nil
		}
	}
	return nil, storage.ErrForbidden
}
func (w *readSubscription) current(ctx context.Context) error {
	hub := w.hub
	hub.mu.Lock()
	valid := !hub.closed && !w.closed && hub.subscriptions[w.id] == w && time.Since(w.lastUsed) <= 2*time.Minute
	hub.mu.Unlock()
	if !valid || broker.Transport(ctx) != w.transport {
		return storage.ErrForbidden
	}
	provider, err := hub.host.subscriptionTarget(ctx, w.operation)
	if err != nil || provider != w.provider {
		return storage.ErrForbidden
	}
	return nil
}
func (w *readSubscription) project(ctx context.Context) (json.RawMessage, error) {
	if err := w.current(ctx); err != nil {
		return nil, err
	}
	if w.operation == entityEventOperation {
		return json.RawMessage(`[]`), nil
	}
	value, err := w.hub.host.API(nil, true).Invoke(contract.WithReadOnly(ctx), w.operation, w.input)
	if err != nil {
		return nil, err
	}
	raw, err := contract.MarshalJSON(value)
	if err != nil {
		return nil, err
	}
	if len(raw) > 15*1024 {
		return nil, storage.ErrBodyTooLarge
	}
	var wrapper struct {
		Value any `json:"value"`
	}
	if contract.Decode(append(append([]byte("{\"value\":"), raw...), '}'), &wrapper) != nil {
		return nil, storage.ErrIncompatible
	}
	raw, err = contract.CanonicalJSON(wrapper.Value)
	if err == nil {
		err = w.current(ctx)
	}
	return raw, err
}
func (w *readSubscription) effect(value any) broker.CallEffect {
	return broker.CallEffect{Value: value, Current: func(ctx context.Context) error {
		err := w.current(ctx)
		if err != nil {
			w.stop()
		}
		return err
	}}
}

func (w *readSubscription) stop() {
	hub := w.hub
	hub.mu.Lock()
	defer hub.mu.Unlock()
	w.closed = true
	if hub.subscriptions[w.id] == w {
		delete(hub.subscriptions, w.id)
	}
	select {
	case w.signal <- struct{}{}:
	default:
	}
}
func (w *readSubscription) next(ctx context.Context, after int64, wait time.Duration) (any, error) {
	if broker.Transport(ctx) != w.transport {
		return nil, storage.ErrForbidden
	}
	if !w.mu.TryLock() {
		return nil, storage.ErrConflict
	}
	defer w.mu.Unlock()
	if after < 0 || after > w.sequence {
		return nil, storage.ErrConflict
	}
	timer := time.NewTimer(wait)
	defer timer.Stop()
	for {
		if err := w.current(ctx); err != nil {
			w.stop()
			return nil, err
		}
		hub := w.hub
		hub.mu.Lock()
		dirty := w.dirty
		w.dirty = false
		var changes []storage.SyncStateEvent
		if w.operation == entityEventOperation && after == w.sequence && len(w.entities) > 0 {
			count := min(24, len(w.entities))
			changes, w.entities = w.entities[:count], w.entities[count:]
		}
		w.lastUsed = time.Now()
		hub.mu.Unlock()
		if len(changes) > 0 {
			w.value, _ = json.Marshal(changes)
			w.sequence++
		} else if dirty && w.operation != entityEventOperation {
			value, err := w.project(ctx)
			if err != nil {
				w.stop()
				return nil, err
			}
			if !bytes.Equal(value, w.value) {
				w.value = value
				w.sequence++
			}
		}
		if w.sequence > after {
			return w.effect(map[string]any{"subscriptionId": w.id, "sequence": w.sequence, "kind": "changed", "value": w.value}), nil
		}
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-hub.life.Done():
			return nil, storage.ErrForbidden
		case <-w.signal:
		case <-timer.C:
			if err := w.current(ctx); err != nil {
				w.stop()
				return nil, err
			}
			return w.effect(map[string]any{"subscriptionId": w.id, "sequence": w.sequence, "kind": "idle", "value": nil}), nil
		}
	}
}
func (h *Host) subscriptionDefinitions() []broker.Definition {
	output := json.RawMessage(`{"type":"object","properties":{"subscriptionId":{"type":"string","format":"uuid"},"sequence":{"type":"integer","minimum":0},"kind":{"enum":["snapshot","changed","idle"]},"value":{}},"required":["subscriptionId","sequence","kind","value"],"additionalProperties":false}`)
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.events.subscribe", DomainOperationKey: "read", Description: "Subscribe to a declared authorized public read projection. Receives an initial snapshot; committed changes are coalesced. Handles expire after two idle minutes and do not survive app exit. Reconnect by reading a fresh snapshot.", InputSchema: json.RawMessage(`{"type":"object","properties":{"operationId":{"type":"string"},"input":{}},"required":["operationId","input"],"additionalProperties":false}`), OutputSchema: output}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Operation string          `json:"operationId"`
				Input     json.RawMessage `json:"input"`
			}
			if len(input) > 15*1024 || contract.Decode(input, &args) != nil || !contract.OperationID(args.Operation) || len(args.Input) == 0 {
				return nil, errors.New("invalid_argument")
			}
			provider, err := h.subscriptionTarget(ctx, args.Operation)
			if err != nil {
				return nil, err
			}
			id, err := contract.NewID()
			if err != nil {
				return nil, err
			}
			hub := h.background
			w := &readSubscription{hub: hub, id: id, operation: args.Operation, transport: broker.Transport(ctx), provider: provider, input: bytes.Clone(args.Input), lastUsed: time.Now(), signal: make(chan struct{}, 1)}
			hub.mu.Lock()
			for _, old := range hub.subscriptions {
				if time.Since(old.lastUsed) > 2*time.Minute {
					old.closed = true
					delete(hub.subscriptions, old.id)
					select {
					case old.signal <- struct{}{}:
					default:
					}
				}
			}
			if hub.closed {
				hub.mu.Unlock()
				return nil, errors.New("capability_unavailable")
			}
			if len(hub.subscriptions) >= 8 {
				hub.mu.Unlock()
				return nil, errors.New("plugin_busy")
			}
			hub.subscriptions[id] = w
			hub.mu.Unlock()
			value, err := w.project(ctx)
			if err != nil {
				w.stop()
				return nil, err
			}
			w.value = value
			return w.effect(map[string]any{"subscriptionId": id, "sequence": 0, "kind": "snapshot", "value": value}), nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.events.next", DomainOperationKey: "read", Description: "Wait for a committed projection change without scanning plugins. Replay the latest value with the same sequence until the caller advances afterSequence. Idle is a heartbeat, not a business change.", InputSchema: json.RawMessage(`{"type":"object","properties":{"subscriptionId":{"type":"string","format":"uuid"},"afterSequence":{"type":"integer","minimum":0},"waitMs":{"type":"integer","minimum":0,"maximum":10000}},"required":["subscriptionId","afterSequence"],"additionalProperties":false}`), OutputSchema: output}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				ID    string `json:"subscriptionId"`
				After *int64 `json:"afterSequence"`
				Wait  *int   `json:"waitMs"`
			}
			if contract.Decode(input, &args) != nil || !contract.IsID(args.ID) || args.After == nil {
				return nil, errors.New("invalid_argument")
			}
			wait := 10000
			if args.Wait != nil {
				wait = *args.Wait
			}
			if wait < 0 || wait > 10000 {
				return nil, errors.New("invalid_argument")
			}
			h.background.mu.Lock()
			w := h.background.subscriptions[args.ID]
			h.background.mu.Unlock()
			if w == nil {
				return nil, storage.ErrNotFound
			}
			if wait > 0 && platform.Frontend(ctx) == "mobile" && w.operation != entityEventOperation {
				return nil, errors.New("capability_unavailable")
			}
			return w.next(ctx, *args.After, time.Duration(wait)*time.Millisecond)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.events.close", DomainOperationKey: "read", Description: "Release this runtime subscription. Closing an already released handle is safe and never changes business data.", InputSchema: json.RawMessage(`{"type":"object","properties":{"subscriptionId":{"type":"string","format":"uuid"}},"required":["subscriptionId"],"additionalProperties":false}`), OutputSchema: json.RawMessage(`{"type":"boolean"}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				ID string `json:"subscriptionId"`
			}
			if contract.Decode(input, &args) != nil || !contract.IsID(args.ID) {
				return nil, errors.New("invalid_argument")
			}
			h.background.mu.Lock()
			w := h.background.subscriptions[args.ID]
			h.background.mu.Unlock()
			if w != nil {
				if w.transport != broker.Transport(ctx) {
					return nil, storage.ErrForbidden
				}
				w.stop()
			}
			return true, nil
		}},
	}
}
