package storage

import (
	"context"
	"database/sql"
	"errors"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

func (peer *PeerSync) pairFile(unit syncv1.Unit) string {
	contract := peer.root.projection.Load()
	if contract == nil || contract.PairFile == nil || contract.PairKeys == nil || contract.CheckPair == nil {
		return ""
	}
	return contract.PairFile(unit)
}

func (peer *PeerSync) competingFile(ctx context.Context, tx *sql.Tx, op syncpeer.Operation, record transactionRecord) (*transactionRecord, error) {
	if len(record.Branches) != 1 || peer.pairFile(op.Unit) == "" {
		return nil, nil
	}
	var prior transactionRecord
	found, err := graphValue(ctx, tx, "v2tx:"+record.Branches[0], &prior)
	if err != nil || !found || prior.State != "applied" || prior.Unit.Rule != op.Unit.Rule || peer.pairFile(prior.Unit) == "" {
		return nil, err
	}
	keys := peer.root.projection.Load().PairKeys(op.Unit)
	if len(keys) != 2 || !slices.Equal(keys, peer.root.projection.Load().PairKeys(prior.Unit)) {
		return nil, nil
	}
	previous := prior.Unit.Transaction
	if previous.Epoch != op.Unit.Transaction.Epoch || previous.WriterID == op.Writer {
		return nil, nil
	}
	for _, dep := range op.Unit.Transaction.Dependencies {
		var head dependencyHead
		if _, err := graphValue(ctx, tx, headName(previous.Epoch, dep.Key), &head); err != nil {
			return nil, err
		}
		if slices.Contains(keys, dep.Key) {
			if head.Writer != previous.ID || len(head.Readers) != 0 || !slices.Equal(editParents(prior.Unit, dep.Key), editParents(op.Unit, dep.Key)) {
				return nil, nil
			}
		} else if head.Writer != dep.Head || dep.Write && !slices.Equal(head.Readers, dep.Readers) {
			return nil, nil
		}
	}
	return &prior, nil
}

func (peer *PeerSync) projectFilePair(ctx context.Context, tx *sql.Tx, source syncv1.Peer, op syncpeer.Operation, prior transactionRecord) (syncv1.CommittedUnit, bool, error) {
	r := peer.root
	var empty syncv1.CommittedUnit
	previous := prior.Unit.Transaction
	other := syncpeer.Operation{Writer: previous.WriterID, Mutation: syncpeer.Mutation{RequestID: previous.RequestID, Unit: prior.Unit}}
	if _, err := tx.ExecContext(ctx, "SAVEPOINT file_pair"); err != nil {
		return empty, false, err
	}
	projected, result, _, _, err := r.mergeSyncUnit(ctx, tx, source, op.Unit, nil)
	if err != nil {
		return empty, false, err
	}
	rollback := func() (syncv1.CommittedUnit, bool, error) {
		if _, rollback := tx.ExecContext(ctx, "ROLLBACK TO file_pair"); rollback != nil {
			return empty, false, rollback
		}
		_, release := tx.ExecContext(ctx, "RELEASE file_pair")
		return empty, false, release
	}
	if result.State != "accepted" {
		return rollback()
	}
	scope := ProjectionOperation{Owner: op.Unit.Rule, Unit: op.Unit, root: r, tx: tx}
	valid, err := r.projection.Load().CheckPair(ctx, &scope, []string{peer.pairFile(op.Unit), peer.pairFile(prior.Unit)})
	if err != nil {
		return empty, false, err
	}
	if !valid {
		return rollback()
	}
	if err := r.validateProjection(ctx, tx, op.Unit, nil); err != nil {
		if !projectionRejected(err) {
			return empty, false, err
		}
		if !errors.Is(err, ErrConflict) || !other.Clock(other.Writer).After(op.Clock(op.Writer)) {
			return rollback()
		}
		head, readErr := r.managedFileRecord(ctx, tx, op.Unit.Rule, "f.file_id=? AND v.revision=f.revision", peer.pairFile(prior.Unit))
		if readErr != nil {
			return empty, false, readErr
		}
		control := head.control
		if control.ExpectedRevision != 0 || control.RequestID != previous.RequestID || control.ContentDeleted {
			return rollback()
		}
		control.ExpectedRevision++
		control.ContentDeleted = true
		control.ExpectedState = nil
		if control.RequestID, err = contract.NewID(); err != nil {
			return empty, false, err
		}
		if control.VersionID, err = contract.NewID(); err != nil {
			return empty, false, err
		}
		files := &Session{root: r, owner: op.Unit.Rule, installation: r.localDeviceID}
		var inputs []journalRow
		if err = files.writeFileMutation(ctx, tx, control, head, &inputs); err != nil {
			return empty, false, err
		}
		clock, err := r.nextSyncClock(ctx, tx, source.Epoch)
		if err != nil {
			return empty, false, err
		}
		_, retained, err := r.buildSyncUnit(ctx, tx, op.Unit.Rule, clock, inputs)
		if err != nil {
			return empty, false, err
		}
		projected.Changes = append(projected.Changes, retained.Changes...)
		prior.State = "conflict"
		if err = saveGraphValue(ctx, tx, "v2tx:"+previous.ID, prior); err != nil {
			return empty, false, err
		}
		if err = peer.recordProjectionState(ctx, tx, other, "conflict"); err != nil {
			return empty, false, err
		}

		if err := r.validateProjection(ctx, tx, op.Unit, nil); err != nil {
			if !projectionRejected(err) {
				return empty, false, err
			}
			return rollback()
		}
	}
	if _, err = tx.ExecContext(ctx, "RELEASE file_pair"); err != nil {
		return empty, false, err
	}
	if err = saveGraphValue(ctx, tx, "v2tx:"+op.Unit.Transaction.ID, transactionRecord{Unit: op.Unit, State: "waiting"}); err != nil {
		return empty, false, err
	}
	projected.Original = &op.Unit
	id := op.Unit.Transaction.ID
	if err := r.markTransaction(ctx, tx, id, "applied"); err != nil {
		return empty, false, err
	}
	if prior.State == "applied" {
		heads := []string{previous.ID, id}
		slices.Sort(heads)
		for _, key := range peer.root.projection.Load().PairKeys(op.Unit) {
			if err := saveGraphValue(ctx, tx, headName(source.Epoch, key), dependencyHead{Writer: heads[0], Readers: heads[1:]}); err != nil {
				return empty, false, err
			}
		}
	}
	return projected, true, nil
}
