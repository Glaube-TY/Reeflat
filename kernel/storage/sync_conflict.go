package storage

import (
	"context"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type SyncConflictInspection struct {
	State     string          `json:"state"`
	Conflicts []syncv1.Entity `json:"conflicts"`
}

func (r *Root) InspectSyncConflicts(ctx context.Context) (*SyncConflictInspection, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return nil, err
	}
	conflicts, err := r.syncConflictEntities(ctx, r.db["state"], "", "")
	if err != nil {
		return nil, err
	}
	state := "unambiguous"
	if len(conflicts) > 0 {
		state = "conflict"
	}
	return &SyncConflictInspection{State: state, Conflicts: conflicts}, nil
}
