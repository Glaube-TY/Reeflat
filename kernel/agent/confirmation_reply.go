package agent

import "context"

type confirmationResumeKey struct{}

func (s *Service) saveDecision(ctx context.Context, plan Confirmation) error {
	s.mutex.Lock()
	defer s.mutex.Unlock()
	return s.saveDecisionLocked(ctx, plan)
}

func (s *Service) saveDecisionLocked(ctx context.Context, plan Confirmation) error {
	confirmationKey := "confirmation:" + plan.ID
	if plan.Automatic || plan.Transport != "" || unresolvedRunApproval(plan) {
		return saveRecord(ctx, s, confirmationKey, plan)
	}
	runKey := "run:" + plan.RunID
	snapshot, found, err := readRecord[RunSnapshot](ctx, s, runKey)
	if err != nil {
		return err
	}
	if !found || snapshot.SessionID != plan.SessionID || snapshot.ConfirmationID != plan.ID || s.runs[plan.RunID] != nil {
		return saveRecord(ctx, s, confirmationKey, plan)
	}
	session, err := s.Session(ctx, plan.SessionID)
	if err != nil {
		return err
	}
	if session.Archived || session.RunID != snapshot.RunID {
		return saveRecord(ctx, s, confirmationKey, plan)
	}
	confirmation, err := makeAgentRecord(confirmationKey, plan)
	if err != nil {
		return err
	}
	recovery, err := s.readRunResume(ctx, snapshot)
	if err != nil {
		return err
	}
	if recovery == nil {
		return saveRecord(ctx, s, confirmationKey, plan)
	}
	if err := recovery.rememberWrites(plan); err != nil {
		return err
	}
	checkpoint, hasCheckpoint, err := (checkpointStore{s}).Get(ctx, plan.RunID)
	clear(checkpoint)
	if err == nil && hasCheckpoint {
		recovery.ApprovalResumeID = plan.ID
	}
	snapshot.ConfirmationID = ""
	snapshot.State, snapshot.Error, snapshot.Resumable = "interrupted", "", true
	for index := range snapshot.Steps {
		step := &snapshot.Steps[index]
		if step.Result != "approval-required" {
			continue
		}
		step.Result = plan.Status
		if plan.Status != "completed" {
			step.State = "failed"
		}
		if plan.Status == "failed" && len(plan.Actions) == 1 {
			step.ErrorCode = plan.Actions[0].Code
		}
	}
	settings, settingsErr := s.settings(ctx)
	provider, providerErr := s.modelRecord(ctx, recovery.Request.Selection.ProviderID)
	var current *run
	if !s.closed && settingsErr == nil && settings.Enabled && providerErr == nil && recovery.ApprovalResumeID != "" {
		if approvalRank(session.ApprovalMode) < approvalRank(recovery.ApprovalMode) {
			recovery.ApprovalMode = session.ApprovalMode
		}
		snapshot.State, snapshot.Resumable = "running", false
		current = &run{snapshot: snapshot, approvalMode: recovery.ApprovalMode, userMessagePosition: recovery.UserMessagePosition, previousReply: recovery.PreviousReply, recovery: *recovery}
		if snapshot.ModelProgress != nil {
			current.modelProgress.value = *snapshot.ModelProgress
		}
		s.event(current, "state", "", "")
		snapshot = current.snapshot
	} else {
		snapshot.Sequence++
	}
	record, err := makeAgentRecord(runKey, snapshot)
	if err != nil {
		return err
	}
	protected, err := s.runResumeRecords(ctx, *recovery)
	if err != nil {
		return err
	}
	if err := s.store.WriteBatch(ctx, append(protected, confirmation, record), runResumePrefix(plan.RunID)); err != nil {
		return err
	}
	delete(s.finished, snapshot.RunID)
	if current != nil {
		s.launchRunLocked(context.WithValue(ctx, confirmationResumeKey{}, plan), current, recovery.Request, provider, session)
	}
	return nil
}
