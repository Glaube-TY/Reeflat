package agent

import (
	"context"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type runWriteReceipt struct {
	ConfirmationID string `json:"confirmationId"`
	RequestID      string `json:"requestId"`
	Status         string `json:"status"`
}

func runActionIdentity(action Action) (string, error) {
	var arguments any
	if len(action.Arguments) != 0 && contract.Decode(action.Arguments, &arguments) != nil {
		return "", storage.ErrIncompatible
	}
	if action.Kind == "plugin" || action.Kind == "broker" {
		return parameterFingerprint([]any{action.Kind, action.PluginKey, action.InstallationID, action.Operation, action.Outcome, arguments})
	}
	return parameterFingerprint([]any{action.Kind, action.PluginKey, action.InstallationID, action.Operation, action.Outcome, arguments,
		action.Title, action.PlanDay, action.DueAt, action.Priority, action.ProjectID, action.Mood, action.Source, action.ExpectedRevision})
}

func (recovery *runResumeState) rememberWrites(plan Confirmation) error {
	for _, action := range plan.Actions {
		if action.RequestID == "" || action.Status == "skipped" {
			continue
		}
		fingerprint, err := runActionIdentity(action)
		if err != nil {
			return err
		}
		if recovery.Writes == nil {
			recovery.Writes = map[string]runWriteReceipt{}
		}
		recovery.Writes[fingerprint] = runWriteReceipt{ConfirmationID: plan.ID, RequestID: action.RequestID, Status: action.Status}
	}
	return nil
}

func (s *Service) previousRunActions(ctx context.Context, current *run, actions []Action) (string, error) {
	var matched []Action
	for _, action := range actions {
		fingerprint, err := runActionIdentity(action)
		if err != nil {
			return "", err
		}
		record, exists := current.recovery.Writes[fingerprint]
		if !exists {
			continue
		}
		plan, err := s.confirmation(ctx, record.ConfirmationID)
		if err != nil {
			return "", err
		}
		if plan.RunID != current.snapshot.RunID || plan.SessionID != current.snapshot.SessionID {
			return "", storage.ErrIncompatible
		}
		if unresolvedRunApproval(plan) {
			return marshalTool(map[string]string{"error": runApprovalPending.Error()})
		}
		priorCount := len(matched)
		for _, previous := range plan.Actions {
			if previous.RequestID != record.RequestID {
				continue
			}
			identity, err := runActionIdentity(previous)
			if err != nil {
				return "", err
			}
			if identity != fingerprint {
				continue
			}
			if err := s.checkAction(ctx, plan, previous); err != nil {
				return "", err
			}
			matched = append(matched, previous)
			break
		}
		if len(matched) == priorCount {
			return "", storage.ErrIncompatible
		}
	}
	if len(matched) == 0 {
		return "", nil
	}
	receipt, _ := confirmationReceipt(Confirmation{Status: confirmationStatus(Confirmation{Actions: matched}), Actions: matched})
	if len(matched) < len(actions) {
		return marshalTool(map[string]string{"status": "partial", "receipt": receipt, "detail": "Through their original receipts, the matching actions are already recorded. Submit only new actions."})
	}
	return receipt, nil
}

type runLoopGuard struct {
	Signature string `json:"signature,omitempty"`
	Calls     int    `json:"calls,omitempty"`
	ErrorCode string `json:"errorCode,omitempty"`
	Errors    int    `json:"errors,omitempty"`
}

func (guard *runLoopGuard) begin(name, raw string) error {
	var arguments any
	if contract.Decode([]byte(raw), &arguments) != nil {
		arguments = raw
	}
	signature, err := parameterFingerprint([]any{name, arguments})
	if err != nil {
		return err
	}
	if guard.Signature != signature {
		guard.Signature, guard.Calls = signature, 0
	}
	guard.Calls++
	if guard.Calls >= 5 {
		return agentLoopDetected
	}
	return nil
}

func (guard *runLoopGuard) observe(code string) {
	if code == "" || guard.ErrorCode != code {
		guard.ErrorCode, guard.Errors = code, 0
	}
	if code != "" {
		guard.Errors++
	}
}

func (guard runLoopGuard) correction() string {
	if guard.Calls >= 3 || guard.Errors >= 3 {
		return "The same tool call or error has repeated without progress. Try another approach or explain the missing permission or prerequisite to the user. Do not repeat the same call."
	}
	return ""
}
