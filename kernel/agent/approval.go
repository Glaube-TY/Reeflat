package agent

import (
	"context"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type ApprovalMode string

const (
	RequestApproval  ApprovalMode = "request"
	AssistedApproval ApprovalMode = "assisted"
	FullAccess       ApprovalMode = "full-access"
)

type ApprovalChange struct {
	SessionID string       `json:"sessionId"`
	Expected  ApprovalMode `json:"expected"`
	Mode      ApprovalMode `json:"mode"`
}

func approvalRank(mode ApprovalMode) int {
	switch mode {
	case RequestApproval:
		return 1
	case AssistedApproval:
		return 2
	case FullAccess:
		return 3
	default:
		return 0
	}
}

func currentApproval(mode ApprovalMode) ApprovalMode {
	if mode == "" {
		return RequestApproval
	}
	return mode
}

func automaticallyApproves(mode ApprovalMode, actions []Action) bool {
	if mode == FullAccess {
		return true
	}
	if mode != AssistedApproval {
		return false
	}
	for _, action := range actions {
		if action.Safety != contract.AgentRoutine {
			return false
		}
	}
	return true
}

func (s *Service) ChangeApproval(ctx context.Context, change ApprovalChange) (SessionSummary, error) {
	if approvalRank(change.Mode) == 0 || approvalRank(change.Expected) == 0 {
		return SessionSummary{}, invalid
	}
	s.mutex.Lock()
	defer s.mutex.Unlock()
	session, err := s.Session(ctx, change.SessionID)
	if err != nil {
		return SessionSummary{}, err
	}
	if session.External {
		return SessionSummary{}, storage.ErrForbidden
	}
	if session.ApprovalMode != change.Expected {
		return SessionSummary{}, storage.ErrConflict
	}
	if session.ApprovalMode == change.Mode {
		return session.SessionSummary, nil
	}
	if execution := s.runs[session.RunID]; execution != nil && approvalRank(change.Mode) < approvalRank(execution.approvalMode) {
		execution.cancel()
	}
	session.ApprovalMode = change.Mode
	return session.SessionSummary, saveRecord(ctx, s, "session:"+session.ID, session)
}
