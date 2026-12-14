package catalog

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"strconv"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (h *Host) blockDependents(unit syncv1.Unit) bool {
	for _, change := range unit.Changes {
		if change.Wire() == "tasks:series" {
			return true
		}
	}
	return false
}

func (h *Host) editField(unit syncv1.Unit, row syncv1.Change) string {
	h.mu.Lock()
	bundled := h.bundled[unit.Rule] != nil
	h.mu.Unlock()
	if !bundled {
		return ""
	}
	switch row.Wire() {
	case "tasks:task":
		if len(unit.Changes) != 3 || unit.Rule != "tasks" {
			return ""
		}
		for name := range row.Fields {
			if name != "revision" && name != "updatedAt" && name != "title" && name != "priorityKey" && name != "priorityOrder" {
				return ""
			}
		}
		_, title := row.Fields["title"]
		_, priority := row.Fields["priorityKey"]
		if priority == title {
			return ""
		}
		if title {
			if _, ok := row.Fields["priorityOrder"]; ok {
				return ""
			}
		}
		for _, change := range unit.Changes {
			switch change.Wire() {
			case "tasks:activity":
				var id string
				if json.Unmarshal(change.Fields["taskId"].Value, &id) != nil || id != row.ID {
					return ""
				}
			case "platform:entity-ownership", "tasks:task":
			default:
				return ""
			}
		}
		if title {
			return "title"
		}
		return "priority"
	case "platform:managed-file":
		if unit.Rule == "notes" && len(unit.Changes) == 5 && len(row.Fields) <= 3 && len(row.Blobs) == 1 && row.Fields["body"].Value != nil && row.Fields["revision"].Value != nil && (len(row.Fields) == 2 || row.Fields["updatedAt"].Value != nil) {
			return "markdown"
		}
	}
	return ""
}

func (h *Host) transferCandidate(unit syncv1.Unit) string {
	if unit.Rule != "accounting" || len(unit.Changes) != 6 || unit.Transaction == nil {
		return ""
	}
	h.mu.Lock()
	bundled := h.bundled[unit.Rule] != nil
	h.mu.Unlock()
	if !bundled {
		return ""
	}
	var file string
	for _, change := range unit.Changes {
		if change.Op != "upsert" || change.BaseRevision != nil || change.Domain != "platform" {
			return ""
		}
		switch change.Type {
		case "managed-file":
			var path string
			if file != "" || json.Unmarshal(change.Fields["path"].Value, &path) != nil || !strings.HasPrefix(path, "entries/") {
				return ""
			}
			file = change.ID
		case "managed-file-version", "file-object", "entity-ownership":
		default:
			return ""
		}
	}
	return file
}

func transferAccountKeys(unit syncv1.Unit) []string {
	var keys []string
	for _, dep := range unit.Transaction.Dependencies {
		if dep.Write && strings.HasPrefix(dep.Key, "op/accounting/account/") {
			keys = append(keys, dep.Key)
		}
	}
	return keys
}

func checkTransferPair(ctx context.Context, scope *storage.ProjectionOperation, ids []string) (bool, error) {
	policy, err := scope.Setting(ctx, "ledgerPolicy")
	if err != nil {
		return false, err
	}
	if policy != "strict" {
		return false, nil
	}
	for _, id := range ids {
		file, err := scope.File(ctx, id, false)
		if err != nil {
			return false, err
		}
		var entry struct{ Kind string }
		if file.Deleted || json.Unmarshal(file.Body, &entry) != nil || entry.Kind != "transfer" {
			return false, nil
		}
	}
	return true, nil
}

func (h *Host) projectionAvailable(key string) bool {
	h.mu.Lock()
	selected := h.bindings[key]
	h.mu.Unlock()
	return h.activated.Load() && !h.SafeMode() && selected != nil && !selected.closed.Load() && !selected.backgroundFailed.Load() && !h.extensionBlocked(key)
}

func (h *Host) validateLocalProjection(ctx context.Context, op *storage.ProjectionOperation) error {
	if op.Owner != "accounting" {
		return nil
	}
	policy, err := op.Setting(ctx, "ledgerPolicy")
	if err != nil || policy == "offline" {
		return err
	}
	return h.checkBalances(ctx, op, true)
}

func (h *Host) checkBalances(ctx context.Context, op *storage.ProjectionOperation, strict bool) error {
	files, err := op.Files(ctx)
	if err != nil {
		return err
	}
	if err = h.validateLedger(ctx, files, strict); err != nil {
		if errors.Is(err, syncpeer.ErrConstraint) {
			return storage.ErrConflict
		}
		return errors.Join(storage.ErrTypedRow, err)
	}
	return nil
}

func pluginAsset(path string) bool {
	return strings.HasPrefix(path, "attachments/") || strings.HasPrefix(path, "images/") || strings.HasPrefix(path, "metadata/assets/")
}

func (h *Host) describeProjection(ctx context.Context, op *storage.ProjectionOperation) error {
	h.mu.Lock()
	selected := h.bindings[op.Owner]
	bundled := h.bundled[op.Owner] != nil
	h.mu.Unlock()
	if selected == nil {
		return storage.ErrForbidden
	}
	for _, change := range op.Unit.Changes {
		if change.Domain == op.Owner {
			for _, dep := range selected.declaration.SyncDependencies {
				if dep.Operation != change.Op || dep.Type != change.Type {
					continue
				}
				row, err := op.Record(ctx, change.Type, change.ID)
				if err != nil {
					return err
				}
				var values []string
				for _, name := range dep.Fields {
					value, found := row[name]
					if !found {
						return storage.ErrTypedRow
					}
					body, err := contract.CanonicalJSON(value)
					if err != nil {
						return err
					}
					values = append(values, string(body))
				}
				op.Depend(dep.Write, dep.Name, values...)
			}
			if bundled && op.Owner == "tasks" {
				if err := taskDependencies(ctx, op, change); err != nil {
					return err
				}
			}
		}
		if !bundled || change.Wire() != "platform:managed-file" {
			continue
		}
		path, err := op.Path(ctx, change.ID)
		if err != nil {
			return err
		}
		if pluginAsset(path) {
			continue
		}
		file, err := op.File(ctx, change.ID, false)
		if err != nil {
			return err
		}
		switch op.Owner {
		case "notes":
			prior, err := op.File(ctx, change.ID, true)
			if err != nil {
				return err
			}
			if err = noteDependencies(ctx, op, file, prior); err != nil {
				return err
			}
		case "journal":
			if err := journalDependencies(ctx, op, file); err != nil {
				return err
			}
		case "capsules":
			if err := claimDependencies(op, file); err != nil {
				return err
			}
		case "accounting":
			policy, err := op.Setting(ctx, "ledgerPolicy")
			if err != nil {
				return err
			}
			prior, err := op.File(ctx, change.ID, true)
			if err != nil {
				return err
			}
			for _, version := range []storage.ProjectionFile{file, prior} {
				if err := ledgerDependencies(op, version, policy != "offline"); err != nil {
					return err
				}
			}
			if err = h.checkBalances(ctx, op, policy != "offline"); err != nil {
				return err
			}
		case "calendar":
			if !file.Deleted {
				if err := validateEvent(file); err != nil {
					return err
				}
			}
		}
	}
	return nil
}

type operationScope interface {
	Depend(bool, string, ...string)
	File(context.Context, string, bool) (storage.ProjectionFile, error)
	FileAt(context.Context, string) (storage.ProjectionFile, error)
	Record(context.Context, string, string) (map[string]any, error)
}

func taskDependencies(ctx context.Context, op operationScope, change syncv1.Change) error {
	row, err := op.Record(ctx, change.Type, change.ID)
	if err != nil {
		return err
	}
	series, _ := row["seriesId"].(string)
	phase, _ := row["recurrencePhaseId"].(string)
	if change.Type == "series" {
		series = change.ID
		phase, _ = row["activeRecurrencePhaseId"].(string)
	}
	if series != "" {
		op.Depend(true, "series", series)
	}
	if change.Type == "task" {
		parent, _ := row["parentId"].(string)
		if _, moved := change.Fields["parentId"]; change.Op == "delete" || change.Op == "restore" || moved && (change.BaseRevision != nil || parent != "") {
			op.Depend(true, "tree")
		}
		occurrence, _ := row["occurrenceKey"].(string)
		if occurrence != "" {
			if _, err := time.Parse("2006-01-02T15:04", occurrence); err != nil {
				return storage.ErrConflict
			}
			op.Depend(true, "occurrence", series, occurrence)
		}
		if series == "" && phase == "" && occurrence == "" {
			return nil
		}
		if occurrence == "" {
			return storage.ErrConflict
		}
	} else if change.Type != "series" {
		return nil
	}
	if change.Op == "delete" {
		return nil
	}
	if !contract.IsID(series) || !contract.IsID(phase) {
		return storage.ErrConflict
	}
	prior, err := op.Record(ctx, "phase", phase)
	if err != nil || prior["seriesId"] != series || prior["deletedAt"] != nil {
		return storage.ErrConflict
	}
	return nil
}

func noteHeader(body []byte, field string) string {
	header, rest, found := bytes.Cut(body, []byte("\n"))
	if !found || string(bytes.TrimSpace(header)) != "---" {
		return ""
	}
	for len(rest) > 0 {
		line, remaining, _ := bytes.Cut(rest, []byte("\n"))
		rest = remaining
		if string(bytes.TrimSpace(line)) == "---" {
			break
		}
		if key, value, ok := strings.Cut(string(line), ":"); ok && strings.Trim(strings.TrimSpace(key), "\"'") == field {
			value = strings.TrimSpace(value)
			if unquoted, err := strconv.Unquote(value); err == nil {
				return unquoted
			}
			return strings.Trim(value, "'")
		}
	}
	return ""
}

func noteDependencies(ctx context.Context, op operationScope, file, prior storage.ProjectionFile) error {
	if file.Extension != "md" || !strings.HasPrefix(file.Path, "docs/") {
		return nil
	}
	parent := noteHeader(file.Body, "parentId")
	if !file.Deleted && prior.ID != "" && !prior.Deleted && parent == noteHeader(prior.Body, "parentId") && noteHeader(file.Body, "title") == noteHeader(prior.Body, "title") {
		return nil
	}
	op.Depend(true, "tree")
	seen := map[string]bool{file.ID: true}
	for parent != "" && parent != "null" {
		if seen[parent] || !contract.IsID(parent) {
			return storage.ErrConflict
		}
		seen[parent] = true
		ancestor, err := op.File(ctx, parent, false)
		if err != nil || ancestor.Deleted {
			return storage.ErrConflict
		}
		parent = noteHeader(ancestor.Body, "parentId")
	}
	return nil
}

func journalDependencies(ctx context.Context, op operationScope, file storage.ProjectionFile) error {
	if !strings.HasPrefix(file.Path, "entries/") {
		return nil
	}
	if file.Extension == "ref" {
		_, suffix, _ := strings.Cut(file.Path, "/date-")
		id := strings.TrimSuffix(suffix, ".ref")
		if !contract.IsID(id) || !file.Deleted && string(file.Body) != id {
			return storage.ErrConflict
		}
		op.Depend(true, "date", id, file.Path)
		return nil
	}
	if file.Deleted {
		return nil
	}
	var entry struct{ Day int }
	header, _, _ := bytes.Cut(file.Body, []byte("\n"))
	if json.Unmarshal(header, &entry) != nil {
		return storage.ErrTypedRow
	}
	day, err := time.Parse("20060102", strconv.Itoa(entry.Day))
	if err != nil {
		return storage.ErrTypedRow
	}
	dir := "entries/" + day.Format("01/02/2006") + "/"
	if strings.HasPrefix(file.Path, dir) {
		return nil
	}
	path := dir + "date-" + file.ID + ".ref"
	op.Depend(false, "date", file.ID, path)
	ref, err := op.FileAt(ctx, path)
	if err != nil || string(ref.Body) != file.ID {
		return storage.ErrConflict
	}
	return nil
}

func claimDependencies(op operationScope, file storage.ProjectionFile) error {
	if file.Deleted || pluginAsset(file.Path) {
		return nil
	}
	var review struct {
		ReviewID, CapsuleID string
		Items               []struct{ CapsuleID string }
	}
	if json.Unmarshal(file.Body, &review) != nil {
		return storage.ErrTypedRow
	}
	if review.ReviewID != "" {
		op.Depend(true, "review", review.ReviewID)
	}
	if review.CapsuleID != "" {
		op.Depend(true, "claim", review.CapsuleID)
	}
	for _, card := range review.Items {
		op.Depend(true, "claim", card.CapsuleID)
	}
	return nil
}

func ledgerDependencies(op operationScope, file storage.ProjectionFile, strict bool) error {
	if file.ID == "" {
		return nil
	}
	group, _, _ := strings.Cut(file.Path, "/")
	if group == "imports" {
		op.Depend(true, "import")
		return nil
	}
	op.Depend(false, "import")
	if group == "accounts" {
		op.Depend(true, "account", file.ID)
	}
	if group != "entries" {
		return nil
	}
	op.Depend(true, "refund", file.ID)
	if file.Deleted {
		return nil
	}
	var entry struct {
		AccountID, TargetID, RefundOf string
		Occurrence                    *struct {
			ScheduleID string
			Day        string
		}
	}
	if json.Unmarshal(file.Body, &entry) != nil {
		return storage.ErrTypedRow
	}
	if entry.RefundOf != "" {
		op.Depend(true, "refund", entry.RefundOf)
	}
	if entry.Occurrence != nil {
		op.Depend(true, "occurrence", entry.Occurrence.ScheduleID, entry.Occurrence.Day)
	}
	for _, id := range []string{entry.AccountID, entry.TargetID} {
		if id != "" {
			op.Depend(strict, "account", id)
		}
	}
	return nil
}

func validateEvent(file storage.ProjectionFile) error {
	if file.Extension != "json" || file.MIME != "application/json" || len(file.Body) > 16<<10 {
		return storage.ErrTypedRow
	}
	var event struct {
		EventID, Title, StartAt, EndAt string
		ReminderAt                     *string
	}
	if syncv1.Decode(file.Body, &event) != nil || event.EventID != file.ID || strings.TrimSpace(event.Title) == "" || len([]rune(event.Title)) > 160 {
		return storage.ErrConflict
	}
	start, first := contract.ParseUTCTime(event.StartAt)
	end, last := contract.ParseUTCTime(event.EndAt)
	if first != nil || last != nil || len(event.StartAt) != 24 || len(event.EndAt) != 24 || !start.Before(end) {
		return storage.ErrConflict
	}
	if event.ReminderAt != nil {
		reminder, err := contract.ParseUTCTime(*event.ReminderAt)
		if err != nil || len(*event.ReminderAt) != 24 || reminder.UnixMilli() < 0 {
			return storage.ErrConflict
		}
	}
	return nil
}
