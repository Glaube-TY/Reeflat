package storage

import (
	"context"
	"crypto/ed25519"
	"database/sql"
	"encoding/json"
	"errors"
	"maps"
	"slices"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type transactionRecord struct {
	Unit     syncv1.Unit
	State    string
	Branches []string
}

type dependencyHead struct {
	Writer  string
	Readers []string
}

func transactionDigest(unit syncv1.Unit) (string, error) {
	return unit.TransactionDigest()
}

func transactionOwner(unit syncv1.Unit) string {
	if syncFileDomain(unit.Rule) {
		return unit.Rule
	}
	for _, change := range unit.Changes {
		if change.Domain != "platform" {
			return change.Domain
		}
	}
	return "platform"
}

func entityDependencies(unit syncv1.Unit) map[string]bool {
	keys := map[string]bool{}
	for _, change := range unit.Changes {
		if change.Patch != nil {
			keys[change.Wire()+"/"+change.ID] = false
			for field := range change.Patch.ReadHeads {
				keys["op/"+change.Domain+"/field/"+change.ID+"/"+sparseDerivedID(field)] = slices.Contains(change.Patch.Fields, field)
			}
			continue
		}
		keys[change.Wire()+"/"+change.ID] = change.Op != "upsert" || len(change.Fields) != 0
	}
	if clear := unit.WorkspaceClear; clear != nil {
		keys["platform:workspace/"+clear.WorkspaceID] = true
		for _, panel := range clear.Panels {
			keys["platform:workspace-panel/"+panel.PanelID] = true
		}
	}
	if choice := unit.FileResolution; choice != nil {
		keys["platform:managed-file/"+choice.FileID] = true
	}
	return keys
}

func graphValue(ctx context.Context, tx stateReader, key string, target any) (bool, error) {
	var source string
	err := tx.QueryRowContext(ctx, "SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?", key).Scan(&source)
	if errors.Is(err, sql.ErrNoRows) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	return true, json.Unmarshal([]byte(source), target)
}

func saveGraphValue(ctx context.Context, tx stateWriter, key string, value any) error {
	var body []byte
	var err error
	if record, ok := value.(transactionRecord); ok {
		body, err = marshalSyncValue(record)
	} else {
		body, err = json.Marshal(value)
	}
	if err != nil {
		return err
	}
	_, err = tx.ExecContext(ctx, "INSERT INTO plugin_metadata VALUES('platform',?,?) ON CONFLICT(plugin_key,setting_key) DO UPDATE SET value=excluded.value", key, string(body))
	return err
}

func headName(epoch, key string) string { return "v2head:" + epoch + ":" + key }

func (r *Root) transactionSpace(ctx context.Context, tx *sql.Tx, epoch string) (string, error) {
	binding, err := readPeerBinding(ctx, tx, r.spaceID)
	if err != nil {
		return "", err
	}
	if binding != nil && binding.Trust.ModeEpoch == epoch {
		return binding.Trust.SpaceID, nil
	}
	return r.spaceID, nil
}

func (r *Root) prepareTransaction(ctx context.Context, tx *sql.Tx, epoch, writer, request string, unit *syncv1.Unit) error {
	if writer != r.localDeviceID {
		return ErrForbidden
	}
	keys := entityDependencies(*unit)
	if err := r.projectionKeys(ctx, tx, *unit, keys); err != nil {
		return err
	}
	material, err := r.readLocalSyncMaterial(ctx, r.db["core"])
	if err != nil || material == nil {
		return errors.Join(ErrForbidden, err)
	}
	space, err := r.transactionSpace(ctx, tx, epoch)
	if err != nil {
		return err
	}
	var grant string
	peer, err := readPeerBinding(ctx, tx, r.spaceID)
	if err != nil {
		return err
	}
	if peer != nil && peer.Trust.ModeEpoch == epoch {
		grant = peer.Local.Generation
	} else {
		decision, err := readSyncDecision(ctx, tx, epoch)
		if err != nil {
			return err
		}
		grant = decision.MemberGeneration
		if grant == "" && writer == r.localDeviceID {
			member, lookup := r.readSyncMember(ctx, r.db["core"], epoch, writer)
			if lookup == nil {
				grant = member.Generation
			} else if lookup != ErrNotFound {
				return lookup
			}
		}
	}
	t := &syncv1.Transaction{MemberGeneration: grant, SpaceID: space, Epoch: epoch, WriterID: writer, RequestID: request, PublicKey: material.public}
	for _, key := range slices.Sorted(maps.Keys(keys)) {
		var head dependencyHead
		if _, err := graphValue(ctx, tx, headName(epoch, key), &head); err != nil {
			return err
		}
		dep := syncv1.Dependency{Key: key, Write: keys[key], Head: head.Writer}
		if dep.Write {
			dep.Readers = head.Readers
		}
		if len(dep.Readers) > 0 && dep.Key == mobileHomeDependency(mobileHomeFileID(*unit)) && ctx.Value(mobileHomeBasis{}) != mobileHomeFingerprint(mobileHomeParents(dep)) {
			return ErrConflict
		}
		t.Dependencies = append(t.Dependencies, dep)
	}
	unit.Transaction = t
	t.ID, err = transactionDigest(*unit)
	if err != nil {
		return err
	}
	t.Signature, err = r.signSyncBytes(ctx, []byte(t.ID))
	return err
}

func (r *Root) verifyTransaction(ctx context.Context, space, epoch, writer, request string, unit syncv1.Unit) error {
	limit := syncv1.MaxChanges * 16
	if clear := unit.WorkspaceClear; clear != nil && len(clear.Panels) == syncv1.MaxWorkspacePanels && unit.Rule == syncv1.WorkspaceClearRule && len(unit.Changes) == 0 {
		limit = syncv1.MaxWorkspacePanels + 1
	}
	t := unit.Transaction
	if t == nil || t.SpaceID != space || t.Epoch != epoch || t.WriterID != writer || t.RequestID != request || len(t.PublicKey) != ed25519.PublicKeySize || len(t.Dependencies) == 0 || len(t.Dependencies) > limit {
		return ErrForbidden
	}
	digestEnd := syncv1.Measure(ctx, "encode")
	id, err := transactionDigest(unit)
	digestEnd()
	if err != nil || id != t.ID {
		return ErrForbidden
	}
	end := syncv1.Measure(ctx, "verify")
	valid := ed25519.Verify(t.PublicKey, []byte(id), t.Signature)
	end()
	if !valid {
		return ErrForbidden
	}
	for _, change := range unit.Changes {
		if !validPatchChange(change) || change.Patch != nil && len(unit.Changes) != 1 {
			return ErrForbidden
		}
	}
	required := entityDependencies(unit)
	last := ""
	for _, dep := range t.Dependencies {
		if dep.Key <= last || len(dep.Key) > 512 || dep.Head != "" && !syncv1.ValidDigest(dep.Head) || !dep.Write && len(dep.Readers) > 0 || !slices.IsSorted(dep.Readers) {
			return ErrForbidden
		}
		for _, reader := range dep.Readers {
			if !syncv1.ValidDigest(reader) {
				return ErrForbidden
			}
		}
		if write, ok := required[dep.Key]; ok {
			if write != dep.Write {
				return ErrForbidden
			}
			delete(required, dep.Key)
		} else if !strings.HasPrefix(dep.Key, "op/"+transactionOwner(unit)+"/") {
			return ErrForbidden
		}
		last = dep.Key
	}
	if len(required) != 0 {
		return ErrForbidden
	}
	return nil
}

func (r *Root) receiveTransaction(ctx context.Context, tx *sql.Tx, epoch, writer, request string, unit syncv1.Unit) (string, error) {
	return r.receiveForProjection(ctx, tx, epoch, writer, request, unit, nil)
}

func (r *Root) receiveForProjection(ctx context.Context, tx *sql.Tx, epoch, writer, request string, unit syncv1.Unit, ready *transactionRecord) (string, error) {
	space, err := r.transactionSpace(ctx, tx, epoch)
	if err != nil {
		return "", err
	}
	if err := r.verifyTransaction(ctx, space, epoch, writer, request, unit); err != nil {
		return "", err
	}
	t := unit.Transaction
	key := "v2tx:" + t.ID
	var prior transactionRecord
	found, err := graphValue(ctx, tx, key, &prior)
	if err != nil {
		return "", err
	}
	if found && prior.State != "waiting" {
		return prior.State, nil
	}
	requestKey := "v2request:" + epoch + ":" + writer + ":" + request
	var previous string
	if exists, err := graphValue(ctx, tx, requestKey, &previous); err != nil {
		return "", err
	} else if exists && previous != t.ID {
		return "", ErrConflict
	}
	if !found {
		if err := saveGraphValue(ctx, tx, requestKey, t.ID); err != nil {
			return "", err
		}
	}
	record := transactionRecord{Unit: unit, State: "waiting"}
	if fileID := mobileHomeFileID(unit); fileID != "" {
		return r.receiveMobileHome(ctx, tx, record, fileID)
	}
	waiting := !r.canProject(unit)
	branches := map[string]bool{}
	var collision string
	for _, dep := range t.Dependencies {
		var head dependencyHead
		if _, err := graphValue(ctx, tx, headName(epoch, dep.Key), &head); err != nil {
			return "", err
		}
		if head.Writer == dep.Head && (!dep.Write || slices.Equal(dep.Readers, head.Readers)) {
			continue
		}
		if collision == "" {
			collision = dep.Key
		} else {
			collision = "multiple"
		}
		parents := slices.Clone(dep.Readers)
		if dep.Head != "" {
			parents = append(parents, dep.Head)
		}
		missing := false
		for _, id := range parents {
			var parent transactionRecord
			seen, err := graphValue(ctx, tx, "v2tx:"+id, &parent)
			if err != nil {
				return "", err
			}
			if !seen || parent.State == "waiting" {
				missing = true
				waiting = true
				continue
			}
			if parent.Unit.Transaction.Epoch != epoch {
				return "", ErrForbidden
			}
			if parent.State != "applied" {
				branches[id] = true
			}
		}
		if missing {
			continue
		}
		if head.Writer != "" && head.Writer != dep.Head {
			branches[head.Writer] = true
		}
		if dep.Write {
			for _, id := range head.Readers {
				if !slices.Contains(dep.Readers, id) {
					branches[id] = true
				}
			}
		}
		if !waiting && len(branches) == 0 {
			record.State = "invalid"
		}
	}
	if len(branches) != 0 && record.State == "waiting" && collision != "multiple" {
		if _, kind := r.editableRow(unit); kind != "" {
			if waiting {
				return "waiting", saveGraphValue(ctx, tx, key, record)
			}
			var head dependencyHead
			if _, err := graphValue(ctx, tx, headName(epoch, collision), &head); err != nil {
				return "", err
			}
			heads := mobileHomeParents(syncv1.Dependency{Head: head.Writer, Readers: head.Readers})
			matches := true
			for id := range branches {
				if !slices.Contains(heads, id) {
					matches = false
					break
				}
			}
			if matches {
				ok, err := r.concurrentEdits(ctx, tx, unit, collision, heads)
				if err != nil {
					return "", err
				}
				if ok {
					return "concurrent", saveGraphValue(ctx, tx, key, record)
				}
			}
		}
	}
	if len(branches) != 0 {
		record.State = "conflict"
		record.Branches = slices.Sorted(maps.Keys(branches))
		for id := range branches {
			var sibling transactionRecord
			if _, err := graphValue(ctx, tx, "v2tx:"+id, &sibling); err != nil {
				return "", err
			}
			if !slices.Contains(sibling.Branches, t.ID) {
				sibling.Branches = append(sibling.Branches, t.ID)
				if err := saveGraphValue(ctx, tx, "v2tx:"+id, sibling); err != nil {
					return "", err
				}
			}
		}
	}
	if ready != nil && !waiting && record.State == "waiting" {
		*ready = record
		return "ready", nil
	}
	if err := saveGraphValue(ctx, tx, key, record); err != nil {
		return "", err
	}
	if !waiting && record.State == "waiting" {
		return "ready", nil
	}
	return record.State, nil
}

func (r *Root) markTransaction(ctx context.Context, tx *sql.Tx, id, state string) error {
	key := "v2tx:" + id
	var record transactionRecord
	found, err := graphValue(ctx, tx, key, &record)
	if err != nil || !found || record.Unit.Transaction == nil || record.Unit.Transaction.ID != id {
		return errors.Join(ErrIncompatible, err)
	}
	return finishTransaction(ctx, tx, record, state)
}

func finishTransaction(ctx context.Context, tx *sql.Tx, record transactionRecord, state string) error {
	id := record.Unit.Transaction.ID
	key := "v2tx:" + id
	if record.State == state {
		return nil
	}
	if record.State != "waiting" {
		return ErrConflict
	}
	if state == "applied" {
		t := record.Unit.Transaction
		if fileID := mobileHomeFileID(record.Unit); fileID != "" {
			return saveMobileHomeHeads(ctx, tx, record, fileID, []string{id}, false)
		}
		for _, dep := range t.Dependencies {
			key := headName(t.Epoch, dep.Key)
			head := dependencyHead{Writer: id}
			if !dep.Write {
				if _, err := graphValue(ctx, tx, key, &head); err != nil {
					return err
				}
				head.Writer = dep.Head
				head.Readers = append(head.Readers, id)
				slices.Sort(head.Readers)
			}
			if err := saveGraphValue(ctx, tx, key, head); err != nil {
				return err
			}
		}
	}
	record.State = state
	return saveGraphValue(ctx, tx, key, record)
}
