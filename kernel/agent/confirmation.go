package agent

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"

	"github.com/cloudwego/eino/components/tool"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

const confirmationLimit = 128

type ProposedTask struct {
	Title     string `json:"title"`
	PlanDay   string `json:"planDay,omitempty"`
	DueAt     string `json:"dueAt,omitempty"`
	Priority  string `json:"priority,omitempty"`
	ProjectID string `json:"projectId,omitempty"`
}

type Action struct {
	ID string `json:"id"`
	ProposedTask
	Kind             string            `json:"kind,omitempty"`
	PluginKey        string            `json:"pluginKey,omitempty"`
	PluginName       map[string]string `json:"pluginName,omitempty"`
	InstallationID   string            `json:"installationId,omitempty"`
	PackageDigest    string            `json:"packageDigest,omitempty"`
	Allocate         []string          `json:"allocate,omitempty"`
	Allocated        map[string]string `json:"allocated,omitempty"`
	Safety           string            `json:"safety,omitempty"`
	Operation        string            `json:"operation,omitempty"`
	Outcome          string            `json:"outcome,omitempty"`
	Arguments        json.RawMessage   `json:"arguments,omitempty"`
	Preview          string            `json:"preview,omitempty"`
	Mood             string            `json:"mood,omitempty"`
	Source           string            `json:"source,omitempty"`
	MaterialID       string            `json:"materialId,omitempty"`
	ProjectName      string            `json:"projectName,omitempty"`
	InputFingerprint string            `json:"inputFingerprint,omitempty"`
	EntityID         string            `json:"entityId,omitempty"`
	RequestID        string            `json:"requestId,omitempty"`
	ExpectedRevision int64             `json:"expectedRevision"`
	Revision         int64             `json:"revision,omitempty"`
	Result           json.RawMessage   `json:"result,omitempty"`
	SortKey          int64             `json:"sortKey,omitempty"`
	Status           string            `json:"status"`
	Code             string            `json:"code,omitempty"`
}

const confirmationVersion = 1

type Confirmation struct {
	Version        int      `json:"version"`
	ID             string   `json:"id"`
	SessionID      string   `json:"sessionId"`
	RunID          string   `json:"runId"`
	Owner          string   `json:"owner"`
	InstallationID string   `json:"installationId"`
	Fingerprint    string   `json:"fingerprint"`
	Automatic      bool     `json:"automatic,omitempty"`
	Transport      string   `json:"transport,omitempty"`
	Status         string   `json:"status"`
	Actions        []Action `json:"actions"`
}

type ConfirmationDecision struct {
	ConfirmationID    string    `json:"confirmationId"`
	Decision          string    `json:"decision"`
	SelectedActionIDs *[]string `json:"selectedActionIds,omitempty"`
}

func (s *Service) grant(ctx context.Context, key, installationID, operation string, write bool) error {
	if ExternalTransport(ctx) == "" {
		configuration, err := s.settings(ctx)
		if err != nil {
			return err
		}
		if !configuration.Enabled {
			return storage.ErrForbidden
		}
	}
	scopeOperation := operation
	if key == PlatformKey && ReceiptAction(ctx) != "" {
		scopeOperation = ReceiptAction(ctx)
	}
	if !s.domain.AllowsPluginAPI(installationID, scopeOperation) {
		return storage.ErrForbidden
	}
	for _, plugin := range s.domain.Plugins(ctx) {
		if plugin.Key == key && plugin.InstallationID == installationID && (plugin.Grant == WriteGrant || !write && plugin.Grant == ReadGrant) {
			return nil
		}
	}
	return storage.ErrForbidden
}

func (s *Service) invoke(ctx context.Context, key, installationID, operation string, input any, write bool) (any, error) {
	return s.invokeAuthorized(ctx, key, installationID, operation, input, write, !write)
}

func (s *Service) invokeAuthorized(ctx context.Context, key, installationID, operation string, input any, write, readOnly bool) (any, error) {
	s.grants.RLock()
	defer s.grants.RUnlock()
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if err := s.grant(ctx, key, installationID, operation, write); err != nil {
		return nil, err
	}
	ctx = context.WithValue(ctx, toolAuthorityKey{}, toolAuthority{key, operation, s.domain.AllowsPluginAPI, write && !readOnly})
	if readOnly {
		ctx = contract.WithReadOnly(ctx)
	}
	return s.domain.Invoke(ctx, key, installationID, operation, input)
}

type toolAuthorityKey struct{}
type toolAuthority struct {
	provider  string
	operation string
	allowed   func(string, string) bool
	write     bool
}

func AllowsDelegatedAPI(ctx context.Context, provider, installation, operation, effect string) bool {
	authority, scoped := ctx.Value(toolAuthorityKey{}).(toolAuthority)
	if !scoped {
		return true
	}
	if !authority.allowed(installation, operation) {
		return false
	}
	if effect != "write" || authority.write && provider == authority.provider {
		return true
	}
	return authority.write && authority.provider == "capsules" && provider == "notes" &&
		slices.Contains([]string{"archive", "review-reconcile"}, authority.operation) &&
		slices.Contains([]string{"create", "append-body", "outcome", "source-state", "source-commit", "reconcile"}, operation)
}

func InvocationRequestID(ctx context.Context) string {
	id, _ := ctx.Value(invocationRequestKey{}).(string)
	return id
}

type invocationRequestKey struct{}

func proposedTasks(input []ProposedTask) ([]ProposedTask, error) {
	if len(input) == 0 || len(input) > 8 {
		return nil, invalid
	}
	normalized := make([]ProposedTask, len(input))
	for index, task := range input {
		task.Title = strings.TrimSpace(task.Title)
		if task.Title == "" || len(task.Title) > 240 || strings.ContainsAny(task.Title, "\r\n\x00") || task.ProjectID != "" && !contract.IsID(task.ProjectID) {
			return nil, invalid
		}
		if task.PlanDay != "" {
			if _, err := time.Parse(time.DateOnly, task.PlanDay); err != nil {
				return nil, invalid
			}
		}
		if task.DueAt != "" {
			due, err := time.Parse(time.RFC3339, task.DueAt)
			if err != nil {
				return nil, invalid
			}
			task.DueAt = due.UTC().Format("2006-01-02T15:04:05.000Z")
		}
		if !slices.Contains([]string{"", "low", "medium", "high"}, task.Priority) {
			return nil, invalid
		}
		normalized[index] = task
	}
	return normalized, nil
}

func (s *Service) taskProjects(ctx context.Context, installationID string, tasks []ProposedTask) (map[string]string, error) {
	needed := make(map[string]bool)
	for _, task := range tasks {
		if task.ProjectID != "" {
			needed[task.ProjectID] = true
		}
	}
	names := make(map[string]string)
	cursor := ""
	for pageIndex := 0; pageIndex < 5 && len(needed) > 0; pageIndex++ {
		input := map[string]string{"kind": "project"}
		if cursor != "" {
			input["cursor"] = cursor
		}
		result, err := s.invoke(ctx, "tasks", installationID, "organization-list", input, false)
		if err != nil {
			return nil, err
		}
		var page struct {
			Items []struct {
				ID   string `json:"projectId"`
				Name string `json:"name"`
			} `json:"items"`
			NextCursor string `json:"nextCursor"`
		}
		if !decodeResult(result, &page) {
			return nil, modelUnavailable
		}
		for _, project := range page.Items {
			if needed[project.ID] {
				names[project.ID] = project.Name
				delete(needed, project.ID)
			}
		}
		if page.NextCursor == "" {
			break
		}
		cursor = page.NextCursor
	}
	if len(needed) != 0 {
		return nil, storage.ErrNotFound
	}
	return names, nil
}

func planFingerprint(plan Confirmation) (string, error) {
	actions := make([]any, len(plan.Actions))
	for index, action := range plan.Actions {
		parameters := []any{action.ID, action.Title, action.PlanDay, action.DueAt, action.Priority, action.ProjectID, action.ProjectName,
			action.Kind, action.PluginKey, action.InstallationID, action.PackageDigest, action.Operation, action.Outcome,
			string(action.Arguments), action.Preview, action.Mood, action.Source, action.Safety}
		for _, field := range action.Allocate {
			parameters = append(parameters, field)
		}
		actions[index] = parameters
	}
	parameters := []any{plan.Owner, plan.ID, plan.RunID, plan.SessionID, plan.InstallationID, actions, plan.Automatic}
	if plan.Transport != "" {
		parameters = append(parameters, plan.Transport)
	}
	return parameterFingerprint(parameters)
}

func parameterFingerprint(value any) (string, error) {
	body, err := contract.CanonicalJSON(value)
	if err != nil {
		return "", err
	}
	hash := sha256.Sum256(body)
	return hex.EncodeToString(hash[:]), nil
}

func (s *Service) taskActions(ctx context.Context, plugin Plugin, proposals []ProposedTask) ([]Action, error) {
	normalized, err := proposedTasks(proposals)
	if err != nil {
		return nil, err
	}
	names, err := s.taskProjects(ctx, plugin.InstallationID, normalized)
	if err != nil {
		return nil, err
	}
	result := make([]Action, 0, len(normalized))
	for _, task := range normalized {
		result = append(result, Action{ProposedTask: task, ProjectName: names[task.ProjectID], Kind: "task", Safety: "routine", PluginKey: plugin.Key, InstallationID: plugin.InstallationID, PackageDigest: plugin.PackageDigest, Operation: "create", Outcome: "outcome"})
	}
	return result, nil
}

func (s *Service) submitActions(ctx context.Context, current *run, actions []Action, name string) (string, error) {
	s.mutex.Lock()
	if err := ctx.Err(); err != nil {
		s.mutex.Unlock()
		return "", err
	}
	if s.closed || s.runs[current.snapshot.RunID] != current {
		s.mutex.Unlock()
		return "", storage.ErrForbidden
	}
	if receipt, err := s.previousRunActions(ctx, current, actions); receipt != "" || err != nil {
		s.mutex.Unlock()
		return receipt, err
	}
	automatic := automaticallyApproves(current.approvalMode, actions)
	planID := current.snapshot.ConfirmationID
	if automatic {
		planID = ""
	}
	plan, err := s.proposeActions(ctx, current.snapshot.SessionID, current.snapshot.RunID, planID, actions, automatic)
	if err == nil && automatic {
		plan, err = s.stageDecision(ctx, plan, nil)
		if err == nil {
			s.decisions[plan.ID] = make(chan struct{})
		}
	} else if err == nil {
		current.snapshot.ConfirmationID = plan.ID
		s.event(current, "confirmation", "", name)
	}
	if err == nil && automatic {
		err = current.recovery.rememberWrites(plan)
		if err != nil {
			s.finishDecisionLocked(plan.ID)
		}
	}
	s.mutex.Unlock()
	if err != nil {
		return "", err
	}
	if !automatic {
		return "", tool.StatefulInterrupt(ctx, plan.ID, plan.ID)
	}
	plan, err = s.executeDecision(ctx, plan)
	if err != nil {
		return "", err
	}
	s.mutex.Lock()
	err = current.recovery.rememberWrites(plan)
	s.mutex.Unlock()
	if err != nil {
		return "", err
	}
	receipt, completed := confirmationReceipt(plan)
	s.toolFinished(ctx, current, name, completed, nil)
	return receipt, nil
}

func confirmationReceipt(plan Confirmation) (string, int) {
	receipts := make([]map[string]string, 0, len(plan.Actions))
	completed := 0
	for _, action := range plan.Actions {
		receipts = append(receipts, map[string]string{"title": action.Title, "status": action.Status, "code": action.Code, "entityId": action.EntityID, "result": clip(string(action.Result), 1000)})
		if action.Status == "created" || action.Status == "completed" {
			completed++
		}
	}
	receipt, _ := marshalTool(map[string]any{"status": plan.Status, "actions": receipts})
	return receipt, completed
}

func (s *Service) proposeActions(ctx context.Context, sessionID, runID, planID string, actions []Action, automatic bool) (Confirmation, error) {
	var plan Confirmation
	var err error
	if planID != "" {
		plan, err = s.confirmation(ctx, planID)
		if err != nil {
			return plan, err
		}
		if plan.Status != "pending" || plan.Version != confirmationVersion || plan.RunID != runID || plan.Automatic {
			return plan, busy
		}
	} else {
		plans, err := listRecords[Confirmation](ctx, s, "confirmation:", confirmationLimit)
		if err != nil {
			return plan, err
		}
		if len(plans) >= confirmationLimit {
			return plan, invalid
		}
		id, err := contract.NewID()
		if err != nil {
			return plan, err
		}
		plan = Confirmation{Version: confirmationVersion, ID: id, SessionID: sessionID, RunID: runID, Owner: s.store.Scope(), Automatic: automatic, Status: "pending"}
	}
	if len(actions) == 0 || len(plan.Actions)+len(actions) > 8 {
		return Confirmation{}, invalid
	}
	for _, action := range actions {
		if err = s.checkAction(ctx, plan, action); err != nil {
			return Confirmation{}, err
		}
		action.ID, err = contract.NewID()
		if err != nil {
			return Confirmation{}, err
		}
		action.Status = "pending"
		plan.Actions = append(plan.Actions, action)
	}
	plan.Fingerprint, err = planFingerprint(plan)
	if err != nil {
		return Confirmation{}, err
	}
	if automatic {
		return plan, nil
	}
	return plan, saveRecord(ctx, s, "confirmation:"+plan.ID, plan)
}

func (action Action) target(plan Confirmation) (plugin, installation, operation, outcome string) {
	if action.Kind == "" {
		return "tasks", plan.InstallationID, "create", "outcome"
	}
	return action.PluginKey, action.InstallationID, action.Operation, action.Outcome
}

func (s *Service) checkAction(ctx context.Context, plan Confirmation, action Action) error {
	plugin, installation, operation, _ := action.target(plan)
	if err := s.grant(ctx, plugin, installation, operation, true); err != nil {
		return err
	}
	if action.PackageDigest != "" {
		for _, current := range s.domain.Plugins(ctx) {
			if current.Key == plugin && current.InstallationID == installation && current.PackageDigest == action.PackageDigest {
				return nil
			}
		}
		return storage.ErrConflict
	}
	return nil
}

func (plan Confirmation) Public() Confirmation {
	plan.Actions = slices.Clone(plan.Actions)
	for index := range plan.Actions {
		action := &plan.Actions[index]
		action.Arguments, action.Allocate, action.Allocated = nil, nil, nil
		action.PackageDigest = ""
		action.InputFingerprint = ""
	}
	return plan
}

func (s *Service) confirmation(ctx context.Context, id string) (Confirmation, error) {
	if !contract.IsID(id) {
		return Confirmation{}, invalid
	}
	plan, found, err := readRecord[Confirmation](ctx, s, "confirmation:"+id)
	if err != nil {
		return plan, err
	}
	if !found {
		return plan, storage.ErrNotFound
	}
	return s.validateConfirmation(plan, id)
}

func (s *Service) validateConfirmation(plan Confirmation, id string) (Confirmation, error) {
	fingerprint, err := planFingerprint(plan)
	if err != nil || plan.Owner != s.store.Scope() || plan.ID != id || plan.Fingerprint != fingerprint || plan.Version != confirmationVersion {
		return Confirmation{}, storage.ErrIncompatible
	}
	for _, action := range plan.Actions {
		if action.EntityID == "" && action.RequestID == "" {
			continue
		}
		fingerprint, err := actionFingerprint(action)
		if err != nil || action.ExpectedRevision != 0 || actionCreatesEntity(action.Kind) && !contract.IsID(action.EntityID) || !contract.IsID(action.RequestID) || action.Kind == "capsule" && !contract.IsID(action.MaterialID) || action.InputFingerprint != fingerprint {
			return Confirmation{}, storage.ErrIncompatible
		}
	}
	return plan, nil
}

func (s *Service) Confirmations(ctx context.Context, sessionID string) ([]Confirmation, error) {
	if sessionID != "" && !contract.IsID(sessionID) {
		return nil, invalid
	}
	plans, err := listRecords[Confirmation](ctx, s, "confirmation:", confirmationLimit)
	if err != nil {
		return nil, err
	}
	result := make([]Confirmation, 0, len(plans))
	for _, plan := range plans {
		if sessionID != "" && plan.SessionID == sessionID || sessionID == "" && slices.Contains([]string{"pending", "working", "unknown"}, plan.Status) {
			if _, err := s.validateConfirmation(plan, plan.ID); err != nil {
				return nil, err
			}
			result = append(result, plan)
		}
	}
	return result, nil
}

func (s *Service) Decide(ctx context.Context, decision ConfirmationDecision) (Confirmation, error) {
	if decision.Decision != "approve" && decision.Decision != "reject" {
		return Confirmation{}, invalid
	}
	s.mutex.Lock()
	plan, err := s.prepareDecision(ctx, decision)
	if err != nil || s.decisions[plan.ID] != nil || plan.Status != "working" {
		s.mutex.Unlock()
		return plan, err
	}
	s.decisions[plan.ID] = make(chan struct{})
	s.workers.Add(1)
	s.mutex.Unlock()
	defer s.workers.Done()
	return s.executeDecision(ctx, plan)
}

func (s *Service) finishDecisionLocked(id string) {
	close(s.decisions[id])
	delete(s.decisions, id)
}

func (s *Service) executeDecision(ctx context.Context, plan Confirmation) (Confirmation, error) {
	defer func() {
		s.mutex.Lock()
		s.finishDecisionLocked(plan.ID)
		s.mutex.Unlock()
	}()
	return s.apply(ctx, plan)
}

func (s *Service) prepareDecision(ctx context.Context, decision ConfirmationDecision) (Confirmation, error) {
	if s.closed {
		return Confirmation{}, storage.ErrForbidden
	}
	plan, err := s.confirmation(ctx, decision.ConfirmationID)
	if err != nil {
		return Confirmation{}, err
	}
	if plan.Status != "pending" {
		if plan.Status == "working" && s.decisions[plan.ID] == nil {
			plan.Status = "unknown"
		}
		return plan, nil
	}
	if plan.Transport != "" && decision.Decision == "approve" {
		if _, err := s.currentExternalSession(ctx, plan.SessionID); err != nil {
			return Confirmation{}, err
		}
		ctx = s.externalExecution(ctx, plan.SessionID, plan.Transport)
	}
	if s.runs[plan.RunID] != nil {
		return plan, busy
	}
	if plan.Transport == "" {
		snapshot, found, err := readRecord[RunSnapshot](ctx, s, "run:"+plan.RunID)
		if err != nil {
			return plan, err
		}
		if !found || snapshot.SessionID != plan.SessionID || snapshot.State != "awaiting-confirmation" && snapshot.State != "running" && snapshot.State != "interrupted" {
			return plan, busy
		}
		if decision.Decision == "approve" {
			if snapshot.ConfirmationID != plan.ID {
				return plan, busy
			}
			recovery, err := s.readRunResume(ctx, snapshot)
			if err != nil {
				return plan, err
			}
			checkpoint, hasCheckpoint, err := (checkpointStore{s}).Get(ctx, plan.RunID)
			clear(checkpoint)
			if err != nil {
				return plan, err
			}
			if recovery == nil || !hasCheckpoint {
				return plan, busy
			}
		}
		if snapshot.ReplyPosition != nil {
			reply, found, err := readRecord[Message](ctx, s, messageKey(snapshot.SessionID, *snapshot.ReplyPosition))
			if err != nil {
				return plan, err
			}
			if !found || reply.Role != "assistant" || reply.RunID != plan.RunID {
				return plan, storage.ErrConflict
			}
		}
	}
	if decision.Decision == "reject" {
		plan.Status = "rejected"
		for index := range plan.Actions {
			plan.Actions[index].Status = "skipped"
		}
		return plan, s.saveDecisionLocked(ctx, plan)
	}
	return s.stageDecision(ctx, plan, decision.SelectedActionIDs)
}

func (s *Service) stageDecision(ctx context.Context, plan Confirmation, selectedActionIDs *[]string) (Confirmation, error) {
	selected := map[string]bool{}
	if selectedActionIDs != nil {
		for _, id := range *selectedActionIDs {
			if selected[id] || !slices.ContainsFunc(plan.Actions, func(action Action) bool { return action.ID == id }) {
				return Confirmation{}, invalid
			}
			selected[id] = true
		}
		if len(selected) == 0 {
			return Confirmation{}, invalid
		}
	}
	for index := range plan.Actions {
		action := &plan.Actions[index]
		if selectedActionIDs != nil && !selected[action.ID] {
			action.Status = "skipped"
			continue
		}
		if err := s.checkAction(ctx, plan, *action); err != nil {
			return Confirmation{}, err
		}
		var err error
		action.RequestID, err = contract.NewID()
		if err != nil {
			return Confirmation{}, err
		}
		if action.Kind == "plugin" {
			var original struct {
				RequestID string `json:"requestId"`
			}
			if json.Unmarshal(action.Arguments, &original) != nil {
				return Confirmation{}, storage.ErrIncompatible
			}
			if original.RequestID != "" {
				if !contract.IsID(original.RequestID) {
					return Confirmation{}, invalid
				}
				action.RequestID = original.RequestID
			}
		}
		if actionCreatesEntity(action.Kind) {
			action.EntityID, err = contract.NewID()
			if err != nil {
				return Confirmation{}, err
			}
		}
		if action.Kind == "capsule" {
			action.MaterialID, err = contract.NewID()
			if err != nil {
				return Confirmation{}, err
			}
		}
		if len(action.Allocate) != 0 {
			action.Allocated = make(map[string]string, len(action.Allocate))
			for _, field := range action.Allocate {
				id, allocateErr := contract.NewID()
				if allocateErr != nil {
					return Confirmation{}, allocateErr
				}
				action.Allocated[field] = id
			}
		}
		action.SortKey = time.Now().UTC().UnixMicro() + int64(index)
		action.InputFingerprint, err = actionFingerprint(*action)
		if err != nil {
			return Confirmation{}, err
		}
		action.Status = "ready"
	}
	plan.Status = "working"
	return plan, saveRecord(ctx, s, "confirmation:"+plan.ID, plan)
}

func actionCreatesEntity(kind string) bool {
	return kind != "plugin" && kind != "broker" && kind != journalAttachmentActionKind
}

func nullable(value string) any {
	if value == "" {
		return nil
	}
	return value
}

func taskInput(action Action) map[string]any {
	return map[string]any{
		"taskId": action.EntityID, "requestId": action.RequestID,
		"values": map[string]any{"title": action.Title, "statusKey": "open", "priorityKey": nullable(action.Priority),
			"sortKey": action.SortKey, "startAt": nil, "dueAt": nullable(action.DueAt), "planDay": nullable(action.PlanDay), "projectId": nullable(action.ProjectID)},
	}
}

func actionInput(action Action) (map[string]any, error) {
	if action.Kind == "" || action.Kind == "task" {
		return taskInput(action), nil
	}
	var arguments map[string]any
	if contract.Decode(action.Arguments, &arguments) != nil || arguments == nil {
		return nil, storage.ErrIncompatible
	}
	for field, id := range action.Allocated {
		arguments[field] = id
	}
	if action.Kind == "broker" {
		return arguments, nil
	}
	arguments["requestId"] = action.RequestID
	switch action.Kind {
	case "journal":
		arguments["entryId"], arguments["revision"], arguments["versionId"] = action.EntityID, action.ExpectedRevision, nil
	case "capsule":
		arguments["capsuleId"], arguments["materialId"] = action.EntityID, action.MaterialID
	}
	return arguments, nil
}

func actionFingerprint(action Action) (string, error) {
	input, err := actionInput(action)
	if err != nil {
		return "", err
	}
	if action.Kind == "" {
		return parameterFingerprint([]any{action.ExpectedRevision, input})
	}
	return parameterFingerprint([]any{action.Kind, action.PluginKey, action.InstallationID, action.PackageDigest, action.Operation, action.Outcome, action.ExpectedRevision, input})
}

type packageDigestKey struct{}

type receiptActionKey struct{}

func ReceiptAction(ctx context.Context) string {
	operation, _ := ctx.Value(receiptActionKey{}).(string)
	return operation
}

func ExpectedPackageDigest(ctx context.Context) string {
	value, _ := ctx.Value(packageDigestKey{}).(string)
	return value
}

func decodeResult(result any, target any) bool {
	source, err := json.Marshal(result)
	return err == nil && json.Unmarshal(source, target) == nil
}

func (s *Service) apply(ctx context.Context, plan Confirmation) (Confirmation, error) {
	if plan.Transport != "" {
		ctx = s.externalExecution(ctx, plan.SessionID, plan.Transport)
	}
	persistence, cancel := context.WithTimeout(context.WithoutCancel(ctx), time.Minute)
	defer cancel()
	for index := range plan.Actions {
		action := &plan.Actions[index]
		if action.Status != "ready" {
			continue
		}
		if ctx.Err() != nil {
			action.Status, action.Code = "skipped", "not_submitted"
			continue
		}
		if err := s.checkAction(ctx, plan, *action); err != nil {
			action.Status, action.Code = "failed", broker.ErrorCode(err)
			continue
		}
		input, err := actionInput(*action)
		if err != nil {
			return plan, err
		}
		key, installation, operation, _ := action.target(plan)
		action.Status = "unknown"
		if err := saveRecord(persistence, s, "confirmation:"+plan.ID, plan); err != nil {
			return plan, err
		}
		call := context.WithValue(ctx, packageDigestKey{}, action.PackageDigest)
		call = context.WithValue(call, invocationRequestKey{}, action.RequestID)
		var result any
		if action.Kind == journalAttachmentActionKind {
			result, err = s.applyJournalAttachment(call, plan, *action)
		} else {
			result, err = s.invoke(call, key, installation, operation, input, true)
		}
		if err == nil {
			if action.Kind == "broker" {
				recordBrokerResult(result, action)
			} else if action.Kind == "plugin" || action.Kind == journalAttachmentActionKind {
				if receiptErr := s.reconcileAction(persistence, plan, action); receiptErr != nil {
					action.Code = broker.ErrorCode(receiptErr)
				}
			} else {
				observeCreated(result, action)
			}
		} else {
			code := broker.ErrorCode(err)
			action.Code = code
			if slices.Contains([]string{"invalid_argument", "conflict", "forbidden", "not_found", "capability_unavailable", "plugin_ui_unavailable", "unsafe_path", "system_action_pending", "body_too_large", "plugin_storage_quota_exceeded"}, code) {
				action.Status, action.Code = "failed", code
			}
		}
		if err = saveRecord(persistence, s, "confirmation:"+plan.ID, plan); err != nil {
			return plan, err
		}
	}
	plan.Status = confirmationStatus(plan)
	return plan, s.saveDecision(persistence, plan)
}

func observeCreated(result any, action *Action) {
	var receipt struct {
		TaskID    string `json:"taskId"`
		VersionID string `json:"versionId"`
		CapsuleID string `json:"capsuleId"`
		Status    string `json:"status"`
		Revision  int64  `json:"revision"`
	}
	if !decodeResult(result, &receipt) {
		return
	}
	switch action.Kind {
	case "", "task":
		if receipt.TaskID != action.EntityID || receipt.Revision != 1 {
			return
		}
	case "journal":
		if !contract.IsID(receipt.VersionID) || receipt.Revision != 1 {
			return
		}
	case "capsule":
		if receipt.CapsuleID != action.EntityID || receipt.Status != "confirmed" {
			return
		}
	default:
		return
	}
	action.Status, action.Revision = "created", max(1, receipt.Revision)
}

func (s *Service) reconcileAction(ctx context.Context, plan Confirmation, action *Action) error {
	key, installation, originalOperation, operation := action.target(plan)
	ctx = context.WithValue(ctx, packageDigestKey{}, action.PackageDigest)
	if err := s.grant(ctx, key, installation, originalOperation, true); err != nil {
		return err
	}
	if action.Kind == "broker" {
		return nil
	}
	input := map[string]any{"requestId": action.RequestID}
	switch action.Kind {
	case "journal":
		input["entryId"], input["revision"] = action.EntityID, action.ExpectedRevision
	case journalAttachmentActionKind:
		var approved journalAttachmentTarget
		if contract.Decode(action.Arguments, &approved) != nil {
			return storage.ErrIncompatible
		}
		input["entryId"], input["revision"] = approved.EntryID, approved.Revision
	case "capsule":
		input["capsuleId"] = action.EntityID
	case "plugin":
		operations := CatalogOperations(s.domain.Operations(ctx, key, installation))
		position := slices.IndexFunc(operations, func(candidate CatalogOperation) bool {
			return candidate.Key == action.Operation && candidate.Outcome == action.Outcome
		})
		if position < 0 {
			return storage.ErrForbidden
		}
		arguments, err := actionInput(*action)
		if err != nil {
			return err
		}
		input, err = operations[position].receiptInput(arguments)
		if err != nil {
			return err
		}
		return s.readActionReceipt(ctx, action, key, installation, operation, input, operations[position].receipt.DomainOperationKey == "read")
	}
	return s.readActionReceipt(ctx, action, key, installation, operation, input, false)
}

func (s *Service) readActionReceipt(ctx context.Context, action *Action, key, installation, operation string, input map[string]any, readOnly bool) error {
	result, err := s.invokeAuthorized(context.WithValue(ctx, receiptActionKey{}, action.Operation), key, installation, operation, input, true, readOnly)
	if err != nil {
		return err
	}
	var outcome struct {
		RequestID  string          `json:"requestId"`
		Outcome    string          `json:"outcome"`
		Status     string          `json:"status"`
		Error      string          `json:"error"`
		Reason     string          `json:"reason"`
		Revision   int64           `json:"revision"`
		Conflicted bool            `json:"conflicted"`
		Result     json.RawMessage `json:"result"`
		Mutations  []struct {
			EntityID  string `json:"entityId"`
			TypeKey   string `json:"typeKey"`
			Operation string `json:"operation"`
		} `json:"mutations"`
	}
	if !decodeResult(result, &outcome) {
		return nil
	}
	knownOriginal := action.PluginKey == "journal" && operation == "entry-outcome" ||
		action.PluginKey == "capsules" && operation == "capture-outcome"
	if (outcome.RequestID != "" || !knownOriginal) && outcome.RequestID != action.RequestID {
		return nil
	}
	state := outcome.Outcome
	if state == "" {
		state = outcome.Status
	}
	if state == "superseded" || outcome.Conflicted {
		action.Status, action.Code = "failed", "conflict"
		return nil
	}
	if state == "rejected" {
		reason := outcome.Error
		if reason == "" {
			reason = outcome.Reason
		}
		action.Status, action.Code = "failed", broker.ErrorCode(fmt.Errorf("%s", reason))
		return nil
	}
	if state != "confirmed" && state != "committed" {
		return nil
	}
	action.Code = ""
	switch action.Kind {
	case "journal":
		if outcome.Revision == 1 {
			action.Status, action.Revision = "created", outcome.Revision
		}
	case "capsule":
		action.Status, action.Revision = "created", 1
	case "plugin", journalAttachmentActionKind:
		action.Status = "completed"
		action.Result = boundedActionResult(result)
		if action.PluginKey == "notes" && action.Operation == "create" {
			arguments, err := actionInput(*action)
			if err != nil {
				return err
			}
			if id, _ := arguments["noteId"].(string); contract.IsID(id) {
				action.Status, action.EntityID = "created", id
			}
		}
	default:
		var revisions []int64
		if json.Unmarshal(outcome.Result, &revisions) != nil || len(revisions) != len(outcome.Mutations) {
			return nil
		}
		for position, mutation := range outcome.Mutations {
			if mutation.EntityID == action.EntityID && mutation.TypeKey == "task" && mutation.Operation == "create" && revisions[position] == 1 {
				action.Status, action.Revision = "created", revisions[position]
				break
			}
		}
	}
	return nil
}

func boundedActionResult(result any) json.RawMessage {
	body, err := json.Marshal(result)
	if err != nil || len(body) > 32768 {
		return nil
	}
	return body
}

func recordBrokerResult(result any, action *Action) {
	action.Result = boundedActionResult(result)
	var receipt struct {
		Outcome    string `json:"outcome"`
		Status     string `json:"status"`
		Reason     string `json:"reason"`
		Conflicted bool   `json:"conflicted"`
	}
	if len(action.Result) != 0 {
		_ = json.Unmarshal(action.Result, &receipt)
	}
	if receipt.Conflicted {
		action.Status, action.Code = "failed", "conflict"
		return
	}
	if receipt.Outcome == "" {
		receipt.Outcome = receipt.Status
	}
	switch receipt.Outcome {
	case "unknown", "pending":
		return
	case "rejected", "superseded":
		action.Status, action.Code = "failed", broker.ErrorCode(errors.New(receipt.Reason))
	default:
		action.Status = "completed"
	}
}

func confirmationStatus(plan Confirmation) string {
	for _, action := range plan.Actions {
		if action.Status == "unknown" {
			return "unknown"
		}
	}
	hasCreated, hasFailure := false, false
	for _, action := range plan.Actions {
		hasCreated = hasCreated || action.Status == "created" || action.Status == "completed"
		hasFailure = hasFailure || action.Status == "failed" || action.Status == "skipped" || action.Status == "ready"
	}
	if hasCreated && hasFailure {
		return "partial"
	}
	if hasCreated {
		return "completed"
	}
	return "failed"
}

func (s *Service) Check(ctx context.Context, id string) (Confirmation, error) {
	for {
		s.mutex.Lock()
		if s.closed {
			s.mutex.Unlock()
			return Confirmation{}, storage.ErrForbidden
		}
		done := s.decisions[id]
		if done == nil {
			break
		}
		s.mutex.Unlock()
		select {
		case <-ctx.Done():
			return Confirmation{}, ctx.Err()
		case <-done:
		}
	}
	plan, err := s.confirmation(ctx, id)
	if err != nil || !slices.Contains([]string{"unknown", "working"}, plan.Status) {
		s.mutex.Unlock()
		return plan, err
	}
	s.decisions[id] = make(chan struct{})
	s.workers.Add(1)
	s.mutex.Unlock()
	ctx = withExternalTransport(ctx, plan.Transport)
	defer s.workers.Done()
	defer func() {
		s.mutex.Lock()
		s.finishDecisionLocked(id)
		s.mutex.Unlock()
	}()
	for index := range plan.Actions {
		action := &plan.Actions[index]
		if action.Status == "ready" {
			action.Status, action.Code = "skipped", "not_submitted"
		}
		if action.Status != "unknown" {
			continue
		}
		if err := s.reconcileAction(ctx, plan, action); err != nil {
			return plan, err
		}
	}
	plan.Status = confirmationStatus(plan)
	persistence, cancel := context.WithTimeout(context.WithoutCancel(ctx), time.Minute)
	defer cancel()
	return plan, s.saveDecision(persistence, plan)
}
