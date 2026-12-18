package catalog

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func coalesceSyncChanges(ctx context.Context, signal <-chan []storage.SyncStateEvent, changes []storage.SyncStateEvent) ([]storage.SyncStateEvent, bool) {
	if !storage.RemoteInvalidations(changes) {
		return changes, true
	}
	timer := time.NewTimer(12 * time.Millisecond)
	defer timer.Stop()
	for range 32 {
		select {
		case <-ctx.Done():
			return nil, false
		case <-timer.C:
			return changes, true
		case next, open := <-signal:
			if !open {
				return nil, false
			}
			if len(next) == 0 {
				return append(changes, storage.SyncStateEvent{}), true
			}
			if !storage.RemoteInvalidations(next) {
				return append(changes, next...), true
			}
			changes = storage.MergeSyncStateEvents(changes, next)
		}
	}
	return changes, true
}

type watchKey struct {
	source *binding
	slot   int
}
type watchDeliveryKey struct{}
type backgroundHub struct {
	host                     *Host
	subscriptions            map[string]*readSubscription
	notifications            map[*binding]*notificationWork
	notificationRunning      bool
	remotePull               bool
	notificationWorkers      sync.WaitGroup
	notificationBurstAt      time.Time
	notificationBursts       int
	notificationSourceBursts map[string]int
	startedAt                int64
	mu                       sync.Mutex
	slots                    map[watchKey]*apiWatch
	notices                  map[*apiWatch]bool
	queue                    chan *apiWatch
	wakeSignal               chan struct{}
	intervals                map[*binding][]*intervalWork
	jobs                     map[*binding]*jobWork
	surfaces                 map[*DialogSurface]bool
	deliveries               map[*DialogContent]bool
	views                    map[string]*ViewLease
	viewGeneration           int64
	life                     context.Context
	cancel                   context.CancelFunc
	stop                     func()
	done                     chan struct{}
	started, closed          bool
}
type apiWatch struct {
	hub                                      *backgroundHub
	source, provider                         *binding
	slot                                     int
	id, api, operation                       string
	input                                    json.RawMessage
	eventOnly                                bool
	ready, dirty, queued, processing, closed bool
	last                                     []byte
	lastScope                                string
	events                                   []json.RawMessage
	sequence                                 int64
	notice                                   string
	retryAt                                  time.Time
	readFailures                             int
}

func newBackgroundHub(host *Host) *backgroundHub {
	life, cancel := context.WithCancel(context.Background())
	return &backgroundHub{host: host, slots: map[watchKey]*apiWatch{}, subscriptions: map[string]*readSubscription{}, notifications: map[*binding]*notificationWork{}, startedAt: time.Now().UnixMilli(), notices: map[*apiWatch]bool{}, queue: make(chan *apiWatch, 512), wakeSignal: make(chan struct{}, 1), intervals: map[*binding][]*intervalWork{}, jobs: map[*binding]*jobWork{}, surfaces: map[*DialogSurface]bool{}, deliveries: map[*DialogContent]bool{}, views: map[string]*ViewLease{}, done: make(chan struct{}), life: life, cancel: cancel}
}
func (hub *backgroundHub) start() error {
	hub.mu.Lock()
	defer hub.mu.Unlock()
	if hub.closed {
		return runner.ErrUnavailable
	}
	if hub.started {
		return nil
	}
	signal, stop, err := hub.host.root.ObserveState()
	if err != nil {
		return err
	}
	hub.started, hub.stop = true, stop
	go func() {
		defer close(hub.done)
		timer := time.NewTimer(time.Hour)
		defer timer.Stop()
		reconcile := time.NewTicker(time.Second)
		defer reconcile.Stop()
		state, _ := hub.host.root.ReconcileState(hub.life, "")
		for {
			work, delay := hub.nextScheduled()
			timer.Reset(delay)
			var done func()
			select {
			case <-hub.life.Done():
				return
			case changes, ok := <-signal:
				if ok {
					changes, ok = coalesceSyncChanges(hub.life, signal, changes)
				}
				if !ok {
					hub.close()
					return
				}

				if done = hub.host.root.UpdateGate.AwaitAdmission(hub.life); done == nil {
					return
				}
				generic, extensions, localNotes, localFile := len(changes) == 0, false, false, false
				domains := map[string]bool{}
				var published []storage.SyncStateEvent
				for _, change := range changes {
					if change.Kind == "" {
						generic = true
						continue
					}
					localNotes = localNotes || change.Origin == "local" && change.Domain == "notes"
					localFile = localFile || change.Origin == "local" && change.Domain == "platform" && change.Type == "managed-file"
					domains[change.Domain] = true
					published = append(published, change)
					extensions = extensions || change.Domain == "platform" && (change.Type == "plugin-installation" || change.Type == "" || change.Type == "plugin-setting")
				}
				hub.publishEntities(published)
				if generic || localNotes || localFile {
					hub.host.wakeSync()
				}
				if generic {
					hub.invalidate(nil)
				} else {
					hub.invalidateChanges(nil, domains, localNotes, storage.RemoteInvalidations(changes))
				}
				if next, err := hub.host.root.ReconcileState(hub.life, ""); err == nil {
					state = next
				}
				if generic || extensions {
					hub.host.mutation.Lock()
					if hub.host.activated.Load() {
						_ = hub.host.reconcileExtensions(hub.life)
					}
					hub.host.mutation.Unlock()
				}
			case <-reconcile.C:
				if done = hub.host.root.UpdateGate.AwaitAdmission(hub.life); done == nil {
					return
				}
				hub.wake()
				if next, err := hub.host.root.ReconcileState(hub.life, state); err == nil {
					state = next
				}
			case <-hub.wakeSignal:
			case <-timer.C:
				if work != nil {
					if done = hub.host.root.UpdateGate.AwaitAdmission(hub.life); done == nil {
						return
					}
					work.process()
				}
			case watch := <-hub.queue:
				if done = hub.host.root.UpdateGate.AwaitAdmission(hub.life); done == nil {
					return
				}
				watch.process()
			}
			if done != nil {
				done()
			}
		}
	}()
	return nil
}
func (w *apiWatch) scheduleLocked() {
	hub := w.hub
	if w.queued || w.processing || hub.closed || w.source.closed.Load() || w.source.busy.Load() != 0 || !w.closed && time.Now().Before(w.retryAt) {
		return
	}
	if w.closed {
		if w.notice == "" {
			return
		}
	} else {
		if !w.ready || (!w.dirty && len(w.events) == 0) || w.provider.busy.Load() != 0 {
			return
		}
	}
	w.queued = true
	// At most 256 active and 256 closing handles own one queue entry each.
	select {
	case hub.queue <- w:
	default:
		w.queued = false
	}
}
func (hub *backgroundHub) wake() {
	select {
	case hub.wakeSignal <- struct{}{}:
	default:
	}
	hub.mu.Lock()
	defer hub.mu.Unlock()
	for _, watch := range hub.slots {
		watch.scheduleLocked()
	}
	for watch := range hub.notices {
		watch.scheduleLocked()
	}
}
func (hub *backgroundHub) invalidate(provider *binding) {
	hub.invalidateDomains(provider, nil, false)
}

func (hub *backgroundHub) invalidateDomains(provider *binding, domains map[string]bool, localNotes bool) {
	hub.invalidateChanges(provider, domains, localNotes, false)
}

func (hub *backgroundHub) invalidateChanges(provider *binding, domains map[string]bool, localNotes, remote bool) {
	select {
	case hub.wakeSignal <- struct{}{}:
	default:
	}
	hub.mu.Lock()
	defer hub.mu.Unlock()
	for _, item := range hub.subscriptions {
		if item.operation != entityEventOperation && (provider == nil || item.provider == provider) && (domains == nil || item.provider != nil && domains[item.provider.record.Key()]) {
			item.notifyLocked()
		}
	}
	for source, work := range hub.notifications {
		if (provider == nil || source == provider) && (domains == nil || domains[source.record.Key()]) {
			work.invalidate(time.Now(), remote && hub.remotePull)
		}
	}
	// A transient native UI hint; readers still use their original authorization and data authority.
	for _, lease := range hub.views {
		source := lease.surface.source
		if localNotes && source.record.Key() == "notes" && lease.declaration.Key == "main" && lease.declaration.Kind == "component" {
			continue
		}
		affected := domains == nil || domains[source.record.Key()]
		if !affected && source.readsCalendar.Load() {
			affected = domains["tasks"] || domains["journal"]
		}
		if affected && (provider == nil || source == provider || provider.declaration.CalendarSource != "" && source.readsCalendar.Load()) && lease.contentRevision < 9007199254740991 {
			lease.contentRevision++
		}
	}
	for _, watch := range hub.slots {
		if !watch.eventOnly && (provider == nil || watch.provider == provider) && (domains == nil || domains[watch.provider.record.Key()]) {
			watch.dirty = true
			watch.scheduleLocked()
		}
	}
}
func (w *apiWatch) current(ctx context.Context) error {
	hub := w.hub
	hub.mu.Lock()
	valid := !hub.closed && !w.closed && hub.slots[watchKey{w.source, w.slot}] == w
	hub.mu.Unlock()
	if !valid {
		return runner.ErrUnavailable
	}
	return errors.Join(w.source.current(ctx), w.provider.current(ctx))
}
func (w *apiWatch) close(code string) {
	hub := w.hub
	hub.mu.Lock()
	if w.closed {
		hub.mu.Unlock()
		return
	}
	w.closed = true
	w.events = nil
	delete(hub.slots, watchKey{w.source, w.slot})
	failSource := w.sequence >= 9007199254740991
	if code != "" && !hub.closed && !w.source.closed.Load() && !failSource {
		if len(hub.notices) >= 256 {
			failSource = true
		} else {
			w.notice = code
			hub.notices[w] = true
			w.scheduleLocked()
		}
	}
	hub.mu.Unlock()
	if failSource {
		w.source.failRuntime()
	}
}
func (hub *backgroundHub) retire(binding *binding) {
	hub.mu.Lock()
	delete(hub.notifications, binding)
	delete(hub.intervals, binding)
	delete(hub.jobs, binding)
	surfaces := []*DialogSurface{}
	for surface := range hub.surfaces {
		if surface.source == binding {
			surfaces = append(surfaces, surface)
		}
	}
	owned := []*apiWatch{}
	for _, watch := range hub.slots {
		if watch.source == binding || watch.provider == binding {
			owned = append(owned, watch)
		}
	}
	for watch := range hub.notices {
		if watch.source == binding {
			watch.notice = ""
			delete(hub.notices, watch)
		}
	}
	hub.mu.Unlock()
	for _, surface := range surfaces {
		surface.Close()
	}
	for _, watch := range owned {
		code := "capability_unavailable"
		if watch.source == binding {
			code = ""
		}
		watch.close(code)
	}
	hub.invalidate(nil)
}
func (hub *backgroundHub) close() {
	hub.mu.Lock()
	if hub.closed {
		hub.mu.Unlock()
		return
	}
	hub.closed = true
	hub.cancel()
	for _, watch := range hub.slots {
		watch.closed = true
		watch.events = nil
	}
	for _, item := range hub.subscriptions {
		item.closed = true
		select {
		case item.signal <- struct{}{}:
		default:
		}
	}
	clear(hub.subscriptions)
	clear(hub.slots)
	clear(hub.notices)
	clear(hub.notifications)
	clear(hub.intervals)
	clear(hub.jobs)
	surfaces := []*DialogSurface{}
	for surface := range hub.surfaces {
		surfaces = append(surfaces, surface)
	}
	clear(hub.surfaces)
	clear(hub.deliveries)
	clear(hub.views)
	stop := hub.stop
	hub.mu.Unlock()
	for _, surface := range surfaces {
		surface.Close()
	}
	if stop != nil {
		stop()
	}
}
func (b *binding) stopRuntime() {
	b.mu.Lock()
	service := b.service
	b.mu.Unlock()
	if service != nil {
		service.Close()
	}
}
func (w *apiWatch) freshContext() context.Context {
	ctx := context.WithValue(w.hub.life, pluginBindingKey{}, w.source)
	ctx = context.WithValue(ctx, pluginStackKey{}, []string{w.source.record.Key()})
	return contract.WithReadOnly(ctx)
}

type watchProjection struct {
	value   json.RawMessage
	scope   string
	current func(context.Context) error
}

func (w *apiWatch) projection(ctx context.Context) (watchProjection, error) {
	ctx = withSourceChecks(ctx)
	source, provider, api, err := w.hub.host.apiBinding(ctx, w.provider.record.Key(), w.api)
	if err != nil {
		return watchProjection{}, err
	}
	if source != w.source || provider != w.provider {
		return watchProjection{}, runner.ErrUnavailable
	}
	result, err := api.Invoke(ctx, w.operation, w.input)
	if err != nil {
		return watchProjection{}, err
	}
	raw, err := contract.MarshalJSON(result)
	if err != nil {
		return watchProjection{}, err
	}
	// Keep room for the original subscription envelope within the shared 16 KiB frame.
	if len(raw) > runner.MaxResult-512 {
		return watchProjection{}, runner.ErrLimit
	}
	var envelope struct {
		Value any `json:"value"`
	}
	if err := contract.Decode(append(append([]byte("{\"value\":"), raw...), '}'), &envelope); err != nil {
		return watchProjection{}, err
	}
	canonical, err := contract.CanonicalJSON(envelope.Value)
	return watchProjection{value: canonical, scope: sourceChecksFingerprint(ctx), current: sourceChecksReceipt(ctx)}, err
}
func (w *apiWatch) deliver(ctx context.Context, event map[string]any, notice bool, current func(context.Context) error) error {
	source := w.source
	source.mu.Lock()
	service := source.service
	source.mu.Unlock()
	if service == nil || source.closed.Load() || source.host.closed.Load() {
		return runner.ErrUnavailable
	}
	if !notice {
		if err := w.current(ctx); err != nil {
			return err
		}
		if current != nil {
			if err := current(ctx); err != nil {
				return err
			}
		}
		ctx = context.WithValue(ctx, watchDeliveryKey{}, w)
	}
	raw, err := contract.MarshalJSON(event)
	if err != nil {
		return err
	}
	source.busy.Add(1)
	defer source.finishCall()
	_, err = service.DeliverWatch(ctx, w.slot, raw, notice)
	source.settleRuntime(service)
	return err
}
func (w *apiWatch) retryRead(err error) bool {
	switch broker.ErrorCode(err) {
	case "conflict", "busy", "unknown", "internal_error", "deadline_exceeded", "cancelled", "plugin_outcome_unknown":
	default:
		return false
	}
	hub := w.hub
	hub.mu.Lock()
	defer hub.mu.Unlock()
	if hub.closed || w.closed {
		return false
	}
	w.dirty = true
	w.readFailures++
	w.retryAt = time.Now().Add(retryDelay(w.readFailures))
	return true
}

func (w *apiWatch) process() {
	if w.source.backgroundFailed.Load() {
		w.source.failRuntime()
		return
	}
	hub := w.hub
	hub.mu.Lock()
	w.queued = false
	if hub.closed || w.source.closed.Load() {
		delete(hub.notices, w)
		hub.mu.Unlock()
		return
	}
	if w.source.busy.Load() != 0 || (!w.closed && w.provider.busy.Load() != 0) {
		hub.mu.Unlock()
		return
	}
	w.processing = true
	notice := w.notice
	if w.closed && notice == "" {
		w.processing = false
		hub.mu.Unlock()
		return
	}
	var payload json.RawMessage
	if !w.closed {
		w.dirty = false
		if w.eventOnly {
			if len(w.events) == 0 {
				w.processing = false
				hub.mu.Unlock()
				return
			}
			payload = w.events[0]
			w.events = w.events[1:]
		}
	}
	hub.mu.Unlock()
	defer func() {
		if recover() != nil {
			w.close("capability_unavailable")
		}
		hub.mu.Lock()
		w.processing = false
		w.scheduleLocked()
		hub.mu.Unlock()
	}()
	ctx := w.freshContext()
	if notice != "" {
		hub.mu.Lock()
		w.notice = ""
		delete(hub.notices, w)
		w.sequence++
		sequence := w.sequence
		hub.mu.Unlock()
		_ = w.deliver(ctx, map[string]any{"subscriptionId": w.id, "sequence": sequence, "kind": "closed", "code": notice}, true, nil)
		return
	}
	if err := w.current(ctx); err != nil {
		w.close("capability_unavailable")
		return
	}
	var err error
	var projection watchProjection
	if !w.eventOnly {
		projection, err = w.projection(ctx)
		payload = projection.value
		if err != nil {
			if w.current(ctx) == nil && w.retryRead(err) {
				return
			}
			w.close("capability_unavailable")
			return
		}
	}
	if err := w.current(ctx); err != nil {
		w.close("capability_unavailable")
		return
	}
	hub.mu.Lock()
	if w.closed {
		hub.mu.Unlock()
		return
	}
	if !w.eventOnly && bytes.Equal(w.last, payload) && w.lastScope == projection.scope {
		w.readFailures = 0
		w.retryAt = time.Time{}
		hub.mu.Unlock()
		return
	}
	if w.sequence >= 9007199254740991 {
		hub.mu.Unlock()
		w.close("capability_unavailable")
		return
	}
	w.sequence++
	sequence := w.sequence
	hub.mu.Unlock()
	kind := "changed"
	if w.eventOnly {
		kind = "event"
	}
	if err := w.deliver(ctx, map[string]any{"subscriptionId": w.id, "sequence": sequence, "kind": kind, "value": payload}, false, projection.current); err != nil {
		if !w.eventOnly && w.current(ctx) == nil && w.retryRead(err) {
			return
		}
		w.close("capability_unavailable")
		return
	}
	hub.mu.Lock()
	w.last = bytes.Clone(payload)
	w.lastScope = projection.scope
	w.readFailures = 0
	w.retryAt = time.Time{}
	hub.mu.Unlock()
}
