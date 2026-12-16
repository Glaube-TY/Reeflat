package storage

import (
	"context"
	"database/sql"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type projectionStamp struct {
	connection, revision uint64
	external, schema     int64
}
type projectionTotals struct {
	stamp                         projectionStamp
	count, bytes, staged, maximum int64
	sizes                         [4097]int
	pending                       map[[2]string]int
}

func (b *projectionTotals) adjust(p *fileProjection, length, delta int64) error {
	if length < 1 || length > 4096 {
		return ErrIncompatible
	}
	b.count += delta
	b.bytes += length * delta
	b.sizes[length] += int(delta)
	b.maximum = max(b.maximum, length)
	for b.maximum > 0 && b.sizes[b.maximum] == 0 {
		b.maximum--
	}
	if b.count < 0 || b.count > 65536 || b.bytes < 0 || b.bytes > 64<<20 || b.sizes[length] < 0 {
		return ErrIncompatible
	}
	if p.target == nil {
		return nil
	}
	key := [2]string{p.installation, p.module}
	bytes := 2 * p.target.Size
	if p.target.Size < 0 || p.target.Size > 4<<20 {
		return ErrIncompatible
	}
	if p.baseline != nil {
		if p.baseline.Size < 0 || p.baseline.Size > 4<<20 {
			return ErrIncompatible
		}
		bytes += p.baseline.Size
	}
	b.staged += delta * bytes
	b.pending[key] += int(delta)
	if b.staged < 0 || b.staged > 40<<20 || b.pending[key] < 0 || b.pending[key] > 128 {
		return ErrIncompatible
	}
	if b.pending[key] == 0 {
		delete(b.pending, key)
	}
	return nil
}

const versionStampSQL = "SELECT (SELECT data_version FROM pragma_data_version),(SELECT schema_version FROM pragma_schema_version)"

func (r *Root) takeProjectionTotals(ctx context.Context, tx *sql.Tx) (*projectionTotals, error) {
	defer syncv1.Measure(ctx, "projectionBudget")()
	stamp := projectionStamp{connection: r.runtimeConnection.Load(), revision: r.projectionRevision.Load()}
	if err := tx.QueryRowContext(ctx, versionStampSQL).Scan(&stamp.external, &stamp.schema); err != nil {
		return nil, err
	}
	if current := r.projectionQuota.Swap(nil); current != nil && current.stamp == stamp {
		return current, nil
	}
	defer syncv1.Measure(ctx, "projection.fullscan")()
	if err := requireProjectionBudget(ctx, tx); err != nil {
		return nil, err
	}
	totals := &projectionTotals{stamp: stamp, pending: make(map[[2]string]int)}
	rows, err := tx.QueryContext(ctx, "SELECT installation_id,module_key,phase,byte_count,length(CAST(descriptor AS BLOB)),json_type(descriptor,'$.target'),coalesce(json_extract(descriptor,'$.target.size'),0),coalesce(json_extract(descriptor,'$.baseline.size'),0) FROM plugin_file_projections")
	if err != nil {
		return nil, errors.Join(ErrIncompatible, err)
	}
	defer rows.Close()
	for rows.Next() {
		var p fileProjection
		var length, actual, size, prior int64
		var kind string
		if err := rows.Scan(&p.installation, &p.module, &p.phase, &length, &actual, &kind, &size, &prior); err != nil || length != actual || (kind == "null") != (p.phase == "ready") {
			return nil, errors.Join(ErrIncompatible, err)
		}
		if kind != "null" {
			p.target = &fileControl{Size: size}
			p.baseline = &fileControl{Size: prior}
		}
		if err := totals.adjust(&p, length, 1); err != nil {
			return nil, err
		}
	}
	return totals, rows.Err()
}

func (r *Root) checkProjectionBudget(ctx context.Context) error {
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	current, err := r.takeProjectionTotals(ctx, tx)
	if err != nil {
		return err
	}
	if err = tx.Commit(); err == nil {
		r.projectionQuota.CompareAndSwap(nil, current)
	}
	return err
}
