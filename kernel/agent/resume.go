package agent

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"time"

	"github.com/cloudwego/eino/schema"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

var runApprovalPending = errors.New("agent_approval_pending")
var agentLoopDetected = errors.New("agent_loop_detected")
var runStorageFailed = errors.New("storage_failed")

type runResumeState struct {
	RunID               string                     `json:"runId"`
	Request             RunRequest                 `json:"request"`
	ApprovalMode        ApprovalMode               `json:"approvalMode"`
	UserMessagePosition int                        `json:"userMessagePosition"`
	PreviousReply       *Message                   `json:"previousReply,omitempty"`
	Messages            []*schema.Message          `json:"messages,omitempty"`
	CompletedText       string                     `json:"completedText,omitempty"`
	FinalAnswer         bool                       `json:"finalAnswer,omitempty"`
	ApprovalResumeID    string                     `json:"approvalResumeId,omitempty"`
	Writes              map[string]runWriteReceipt `json:"writes,omitempty"`
	Loop                runLoopGuard               `json:"loop"`
}

func newRunResumeState(current *run, request RunRequest) runResumeState {
	return runResumeState{
		RunID: current.snapshot.RunID, Request: request, ApprovalMode: current.approvalMode,
		UserMessagePosition: current.userMessagePosition, PreviousReply: current.previousReply,
	}
}

func runResumePrefix(runID string) string { return "run-resume:" + runID + ":" }

func checkpointPrefix(runID string) string { return "checkpoint:" + runID + ":" }

func resumeRequestPrefix(runID string) string { return "resume-request:" + runID + ":" }

func (s *Service) runResumeRecords(ctx context.Context, recovery runResumeState) ([]storage.AgentRecord, error) {
	wire, err := json.Marshal(recovery)
	if err != nil {
		return nil, err
	}
	defer clear(wire)
	return s.protectRunParts(ctx, runResumePrefix(recovery.RunID), wire)
}

func (s *Service) readRunResume(ctx context.Context, snapshot RunSnapshot) (*runResumeState, error) {
	wire, exists, err := s.readRunParts(ctx, runResumePrefix(snapshot.RunID))
	if err != nil || !exists {
		return nil, err
	}
	defer clear(wire)
	var recovery runResumeState
	if json.Unmarshal(wire, &recovery) != nil || recovery.RunID != snapshot.RunID ||
		recovery.Request.SessionID != snapshot.SessionID || recovery.Request.Selection == nil || recovery.UserMessagePosition < 0 ||
		approvalRank(recovery.ApprovalMode) == 0 {
		return nil, storage.ErrIncompatible
	}
	return &recovery, nil
}

func (s *Service) runRecords(ctx context.Context, current *run) ([]storage.AgentRecord, error) {
	boundTraceDetails(current.snapshot.Steps)
	snapshot := current.snapshot
	snapshot.DurationMS = max(0, time.Now().UnixMilli()-snapshot.StartedAtMS)
	snapshot.ModelProgress = current.modelProgress.snapshot()
	record, err := makeAgentRecord("run:"+snapshot.RunID, snapshot)
	if err != nil {
		return nil, err
	}
	protected, err := s.runResumeRecords(ctx, current.recovery)
	return append([]storage.AgentRecord{record}, protected...), err
}

func (s *Service) persistRunLocked(ctx context.Context, current *run) error {
	records, err := s.runRecords(ctx, current)
	if err != nil {
		return err
	}
	return s.store.WriteBatch(ctx, records, runResumePrefix(current.snapshot.RunID))
}

func (s *Service) rememberModelState(ctx context.Context, current *run, messages []*schema.Message, completed bool, secret string) error {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	current.recovery.Messages = slices.Clone(messages)
	if completed && len(messages) > 0 {
		reply := messages[len(messages)-1]
		redactor := replyRedactor{secret: secret}
		current.recovery.CompletedText = clip(current.recovery.CompletedText+visibleReplyText(redactor.feed(reply.Content, true)), answerLimit)
		current.recovery.FinalAnswer = len(reply.ToolCalls) == 0
	}
	return s.persistRunLocked(ctx, current)
}

func resumeMessages(messages []*schema.Message) []*schema.Message {
	index := len(messages) - 1
	delivered := map[string]bool{}
	for index >= 0 && messages[index].Role == schema.Tool {
		delivered[messages[index].ToolCallID] = true
		index--
	}
	if index < 0 || len(messages[index].ToolCalls) == 0 {
		return messages
	}
	resumed := slices.Clone(messages)
	for _, call := range messages[index].ToolCalls {
		if !delivered[call.ID] {
			resumed = append(resumed, schema.ToolMessage(`{"error":"interrupted","detail":"The tool result was interrupted. Check the original receipt before repeating a write."}`, call.ID, schema.WithToolName(call.Function.Name)))
		}
	}
	return resumed
}

func resumableModelFailure(err error) bool {
	for _, failure := range []error{modelConnectionFailed, modelFirstResponseTimeout, modelStreamIdle, modelStreamInterrupted, modelRequestTimeout} {
		if errors.Is(err, failure) {
			return true
		}
	}
	return false
}

func (s *Service) launchRunLocked(ctx context.Context, current *run, request RunRequest, provider storedModel, session Session) {
	worker, cancel := context.WithCancel(context.WithoutCancel(ctx))
	current.cancel = cancel
	runID := current.snapshot.RunID
	delete(s.finished, runID)
	s.runs[runID] = current
	s.workers.Add(1)
	go s.generate(worker, current, request, provider, session)
}

func (s *Service) recoveryAdmission(ctx context.Context, request RunRequest) (RunSnapshot, Session, error) {
	if s.closed || len(s.runs) >= 4 {
		return RunSnapshot{}, Session{}, busy
	}
	settings, err := s.settings(ctx)
	if err != nil {
		return RunSnapshot{}, Session{}, err
	}
	if !settings.Enabled {
		return RunSnapshot{}, Session{}, storage.ErrForbidden
	}
	session, err := s.Session(ctx, request.SessionID)
	if err != nil {
		return RunSnapshot{}, Session{}, err
	}
	if session.External || session.Archived {
		return RunSnapshot{}, Session{}, storage.ErrForbidden
	}
	if session.ApprovalMode != currentApproval(request.ExpectedApproval) {
		return RunSnapshot{}, Session{}, storage.ErrConflict
	}
	if session.RunID != request.ResumeRunID || s.runs[session.RunID] != nil {
		return RunSnapshot{}, Session{}, storage.ErrConflict
	}
	snapshot, found, err := readRecord[RunSnapshot](ctx, s, "run:"+request.ResumeRunID)
	if err != nil {
		return RunSnapshot{}, Session{}, err
	}
	if !found || snapshot.SessionID != session.ID || snapshot.State != "running" && snapshot.State != "interrupted" && (snapshot.State != "failed" || !snapshot.Resumable) {
		return RunSnapshot{}, Session{}, storage.ErrConflict
	}
	return snapshot, session, nil
}

func (s *Service) runConfirmations(ctx context.Context, snapshot RunSnapshot) ([]Confirmation, error) {
	plans, err := s.Confirmations(ctx, snapshot.SessionID)
	return slices.DeleteFunc(plans, func(plan Confirmation) bool { return plan.RunID != snapshot.RunID || plan.Transport != "" }), err
}

func unresolvedRunApproval(plan Confirmation) bool {
	return plan.Status == "pending" || plan.Status == "working" || plan.Status == "unknown"
}

func (s *Service) reconcileRun(ctx context.Context, snapshot RunSnapshot) error {
	plans, err := s.runConfirmations(ctx, snapshot)
	if err != nil {
		return err
	}
	for _, plan := range plans {
		if plan.Status == "working" || plan.Status == "unknown" {
			plan, err = s.Check(ctx, plan.ID)
			if err != nil && (ctx.Err() != nil || !unresolvedRunApproval(plan)) {
				return err
			}
		}
		if unresolvedRunApproval(plan) {
			return runApprovalPending
		}
	}
	return nil
}

func (s *Service) recoveredExecution(ctx context.Context, snapshot RunSnapshot, session Session) (*run, storedModel, error) {
	recovery, err := s.readRunResume(ctx, snapshot)
	if err != nil {
		return nil, storedModel{}, err
	}
	if recovery == nil {
		return nil, storedModel{}, storage.ErrConflict
	}
	provider, err := s.modelRecord(ctx, recovery.Request.Selection.ProviderID)
	if err != nil {
		return nil, storedModel{}, err
	}
	if _, _, err := chooseModel(provider.Model, *recovery.Request.Selection); err != nil {
		return nil, storedModel{}, err
	}
	if approvalRank(session.ApprovalMode) < approvalRank(recovery.ApprovalMode) {
		recovery.ApprovalMode = session.ApprovalMode
	}
	current := &run{snapshot: snapshot, userMessagePosition: recovery.UserMessagePosition, previousReply: recovery.PreviousReply, approvalMode: recovery.ApprovalMode, recovery: *recovery}
	if snapshot.ModelProgress != nil {
		current.modelProgress.value = *snapshot.ModelProgress
	}
	return current, provider, nil
}

func (s *Service) resumeRun(ctx context.Context, request RunRequest) (RunSnapshot, error) {
	if !contract.IsID(request.SessionID) || !contract.IsID(request.ResumeRunID) || !contract.IsID(request.RequestID) ||
		request.RequestID == request.ResumeRunID || strings.TrimSpace(request.Input) != "" || request.Regenerate != nil ||
		request.Selection != nil || request.ModelID != "" || request.Profile != "" || request.OffsetMinutes != nil ||
		len(request.Context) != 0 || len(request.Attachments) != 0 || request.DraftRevision != nil || request.DraftSessionID != "" {
		return RunSnapshot{}, invalid
	}
	s.mutex.Lock()
	snapshot, _, err := s.recoveryAdmission(ctx, request)
	s.mutex.Unlock()
	if err != nil {
		return RunSnapshot{}, err
	}
	if err := s.reconcileRun(ctx, snapshot); err != nil {
		return RunSnapshot{}, err
	}
	s.mutex.Lock()
	defer s.mutex.Unlock()
	snapshot, session, err := s.recoveryAdmission(ctx, request)
	if err != nil {
		return RunSnapshot{}, err
	}
	requestKey := resumeRequestPrefix(snapshot.RunID) + request.RequestID
	if _, found, err := readRecord[bool](ctx, s, requestKey); err != nil || found {
		if err == nil {
			err = storage.ErrConflict
		}
		return RunSnapshot{}, err
	}
	plans, err := s.runConfirmations(ctx, snapshot)
	if err != nil {
		return RunSnapshot{}, err
	}
	if slices.ContainsFunc(plans, unresolvedRunApproval) {
		return RunSnapshot{}, runApprovalPending
	}
	current, provider, err := s.recoveredExecution(ctx, snapshot, session)
	if err != nil {
		return RunSnapshot{}, err
	}
	for _, plan := range plans {
		if err := current.recovery.rememberWrites(plan); err != nil {
			return RunSnapshot{}, err
		}
	}
	prefixes := []string{runResumePrefix(snapshot.RunID)}
	if id := current.recovery.ApprovalResumeID; id != "" {
		plan, err := s.confirmation(ctx, id)
		if err != nil {
			return RunSnapshot{}, err
		}
		if plan.RunID != snapshot.RunID || plan.SessionID != snapshot.SessionID || unresolvedRunApproval(plan) {
			return RunSnapshot{}, runApprovalPending
		}
		ctx = context.WithValue(ctx, confirmationResumeKey{}, plan)
	} else {
		prefixes = append(prefixes, checkpointPrefix(snapshot.RunID))
		current.recovery.Messages = resumeMessages(current.recovery.Messages)
	}
	current.snapshot.Text = current.recovery.CompletedText
	current.snapshot.Tool, current.snapshot.Error, current.snapshot.ConfirmationID = "", "", ""
	current.snapshot.State, current.snapshot.Resumable, current.snapshot.ResumeRequestID = "running", false, request.RequestID
	for index := range current.snapshot.Steps {
		s.finishTraceStep(current, index, "failed", "interrupted")
	}
	s.event(current, "state", "", "")
	records, err := s.runRecords(ctx, current)
	if err != nil {
		return RunSnapshot{}, err
	}
	accepted, err := makeAgentRecord(requestKey, true)
	if err != nil {
		return RunSnapshot{}, err
	}
	if err := s.store.WriteBatch(ctx, append(records, accepted), prefixes...); err != nil {
		return RunSnapshot{}, err
	}
	s.launchRunLocked(ctx, current, current.recovery.Request, provider, session)
	return current.snapshot, nil
}
