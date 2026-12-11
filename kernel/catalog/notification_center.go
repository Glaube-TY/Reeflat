package catalog

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const notificationHorizon = 30 * 24 * time.Hour
const notificationTokenTTL = 10 * time.Minute

type notificationActivation struct {
	account string
	expires time.Time
	records []storage.NotificationJob
}

type notificationState struct {
	mu     sync.Mutex
	policy storage.NotificationPolicy
	tokens map[string]notificationActivation
}

func (h *Host) NotificationPolicy() storage.NotificationPolicy {
	h.reminders.mu.Lock()
	defer h.reminders.mu.Unlock()
	return h.reminders.policy
}

func (h *Host) ApplyNotificationPolicy(value storage.NotificationPolicy) error {
	if !storage.ValidNotificationPolicy(value) {
		return errors.New("invalid_argument")
	}
	h.reminders.mu.Lock()
	previous := h.reminders.policy
	if value.Version < previous.Version || value.Version == previous.Version && value != previous {
		h.reminders.mu.Unlock()
		return storage.ErrConflict
	}
	h.reminders.policy = value
	if previous != value && previous.Version != 0 {
		if alarms, ok := h.system.(platform.NotificationAlarms); ok {
			alarms.ClearNotificationAlarms()
		}
	}
	h.reminders.mu.Unlock()
	if previous != value {
		h.background.mu.Lock()
		for _, work := range h.background.notifications {
			work.next = time.Now()
		}
		h.background.mu.Unlock()
		h.background.notificationChanged()
	}
	return nil
}

func (h *Host) notificationAccount(ctx context.Context) string {
	if access := h.syncAccount.Load(); ctx.Err() == nil && access != nil {
		return access.id
	}
	return ""
}

func (h *Host) notificationAccountChanged() {
	h.reminders.mu.Lock()
	clear(h.reminders.tokens)
	if alarms, ok := h.system.(platform.NotificationAlarms); ok && h.reminders.policy.Version != 0 {
		alarms.ClearNotificationAlarms()
	}
	h.reminders.mu.Unlock()
	h.background.mu.Lock()
	for _, work := range h.background.notifications {
		work.dirty = true
		work.next = time.Now()
	}
	h.background.mu.Unlock()
	h.background.notificationChanged()
}

func (h *Host) notificationSettingsResult() map[string]any {
	value := h.NotificationPolicy()
	_, native := h.system.(platform.NotificationSender)
	permission := "not-applicable"
	if native {
		permission = "granted"
		if system, ok := h.system.(platform.NotificationPermission); ok {
			permission = system.NotificationPermissionState()
		}
	}
	configuration := "ready"
	if value.Version == 0 {
		configuration = "unreadable"
	}
	result := map[string]any{"enabled": value.Enabled, "showPreview": value.ShowPreview, "state": value.State,
		"version": value.Version, "enabledAt": value.EnabledAt, "configurationState": configuration, "supported": true,
		"nativeSupported": native, "permissionState": permission, "mode": "while-running"}
	if alarms, ok := h.system.(platform.NotificationAlarms); ok {
		state := alarms.NotificationAlarmStatus()
		result["backgroundMode"], result["exactAlarmState"], result["backgroundPlanExpired"] = state.BackgroundMode, state.ExactAlarmState, state.BackgroundPlanExpired
	}
	return result
}

func (h *Host) notificationBindings(ctx context.Context) map[string]*binding {
	result := map[string]*binding{}
	if h.notificationAccount(ctx) == "" && h.account != nil {
		return result
	}
	caller, _ := ctx.Value(pluginBindingKey{}).(*binding)
	var readable map[string]bool
	if caller != nil {
		readable = map[string]bool{caller.record.ID(): true}
		if caller.session.EntitySourcesAllowed() {
			if choices, _, err := h.entityCandidates(ctx, caller, ""); err == nil {
				for _, source := range choices {
					readable[source.publisher.record.ID()] = true
				}
			}
		}
	}
	var exposed map[string]bool
	if agentCall, _ := ctx.Value(notificationAgentKey{}).(bool); agentCall {
		exposed = map[string]bool{}
		for _, op := range (agentDomain{h}).publicOperations(ctx, "") {
			if op.DomainOperationKey != "read" || op.Agent == nil || op.Agent.Safety != "read" {
				continue
			}
			source := (agentDomain{h}).binding(op.Provider, "")
			if source != nil && h.pluginAPIAllowed(source.record.ID(), op.OperationKey) {
				exposed[op.Provider] = true
			}
		}
	} else if h.environment(ctx).Frontend == "service" && broker.Transport(ctx) != "" {
		exposed = map[string]bool{}
		for _, op := range h.API(nil, false).Discover(ctx) {
			if op.Provider != "" && op.DomainOperationKey == "read" {
				exposed[op.Provider] = true
			}
		}
	}
	h.mu.Lock()
	selected := make([]*binding, 0, len(h.bindings))
	for _, b := range h.bindings {
		selected = append(selected, b)
	}
	h.mu.Unlock()
	for _, b := range selected {
		id := b.record.ID()
		if len(b.declaration.NotificationSources) != 0 && (readable == nil || readable[id]) &&
			(exposed == nil || exposed[b.record.Key()]) && b.current(ctx) == nil {
			result[id] = b
		}
	}
	return result
}

func notificationInstallations(allowed map[string]*binding) []string {
	ids := make([]string, 0, len(allowed))
	for key := range allowed {
		ids = append(ids, key)
	}
	slices.Sort(ids)
	return ids
}

func notificationDefinition(operation, mode, input string, call func(context.Context, json.RawMessage) (any, error)) broker.Definition {
	return broker.Definition{Descriptor: broker.Descriptor{OperationID: "platform.notifications." + operation, DomainOperationKey: mode,
		Watchable: operation == "list", InputSchema: json.RawMessage(input), OutputSchema: json.RawMessage("{}")}, Call: call}
}

func (h *Host) notificationCenterDefinitions() []broker.Definition {
	return []broker.Definition{
		notificationDefinition("settings", "read", `{"type":"object","additionalProperties":false}`, func(ctx context.Context, input json.RawMessage) (any, error) {
			var empty struct{}
			if contract.Decode(input, &empty) != nil {
				return nil, errors.New("invalid_argument")
			}
			return h.notificationSettingsResult(), nil
		}),
		notificationDefinition("configure", "write", `{"type":"object"}`, func(context.Context, json.RawMessage) (any, error) { return nil, storage.ErrForbidden }),
		notificationDefinition("list", "read", `{"type":"object","properties":{"feed":{"enum":["pending","upcoming","history"]},"limit":{"type":"integer","minimum":1,"maximum":20},"cursor":{"type":"string","maxLength":320}},"additionalProperties":false}`, h.notificationList),
		notificationDefinition("conflicts", "read", `{"type":"object","properties":{"fireAt":{"type":"string"},"windowMinutes":{"type":"integer","minimum":1,"maximum":60},"excludeProvider":{"type":"string"},"excludeNotificationId":{"type":"string"}},"required":["fireAt"],"additionalProperties":false}`, h.notificationConflicts),
		notificationDefinition("dismiss", "write", `{"type":"object","properties":{"jobId":{"type":"string","pattern":"^[a-f0-9]{64}$"},"state":{"type":"string","pattern":"^[a-f0-9]{64}$"}},"required":["jobId","state"],"additionalProperties":false}`, h.notificationDismiss),
		notificationDefinition("open", "read", `{"type":"object","properties":{"jobId":{"type":"string"},"token":{"type":"string"}},"additionalProperties":false}`, h.notificationOpen),
	}
}

type notificationCursor struct {
	Scope           string
	From, Until, At int64
	ID              string
}

func notificationItem(job storage.NotificationJob) map[string]any {
	return map[string]any{"jobId": job.JobID, "installationId": job.InstallationID, "provider": job.Provider, "sourceKey": job.SourceKey,
		"notificationId": job.ID, "occurrenceKey": job.OccurrenceKey, "fireAt": job.FireAt, "payload": job.Payload, "state": job.State(), "status": job.Status(),
		"updatedAt": job.UpdatedAt, "scheduleState": job.ScheduleState, "scheduleGeneration": job.ScheduleGeneration, "deliveryState": job.DeliveryState,
		"deliveredAt": job.DeliveredAt, "readAt": job.ReadAt, "clearedAt": job.ClearedAt, "target": job.Target}
}

func (h *Host) notificationList(ctx context.Context, input json.RawMessage) (any, error) {
	var args struct {
		Feed   string `json:"feed"`
		Limit  *int   `json:"limit"`
		Cursor string `json:"cursor"`
	}
	if contract.Decode(input, &args) != nil || len(args.Cursor) > 320 {
		return nil, errors.New("invalid_argument")
	}
	filter := storage.NotificationFilter{Feed: args.Feed, Limit: 10}
	if filter.Feed == "" {
		filter.Feed = "pending"
	}
	if !slices.Contains([]string{"pending", "upcoming", "history"}, filter.Feed) {
		return nil, errors.New("invalid_argument")
	}
	if args.Limit != nil {
		filter.Limit = *args.Limit
	}
	if filter.Limit < 1 || filter.Limit > 20 {
		return nil, errors.New("invalid_argument")
	}
	filter.Limit++
	allowed := h.notificationBindings(ctx)
	filter.Installations = notificationInstallations(allowed)
	scopeData, _ := json.Marshal([]any{h.catalogContext, filter.Feed, filter.Installations})
	sum := sha256.Sum256(scopeData)
	cursor := notificationCursor{Scope: hex.EncodeToString(sum[:]), From: time.Now().UnixMilli()}
	cursor.Until = cursor.From + notificationHorizon.Milliseconds()
	if args.Cursor != "" {
		body, err := base64.RawURLEncoding.DecodeString(args.Cursor)
		var supplied notificationCursor
		if err != nil || contract.Decode(body, &supplied) != nil || supplied.Scope != cursor.Scope ||
			len(supplied.ID) != 64 || supplied.At < 0 || supplied.From < cursor.From-int64((24*time.Hour)/time.Millisecond) ||
			supplied.Until-supplied.From != notificationHorizon.Milliseconds() {
			return nil, storage.ErrConflict
		}
		cursor = supplied
	}
	filter.From, filter.Until, filter.AfterFire, filter.AfterID = cursor.From, cursor.Until, cursor.At, cursor.ID
	jobs, total, err := h.root.NotificationPage(ctx, filter)
	if err != nil {
		return nil, err
	}
	hasMore := len(jobs) == filter.Limit
	if hasMore {
		jobs = jobs[:len(jobs)-1]
	}
	counts, err := h.root.NotificationUnread(ctx, filter.Installations)
	if err != nil {
		return nil, err
	}
	var minutes map[int64]int
	if filter.Feed == "upcoming" {
		minutes, err = h.root.NotificationMinuteCounts(ctx, filter.Installations, jobs)
		if err != nil {
			return nil, err
		}
	}
	items := make([]map[string]any, 0, len(jobs))
	for _, job := range jobs {
		item := notificationItem(job)
		if count := minutes[job.FireAt/60000*60000]; count > 1 {
			item["conflictCount"] = count
		}
		items = append(items, item)
	}
	var next any
	if hasMore {
		last := jobs[len(jobs)-1]
		cursor.At, cursor.ID = last.FireAt, last.JobID
		body, _ := json.Marshal(cursor)
		next = base64.RawURLEncoding.EncodeToString(body)
	}
	issues := []map[string]string{}
	h.background.mu.Lock()
	for source, work := range h.background.notifications {
		if allowed[source.record.ID()] == source && (work.code != "" || work.dirty) {
			issues = append(issues, map[string]string{"provider": source.record.Key(), "code": "stale"})
		}
	}
	h.background.mu.Unlock()
	slices.SortFunc(issues, func(a, b map[string]string) int { return strings.Compare(a["provider"], b["provider"]) })
	return map[string]any{"items": items, "totalCount": total, "unreadCount": counts.Unread, "unconfirmedCount": counts.Unconfirmed,
		"nextCursor": next, "coverageUntil": cursor.Until, "errors": issues}, nil
}

func (h *Host) notificationConflicts(ctx context.Context, input json.RawMessage) (any, error) {
	var args struct {
		Fire            string `json:"fireAt"`
		Window          *int   `json:"windowMinutes"`
		ExcludeProvider string `json:"excludeProvider"`
		ExcludeID       string `json:"excludeNotificationId"`
	}
	if contract.Decode(input, &args) != nil || (args.ExcludeID == "") != (args.ExcludeProvider == "") ||
		args.ExcludeID != "" && (!contract.PluginKey(args.ExcludeProvider) || !contract.IsID(args.ExcludeID)) {
		return nil, errors.New("invalid_argument")
	}
	fire, err := contract.ParseUTCTime(args.Fire)
	if err != nil {
		return nil, errors.New("invalid_argument")
	}
	width := int64(60000)
	if args.Window != nil {
		if *args.Window < 1 || *args.Window > 60 {
			return nil, errors.New("invalid_argument")
		}
		width *= int64(*args.Window)
	}
	start := fire.UnixMilli() / width * width
	allowed := h.notificationBindings(ctx)
	filter := storage.NotificationFilter{Installations: notificationInstallations(allowed),
		Feed: "upcoming", From: start, Until: start + width, Limit: 20, ExcludeModule: args.ExcludeProvider, ExcludeID: args.ExcludeID}
	if caller, _ := ctx.Value(pluginBindingKey{}).(*binding); caller != nil {
		if caller.current(ctx) != nil {
			return nil, storage.ErrForbidden
		}
		filter.OwnInstallation = caller.record.ID()
		filter.TargetSources = map[string][]string{}
		if caller.session.EntitySourcesAllowed() {
			if sources, _, err := h.entityCandidates(ctx, caller, ""); err == nil {
				for _, candidate := range sources {
					id := candidate.publisher.record.ID()
					filter.TargetSources[id] = append(filter.TargetSources[id], candidate.source.Key)
				}
			}
		}
	}
	jobs, count, err := h.root.NotificationPage(ctx, filter)
	if err != nil {
		return nil, err
	}
	items := make([]map[string]any, 0, len(jobs))
	for _, job := range jobs {
		var payload struct{ Title map[string]string }
		if err := json.Unmarshal(job.Payload, &payload); err != nil {
			return nil, err
		}
		items = append(items, map[string]any{"jobId": job.JobID, "provider": job.Provider, "sourceKey": job.SourceKey,
			"notificationId": job.ID, "fireAt": job.FireAt, "title": payload.Title})
	}
	for _, source := range allowed {
		if source.current(ctx) != nil {
			return nil, storage.ErrForbidden
		}
	}
	return map[string]any{"bucketStart": start, "bucketEnd": start + width, "coverageUntil": time.Now().Add(notificationHorizon).UnixMilli(),
		"count": count, "items": items}, nil
}

func (h *Host) notificationDismiss(ctx context.Context, input json.RawMessage) (any, error) {
	var args struct {
		ID    string `json:"jobId"`
		State string `json:"state"`
	}
	if contract.Decode(input, &args) != nil {
		return nil, errors.New("invalid_argument")
	}
	job, err := h.root.NotificationJob(ctx, args.ID)
	if err != nil {
		return nil, err
	}
	if h.notificationBindings(ctx)[job.InstallationID] == nil {
		return nil, storage.ErrForbidden
	}
	if err := h.root.DismissNotification(ctx, args.ID, args.State); err != nil {
		return nil, err
	}
	h.background.notificationChanged()
	return true, nil
}

func (h *Host) newNotificationToken(account string, records []storage.NotificationJob) (string, error) {
	var key [24]byte
	if _, err := rand.Read(key[:]); err != nil {
		return "", err
	}
	token := base64.RawURLEncoding.EncodeToString(key[:])
	h.reminders.mu.Lock()
	defer h.reminders.mu.Unlock()
	if !h.retainNotificationToken(token, account, records, time.Now().Add(notificationTokenTTL)) {
		return "", platform.ErrUnavailable
	}
	return token, nil
}

func (h *Host) retainNotificationToken(token, account string, records []storage.NotificationJob, expires time.Time) bool {
	now := time.Now()
	for key, entry := range h.reminders.tokens {
		if !entry.expires.After(now) || entry.account != account {
			delete(h.reminders.tokens, key)
		}
	}
	if len(h.reminders.tokens) >= 128 {
		return false
	}
	if h.reminders.tokens == nil {
		h.reminders.tokens = map[string]notificationActivation{}
	}
	h.reminders.tokens[token] = notificationActivation{account: account, records: records, expires: expires}
	return true
}

func (h *Host) notificationOpen(ctx context.Context, input json.RawMessage) (any, error) {
	var args struct {
		Job   string `json:"jobId"`
		Token string `json:"token"`
	}
	if contract.Decode(input, &args) != nil || (args.Job == "") == (args.Token == "") || len(args.Token) > 64 {
		return nil, errors.New("invalid_argument")
	}
	account := h.notificationAccount(ctx)
	if account == "" || h.environment(ctx).Frontend == "service" {
		return nil, storage.ErrForbidden
	}
	if _, plugin := ctx.Value(pluginBindingKey{}).(*binding); plugin {
		return nil, storage.ErrForbidden
	}
	allowed := h.notificationBindings(ctx)
	var expected string
	if args.Token != "" {
		h.reminders.mu.Lock()
		entry, found := h.reminders.tokens[args.Token]
		delete(h.reminders.tokens, args.Token)
		h.reminders.mu.Unlock()
		if !found || entry.account != account || !entry.expires.After(time.Now()) || len(entry.records) == 0 {
			return nil, storage.ErrNotFound
		}
		if len(entry.records) > 1 {
			for _, record := range entry.records {
				job, err := h.root.NotificationJob(ctx, record.JobID)
				if err != nil || job.State() != record.State() || job.ScheduleState != "planned" {
					continue
				}
				if source := allowed[job.InstallationID]; source != nil && source.current(ctx) == nil &&
					(job.Target == nil || source.session.CheckNotificationTarget(ctx, *job.Target) == nil) && h.notificationAccount(ctx) == account {
					return map[string]any{"center": true, "jobId": job.JobID}, nil
				}
			}
			return nil, storage.ErrNotFound
		}
		args.Job, expected = entry.records[0].JobID, entry.records[0].State()
	}
	job, err := h.root.NotificationJob(ctx, args.Job)
	if err != nil {
		return nil, err
	}
	if expected != "" && (job.State() != expected || job.ScheduleState != "planned") {
		return nil, storage.ErrNotFound
	}
	source := allowed[job.InstallationID]
	if source == nil || source.current(ctx) != nil || job.Provider != source.record.Key() || h.notificationAccount(ctx) != account {
		return nil, storage.ErrNotFound
	}
	if job.Target == nil {
		return map[string]any{"center": true, "jobId": job.JobID}, nil
	}
	target, ok := source.declaration.EntitySource(job.Target.SourceKey)
	if !ok || target.Open == nil {
		return nil, storage.ErrNotFound
	}
	if source.session.CheckNotificationTarget(ctx, *job.Target) != nil || source.current(ctx) != nil || h.notificationAccount(ctx) != account {
		return nil, storage.ErrNotFound
	}
	return map[string]any{"jobId": job.JobID, "moduleKey": source.record.Key(), "viewKey": target.Open.ViewKey,
		"detail": ViewNavigationDetail{OperationKey: target.Open.OperationKey, EntityID: job.Target.EntityID}}, nil
}
