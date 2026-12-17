package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"encoding/json/jsontext"
	jsonv2 "encoding/json/v2"
	"errors"
	"maps"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

var syncAccountID = regexp.MustCompile("^[A-Za-z0-9@+._:-]{1,256}$")

type SyncBinding struct {
	Role          string `json:"role"`
	AccountID     string `json:"accountId"`
	Epoch         string `json:"epoch"`
	Address       string `json:"address,omitempty"`
	RemoteAddress string `json:"remoteAddress,omitempty"`
	ServerKey     string `json:"serverKey"`
	Issuer        string `json:"issuer,omitempty"`
	Paused        bool   `json:"paused,omitempty"`
	DeviceID      string `json:"deviceId,omitempty"`
}

func (r *Root) ReadSyncBinding(ctx context.Context) (*SyncBinding, error) {
	if r.recoveryOffline || r.syncSwitch.Load() != nil {
		return nil, nil
	}
	return r.readSyncBinding(ctx)
}

func (r *Root) readSyncBinding(ctx context.Context) (*SyncBinding, error) {
	var source string
	err := r.db["core"].QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key='sync-v1-binding'", "device:"+r.localDeviceID).Scan(&source)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	binding := new(SyncBinding)
	if err = contract.Decode([]byte(source), binding); err != nil || !validSyncBinding(*binding) {
		return nil, ErrIncompatible
	}
	return binding, nil
}

func validSyncBinding(binding SyncBinding) bool {
	return syncAccountID.MatchString(binding.AccountID) && contract.IsID(binding.Epoch) && bareHashPattern.MatchString(binding.ServerKey) &&
		(binding.Role == "hub" && !binding.Paused && binding.Address == "" && binding.RemoteAddress == "" && (binding.Issuer == "" || syncAccountID.MatchString(binding.Issuer)) ||
			binding.Role == "client" && binding.Issuer == "" && contract.ValidServiceOrigin(binding.Address) &&
				(binding.RemoteAddress == "" || contract.ValidServiceOrigin(binding.RemoteAddress)))
}

func (r *Root) ConfigureSyncBinding(ctx context.Context, binding SyncBinding) error {
	if r.recoveryOffline || contract.IsReadOnly(ctx) || !validSyncBinding(binding) {
		return ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.syncSwitch.Load() != nil {
		return ErrSyncSwitchPending
	}
	if err := r.guardState(ctx, r.db["state"]); err != nil {
		return err
	}
	if peer, err := readPeerBinding(ctx, r.db["state"], r.spaceID); err != nil {
		return err
	} else if peer != nil {
		return ErrConflict
	}
	current, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return err
	}
	if current != nil && (current.AccountID != binding.AccountID || current.Epoch != binding.Epoch || current.ServerKey != binding.ServerKey || current.Issuer != binding.Issuer || current.Role != binding.Role || current.DeviceID != binding.DeviceID) {
		return ErrConflict
	}
	if current == nil {
		tx, err := r.db["state"].BeginTx(ctx, nil)
		if err != nil {
			return err
		}
		defer tx.Rollback()
		if _, err = tx.ExecContext(ctx, "INSERT INTO sync_cursor(space_id,epoch) VALUES(?,?) ON CONFLICT DO NOTHING", r.spaceID, binding.Epoch); err != nil {
			return err
		}
		if binding.Role == "hub" {
			if err := r.seedSyncCheckpoint(ctx, tx, binding.Epoch); err != nil {
				return err
			}
		}
		if err := r.commitSharedState(tx); err != nil {
			return err
		}
	}
	source, err := json.Marshal(binding)
	if err != nil {
		return err
	}
	_, err = r.db["core"].ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,'sync-v1-binding',?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at", "device:"+r.localDeviceID, string(source), time.Now().Unix())
	return err
}

func (r *Root) SyncDomains() map[string]int {
	return map[string]int{"platform": 1, "content": 1}
}

func syncFileDomain(key string) bool {
	return key != "" && key != "platform" && key != "checkpoint" && key != syncv1.WorkspaceOrderRule && key != syncv1.WorkspaceClearRule && key != syncv1.FileResolutionRule
}

func syncAllowed(domains map[string]int, key string) bool {
	return domains[key] == 1 || key != "platform" && domains["content"] == 1
}

func (r *Root) SyncWatermark(ctx context.Context, epoch string) (syncv1.Watermark, error) {
	if err := r.guardSyncEpoch(ctx, epoch); err != nil {
		return syncv1.Watermark{}, err
	}
	mark := syncv1.Watermark{Epoch: epoch}
	err := r.db["state"].QueryRowContext(ctx, "SELECT visible_seq,floor_seq FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&mark.LatestSeq, &mark.FloorSeq)
	return mark, err
}

func readSyncEntity(ctx context.Context, db stateReader, key syncv1.EntityKey) (*syncv1.Entity, error) {
	entity := &syncv1.Entity{EntityKey: key}
	var tombstone, fields, opaque, blobs, conflicts []byte
	err := db.QueryRowContext(ctx, "SELECT revision,deleted,tombstone_stamp,fields,opaque,blobs,conflicts FROM sync_entity_clock WHERE domain=? AND type=? AND entity_id=?", key.Domain, key.Type, key.ID).Scan(&entity.Revision, &entity.Deleted, &tombstone, &fields, &opaque, &blobs, &conflicts)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if err = errors.Join(json.Unmarshal(fields, &entity.Fields), json.Unmarshal(opaque, &entity.Opaque), json.Unmarshal(blobs, &entity.Blobs), json.Unmarshal(conflicts, &entity.Conflicts)); err != nil {
		return nil, errors.Join(ErrIncompatible, err)
	}
	if len(tombstone) != 0 {
		var clock syncv1.Stamp
		if err = json.Unmarshal(tombstone, &clock); err != nil {
			return nil, errors.Join(ErrIncompatible, err)
		}
		entity.Tombstone = &clock
	}
	return entity, nil
}

const writeSyncClockSQL = "INSERT INTO sync_entity_clock(domain,type,entity_id,revision,deleted,tombstone_stamp,fields,opaque,blobs,conflicts) VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(domain,type,entity_id) DO UPDATE SET revision=excluded.revision,deleted=excluded.deleted,tombstone_stamp=excluded.tombstone_stamp,fields=excluded.fields,opaque=excluded.opaque,blobs=excluded.blobs,conflicts=excluded.conflicts"

var syncEncoding = jsonv2.WithMarshalers(jsonv2.JoinMarshalers(
	jsonv2.MarshalToFunc(writeSyncFields[syncv1.Field]),
	jsonv2.MarshalToFunc(writeSyncFields[syncv1.FieldChange]),
))

func marshalSyncValue(value any) ([]byte, error) {
	return jsonv2.Marshal(value, json.DefaultOptionsV1(), syncEncoding)
}

func appendFieldClock(dst []byte, clock syncv1.TimeStamp, writer *string) ([]byte, error) {
	if clock.Millis < 0 {
		return nil, ErrIncompatible
	}
	dst = append(dst, '[', '"')
	dst = strconv.AppendInt(dst, int64(clock.Millis), 10)
	dst = append(dst, '"', ',')
	dst = strconv.AppendUint(dst, uint64(clock.Logical), 10)
	if writer != nil {
		dst = append(dst, ',')
		before := len(dst)
		quoted, err := jsontext.AppendQuote(dst, *writer)
		if err != nil {
			encoded, err := json.Marshal(*writer)
			if err != nil {
				return nil, err
			}
			quoted = append(dst[:before], encoded...)
		}
		dst = quoted
	}
	return append(dst, ']'), nil
}

func writeSyncFields[T syncv1.Field | syncv1.FieldChange](enc *jsontext.Encoder, fields map[string]T) error {
	if fields == nil {
		return enc.WriteToken(jsontext.Null)
	}
	if err := enc.WriteToken(jsontext.BeginObject); err != nil {
		return err
	}
	scratch := enc.AvailableBuffer()
	for _, name := range slices.Sorted(maps.Keys(fields)) {
		if err := enc.WriteToken(jsontext.String(name)); err != nil {
			return err
		}
		var raw json.RawMessage
		var clock syncv1.TimeStamp
		var writer *string
		var base *syncv1.Stamp
		switch field := any(fields[name]).(type) {
		case syncv1.Field:
			raw, clock, writer = field.Value, field.Clock.TimeStamp, &field.Clock.Writer
		case syncv1.FieldChange:
			raw, clock, base = field.Value, field.Clock, field.Base
		}
		body := append(scratch[:0], `{"value":`...)
		if raw == nil {
			body = append(body, "null"...)
		} else if !json.Valid(raw) {
			return ErrIncompatible
		} else {
			body = append(body, raw...)
		}
		if writer == nil {
			body = append(body, `,"base":`...)
			if base == nil {
				body = append(body, "null"...)
			} else {
				var err error
				body, err = appendFieldClock(body, base.TimeStamp, &base.Writer)
				if err != nil {
					return err
				}
			}
		}
		body, err := appendFieldClock(append(body, `,"clock":`...), clock, writer)
		if err != nil {
			return err
		}
		scratch = append(body, '}')
		if err := enc.WriteValue(scratch); err != nil {
			return err
		}
	}
	return enc.WriteToken(jsontext.EndObject)
}

func writeSyncEntity(ctx context.Context, tx stateWriter, entity syncv1.Entity) error {
	var tombstone []byte
	var err error
	if entity.Tombstone != nil {
		tombstone, err = json.Marshal(entity.Tombstone)
		if err != nil {
			return err
		}
	}
	fields, err := marshalSyncValue(entity.Fields)
	if err != nil {
		return err
	}
	if entity.Opaque == nil {
		entity.Opaque = map[string]syncv1.Field{}
	}
	if entity.Blobs == nil {
		entity.Blobs = []syncv1.BlobRef{}
	}
	opaque, err := syncv1.Encode(entity.Opaque)
	if err != nil {
		return err
	}
	blobs, err := json.Marshal(entity.Blobs)
	if err != nil {
		return err
	}
	conflicts, err := json.Marshal(entity.Conflicts)
	if err != nil {
		return err
	}
	_, err = tx.ExecContext(ctx, writeSyncClockSQL, entity.Domain, entity.Type, entity.ID, entity.Revision, entity.Deleted, tombstone, fields, opaque, blobs, conflicts)
	return err
}

func (r *Root) nextSyncClock(ctx context.Context, tx *sql.Tx, epoch string) (syncv1.TimeStamp, error) {
	var clock syncv1.TimeStamp
	if err := tx.QueryRowContext(ctx, "SELECT hlc_ms,hlc_logical FROM sync_cursor WHERE space_id=? AND epoch=?", r.spaceID, epoch).Scan(&clock.Millis, &clock.Logical); err != nil {
		return clock, err
	}
	now := syncv1.Sequence(time.Now().UnixMilli())
	if now > clock.Millis {
		clock = syncv1.TimeStamp{Millis: now}
	} else if clock.Logical < 65535 {
		clock.Logical++
	} else {
		return clock, ErrConflict
	}
	_, err := tx.ExecContext(ctx, "UPDATE sync_cursor SET hlc_ms=?,hlc_logical=? WHERE space_id=? AND epoch=?", clock.Millis, clock.Logical, r.spaceID, epoch)
	return clock, err
}

func (r *Root) observeSyncStamps(ctx context.Context, tx *sql.Tx, epoch string, units []syncv1.CommittedUnit) error {
	var newest syncv1.Stamp
	for _, unit := range units {
		if clear := unit.WorkspaceClear; clear != nil && clear.Stamp.After(newest) {
			newest = clear.Stamp
		}
		for _, change := range unit.Changes {
			if change.Tombstone != nil && change.Tombstone.After(newest) {
				newest = *change.Tombstone
			}
			for _, fields := range []map[string]syncv1.Field{change.Fields, change.Opaque} {
				for _, field := range fields {
					if field.Clock.After(newest) {
						newest = field.Clock
					}
				}
			}
		}
	}
	if newest.Millis == 0 {
		return nil
	}
	_, err := tx.ExecContext(ctx, "UPDATE sync_cursor SET hlc_ms=?,hlc_logical=? WHERE space_id=? AND epoch=? AND (hlc_ms,hlc_logical)<(?,?)",
		newest.Millis, newest.Logical, r.spaceID, epoch, newest.Millis, newest.Logical)
	return err
}

func (r *Root) appendLocalJournal(ctx context.Context, tx *sql.Tx, command journalCommand, _ commandReceipt, inputs []journalRow) (*string, error) {
	if len(inputs) == 0 {
		return &command.request, nil
	}
	plan := r.syncSwitch.Load()
	if plan != nil && (r.recoveryOffline || plan.Target != "s3" || plan.Review.Mode != "hub") {
		return nil, ErrSyncSwitchPending
	}
	readBinding := r.ReadSyncBinding
	if plan != nil {
		readBinding = r.readSyncBinding
	}
	binding, err := readBinding(ctx)
	if err != nil {
		return nil, err
	}
	if plan != nil {
		if binding == nil || binding.Role != "hub" || binding.Epoch != plan.Review.Epoch {
			return nil, ErrSyncSwitchPending
		}
		decision, err := readSyncDecision(ctx, tx, binding.Epoch)
		if err != nil {
			return nil, err
		}
		if decision.Stage != "active" || decision.Role != binding.Role {
			return nil, ErrSyncSwitchPending
		}
		if current, err := readPeerBinding(ctx, tx, r.spaceID); err != nil {
			return nil, err
		} else if current != nil {
			return nil, ErrSyncSwitchPending
		}
	}
	var peer *peerBinding
	var epoch string
	if binding == nil {
		peer, err = readPeerBinding(ctx, tx, r.spaceID)
		if err != nil {
			return nil, err
		}
		if peer == nil {
			if contract := r.projection.Load(); contract != nil && contract.Local != nil {
				return &command.request, contract.Local(ctx, &ProjectionOperation{Owner: command.module, root: r, tx: tx})
			}
			return &command.request, nil
		}
		epoch = peer.Trust.ModeEpoch
	} else {
		epoch = binding.Epoch
	}
	clock, err := r.nextSyncClock(ctx, tx, epoch)
	if err != nil {
		return nil, err
	}
	rule := command.module
	if command.syncRule != "" {
		rule = command.syncRule
	}
	unit, committed, err := r.buildSyncUnit(ctx, tx, rule, clock, inputs)
	if err != nil {
		return nil, err
	}
	if len(committed.Changes) == 0 {
		return &command.request, nil
	}
	if plan != nil {
		return &command.request, r.projectionKeys(ctx, tx, unit, entityDependencies(unit))
	}
	if peer != nil {
		return &command.request, r.queuePeerUnit(ctx, tx, peer, command.request, unit)
	}
	err = r.persistLocalSyncUnit(ctx, tx, *binding, command.request, unit, committed)
	return &command.request, err
}

func (r *Root) persistLocalSyncUnit(ctx context.Context, tx *sql.Tx, binding SyncBinding, request string, unit syncv1.Unit, committed syncv1.CommittedUnit) error {
	if err := r.checkSyncWrite(ctx, tx, binding.Epoch); err != nil {
		return err
	}
	if err := r.prepareTransaction(ctx, tx, binding.Epoch, r.localDeviceID, request, &unit); err != nil {
		return err
	}
	if unit.FileResolution == nil {
		var ready transactionRecord
		state, err := r.receiveForProjection(ctx, tx, binding.Epoch, r.localDeviceID, request, unit, &ready)
		if err != nil {
			return err
		}
		if state != "ready" {
			return ErrConflict
		}
		if ready.Unit.Transaction == nil {
			err = r.markTransaction(ctx, tx, unit.Transaction.ID, "applied")
		} else {
			err = finishTransaction(ctx, tx, ready, "applied")
		}
		if err != nil {
			return err
		}
		committed.Original = &unit
	}
	batch := syncv1.Batch{Epoch: binding.Epoch, RequestID: request, Units: []syncv1.Unit{unit}}
	if err := batch.Validate(); err != nil {
		return err
	}
	if binding.Role == "hub" {
		units := []syncv1.CommittedUnit{committed}
		_, err := r.appendSyncLog(ctx, tx, binding.Epoch, r.localDeviceID, request, units, !hasSyncFileChanges(units))
		return err
	}
	body, err := json.Marshal(batch)
	if err != nil {
		return err
	}
	if len(body) > syncv1.MaxBatchBytes {
		return ErrBodyTooLarge
	}
	_, err = tx.ExecContext(ctx, "INSERT INTO sync_outbox(request_id,epoch,body,body_sha256,status) VALUES(?,?,?,?,'queued')", request, binding.Epoch, body, digest(body))
	return err
}

func (r *Root) buildSyncUnit(ctx context.Context, tx *sql.Tx, rule string, clock syncv1.TimeStamp, inputs []journalRow) (syncv1.Unit, syncv1.CommittedUnit, error) {
	return r.buildWriterSyncUnit(ctx, tx, rule, r.localDeviceID, clock, inputs)
}

func (r *Root) buildWriterSyncUnit(ctx context.Context, tx *sql.Tx, rule, writer string, clock syncv1.TimeStamp, inputs []journalRow) (syncv1.Unit, syncv1.CommittedUnit, error) {
	unit := syncv1.Unit{Kind: "transaction", Rule: rule}
	seen := map[[2]string]bool{}
	committed := syncv1.CommittedUnit{Kind: unit.Kind, Rule: unit.Rule}
	for _, input := range inputs {
		key := [2]string{input.wire, input.id}
		if seen[key] {
			continue
		}
		seen[key] = true
		domain, kind, _ := strings.Cut(input.wire, ":")
		if input.wire == "platform:schema-identity" {
			continue
		}
		after, err := r.captureJournalRow(ctx, tx, input.wire, input.id)
		if err != nil {
			return syncv1.Unit{}, syncv1.CommittedUnit{}, err
		}
		if after == nil {
			return syncv1.Unit{}, syncv1.CommittedUnit{}, ErrIncompatible
		}
		current, err := readSyncEntity(ctx, tx, syncv1.EntityKey{Domain: domain, Type: kind, ID: input.id})
		if err != nil {
			return syncv1.Unit{}, syncv1.CommittedUnit{}, err
		}
		change := syncv1.Change{Patch: input.patch, EntityKey: syncv1.EntityKey{Domain: domain, Type: kind, ID: input.id}, Op: "upsert", Fields: map[string]syncv1.FieldChange{}}
		entity := syncv1.Entity{EntityKey: change.EntityKey, Fields: map[string]syncv1.Field{}, Opaque: map[string]syncv1.Field{}, Blobs: []syncv1.BlobRef{}}
		if current != nil {
			change.BaseRevision = &current.Revision
			entity = *current
			entity.Fields = maps.Clone(current.Fields)
		}
		if input.check {
			if current == nil || current.Deleted {
				return syncv1.Unit{}, syncv1.CommittedUnit{}, ErrConflict
			}
			unit.Changes = append(unit.Changes, change)
			continue
		}
		payload := r.recordSyncPayload(*after)
		before := map[string]any{}
		if input.before != nil {
			before = input.before.Payload()
		}
		if after.Operation() == "delete" && (input.wire == "platform:workspace" || input.wire == "platform:workspace-panel") {
			payload = nil
		}
		for name, value := range payload {
			if name == recordSchemaField && current != nil {
				if prior, found := current.Fields[name]; found {
					var known string
					if json.Unmarshal(prior.Value, &known) == nil && known == value {
						continue
					}
				}
			}
			homePath := input.wire == "platform:managed-file" && name == "path" && value == mobileHomePath && payload["moduleKey"] == "platform"
			if current != nil && equalDataValue(before[name], value) && !homePath && !(rule == syncv1.WorkspaceOrderRule && name == "sortOrder") {
				continue
			}
			encoded, err := contract.CanonicalJSON(value)
			if err != nil {
				return syncv1.Unit{}, syncv1.CommittedUnit{}, err
			}
			var base *syncv1.Stamp
			if field, found := entity.Fields[name]; found {
				base = &field.Clock
			}
			change.Fields[name] = syncv1.FieldChange{Value: encoded, Base: base, Clock: clock}
			entity.Fields[name] = syncv1.Field{Value: encoded, Clock: syncv1.Stamp{TimeStamp: clock, Writer: writer}}
		}
		if after.Operation() == "delete" {
			change.Op, change.Fields, change.Clock = "delete", map[string]syncv1.FieldChange{}, &clock
			tombstone := syncv1.Stamp{TimeStamp: clock, Writer: writer}
			entity.Deleted, entity.Tombstone = true, &tombstone
		} else if current != nil && current.Deleted {
			change.Op = "restore"
			entity.Deleted, entity.Tombstone = false, nil
		}
		if input.wire == "platform:managed-file" && payload["fileExtension"] == "md" && change.Op != "delete" {
			owner, _ := payload["moduleKey"].(string)
			record, err := r.managedFileRecord(ctx, tx, owner, "f.file_id=? AND v.revision=f.revision", input.id)
			if err != nil {
				return syncv1.Unit{}, syncv1.CommittedUnit{}, err
			}
			ref := syncv1.TextRef{SHA256: record.control.ContentHash, Bytes: syncv1.Sequence(record.control.Size)}
			if record.previous != nil {
				prior, err := r.managedFileRecord(ctx, tx, owner, "v.version_id=?", *record.previous)
				if err != nil {
					return syncv1.Unit{}, syncv1.CommittedUnit{}, err
				}
				ref.BaseSHA256 = &prior.control.ContentHash
			}
			encoded, err := json.Marshal(ref)
			if err != nil {
				return syncv1.Unit{}, syncv1.CommittedUnit{}, err
			}
			var base *syncv1.Stamp
			if body, found := entity.Fields["body"]; found {
				base = &body.Clock
			}
			change.Fields["body"] = syncv1.FieldChange{Value: encoded, Base: base, Clock: clock}
			entity.Fields["body"] = syncv1.Field{Value: encoded, Clock: syncv1.Stamp{TimeStamp: clock, Writer: writer}}
			blob := syncv1.BlobRef{SHA256: ref.SHA256, Bytes: ref.Bytes}
			change.Blobs, entity.Blobs = []syncv1.BlobRef{blob}, []syncv1.BlobRef{blob}
		}
		if change.Op == "upsert" && len(change.Fields) == 0 {
			continue
		}
		if kind == attachmentCollection && domain != "platform" {
			ref, err := attachmentBlob(entity.Fields["valuesJson"].Value, input.id)
			if err != nil {
				return syncv1.Unit{}, syncv1.CommittedUnit{}, err
			}
			change.Blobs = []syncv1.BlobRef{ref}
			entity.Blobs = change.Blobs
		}
		if input.wire == "platform:file-object" {
			hash, _ := payload["contentHash"].(string)
			size, ok := wireInteger(payload["size"])
			blob := syncv1.BlobRef{SHA256: hash, Bytes: syncv1.Sequence(size)}
			if !ok || !blob.Valid() {
				return syncv1.Unit{}, syncv1.CommittedUnit{}, ErrIncompatible
			}
			change.Blobs, entity.Blobs = []syncv1.BlobRef{blob}, []syncv1.BlobRef{blob}
		}
		entity.Revision++
		if err := writeSyncEntity(ctx, tx, entity); err != nil {
			return syncv1.Unit{}, syncv1.CommittedUnit{}, err
		}
		unit.Changes = append(unit.Changes, change)
		committed.Changes = append(committed.Changes, syncv1.CommittedChange{Entity: entity, Op: change.Op})
	}
	return unit, committed, nil
}

func (r *Root) appendSyncLog(ctx context.Context, tx *sql.Tx, epoch, writer, request string, units []syncv1.CommittedUnit, published bool) (syncv1.Sequence, error) {
	var seq syncv1.Sequence
	err := tx.QueryRowContext(ctx, "UPDATE sync_cursor SET latest_seq=latest_seq+1 WHERE space_id=? AND epoch=? RETURNING latest_seq", r.spaceID, epoch).Scan(&seq)
	if err != nil {
		return 0, err
	}
	body, err := marshalSyncValue(syncv1.Entry{Seq: seq, WriterID: writer, RequestID: request, Units: units})
	if err != nil {
		return 0, err
	}
	if len(body) > syncv1.MaxPullBytes {
		return 0, ErrBodyTooLarge
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO hub_sync_log(server_seq,writer_id,request_id,body,published,created_at) VALUES(?,?,?,?,?,?)", seq, writer, request, body, published, time.Now().Unix()); err != nil {
		return 0, err
	}
	if published {
		err = r.advanceSyncVisible(ctx, tx, epoch)
	} else if span, _ := ctx.Value(syncSpanKey{}).(*syncWriteSpan); span != nil {
		if span.bodies == nil {
			span.bodies = make(map[syncv1.Sequence][]byte)
		}
		span.bodies[seq] = body
	}
	return seq, err
}

func (r *Root) advanceSyncVisible(ctx context.Context, tx *sql.Tx, epoch string) error {
	_, err := tx.ExecContext(ctx, "UPDATE sync_cursor SET visible_seq=coalesce((SELECT min(server_seq)-1 FROM hub_sync_log WHERE published=0),latest_seq),last_confirmed_at=CASE WHEN visible_seq<coalesce((SELECT min(server_seq)-1 FROM hub_sync_log WHERE published=0),latest_seq) THEN ? ELSE last_confirmed_at END WHERE space_id=? AND epoch=?", time.Now().UnixMilli(), r.spaceID, epoch)
	return err
}
