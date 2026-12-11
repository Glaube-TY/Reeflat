package syncpeer

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"maps"
	"slices"
	"strconv"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type Operation struct {
	Writer string `json:"writer"`
	Mutation
}

func (op Operation) ID() string {
	raw, _ := signedBytes("request", []string{op.Writer, op.RequestID})
	return Digest(raw)
}

type Decision struct {
	Operation string `json:"operation"`
	RequestID string `json:"requestId"`
	Writer    string `json:"writer"`
	State     string `json:"state"`
	Code      string `json:"code,omitempty"`
}

type Projection struct {
	Entities  map[syncv1.EntityKey]syncv1.Entity `json:"-"`
	Notes     map[string]TextResult              `json:"notes,omitempty"`
	Decisions []Decision                         `json:"decisions"`
}

func EntityOrder(left, right syncv1.EntityKey) int {
	if difference := strings.Compare(left.Wire(), right.Wire()); difference != 0 {
		return difference
	}
	return strings.Compare(left.ID, right.ID)
}

func (projection Projection) Rows() []syncv1.Entity {
	rows := make([]syncv1.Entity, 0, len(projection.Entities))
	for _, key := range slices.SortedFunc(maps.Keys(projection.Entities), EntityOrder) {
		rows = append(rows, projection.Entities[key])
	}
	return rows
}

func operationOrder(left, right Operation) int {
	a, b := left.Clock(left.Writer), right.Clock(right.Writer)
	if a.After(b) {
		return 1
	}
	if b.After(a) {
		return -1
	}
	return strings.Compare(left.ID(), right.ID())
}

type Rules struct {
	ReadBlob   func(syncv1.BlobRef) ([]byte, error)
	HasBlob    func(syncv1.BlobRef) error
	Accounting func(map[syncv1.EntityKey]syncv1.Entity) error
	Baseline   map[syncv1.EntityKey]syncv1.Entity
	TextRoots  map[syncv1.EntityKey]TextBranch
}

type fieldVersion struct {
	key     syncv1.EntityKey
	field   string
	version syncv1.Stamp
}

type scalarValue struct {
	operation string
	value     json.RawMessage
}

func conflictingFields(operations []Operation) (map[string]bool, error) {
	seen := map[fieldVersion]scalarValue{}
	invalid := map[string]bool{}
	collisions := map[fieldVersion]bool{}
	for _, op := range operations {
		for _, change := range op.Unit.Changes {
			for name, field := range change.Fields {
				key := fieldVersion{change.EntityKey, name, syncv1.Stamp{TimeStamp: field.Clock, Writer: op.Writer}}
				value, err := CanonicalValue(field.Value)
				if err != nil {
					return nil, ErrInvalid
				}
				if prior, exists := seen[key]; exists && !bytes.Equal(prior.value, value) {
					collisions[key] = true
				} else if !exists {
					seen[key] = scalarValue{op.ID(), value}
				}
			}
		}
	}
	for _, op := range operations {
		for _, change := range op.Unit.Changes {
			for name, field := range change.Fields {
				key := fieldVersion{change.EntityKey, name, syncv1.Stamp{TimeStamp: field.Clock, Writer: op.Writer}}
				if collisions[key] {
					invalid[op.ID()] = true
				}
			}
		}
	}
	return invalid, nil
}

func Reduce(ctx context.Context, scope Scope, operations []Operation, rules Rules) (Projection, error) {
	output := Projection{Entities: map[syncv1.EntityKey]syncv1.Entity{}, Notes: map[string]TextResult{}, Decisions: []Decision{}}
	maps.Copy(output.Entities, rules.Baseline)
	operations = slices.Clone(operations)
	slices.SortFunc(operations, operationOrder)
	invalid, err := conflictingFields(operations)
	if err != nil {
		return output, err
	}
	notes := map[syncv1.EntityKey][]TextBranch{}
	requests := map[string]bool{}
	for _, op := range operations {
		if err := ctx.Err(); err != nil {
			return output, err
		}
		if requests[op.ID()] {
			continue
		}
		requests[op.ID()] = true
		decision := Decision{Operation: op.ID(), RequestID: op.RequestID, Writer: op.Writer, State: "accepted"}
		switch {
		case invalid[op.ID()]:
			err = ErrFork
		default:
			err = reduceOperation(scope, output.Entities, notes, op, rules)
		}
		switch {
		case errors.Is(err, ErrWaiting):
			decision.State, decision.Code = "waiting", err.Error()
		case errors.Is(err, ErrFork) || errors.Is(err, ErrInvalid) || errors.Is(err, ErrConstraint):
			decision.State, decision.Code = "needs_attention", err.Error()
		case err != nil:
			return output, err
		}
		output.Decisions = append(output.Decisions, decision)
	}
	for key, branches := range notes {
		if root, ok := rules.TextRoots[key]; ok {
			branches = append(branches, root)
		}
		if rules.ReadBlob == nil {
			return output, ErrWaiting
		}
		result, err := ResolveText(ctx, scope, key, branches, rules.ReadBlob)
		if err != nil {
			return output, err
		}
		output.Notes[key.ID] = result
		row := output.Entities[key]
		row.Deleted = result.Body == nil
		if !row.Deleted {
			row.Tombstone = nil
			ref := syncv1.TextRef{SHA256: result.Body.SHA256, Bytes: result.Body.Bytes}
			body, _ := json.Marshal(ref)
			field := row.Fields["body"]
			field.Value = body
			row.Fields["body"] = field
			row.Blobs = []syncv1.BlobRef{*result.Body}
		}
		output.Entities[key] = row
	}
	return output, nil
}

var ErrConstraint = errors.New("peer_domain_constraint")

func reduceOperation(scope Scope, rows map[syncv1.EntityKey]syncv1.Entity, notes map[syncv1.EntityKey][]TextBranch, op Operation, rules Rules) error {
	if clear := op.Unit.WorkspaceClear; clear != nil {
		return clearWorkspace(rows, *clear)
	}
	next := make(map[syncv1.EntityKey]syncv1.Entity, len(op.Unit.Changes))
	branches := map[syncv1.EntityKey]TextBranch{}
	topology := false
	for _, change := range op.Unit.Changes {
		if rules.HasBlob != nil {
			for _, ref := range change.Blobs {
				if err := rules.HasBlob(ref); err != nil {
					return err
				}
			}
		} else if rules.ReadBlob != nil {
			for _, ref := range change.Blobs {
				if _, err := rules.ReadBlob(ref); err != nil {
					return err
				}
			}
		} else if len(change.Blobs) != 0 {
			return ErrWaiting
		}
		key := change.EntityKey
		current := rows[key]
		if key.Wire() == "platform:workspace" || key.Wire() == "platform:workspace-panel" {
			topology = true
		}
		_, text := op.Text[change.ID]
		text = text && change.Wire() == "platform:managed-file"
		if current.Revision == 0 && (change.Op == "delete" || change.BaseRevision != nil && !text) {
			return ErrWaiting
		}
		if text {
			branch, err := Branch(scope, op.Writer, op.Mutation, change)
			if err != nil {
				return err
			}
			branches[key] = branch
		}
		strict := strongUnit(op.Unit.Rule) && !text
		if strict {
			for name, field := range change.Fields {
				if key.Wire() == "tasks:task" && (name == "revision" || name == "updatedAt") {
					continue
				}
				prior, exists := current.Fields[name]
				if field.Base != nil && (!exists || prior.Clock != *field.Base) {
					return ErrConstraint
				}
			}
		}
		current.EntityKey = key
		current.Fields = maps.Clone(current.Fields)
		if current.Fields == nil {
			current.Fields = map[string]syncv1.Field{}
		}
		if change.Op == "delete" {
			clock := syncv1.Stamp{TimeStamp: *change.Clock, Writer: op.Writer}
			if current.Tombstone == nil || clock.After(*current.Tombstone) {
				current.Tombstone, current.Deleted = &clock, true
			}
		} else {
			for name, field := range change.Fields {
				clock := syncv1.Stamp{TimeStamp: field.Clock, Writer: op.Writer}
				previous, exists := current.Fields[name]
				if !exists || clock.After(previous.Clock) {
					value, err := CanonicalValue(field.Value)
					if err != nil {
						return ErrInvalid
					}
					current.Fields[name] = syncv1.Field{Value: value, Clock: clock}
				}
			}
			if change.Op == "restore" && current.Tombstone != nil && op.Clock(op.Writer).After(*current.Tombstone) {
				current.Tombstone, current.Deleted = nil, false
			}
			if len(change.Blobs) != 0 {
				current.Blobs = change.Blobs
			}
		}
		current.Revision++
		if field, exists := current.Fields["revision"]; key.Wire() == "tasks:task" && exists {
			field.Value = json.RawMessage(strconv.FormatInt(int64(current.Revision), 10))
			current.Fields["revision"] = field
		}
		next[key] = current
	}
	if op.Unit.Rule == "accounting" {
		if rules.Accounting == nil {
			return ErrInvalid
		}
		ledger := maps.Clone(rows)
		maps.Copy(ledger, next)
		if err := rules.Accounting(ledger); err != nil {
			return err
		}
	}
	if topology {
		if err := checkTopology(rows, next, op.Unit.Rule == syncv1.WorkspaceOrderRule); err != nil {
			return err
		}
	}
	for key, branch := range branches {
		notes[key] = append(notes[key], branch)
	}
	maps.Copy(rows, next)
	return nil
}

func checkTopology(rows, next map[syncv1.EntityKey]syncv1.Entity, ordering bool) error {
	panels, workspaces := 0, 0
	visit := func(row syncv1.Entity) error {
		if row.Deleted {
			return nil
		}
		switch row.Wire() {
		case "platform:workspace":
			workspaces++
			if ordering {
				if _, found := next[row.EntityKey]; !found {
					return ErrConstraint
				}
			}
		case "platform:workspace-panel":
			var parent string
			if json.Unmarshal(row.Fields["workspaceId"].Value, &parent) != nil {
				return ErrInvalid
			}
			key := syncv1.EntityKey{Domain: "platform", Type: "workspace", ID: parent}
			workspace, changed := next[key]
			if !changed {
				workspace = rows[key]
			}
			if workspace.Revision == 0 {
				return ErrWaiting
			}
			if !workspace.Deleted {
				panels++
			}
		}
		return nil
	}
	for key, row := range rows {
		if _, changed := next[key]; !changed {
			if err := visit(row); err != nil {
				return err
			}
		}
	}
	for _, row := range next {
		if err := visit(row); err != nil {
			return err
		}
	}
	if panels > syncv1.MaxWorkspacePanels || workspaces > syncv1.MaxWorkspaces {
		return ErrConstraint
	}
	return nil
}

func strongUnit(rule string) bool {
	return rule == "accounting" || rule == "calendar" || rule == "tasks" || rule == syncv1.WorkspaceOrderRule
}

func clearWorkspace(rows map[syncv1.EntityKey]syncv1.Entity, clear syncv1.WorkspaceClear) error {
	key := syncv1.EntityKey{Domain: "platform", Type: "workspace", ID: clear.WorkspaceID}
	workspace, exists := rows[key]
	if !exists {
		return ErrWaiting
	}
	if workspace.Deleted || workspace.Revision != clear.WorkspaceRevision {
		return ErrConstraint
	}
	ids := make(map[string]syncv1.Sequence, len(clear.Panels))
	for _, panel := range clear.Panels {
		ids[panel.PanelID] = panel.Revision
	}
	var panels []syncv1.Entity
	for key, row := range rows {
		if key.Wire() != "platform:workspace-panel" || row.Deleted {
			continue
		}
		var workspaceID string
		_ = json.Unmarshal(row.Fields["workspaceId"].Value, &workspaceID)
		if workspaceID != clear.WorkspaceID {
			continue
		}
		if ids[key.ID] != row.Revision {
			return ErrConstraint
		}
		panels = append(panels, row)
	}
	if len(panels) != len(ids) {
		return ErrConstraint
	}
	for _, row := range panels {
		row.Deleted, row.Tombstone = true, &clear.Stamp
		row.Revision++
		rows[row.EntityKey] = row
	}
	return nil
}
