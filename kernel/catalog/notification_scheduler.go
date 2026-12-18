package catalog

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"slices"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const notificationBatchWindow = 15 * time.Second

const alarmPlanHorizon = 48 * time.Hour
const alarmPlanFreshness = 24 * time.Hour
const alarmMaxDelay = 6 * time.Hour

type alarmScope struct {
	SpaceID string `json:"spaceId"`
	Account string `json:"account"`
}

type alarmSlot struct {
	Key    string             `json:"slotKey"`
	FireAt int64              `json:"fireAt"`
	Jobs   []storage.AlarmJob `json:"jobs"`
}

type alarmPlan struct {
	alarmScope
	PolicyVersion int64       `json:"policyVersion"`
	FreshUntil    int64       `json:"freshUntil"`
	Slots         []alarmSlot `json:"slots"`
}

type alarmDelivery struct {
	alarmScope
	PolicyVersion int64              `json:"policyVersion"`
	Token         string             `json:"token"`
	DeliveredAt   int64              `json:"deliveredAt"`
	Outcome       string             `json:"outcome"`
	Jobs          []storage.AlarmJob `json:"jobs"`
}

func notificationFingerprint(value string) string {
	hash := sha256.Sum256([]byte(value))
	return hex.EncodeToString(hash[:])
}

func (h *Host) alarmScope(account string) alarmScope {
	return alarmScope{notificationFingerprint(h.root.SpaceID() + ":" + h.root.DeviceID()), notificationFingerprint(account)}
}

func alarmWindowEnd(fireAt int64) int64 {
	width := notificationBatchWindow.Milliseconds()
	return fireAt - fireAt%width + width
}

func alarmSlots(scope alarmScope, version int64, jobs []storage.ScheduledAlarmJob) []alarmSlot {
	slots := []alarmSlot{}
	for _, job := range jobs {
		if len(slots) == 0 || job.FireAt >= alarmWindowEnd(slots[len(slots)-1].FireAt) {
			slots = append(slots, alarmSlot{})
		}
		slot := &slots[len(slots)-1]
		slot.Jobs = append(slot.Jobs, job.AlarmJob)
		slot.FireAt = job.FireAt
	}
	for i := range slots {
		key, _ := json.Marshal(struct {
			alarmScope
			Version int64
			alarmSlot
		}{scope, version, slots[i]})
		slots[i].Key = notificationFingerprint(string(key))
	}
	return slots
}

func (hub *backgroundHub) publishNotificationAlarms(ctx context.Context) {
	h := hub.host
	alarms, ok := h.system.(platform.NotificationAlarms)
	if !ok || ctx.Err() != nil {
		return
	}
	policy := h.NotificationPolicy()
	account := h.notificationAccount(ctx)
	if policy.Version == 0 || !policy.Enabled || account == "" {
		return
	}
	generation := h.root.StateGeneration()
	hub.mu.Lock()
	projected := make([]*binding, 0, len(hub.notifications))
	for source, work := range hub.notifications {
		if work.projected && !work.dirty && work.code == "" {
			projected = append(projected, source)
		}
	}
	hub.mu.Unlock()
	installations := make([]string, 0, len(projected))
	for _, source := range projected {
		if source.current(ctx) == nil {
			installations = append(installations, source.record.ID())
		}
	}
	now := time.Now()
	scope := h.alarmScope(account)
	jobs, err := h.root.ScheduledAlarmJobs(ctx, installations, max(policy.EnabledAt, now.Add(-alarmMaxDelay).UnixMilli()),
		now.UnixMilli(), now.Add(alarmPlanHorizon).UnixMilli(), notificationBatchWindow.Milliseconds())
	if err != nil {
		return
	}
	plan := alarmPlan{alarmScope: scope, PolicyVersion: policy.Version, Slots: alarmSlots(scope, policy.Version, jobs)}
	binding, err := h.root.ReadSyncBinding(ctx)
	if err != nil {
		return
	}
	route, relay := h.syncRoute.Load(), h.relay.status.Load()
	_, switching := h.root.ActiveSyncSwitch()
	switch {
	case switching != "" || h.root.SpaceJoinPending():
		plan.Slots = []alarmSlot{}
	case binding != nil:
		if binding.AccountID != account || route != nil && route.epoch == binding.Epoch && (slices.Contains(
			[]string{"unauthenticated", "forbidden", "not_entitled", "device_revoked", "entitlement_key_retired", "entitlement_key_unknown", "membership_required", "scope_denied", "epoch_mismatch"}, route.issue)) {
			plan.Slots = []alarmSlot{}
		} else if !binding.Paused && route != nil && route.epoch == binding.Epoch && (route.route == "lan" || route.route == "remote") {
			plan.FreshUntil = now.Add(alarmPlanFreshness).UnixMilli()
		}
	case relay != nil && relay.Mode == "s3":
		if !relay.Paused && !relay.LastChecked.IsZero() {
			plan.FreshUntil = relay.LastChecked.Add(alarmPlanFreshness).UnixMilli()
		}
	default:
		plan.FreshUntil = now.Add(alarmPlanFreshness).UnixMilli()
	}
	body, err := json.Marshal(plan)
	h.reminders.mu.Lock()
	defer h.reminders.mu.Unlock()
	if err == nil && ctx.Err() == nil && policy == h.reminders.policy && h.notificationAccount(ctx) == account &&
		h.root.StateGeneration() == generation && h.alarmScope(account) == scope {
		alarms.PublishNotificationAlarms(string(body))
	}
}

func (h *Host) ObserveNotificationAlarmScopes(ctx context.Context) {
	changes, stop, err := h.root.ObserveState()
	if err != nil {
		return
	}
	go func() {
		defer stop()
		for {
			select {
			case <-ctx.Done():
				return
			case events, open := <-changes:
				if !open {
					return
				}
				if len(events) == 0 || slices.ContainsFunc(events, func(event storage.SyncStateEvent) bool {
					return event.Kind == "" || event.Domain == "platform" && (event.Type == "" || event.Type == "plugin-installation" || event.Type == "plugin-setting")
				}) {
					read, cancel := context.WithTimeout(ctx, 3*time.Second)
					h.background.publishNotificationAlarms(read)
					cancel()
				}
			}
		}
	}()
}

func (h *Host) RefreshNotificationAlarms() {
	h.background.mu.Lock()
	for _, work := range h.background.notifications {
		work.next = time.Now()
	}
	h.background.mu.Unlock()
	h.background.wake()
}

func (h *Host) ImportNotificationAlarms(ctx context.Context, input, token string) error {
	_, done := h.root.UpdateGate.Enter(ctx, false)
	if done == nil {
		return storage.ErrConflict
	}
	defer done()
	if len(input) > 768*1024 {
		return storage.ErrBodyTooLarge
	}
	var handoff struct {
		Records []alarmDelivery `json:"records"`
	}
	if err := contract.Decode([]byte(input), &handoff); err != nil || handoff.Records == nil || len(handoff.Records) > 128 {
		return storage.ErrIncompatible
	}
	if len(handoff.Records) == 0 {
		return nil
	}
	h.accountMu.Lock()
	defer h.accountMu.Unlock()
	account := h.notificationAccount(ctx)
	if account == "" {
		return nil
	}
	scope := h.alarmScope(account)
	bindings := h.notificationBindings(ctx)
	allowed := make(map[string]bool, len(bindings))
	for id := range bindings {
		allowed[id] = true
	}
	policy := h.NotificationPolicy()
	now := time.Now()
	for _, delivery := range handoff.Records {
		if scope != delivery.alarmScope || delivery.PolicyVersion < 1 {
			continue
		}
		expires := time.UnixMilli(delivery.DeliveredAt).Add(notificationTokenTTL)
		activate := token != "" && delivery.Token == token && delivery.Outcome == "accepted" && policy.Enabled &&
			policy.Version == delivery.PolicyVersion && validAlarmToken(token) &&
			delivery.DeliveredAt <= now.UnixMilli() && expires.After(now)
		records, err := h.root.ApplyAlarmDelivery(ctx, delivery.Jobs, delivery.DeliveredAt, delivery.Outcome, allowed, activate)
		if err != nil {
			return err
		}
		if len(records) > 0 {
			h.reminders.mu.Lock()
			if h.notificationAccount(ctx) == account && h.reminders.policy == policy && h.alarmScope(account) == scope {
				h.retainNotificationToken(token, account, records, expires)
			}
			h.reminders.mu.Unlock()
		}
	}
	return ctx.Err()
}

func validAlarmToken(token string) bool {
	raw, err := base64.RawURLEncoding.Strict().DecodeString(token)
	return err == nil && len(raw) == 24
}

type notificationWork struct {
	remoteFirst, remoteNext time.Time
	hub                     *backgroundHub
	source                  *binding
	next                    time.Time
	code                    string
	dirty                   bool
	generation              uint64
	projected               bool
}

func (hub *backgroundHub) addNotifications(source *binding) error {
	if len(source.declaration.NotificationSources) == 0 {
		return nil
	}
	hub.mu.Lock()
	defer hub.mu.Unlock()
	if hub.closed {
		return storage.ErrForbidden
	}
	hub.notifications[source] = &notificationWork{hub: hub, source: source, next: time.Now().Add(300 * time.Millisecond), dirty: true}
	select {
	case hub.wakeSignal <- struct{}{}:
	default:
	}
	return nil
}

func (hub *backgroundHub) notificationChanged() {
	hub.mu.Lock()
	hub.signalSubscriptionsLocked(nil, "platform.notifications.list")
	hub.mu.Unlock()
	if system, ok := hub.host.system.(platform.NotificationChanges); ok {
		system.NotificationsChanged()
	}
	hub.wake()
}

func (work *notificationWork) invalidate(now time.Time, remote bool) {
	if remote && !work.dirty && work.code == "" {
		if work.remoteFirst.IsZero() {
			work.remoteFirst = now
		}
		work.remoteNext = now.Add(250 * time.Millisecond)
		if deadline := work.remoteFirst.Add(time.Second); deadline.Before(work.remoteNext) {
			work.remoteNext = deadline
		}
		return
	}
	work.remoteFirst, work.remoteNext = time.Time{}, time.Time{}
	work.dirty = true
	if next := now.Add(40 * time.Millisecond); work.next.IsZero() || next.Before(work.next) {
		work.next = next
	}
}

func (work *notificationWork) scheduledAt() time.Time {
	if !work.remoteNext.IsZero() && (work.next.IsZero() || work.remoteNext.Before(work.next)) {
		return work.remoteNext
	}
	return work.next
}

func (hub *backgroundHub) setRemotePull(active bool) {
	if hub == nil {
		return
	}
	hub.mu.Lock()
	defer hub.mu.Unlock()
	if hub.remotePull == active {
		return
	}
	hub.remotePull = active
	if !active {
		for _, work := range hub.notifications {
			if !work.remoteNext.IsZero() {
				work.remoteFirst, work.remoteNext = time.Time{}, time.Time{}
				work.dirty = true
				work.next = time.Now()
			}
		}
		select {
		case hub.wakeSignal <- struct{}{}:
		default:
		}
	}
}

func (work *notificationWork) process() {
	hub, source := work.hub, work.source
	hub.mu.Lock()
	if hub.closed || hub.notifications[source] != work || source.closed.Load() {
		hub.mu.Unlock()
		return
	}
	work.dirty = work.dirty || !work.remoteNext.IsZero()
	work.remoteFirst, work.remoteNext = time.Time{}, time.Time{}
	_, done := hub.host.root.UpdateGate.Enter(hub.life, false)
	if done == nil || hub.notificationRunning {
		if done != nil {
			done()
		}
		work.next = time.Now().Add(40 * time.Millisecond)
		hub.mu.Unlock()
		return
	}
	hub.notificationRunning = true
	hub.notificationWorkers.Add(1)
	work.next = time.Time{}
	dirty := work.dirty
	work.dirty = false
	hub.mu.Unlock()

	go func() {
		defer hub.notificationWorkers.Done()
		defer done()
		ctx, cancel := context.WithTimeout(hub.life, 12*time.Second)
		defer cancel()
		next := time.Time{}
		code := ""
		generation := work.generation
		projected := work.projected
		defer func() {
			if recover() != nil {
				code = "execution_failed"
				next = time.Now().Add(5 * time.Second)
			}
			hub.mu.Lock()
			if !hub.closed && hub.notifications[source] == work {
				work.generation, work.projected, work.code = generation, projected, code
				work.dirty = work.dirty || code != ""
				if work.next.IsZero() || !next.IsZero() && next.Before(work.next) {
					work.next = next
				}
			}
			hub.mu.Unlock()
			hub.publishNotificationAlarms(ctx)
			hub.mu.Lock()
			hub.notificationRunning = false
			hub.mu.Unlock()
			hub.notificationChanged()
		}()
		if err := source.current(ctx); err != nil {
			return
		}
		if hub.host.account != nil && hub.host.notificationAccount(ctx) == "" {
			hub.host.reminders.mu.Lock()
			clear(hub.host.reminders.tokens)
			hub.host.reminders.mu.Unlock()
			return
		}
		if dirty || !projected || generation != hub.host.root.StateGeneration() {
			plan, err := hub.host.notificationPlans(ctx, source.record.Key())
			if err == nil {
				err = plan.current(ctx)
			}
			if err == nil {
				intents := make([]storage.NotificationIntent, 0, len(plan.items))
				for _, entry := range plan.items {
					intents = append(intents, storage.NotificationIntent{SourceKey: entry.sourceKey, Item: entry.item})
				}
				_, err = source.session.ReconcileNotifications(ctx, plan.generation, intents)
			}
			if err != nil {
				code = broker.ErrorCode(err)
				next = time.Now().Add(5 * time.Second)
				if errors.Is(err, storage.ErrConflict) {
					next = time.Now().Add(100 * time.Millisecond)
				}
				return
			}
			generation, projected = plan.generation, true
		}
		if !hub.host.NotificationPolicy().Enabled {
			return
		}
		alarms, android := hub.host.system.(platform.NotificationAlarms)
		if android {
			next = time.Now().Add(time.Minute)
			if !alarms.NotificationAlarmsForeground() {
				return
			}
		}
		job, found, err := source.session.NextNotification(ctx)
		if err != nil || !found {
			return
		}
		due := time.UnixMilli(job.FireAt)
		if time.Now().Before(due) {
			if !android || due.Before(next) {
				next = due
			}
			return
		}
		next = hub.dispatchNotifications(ctx, work, generation)
		if next.IsZero() {
			next = time.Now().Add(80 * time.Millisecond)
		}
	}()
}

func (hub *backgroundHub) dispatchNotifications(ctx context.Context, current *notificationWork, generation uint64) (retryAt time.Time) {
	host := hub.host
	policy := host.NotificationPolicy()
	if !policy.Enabled {
		return
	}
	alarms, android := host.system.(platform.NotificationAlarms)
	account := host.notificationAccount(ctx)
	if host.account != nil && account == "" {
		return
	}
	eligible := map[string]*binding{}
	hub.mu.Lock()
	for source, work := range hub.notifications {
		if !work.dirty && work.code == "" && (work == current || work.projected && work.generation == generation) {
			eligible[source.record.ID()] = source
		}
	}
	hub.mu.Unlock()
	now := time.Now()
	ready, _, err := host.root.NotificationPage(ctx, storage.NotificationFilter{Installations: notificationInstallations(eligible), Feed: "upcoming",
		Until: now.Add(notificationBatchWindow).UnixMilli(), Limit: 32})
	if err != nil || len(ready) == 0 {
		return
	}
	first := ready[0].FireAt
	if first > now.UnixMilli() {
		return time.UnixMilli(first)
	}
	windowEnd := first + notificationBatchWindow.Milliseconds()
	if android {
		windowEnd = alarmWindowEnd(first)
	}
	ready = slices.DeleteFunc(ready, func(job storage.NotificationJob) bool { return job.FireAt >= windowEnd })
	last := ready[len(ready)-1].FireAt
	if first >= max(hub.startedAt, policy.EnabledAt) && last > now.UnixMilli() {
		return time.UnixMilli(last)
	}
	if android {
		jobs := make([]storage.AlarmJob, 0, len(ready))
		for _, job := range ready {
			jobs = append(jobs, storage.AlarmJob{JobID: job.JobID, State: job.State()})
		}
		body, err := json.Marshal(jobs)
		if err != nil || !alarms.ClaimNotificationAlarms(string(body)) {
			return now.Add(time.Second)
		}
	}
	claimed := []storage.NotificationJob{}
	status := "unknown"
	defer func() {
		ctx, stop := context.WithTimeout(context.Background(), 3*time.Second)
		defer stop()
		for _, job := range claimed {
			_ = eligible[job.InstallationID].session.FinishNotification(ctx, job.JobID, job.State(), status)
		}
	}()
	bySource := map[string]int{}
	for _, job := range ready {
		source := eligible[job.InstallationID]
		if source == nil || source.current(ctx) != nil || host.NotificationPolicy() != policy {
			continue
		}
		claimedJob, err := source.session.ClaimNotification(ctx, job.JobID, job.State(), generation, policy.NotificationPolicyValue, hub.startedAt, now.UnixMilli())
		if err != nil || !claimedJob {
			continue
		}
		bySource[job.Provider]++
		if len(claimed) >= 12 || bySource[job.Provider] > 4 {
			_ = source.session.FinishNotification(ctx, job.JobID, job.State(), "missed")
			continue
		}
		claimed = append(claimed, job)
	}
	if len(claimed) == 0 {
		return
	}
	sender, native := host.system.(platform.NotificationSender)
	if !native {
		status = "unavailable"
		return
	}
	available := hub.reserveNotificationBurst(now, claimed)
	claimed = slices.DeleteFunc(claimed, func(job storage.NotificationJob) bool {
		if available[job.Provider] {
			return false
		}
		_ = eligible[job.InstallationID].session.FinishNotification(ctx, job.JobID, job.State(), "missed")
		return true
	})
	if len(claimed) == 0 {
		return
	}
	if host.NotificationPolicy() != policy {
		status = "missed"
		return
	}
	payload := platform.Notification{Key: claimed[0].JobID, Count: len(claimed), Version: policy.Version, Preview: policy.ShowPreview}
	if policy.ShowPreview {
		var content struct{ Title, Body map[string]string }
		if err := json.Unmarshal(claimed[0].Payload, &content); err != nil {
			return
		}
		payload.Title = content.Title
	}
	token, err := host.newNotificationToken(account, claimed)
	if err != nil {
		status = "missed"
		return
	}
	payload.Token = token
	check := func(current context.Context) error {
		if host.NotificationPolicy() != policy {
			return platform.ErrNotificationPaused
		}
		if host.notificationAccount(current) != account {
			return storage.ErrForbidden
		}
		for _, job := range claimed {
			provider := eligible[job.InstallationID]
			if err := provider.session.NotificationDispatchCurrent(current, job.JobID, job.State(), generation, policy.NotificationPolicyValue); err != nil {
				return err
			}
		}
		return nil
	}
	err = sender.Notify(broker.WithSystemDispatch(ctx, check), payload)
	switch {
	case err == nil:
		status = "accepted"
	case errors.Is(err, platform.ErrNotificationPaused) || err.Error() == "notification_policy_changed":
		status = "missed"
	case errors.Is(err, platform.ErrNotificationPermission) || err.Error() == "notification_permission_denied":
		status = "permission-denied"
	case broker.ErrorCode(err) == "forbidden":
		status = "cancelled"
	case errors.Is(err, platform.ErrUnknown) || ctx.Err() != nil:
		status = "unknown"
	case errors.Is(err, platform.ErrUnavailable) || broker.ErrorCode(err) == "capability_unavailable":
		status = "unavailable"
	default:
		status = "failed"
	}
	if status != "accepted" && status != "unknown" {
		host.reminders.mu.Lock()
		delete(host.reminders.tokens, token)
		host.reminders.mu.Unlock()
	}
	return
}

func (hub *backgroundHub) reserveNotificationBurst(now time.Time, jobs []storage.NotificationJob) map[string]bool {
	hub.mu.Lock()
	defer hub.mu.Unlock()
	if hub.notificationBurstAt.IsZero() || now.Sub(hub.notificationBurstAt) >= notificationBatchWindow {
		hub.notificationBurstAt = now
		hub.notificationBursts = 0
		hub.notificationSourceBursts = map[string]int{}
	}
	if hub.notificationBursts >= 4 {
		return nil
	}
	sources := map[string]bool{}
	for _, job := range jobs {
		if hub.notificationSourceBursts[job.Provider] < 3 {
			sources[job.Provider] = true
		}
	}
	if len(sources) > 0 {
		hub.notificationBursts++
		for source := range sources {
			hub.notificationSourceBursts[source]++
		}
	}
	return sources
}
