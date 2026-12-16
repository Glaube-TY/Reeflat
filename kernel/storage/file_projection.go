package storage

import (
	"bytes"
	"context"
	"database/sql"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

const projectionColumns = "installation_id,module_key,file_id,revision,phase,CASE WHEN length(CAST(descriptor AS BLOB))<=4096 THEN descriptor END AS descriptor,descriptor_hash,byte_count"

const projectionBudgetSQL = "SELECT COUNT(*) AS count,COALESCE(SUM(MAX(byte_count,length(CAST(descriptor AS BLOB)))),0) AS bytes," +
	"COALESCE(MAX(MAX(byte_count,length(CAST(descriptor AS BLOB)))),0) AS maximum," +
	"COALESCE(SUM(CASE WHEN length(CAST(descriptor AS BLOB))>4096 THEN 41943041 WHEN json_type(descriptor,'$.target')='null' THEN 0 " +
	"WHEN json_type(descriptor,'$.target.size')='integer' AND json_extract(descriptor,'$.target.size') BETWEEN 0 AND 4194304 " +
	"AND (json_type(descriptor,'$.baseline')='null' OR (json_type(descriptor,'$.baseline.size')='integer' " +
	"AND json_extract(descriptor,'$.baseline.size') BETWEEN 0 AND 4194304)) " +
	"THEN 2*json_extract(descriptor,'$.target.size')+COALESCE(json_extract(descriptor,'$.baseline.size'),0) ELSE 41943041 END),0) AS pending_bytes," +
	"(SELECT COALESCE(MAX(pending),0) FROM (SELECT COUNT(*) AS pending FROM plugin_file_projections WHERE phase!='ready' GROUP BY installation_id,module_key)) AS pending " +
	"FROM plugin_file_projections"

type fileProjection struct {
	installation, module, fileID, phase string
	revision                            int64
	baseline, target                    *fileControl
	stagingID, backupID                 string
	location, nextLocation              string
	encoded                             *projectionEncoding
}

type projectionControlKey struct {
	control        fileControl
	mime, expected string
	present        bool
}

func controlKey(control *fileControl) projectionControlKey {
	if control == nil {
		return projectionControlKey{}
	}
	key := projectionControlKey{control: *control, present: true}
	if control.MIME != nil {
		key.mime = *control.MIME
	}
	if control.ExpectedState != nil {
		key.expected = *control.ExpectedState
	}
	return key
}

type projectionEncoding struct {
	baseline, target              projectionControlKey
	stage, backup, location, next string
	body, hash                    string
}

func (p *fileProjection) descriptor() ([]byte, error) {
	baseline, targetKey := controlKey(p.baseline), controlKey(p.target)
	if cached := p.encoded; cached != nil && cached.baseline == baseline && cached.target == targetKey &&
		cached.stage == p.stagingID && cached.backup == p.backupID && cached.location == p.location && cached.next == p.nextLocation {
		return []byte(cached.body), nil
	}
	body, err := p.encodeDescriptor()
	if err != nil {
		return nil, err
	}
	p.encoded = &projectionEncoding{baseline, targetKey, p.stagingID, p.backupID, p.location, p.nextLocation, string(body), digest(body)}
	return body, nil
}

func (p *fileProjection) encodeDescriptor() ([]byte, error) {
	var base, target, stage, backup any
	if p.baseline != nil {
		base = p.baseline.value()
	}
	if p.target != nil {
		target = p.target.value()
	}
	if p.stagingID != "" {
		stage = p.stagingID
	}
	if p.backupID != "" {
		backup = p.backupID
	}
	return contract.CanonicalJSON(contract.OrderedObject{
		{"backupId", backup}, {"baseline", base}, {"location", p.location},
		{"nextLocation", p.nextLocation}, {"stagingId", stage}, {"target", target},
	})
}
func (p *fileProjection) validate() error {
	if !contract.IsID(p.installation) {
		return ErrIncompatible
	}
	return p.validatePresentation()
}
func (p *fileProjection) validatePresentation() error {
	if !machineKey(p.module) || !contract.IsID(p.fileID) || p.revision < 1 || p.revision >= maxSafeInteger {
		return ErrIncompatible
	}
	if !validDataPath(p.location) || p.nextLocation != "" && !validDataPath(p.nextLocation) {
		return ErrIncompatible
	}
	for _, c := range []*fileControl{p.baseline, p.target} {
		if c != nil && (c.validate() != nil || c.ModuleKey != p.module || c.FileID != p.fileID || c.Size > managedProjectionLimit(c)) {
			return ErrIncompatible
		}
	}
	switch p.phase {
	case "ready":
		if p.target != nil || p.stagingID != "" || p.backupID != "" || p.nextLocation != "" {
			return ErrIncompatible
		}
	case "preparing", "published":
		if p.nextLocation == "" || p.target == nil || !contract.IsID(p.stagingID) || !contract.IsID(p.backupID) || p.stagingID == p.backupID || p.fileID == p.stagingID || p.fileID == p.backupID {
			return ErrIncompatible
		}
	default:
		return ErrIncompatible
	}
	descriptor, err := p.descriptor()
	if err != nil || len(descriptor) > 4096 {
		return ErrIncompatible
	}
	return nil
}
func projectionControl(value any) (*fileControl, error) {
	if value == nil {
		return nil, nil
	}
	fields, ok := value.(map[string]any)
	if !ok || len(fields) != 12 && len(fields) != 13 {
		return nil, ErrIncompatible
	}
	row := map[string]any{}
	if path, exists := fields["path"]; exists {
		if len(fields) != 13 {
			return nil, ErrIncompatible
		}
		row["logical_path"] = path
	} else if len(fields) != 12 {
		return nil, ErrIncompatible
	}
	for wire, column := range map[string]string{"moduleKey": "module_key", "fileId": "file_id", "versionId": "version_id", "objectId": "object_id", "requestId": "request_id", "contentHash": "content_hash", "fileExtension": "file_extension", "mime": "mime", "expectedState": "expected_state"} {
		field, exists := fields[wire]
		if !exists {
			return nil, ErrIncompatible
		}
		row[column] = field
	}
	for wire, column := range map[string]string{"expectedRevision": "expected_revision", "size": "byte_count"} {
		number, ok := wireInteger(fields[wire])
		if !ok {
			return nil, ErrIncompatible
		}
		row[column] = number
	}
	deleted, ok := fields["contentDeleted"].(bool)
	if !ok {
		return nil, ErrIncompatible
	}
	row["content_deleted"] = int64(0)
	if deleted {
		row["content_deleted"] = int64(1)
	}
	control, err := controlFromInput(row)
	return &control, err
}
func projectionFromRow(row map[string]any) (*fileProjection, error) {
	p := &fileProjection{}
	var ok bool
	for key, to := range map[string]*string{"installation_id": &p.installation, "module_key": &p.module, "file_id": &p.fileID, "phase": &p.phase} {
		if *to, ok = row[key].(string); !ok {
			return nil, ErrIncompatible
		}
	}
	if p.revision, ok = sqlInteger(row["revision"]); !ok {
		return nil, ErrIncompatible
	}
	descriptor, ok := row["descriptor"].(string)
	if !ok || len(descriptor) < 1 || len(descriptor) > 4096 {
		return nil, ErrIncompatible
	}
	size, ok := sqlInteger(row["byte_count"])
	if !ok || size != int64(len(descriptor)) || row["descriptor_hash"] != digest([]byte(descriptor)) {
		return nil, ErrIncompatible
	}
	if err := readPresentationDescriptor(p, descriptor); err != nil {
		return nil, err
	}
	if !contract.IsID(p.installation) {
		return nil, ErrIncompatible
	}
	return p, nil
}
func readPresentationDescriptor(p *fileProjection, descriptor string) error {
	var fields map[string]any
	if contract.Decode([]byte(descriptor), &fields) != nil || len(fields) != 6 {
		return ErrIncompatible
	}
	for _, name := range []string{"baseline", "target", "stagingId", "backupId", "location", "nextLocation"} {
		if _, ok := fields[name]; !ok {
			return ErrIncompatible
		}
	}
	var ok bool
	if p.location, ok = fields["location"].(string); !ok {
		return ErrIncompatible
	}
	if p.nextLocation, ok = fields["nextLocation"].(string); !ok {
		return ErrIncompatible
	}
	var err error
	if p.baseline, err = projectionControl(fields["baseline"]); err != nil {
		return err
	}
	if p.target, err = projectionControl(fields["target"]); err != nil {
		return err
	}
	for key, to := range map[string]*string{"stagingId": &p.stagingID, "backupId": &p.backupID} {
		if fields[key] == nil {
			continue
		}
		var ok bool
		if *to, ok = fields[key].(string); !ok {
			return ErrIncompatible
		}
	}
	if err := p.validatePresentation(); err != nil {
		return err
	}
	repeated, err := p.descriptor()
	if err != nil || !bytes.Equal(repeated, []byte(descriptor)) {
		return ErrIncompatible
	}
	return nil
}

func requireProjectionBudget(ctx context.Context, db sqlQueryer) error {
	rows, err := queryRows(ctx, db, projectionBudgetSQL)
	if err != nil || len(rows) != 1 {
		return errors.Join(ErrIncompatible, err)
	}
	for key, maximum := range map[string]int64{"count": 65536, "bytes": 64 * 1024 * 1024, "maximum": 4096, "pending_bytes": 40 * 1024 * 1024, "pending": 128} {
		actual, ok := sqlInteger(rows[0].(map[string]any)[key])
		if !ok || actual < 0 || actual > maximum {
			return ErrIncompatible
		}
	}
	return nil
}
func validateFileProjections(db sqlQueryer) error {
	ctx := context.Background()
	if err := requireProjectionBudget(ctx, db); err != nil {
		return err
	}
	rows, err := queryRows(ctx, db, "SELECT "+projectionColumns+" FROM plugin_file_projections")
	if err != nil {
		return err
	}
	for _, row := range rows {
		if _, err := projectionFromRow(row.(map[string]any)); err != nil {
			return err
		}
	}
	return nil
}

type projectionKey struct {
	module, fileID string
}

type projectionBatch map[projectionKey]*fileProjection

func (s *Session) projection(ctx context.Context, fileID string) (*fileProjection, error) {
	key := projectionKey{s.owner, fileID}
	batch := projectionBatch{key: nil}
	if err := s.root.readProjections(ctx, batch); err != nil {
		return nil, err
	}
	return s.checkedProjection(batch[key])
}

func (s *Session) checkedProjection(record *fileProjection) (*fileProjection, error) {
	if record != nil && record.installation != s.installation {
		return nil, ErrIncompatible
	}
	return record, nil
}

func (r *Root) readProjections(ctx context.Context, batch projectionBatch) error {
	if len(batch) == 0 {
		return nil
	}
	db := r.db["runtime"]
	if err := requireOpenStore(db); err != nil {
		return err
	}
	tx, err := db.BeginTx(ctx, &sql.TxOptions{ReadOnly: true})
	if err != nil {
		return err
	}
	defer tx.Rollback()
	totals, err := r.takeProjectionTotals(ctx, tx)
	if err != nil {
		return err
	}
	for key := range batch {
		rows, err := queryRows(ctx, tx, "SELECT "+projectionColumns+" FROM plugin_file_projections WHERE module_key=? AND file_id=?", key.module, key.fileID)
		if err != nil {
			return err
		}
		if len(rows) > 1 {
			return ErrIncompatible
		}
		batch[key] = nil
		if len(rows) == 1 {
			record, err := projectionFromRow(rows[0].(map[string]any))
			if err != nil || record.module != key.module || record.fileID != key.fileID {
				return ErrIncompatible
			}
			batch[key] = record
		}
	}
	if err := requireOpenStore(tx); err != nil {
		return err
	}
	if err = tx.Commit(); err != nil {
		return err
	}
	r.projectionQuota.CompareAndSwap(nil, totals)
	return nil
}

type projectionChange struct {
	session       *Session
	before, after *fileProjection
}

func (s *Session) saveProjection(ctx context.Context, previous, next *fileProjection) error {
	return s.root.saveProjections(ctx, []projectionChange{{s, previous, next}})
}

func (r *Root) saveProjections(ctx context.Context, changes []projectionChange) error {
	if len(changes) == 0 {
		return nil
	}
	db := r.db["runtime"]
	if err := requireOpenStore(db); err != nil {
		return err
	}
	wait := syncv1.Measure(ctx, "runtime.begin")
	tx, err := db.BeginTx(ctx, nil)
	wait()
	if err != nil {
		return err
	}
	defer tx.Rollback()
	totals, err := r.takeProjectionTotals(ctx, tx)
	if err != nil {
		return err
	}

	span, _ := ctx.Value(syncSpanKey{}).(*syncWriteSpan)
	grouped := span != nil && span.root == r && span.queued
	for _, change := range changes {
		s := change.session
		if s.root != r || s.selection != nil || s.recordParent != nil {
			grouped = false
		}
	}
	if grouped {
		if err := r.checkPinnedStore(ctx, "core"); err != nil {
			return err
		}
	}
	for _, change := range changes {
		if err = change.session.writeProjection(ctx, tx, totals, change.before, change.after, grouped); err != nil {
			return err
		}
	}
	if err := requireOpenStore(tx); err != nil {
		return err
	}
	if grouped {
		if err := r.checkPinnedStore(ctx, "core"); err != nil {
			return err
		}
		for _, change := range changes {
			if err := change.session.checkAdmission(); err != nil {
				return err
			}
		}
	}
	if err = syncv1.Timed(ctx, "runtime.commit", tx.Commit); err == nil {
		r.projectionQuota.CompareAndSwap(nil, totals)
	}
	return err
}

func (s *Session) projectionAdmission(grouped bool) error {
	if !grouped {
		return s.allowed(true)
	}
	if !s.write {
		return ErrForbidden
	}
	return s.checkAdmission()
}

func (s *Session) writeProjection(ctx context.Context, tx *sql.Tx, totals *projectionTotals, previous, next *fileProjection, grouped bool) error {

	if err := next.validate(); err != nil {
		return err
	}
	revision := int64(1)
	if previous != nil {
		revision = previous.revision + 1
		if previous.installation != next.installation || previous.module != next.module || previous.fileID != next.fileID {
			return ErrConflict
		}
	}
	if next.revision != revision || next.installation != s.installation || next.module != s.owner {
		return ErrConflict
	}
	if err := s.projectionAdmission(grouped); err != nil {
		return err
	}
	descriptor, err := next.descriptor()
	if err != nil {
		return err
	}
	var result sql.Result
	var before []byte
	if previous == nil {
		result, err = tx.ExecContext(ctx, "INSERT INTO plugin_file_projections(installation_id,module_key,file_id,revision,phase,descriptor,descriptor_hash,byte_count) VALUES(?,?,?,?,?,?,?,?)", next.installation, next.module, next.fileID, next.revision, next.phase, string(descriptor), next.encoded.hash, len(descriptor))
	} else {
		before, err = previous.descriptor()
		if err != nil {
			return err
		}
		result, err = tx.ExecContext(ctx, "UPDATE plugin_file_projections SET revision=?,phase=?,descriptor=?,descriptor_hash=?,byte_count=? WHERE installation_id=? AND module_key=? AND file_id=? AND revision=? AND descriptor_hash=? AND phase=? AND descriptor=? AND byte_count=?", next.revision, next.phase, string(descriptor), next.encoded.hash, len(descriptor), previous.installation, previous.module, previous.fileID, previous.revision, previous.encoded.hash, previous.phase, string(before), len(before))
	}
	if err != nil {
		return err
	}
	changed, err := result.RowsAffected()
	if err != nil || changed != 1 {
		return ErrConflict
	}
	if previous != nil {
		if err := totals.adjust(previous, int64(len(before)), -1); err != nil {
			return err
		}
	}
	if err := totals.adjust(next, int64(len(descriptor)), 1); err != nil {
		return err
	}
	if err := s.projectionAdmission(grouped); err != nil {
		return err
	}
	totals.stamp.revision++
	if s.root.projectionRevision.Load() != totals.stamp.revision {
		return ErrIncompatible
	}
	return nil
}
