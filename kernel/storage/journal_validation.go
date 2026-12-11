package storage

import "context"

type journalValidation struct {
	connection                          uint64
	changes, dataVersion, schemaVersion int64
}

func (proof journalValidation) sameDatabase(next journalValidation) bool {
	return proof.connection == next.connection &&
		proof.dataVersion == next.dataVersion &&
		proof.schemaVersion == next.schemaVersion
}

// Called after a verified local write that preserves the previously admitted graph and conflict branches.
func (r *Root) advanceLocalWriteProof(ctx context.Context, admission journalValidation) {
	if after, err := r.journalValidationState(ctx, r.db["state"]); err == nil && admission.sameDatabase(after) {
		r.managedGraphCookie = &after
	}
}

// Counters belong to one pinned SQLite connection; reconnects cannot reuse its proof.
func (r *Root) journalValidationState(ctx context.Context, db stateReader) (journalValidation, error) {
	for attempt := 0; attempt < 2; attempt++ {
		value := journalValidation{connection: r.stateConnection.Load()}
		var unchanged int
		err := db.QueryRowContext(ctx, "SELECT total_changes(),(SELECT data_version FROM pragma_data_version),(SELECT schema_version FROM pragma_schema_version),reeflat_root_file_unchanged()").Scan(&value.changes, &value.dataVersion, &value.schemaVersion, &unchanged)
		if err != nil {
			return journalValidation{}, err
		}
		if unchanged != 1 {
			return journalValidation{}, ErrIncompatible
		}
		if value.connection != 0 && value.connection == r.stateConnection.Load() {
			return value, nil
		}
	}
	return journalValidation{}, ErrIncompatible
}
