package storage

import (
	"context"
	"encoding/json"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type SyncStateEvent struct {
	Kind    string `json:"kind"`
	SpaceID string `json:"spaceId"`
	syncv1.EntityKey
	Revision     syncv1.Sequence `json:"revision"`
	QueryVersion string          `json:"queryVersion"`
	Origin       string          `json:"origin"`
	RequestID    string          `json:"requestId"`
	ServerSeq    syncv1.Sequence `json:"serverSeq"`
	WorkspaceID  string          `json:"workspaceId,omitempty"`
}

func (r *Root) ObserveState() (<-chan []SyncStateEvent, func(), error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed.Load() {
		return nil, nil, ErrForbidden
	}
	if len(r.stateSignals) >= 32 {
		return nil, nil, ErrBodyTooLarge
	}
	signal := make(chan []SyncStateEvent, 1)
	if r.stateSignals == nil {
		r.stateSignals = map[chan []SyncStateEvent]struct{}{}
	}
	r.stateSignals[signal] = struct{}{}
	cancel := func() {
		r.mu.Lock()
		defer r.mu.Unlock()
		if _, ok := r.stateSignals[signal]; ok {
			delete(r.stateSignals, signal)
			close(signal)
		}
	}
	return signal, cancel, nil
}

// StateGeneration is a disposable native fence for a projection, never a business revision.
func (r *Root) StateGeneration() uint64 { r.mu.Lock(); defer r.mu.Unlock(); return r.stateGeneration }

// ReconcileState repairs missed native hints from existing durable query revisions, without another history.
func (r *Root) ReconcileState(ctx context.Context, previous string) (string, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.RequireRuntime(); err != nil {
		return "", err
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return "", err
	}
	rows, err := queryRows(ctx, r.db["state"], "SELECT domain_key,context_epoch,revision FROM domain_query_states ORDER BY domain_key")
	if err != nil {
		return "", err
	}
	if len(rows) == 0 {
		return "", ErrIncompatible
	}
	for _, value := range rows {
		row := value.(map[string]any)
		epoch, ok := row["context_epoch"].(string)
		revision, valid := sqlInteger(row["revision"])
		if !ok || !contract.IsID(epoch) || !valid || revision < 0 || revision > maxSafeInteger {
			return "", ErrIncompatible
		}
	}
	encoded, err := json.Marshal(rows)
	if err != nil {
		return "", err
	}
	state := digest(encoded)
	if previous != "" && previous != state {
		r.publishState()
	}
	return state, nil
}

// Called only with the Root writer held and after its actual State commit.
func (r *Root) publishState() { r.publishStateEvents(nil) }

func (r *Root) publishNoteCreation(ctx context.Context, control fileControl) {
	version := r.stateQueryVersion(ctx, "platform")
	if version == "" {
		r.publishState()
		return
	}
	r.publishStateEvents([]SyncStateEvent{{
		Kind: "entity.changed", SpaceID: r.spaceID,
		EntityKey: syncv1.EntityKey{Domain: "notes", Type: "document", ID: control.FileID},
		Revision:  1, QueryVersion: version, Origin: "local", RequestID: control.RequestID,
	}})
}

func (r *Root) stateQueryVersion(ctx context.Context, domain string) string {
	var epoch string
	var revision int64
	if err := r.db["state"].QueryRowContext(ctx, "SELECT context_epoch,revision FROM domain_query_states WHERE domain_key=?", domain).Scan(&epoch, &revision); err != nil {
		return ""
	}
	source, _ := json.Marshal([]any{r.spaceID, domain, epoch, revision})
	return digest(source)
}

func (r *Root) publishStateEvents(events []SyncStateEvent) {
	r.stateGeneration++
	for observer := range r.stateSignals {
		select {
		case observer <- events:
		default:
			select {
			case pending := <-observer:
				if len(pending) == 0 || len(events) == 0 {
					pending = append(pending, SyncStateEvent{})
				}
				observer <- MergeSyncStateEvents(pending, events)
			default:
				observer <- events
			}
		}
	}
}

func MergeSyncStateEvents(pending, changes []SyncStateEvent) []SyncStateEvent {
	merged := make([]SyncStateEvent, 0, len(pending)+len(changes))
	positions := map[syncv1.EntityKey]int{}
	domains := map[string]SyncStateEvent{}
	for _, batch := range [][]SyncStateEvent{pending, changes} {
		for _, event := range batch {
			if previous, found := domains[event.Domain]; !found || event.ServerSeq >= previous.ServerSeq {
				domains[event.Domain] = event
			}
			if position, found := positions[event.EntityKey]; found {
				if event.Revision >= merged[position].Revision {
					merged[position] = event
				}
			} else {
				positions[event.EntityKey] = len(merged)
				merged = append(merged, event)
			}
		}
	}
	if len(merged) <= 256 {
		return merged
	}
	merged = merged[:0]
	for _, event := range domains {
		if event.Kind != "" {
			event.Kind = "query.changed"
			event.Type, event.ID, event.WorkspaceID = "", "", ""
		}
		merged = append(merged, event)
	}
	return merged
}

func (r *Root) publishSyncState(ctx context.Context, entry syncv1.Entry) {
	if len(r.stateSignals) == 0 || entry.RequestID == "" {
		r.publishState()
		return
	}
	var events []SyncStateEvent
	versions := map[string]string{}
	add := func(key syncv1.EntityKey, authority, workspaceID string, revision syncv1.Sequence) {
		queryVersion, known := versions[authority]
		if !known {
			queryVersion = r.stateQueryVersion(ctx, authority)
			versions[authority] = queryVersion
		}
		if queryVersion != "" {
			events = append(events, SyncStateEvent{Kind: "entity.changed", SpaceID: r.spaceID, EntityKey: key, Revision: revision,
				QueryVersion: queryVersion, Origin: "sync", RequestID: entry.RequestID, ServerSeq: entry.Seq, WorkspaceID: workspaceID})
		}
	}
	for _, unit := range entry.Units {
		for _, change := range unit.Changes {
			key := change.EntityKey
			var workspaceID string
			if key.Domain == "platform" {
				switch key.Type {
				case "managed-file":
					var moduleKey string
					_ = json.Unmarshal(change.Fields["moduleKey"].Value, &moduleKey)
					if contract.PluginKey(moduleKey) {
						key.Domain = moduleKey
						var extension string
						_ = json.Unmarshal(change.Fields["fileExtension"].Value, &extension)
						if moduleKey == "notes" && extension == "md" {
							key.Type = "document"
						}
					}
				case "workspace-panel":
					_ = json.Unmarshal(change.Fields["workspaceId"].Value, &workspaceID)
				}
			}
			add(key, change.Domain, workspaceID, change.Revision)
		}
		if clear := unit.WorkspaceClear; clear != nil {
			for _, panel := range clear.Panels {
				add(syncv1.EntityKey{Domain: "platform", Type: "workspace-panel", ID: panel.PanelID}, "platform", clear.WorkspaceID, panel.Revision+1)
			}
		}
	}
	r.publishStateEvents(events)
}
