package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type fileRecord struct {
	control  fileControl
	previous *string
	created  int64
	archived bool
}
type protectedFileInput struct {
	control fileControl
	body    []byte
}

func (s *Session) fileRecord(ctx context.Context, db stateReader, predicate string, arguments ...any) (*fileRecord, error) {
	record, err := s.root.managedFileRecord(ctx, db, s.owner, predicate, arguments...)
	if errors.Is(err, ErrNotFound) && predicate == "v.request_id=?" && len(arguments) == 1 {
		if request, ok := arguments[0].(string); ok {
			record, err = s.root.journalFileRecord(ctx, db, s.owner, request)
		}
	}
	if err != nil {
		return nil, err
	}
	if s.recordParent != nil && !strings.HasPrefix(record.control.RelativePath, s.recordParent.flexibleRecordPrefix()) {
		return nil, ErrForbidden
	}
	if strings.HasPrefix(predicate, "f.") {
		if err := s.root.requireSyncFileVisible(ctx, db, record.control.FileID); err != nil {
			if errors.Is(err, ErrUnknown) && record.previous != nil {
				return s.root.managedFileRecord(ctx, db, s.owner, "v.version_id=?", *record.previous)
			}
			return nil, err
		}
	}
	return record, nil
}

const managedFileColumns = "f.file_id,f.module_key,f.file_extension,f.logical_path,v.version_id,v.object_id,v.previous_version_id," +
	"v.request_id,v.request_digest,v.expected_state,v.content_deleted,v.revision,v.created_at,v.updated_at,v.deleted_at," +
	"o.content_hash,o.size,o.mime,o.relative_path,o.deleted_at"

const managedFileLookupSQL = "SELECT " + managedFileColumns +
	" FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id JOIN file_objects o ON o.object_id=v.object_id " +
	"WHERE f.module_key=? AND "

func (r *Root) managedFileRecord(ctx context.Context, db interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, module, predicate string, arguments ...any) (*fileRecord, error) {
	if tx, ok := db.(*sql.Tx); ok && predicate == "f.file_id=? AND v.revision=f.revision" && len(arguments) == 1 {
		if records := recordsIn(ctx, tx); records != nil {
			id, _ := arguments[0].(string)
			if record := records.heads[id]; record != nil && record.control.ModuleKey == module {
				head := *record
				return &head, nil
			}
		}
	}
	args := append([]any{module}, arguments...)
	row := db.QueryRowContext(ctx, managedFileLookupSQL+predicate, args...)
	record, err := scanManagedFileRecord(row, nil)
	if errors.Is(err, sql.ErrNoRows) {
		if predicate == "f.file_id=? AND v.revision=f.revision" {
			var count int
			if err := db.QueryRowContext(ctx,
				"SELECT count(*) FROM managed_files WHERE module_key=? AND file_id=?", module, arguments[0]).Scan(&count); err != nil {
				return nil, err
			}
			if count != 0 {
				return nil, ErrIncompatible
			}
		}
		return nil, ErrNotFound
	}
	return record, err
}

func scanManagedFileRecord(row interface{ Scan(...any) error }, fileCreated *int64) (*fileRecord, error) {
	var result fileRecord
	c := &result.control
	var revision, deleted, updated int64
	var requestDigest, objectPath string
	var versionDeleted, objectDeleted sql.NullInt64
	fields := []any{&c.FileID, &c.ModuleKey, &c.Extension, &c.RelativePath, &c.VersionID, &c.ObjectID, &result.previous,
		&c.RequestID, &requestDigest, &c.ExpectedState, &deleted, &revision, &result.created, &updated, &versionDeleted,
		&c.ContentHash, &c.Size, &c.MIME, &objectPath, &objectDeleted}
	if fileCreated != nil {
		fields = append(fields, fileCreated)
	}
	if err := row.Scan(fields...); err != nil {
		return nil, err
	}
	c.ExpectedRevision, c.ContentDeleted = revision-1, deleted == 1
	if c.validate() != nil || (deleted != 0 && deleted != 1) || updated != result.created ||
		versionDeleted.Valid || objectDeleted.Valid || objectPath != objectRelativePath(c.ModuleKey, c.ObjectID) {
		return nil, ErrIncompatible
	}
	digest, err := c.digest()
	if err != nil || digest != requestDigest {
		return nil, ErrIncompatible
	}
	return &result, nil
}

func (s *Session) protectedInput(ctx context.Context, requestID string) (*protectedFileInput, error) {
	if err := requireOpenStore(s.root.db["runtime"]); err != nil {
		return nil, err
	}
	return s.protectedInputFrom(ctx, s.root.db["runtime"], requestID)
}

func (s *Session) protectedInputFrom(ctx context.Context, db sqlQueryer, requestID string) (*protectedFileInput, error) {
	if err := validateFileInputBudget(db); err != nil {
		return nil, err
	}
	rows, err := queryRows(ctx, db,
		"SELECT request_id,installation_id,module_key,file_id,version_id,object_id,expected_revision,content_hash,"+
			"byte_count,file_extension,logical_path,mime,content_deleted,expected_state,created_at,"+
			"CASE WHEN length(body)<=41943040 AND length(body)=byte_count THEN body END AS body "+
			"FROM plugin_file_write_intents WHERE request_id=? AND installation_id=? AND module_key=?",
		requestID, s.installation, s.owner)
	if err != nil {
		return nil, err
	}
	if len(rows) == 0 {
		return nil, ErrNotFound
	}
	if len(rows) != 1 {
		return nil, ErrIncompatible
	}
	row := rows[0].(map[string]any)
	control, err := controlFromInput(row)
	body, ok := row["body"].([]byte)
	created, createdOK := sqlInteger(row["created_at"])
	if err != nil || !ok || !createdOK || created < 0 || int64(len(body)) != control.Size || digest(body) != control.ContentHash {
		return nil, ErrIncompatible
	}
	return &protectedFileInput{control: control, body: body}, nil
}

func (s *Session) protectFileInput(ctx context.Context, control fileControl, body []byte, reuseObject bool) error {
	r := s.root
	if err := requireOpenStore(r.db["runtime"]); err != nil {
		return err
	}
	tx, err := r.db["runtime"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := s.protectFileInputTx(ctx, tx, control, body, reuseObject, time.Now().Unix()); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	return nil
}
func (s *Session) protectFileInputTx(ctx context.Context, tx *sql.Tx, control fileControl, body []byte, reuseObject bool, created int64) error {
	if err := s.requireFileRequestOpen(ctx, control.RequestID); err != nil {
		return err
	}
	if err := s.requireFileInputRoom(ctx, tx, control, int64(len(body))); err != nil {
		return err
	}
	if err := s.requireFileStorageRoom(ctx, tx, control, reuseObject); err != nil {
		return err
	}
	if s.allowed(true) != nil {
		return ErrForbidden
	}
	_, err := tx.ExecContext(ctx, "INSERT INTO plugin_file_write_intents "+
		"(request_id,installation_id,module_key,file_id,version_id,object_id,expected_revision,content_hash,byte_count,file_extension,logical_path,mime,content_deleted,expected_state,body,created_at) "+
		"VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
		control.RequestID, s.installation, s.owner, control.FileID, control.VersionID, control.ObjectID,
		control.ExpectedRevision, control.ContentHash, control.Size, control.Extension, control.RelativePath, control.MIME,
		control.ContentDeleted, control.ExpectedState, body, created)
	return err
}

type fileStorageClaim struct {
	control fileControl
	reuse   bool
}

func (s *Session) requireFileStorageRoom(ctx context.Context, runtime sqlQueryer, candidate fileControl, reuseObject bool) error {
	return s.requireFileStorageClaims(ctx, runtime, []fileStorageClaim{{candidate, reuseObject}})
}

func (s *Session) requireFileStorageClaims(ctx context.Context, runtime sqlQueryer, claims []fileStorageClaim) error {
	r := s.root
	objects, err := queryRows(ctx, r.db["state"],
		"SELECT o.object_id,o.size FROM file_objects o JOIN (SELECT DISTINCT v.object_id FROM managed_file_versions v "+
			"JOIN managed_files f ON f.file_id=v.file_id WHERE f.module_key=?) owned ON owned.object_id=o.object_id LIMIT 32769", s.owner)
	if err != nil {
		return err
	}
	versions, err := queryRows(ctx, r.db["state"],
		"SELECT v.version_id FROM managed_file_versions v JOIN managed_files f ON f.file_id=v.file_id WHERE f.module_key=? LIMIT 65537", s.owner)
	if err != nil {
		return err
	}
	pending, err := queryRows(ctx, runtime,
		"SELECT version_id,object_id,reserved_bytes AS size FROM ("+fileInputRowsSQL+") WHERE module_key=? LIMIT 4097", s.owner)
	if err != nil {
		return err
	}
	versionIDs, objectSizes := make(map[string]bool), make(map[string]int64)
	for _, value := range versions {
		id, ok := value.(map[string]any)["version_id"].(string)
		if !ok || !contract.IsID(id) {
			return ErrIncompatible
		}
		versionIDs[id] = true
	}
	for _, value := range append(objects, pending...) {
		row := value.(map[string]any)
		if id, ok := row["version_id"].(string); ok {
			if !contract.IsID(id) {
				return ErrIncompatible
			}
			versionIDs[id] = true
		}
		object, ok := row["object_id"].(string)
		size, sizeOK := sqlInteger(row["size"])
		old, exists := objectSizes[object]
		if !ok || !contract.IsID(object) || !sizeOK || size < 0 || exists && old != size {
			return ErrIncompatible
		}
		objectSizes[object] = size
	}
	for _, claim := range claims {
		candidate := claim.control
		if versionIDs[candidate.VersionID] {
			return ErrIncompatible
		}
		oldSize, exists := objectSizes[candidate.ObjectID]
		if exists != claim.reuse || exists && oldSize != candidate.Size {
			return ErrIncompatible
		}
		versionIDs[candidate.VersionID], objectSizes[candidate.ObjectID] = true, candidate.Size
	}
	var total int64
	limit := int64(128 * 1024 * 1024)
	if s.owner == "platform" {
		limit = 640 * 1024 * 1024
	}
	for _, size := range objectSizes {
		total += size
		if total > limit {
			return errors.New("plugin_storage_quota_exceeded")
		}
	}
	if len(versionIDs) > 65536 || len(objectSizes) > 32768 || len(pending) > 4096 {
		return errors.New("plugin_storage_quota_exceeded")
	}
	return nil
}

const stateIdentitySQL = "SELECT (SELECT schema_version FROM pragma_schema_version)," +
	"(SELECT count(*) FROM shared_state_schema_identity),schema_shape_fingerprint,module_descriptions_json," +
	"reeflat_root_file_unchanged(),total_changes() FROM shared_state_schema_identity WHERE singleton_key='shared-state'"

func (r *Root) guardStateSchema(ctx context.Context, tx interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}) (int64, error) {
	var cookie, count, unchanged int64
	var changes int64
	var shape, descriptions string
	err := tx.QueryRowContext(ctx, stateIdentitySQL).
		Scan(&cookie, &count, &shape, &descriptions, &unchanged, &changes)
	if err != nil || cookie != r.stateCookie || count != 1 || unchanged != 1 ||
		shape != r.definition.State.Fingerprint || descriptions != r.definition.State.ModuleDescriptionsJSON {
		return 0, errors.Join(ErrIncompatible, err)
	}
	return changes, nil
}

func (r *Root) guardState(ctx context.Context, tx interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}) error {
	_, err := r.guardStateSchema(ctx, tx)
	return err
}

const stateReadFenceSQL = "SELECT (SELECT schema_version FROM pragma_schema_version),reeflat_root_file_unchanged(),total_changes(),(SELECT query_only FROM pragma_query_only)"

func (r *Root) guardStateRead(ctx context.Context, tx *sql.Tx) (func() error, error) {
	changes, err := r.guardStateSchema(ctx, tx)
	if err != nil {
		return nil, err
	}
	return func() error {
		var cookie, unchanged, current, readOnly int64
		err := tx.QueryRowContext(ctx, stateReadFenceSQL).Scan(&cookie, &unchanged, &current, &readOnly)
		if err != nil || cookie != r.stateCookie || unchanged != 1 || current != changes || readOnly != 1 {
			return errors.Join(ErrIncompatible, err)
		}
		return nil
	}, nil
}

type fileCollectionObservation struct {
	proof journalValidation
	token string
}

func (s *Session) collectionState(ctx context.Context, db stateReader) (string, error) {
	r := s.root
	proof, err := r.journalValidationState(ctx, db)
	if err != nil {
		return "", err
	}
	observation := r.fileCollections[s.owner]
	if observation.proof != proof {
		token, err := r.fileCollectionState(ctx, db, s.owner)
		if err != nil {
			return "", err
		}
		if current, err := r.journalValidationState(ctx, db); err != nil || current != proof {
			return "", errors.Join(ErrIncompatible, err)
		}
		observation = fileCollectionObservation{proof: proof, token: token}
		if r.fileCollections == nil {
			r.fileCollections = make(map[string]fileCollectionObservation)
		}
		r.fileCollections[s.owner] = observation
	}
	s.fileCollectionProof = proof
	return observation.token, nil
}
func (r *Root) fileCollectionState(ctx context.Context, db sqlQueryer, module string) (string, error) {
	rows, err := db.QueryContext(ctx, "SELECT f.file_id,f.revision,v.version_id FROM managed_files f "+
		"JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision WHERE f.module_key=? ORDER BY f.file_id", module)
	if err != nil {
		return "", err
	}
	defer rows.Close()
	values := make([]any, 0)
	for rows.Next() {
		var fileID, fileRevision, versionID any
		if err := rows.Scan(&fileID, &fileRevision, &versionID); err != nil {
			return "", err
		}
		id, idOK := fileID.(string)
		version, versionOK := versionID.(string)
		revision, revisionOK := sqlInteger(fileRevision)
		if !idOK || !versionOK || !revisionOK || !contract.IsID(id) || !contract.IsID(version) || revision < 1 {
			return "", ErrIncompatible
		}
		values = append(values, []any{id, revision, version})
	}
	if err := errors.Join(rows.Err(), rows.Close()); err != nil {
		return "", err
	}
	conflicts, err := r.fileConflictState(ctx, db, module)
	if err != nil {
		return "", err
	}
	if len(conflicts) != 0 {
		values = append(values, conflicts)
	}
	encoded, err := json.Marshal(values)
	if err != nil {
		return "", err
	}
	return fileStateToken(module, digest(encoded))
}

func reservePlatformID(ctx context.Context, tx *sql.Tx, id, entityType string) error {
	var existing string
	err := tx.QueryRowContext(ctx, "SELECT entity_id FROM entity_ownerships WHERE lower(entity_id)=lower(?) LIMIT 1", id).Scan(&existing)
	if err == nil {
		return ErrConflict
	}
	if !errors.Is(err, sql.ErrNoRows) {
		return err
	}
	_, err = tx.ExecContext(ctx, "INSERT INTO entity_ownerships VALUES(?,'platform','platform',?,NULL,NULL)", id, entityType)
	return err
}

func bumpFileQueryRevision(ctx context.Context, tx *sql.Tx) error {
	result, err := tx.ExecContext(ctx, "UPDATE domain_query_states SET revision=revision+1 WHERE domain_key='platform' AND revision<?", maxSafeInteger)
	if err != nil {
		return err
	}
	if count, err := result.RowsAffected(); err != nil || count != 1 {
		return ErrIncompatible
	}
	return nil
}

func (s *Session) writeFileMutation(ctx context.Context, tx *sql.Tx, control fileControl, current *fileRecord, batch *[]journalRow) error {
	return s.writeFileMutationAt(ctx, tx, control, current, batch, time.Now().Unix())
}

func (s *Session) writeFileMutationAt(ctx context.Context, tx *sql.Tx, control fileControl, current *fileRecord, batch *[]journalRow, now int64) error {
	if current != nil && now < current.created {
		now = current.created
	}
	inputs, err := s.journalFileInputs(ctx, tx, control, current)
	if err != nil {
		return err
	}
	if err := s.insertFileMutation(ctx, tx, control, current, now); err != nil {
		return err
	}
	return s.appendFileJournal(ctx, tx, control, now, inputs, batch)
}

func (s *Session) insertFileMutation(ctx context.Context, tx *sql.Tx, control fileControl, current *fileRecord, now int64) error {
	r := s.root
	reuseObject := current != nil && current.control.ObjectID == control.ObjectID
	if reuseObject {
		if current.control.ContentHash != control.ContentHash || current.control.Size != control.Size ||
			!sameText(current.control.MIME, control.MIME) || current.control.ContentDeleted == control.ContentDeleted {
			return ErrIncompatible
		}
	} else {
		if err := reservePlatformID(ctx, tx, control.ObjectID, "file-object"); err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, "INSERT INTO file_objects VALUES(?,?,?,?,?,?,?,NULL)", control.ObjectID,
			control.ContentHash, objectRelativePath(s.owner, control.ObjectID), control.Size, control.MIME, now, now); err != nil {
			return err
		}
	}
	revision := control.ExpectedRevision + 1
	if current == nil {
		if control.ExpectedRevision != 0 || control.ContentDeleted {
			return ErrConflict
		}
		if err := reservePlatformID(ctx, tx, control.FileID, "managed-file"); err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx,
			"INSERT INTO managed_files (file_id,module_key,file_extension,logical_path,revision,created_at,updated_at,deleted_at) VALUES(?,?,?,?,?,?,?,NULL)",
			control.FileID, s.owner, control.Extension, control.RelativePath, revision, now, now); err != nil {
			return err
		}
	} else {
		var deletedAt any
		if control.ContentDeleted {
			deletedAt = now
		}
		result, err := tx.ExecContext(ctx, "UPDATE managed_files SET revision=?,updated_at=?,deleted_at=? WHERE file_id=? AND module_key=? AND revision=? AND file_extension=?",
			revision, now, deletedAt, control.FileID, s.owner, control.ExpectedRevision, control.Extension)
		if err != nil {
			return err
		}
		if count, err := result.RowsAffected(); err != nil || count != 1 {
			return ErrConflict
		}
	}
	if err := reservePlatformID(ctx, tx, control.VersionID, "managed-file-version"); err != nil {
		return err
	}
	var previous *string
	if current != nil {
		previous = &current.control.VersionID
	}
	hash, err := control.digest()
	if err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, "INSERT INTO managed_file_versions "+
		"(version_id,file_id,object_id,previous_version_id,request_id,request_digest,expected_state,content_deleted,revision,created_at,updated_at,deleted_at) "+
		"VALUES(?,?,?,?,?,?,?,?,?,?,?,NULL)", control.VersionID, control.FileID, control.ObjectID, previous,
		control.RequestID, hash, control.ExpectedState, control.ContentDeleted, revision, now, now); err != nil {
		return err
	}
	// The admitted graph is unchanged; validate the appended version and its original head.
	stored, err := r.managedFileRecord(ctx, tx, s.owner, "v.version_id=?", control.VersionID)
	if err != nil {
		return err
	}
	storedHash, err := stored.control.digest()
	if err != nil || storedHash != hash || !sameText(stored.previous, previous) {
		return errors.Join(ErrIncompatible, err)
	}
	return nil
}

func (s *Session) commitFile(ctx context.Context, control fileControl, current *fileRecord) error {
	r := s.root
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return err
	}
	tx, err := r.db["state"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	if control.ExpectedState != nil {
		state, err := s.collectionState(ctx, tx)
		if err != nil {
			return err
		}
		if state != *control.ExpectedState {
			return ErrConflict
		}
	}
	admission, err := r.admitManagedGraph(ctx, tx)
	if err != nil {
		return err
	}
	r.managedGraphCookie = nil
	if err := s.writeFileMutation(ctx, tx, control, current, nil); err != nil {
		return err
	}
	if err := bumpFileQueryRevision(ctx, tx); err != nil {
		return err
	}
	if err := r.guardState(ctx, tx); err != nil {
		return err
	}
	if s.allowed(true) != nil || r.fail != nil && r.fail("before-state-commit") != nil {
		return ErrUnknown
	}
	// Commit errors remain Unknown; the caller must inspect this original request, never resend it.
	if err := r.commitSharedState(tx); err != nil {
		return err
	}
	r.advanceLocalWriteProof(ctx, admission)
	if control.isMobileHome() || current == nil && control.ModuleKey == "notes" && control.Extension == "md" {
		r.publishFileChange(ctx, control)
	} else {
		r.publishState()
	}
	return nil
}
