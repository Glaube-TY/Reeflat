package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"errors"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	f "github.com/Glaube-TY/Reeflat/kernel/foundation"
	v "github.com/Glaube-TY/Reeflat/kernel/syncv1"
	"io"
	"strings"
)

const attachmentCollection = "reeflat-attachments"

type attachmentIntent struct{}
type AttachmentWrite struct {
	RequestID        string     `json:"requestId"`
	ExpectedRevision int64      `json:"expectedRevision"`
	Manifest         f.Manifest `json:"manifest"`
	Name             string     `json:"name"`
	MIME             string     `json:"mime"`
	Predecessor      string     `json:"predecessor,omitempty"`
	Offset           int64      `json:"offset"`
	Content          *string    `json:"contentBase64,omitempty"`
}
type AttachmentRead struct {
	AttachmentID string `json:"attachmentId"`
	VersionID    string `json:"versionId"`
	Offset       int64  `json:"offset"`
}

func (w AttachmentWrite) valid() bool {
	return w.Manifest.Validate() == nil && w.Name != "" && len(w.Name) <= 255 && len(w.MIME) <= 128 && !strings.ContainsAny(w.Name+w.MIME, "\x00\r\n") && w.Predecessor != w.Manifest.VersionID && (w.Predecessor == "" || contract.IsID(w.Predecessor))
}

func (s *Session) WriteAttachment(ctx context.Context, w AttachmentWrite) (any, bool, error) {
	if !s.DataWriteAllowed() || contract.IsReadOnly(ctx) {
		return nil, false, ErrForbidden
	}
	m := w.Manifest
	if !w.valid() || !contract.IsID(w.RequestID) || w.Offset < 0 || w.Offset > m.Bytes || w.ExpectedRevision < 0 || (w.ExpectedRevision == 0) != (w.Predecessor == "") {
		return nil, false, errors.New("invalid_argument")
	}
	var source io.Reader
	if w.Content != nil {
		frame, err := base64.StdEncoding.Strict().DecodeString(*w.Content)
		if err != nil || len(frame) > MaxFileFrameBytes || int64(len(frame)) > m.Bytes-w.Offset {
			return nil, false, errors.New("invalid_argument")
		}
		source = bytes.NewReader(frame)
	}
	offset := w.Offset
	w.Offset, w.Content = 0, nil
	ticket, err := v.SparseHash([]any{s.owner, s.installation, w})
	if err != nil {
		return nil, false, err
	}
	t := v.SparseTransaction{Request: w.RequestID, Author: s.installation, Dataset: recordSourceID(s.owner)}
	r := s.root
	r.attachments.gate.RLock()
	defer r.attachments.gate.RUnlock()
	r.attachments.backup.RLock()
	defer r.attachments.backup.RUnlock()
	n, err := r.writeSparseObject(ctx, t, m, ticket, offset, source, s.Current, true)
	if err != nil && !errors.Is(err, io.ErrUnexpectedEOF) {
		return nil, false, err
	}
	if n < m.Bytes || source == nil {
		return map[string]any{"received": n, "complete": false}, false, nil
	}
	op := "create"
	if w.ExpectedRevision != 0 {
		op = "update"
	}
	values := map[string]any{"manifest": map[string]any{"attachmentId": m.AttachmentID, "versionId": m.VersionID, "objectId": m.ObjectID, "sha256": m.SHA256, "bytes": m.Bytes, "layout": m.Layout}, "name": w.Name, "mime": w.MIME, "predecessor": w.Predecessor}
	ack, changed, err := s.WriteRecord(context.WithValue(ctx, attachmentIntent{}, true), op, RecordWriteRequest{TypeKey: attachmentCollection, EntityID: m.AttachmentID, RequestID: w.RequestID, ExpectedRevision: w.ExpectedRevision, Values: values, Replace: op == "update"})
	if err != nil {
		return nil, false, err
	}
	return map[string]any{"received": n, "complete": true, "receipt": ack}, changed, nil
}

func (s *Session) ReadAttachment(ctx context.Context, request AttachmentRead) (any, error) {
	if !s.DataReadAllowed() {
		return nil, ErrForbidden
	}
	if !contract.IsID(request.AttachmentID) || !contract.IsID(request.VersionID) || request.Offset < 0 {
		return nil, errors.New("invalid_argument")
	}
	r := s.root
	r.attachments.gate.RLock()
	defer r.attachments.gate.RUnlock()
	var hash string
	var size int64
	err := r.sparseTx(ctx, false, func(tx *sql.Tx) error {
		return tx.QueryRowContext(ctx, "SELECT o.sha256,o.bytes FROM sparse_assets a JOIN sparse_attachments b USING(version_id) JOIN sparse_objects o USING(object_id) JOIN sparse_records r ON r.entity_id=a.entity WHERE a.entity=? AND a.version_id=? AND r.collection=? AND r.deleted=0 AND b.deleted=0", request.AttachmentID, request.VersionID, recordCollectionID(s.owner, attachmentCollection)).Scan(&hash, &size)
	})
	if errors.Is(err, sql.ErrNoRows) {
		return nil, ErrNotFound
	}
	if err != nil {
		return nil, err
	}
	var body bytes.Buffer
	length := min(int64(MaxFileFrameBytes), size-request.Offset)
	if length < 0 {
		return nil, errors.New("invalid_argument")
	}
	if err = r.readSparseRange(ctx, hash, size, request.Offset, length, &body); err != nil {
		return nil, err
	}
	if !s.DataReadAllowed() {
		return nil, ErrForbidden
	}
	return map[string]any{"contentBase64": base64.StdEncoding.EncodeToString(body.Bytes()), "offset": request.Offset, "totalBytes": size, "sha256": hash}, nil
}

func attachmentMetadata(raw []byte, id string) (AttachmentWrite, error) {
	var w AttachmentWrite
	if contract.Decode(raw, &w) != nil || !w.valid() || w.Manifest.AttachmentID != id {
		return w, ErrTypedRow
	}
	return w, nil
}
func attachmentBlob(raw json.RawMessage, id string) (v.BlobRef, error) {
	var value string
	if json.Unmarshal(raw, &value) != nil {
		return v.BlobRef{}, ErrTypedRow
	}
	w, err := attachmentMetadata([]byte(value), id)
	return v.BlobRef{SHA256: w.Manifest.SHA256, Bytes: v.Sequence(w.Manifest.Bytes)}, err
}
func (p *RowPlan) storeAttachment(ctx context.Context, tx *sql.Tx, row map[string]any, prior any) error {
	if !p.open {
		return ErrForbidden
	}
	w, err := attachmentMetadata(row["values_json"].([]byte), row["entity_id"].(string))
	if err != nil {
		return err
	}
	m := w.Manifest
	if prior != nil {
		var current string
		if err = tx.QueryRowContext(ctx, "SELECT version_id FROM sparse_attachments a WHERE attachment=? AND NOT EXISTS(SELECT 1 FROM sparse_attachments b WHERE b.predecessor=a.version_id)", m.AttachmentID).Scan(&current); err != nil {
			return err
		}
		if current != w.Predecessor {
			return ErrConflict
		}
	} else {
		w.Predecessor = ""
	}
	for id, kind := range map[string]f.IdentityKind{m.VersionID: f.Version, m.ObjectID: f.Object} {
		if err = claimSparseID(ctx, tx, f.Identity{ID: id, Source: recordSourceID(p.module), Parent: m.AttachmentID, Kind: kind, CreatedBy: m.VersionID}); err != nil {
			return ErrConflict
		}
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_objects VALUES(?,?,?,?)", m.ObjectID, m.SHA256, m.Bytes, m.Layout); err != nil {
		return err
	}
	if _, err = tx.ExecContext(ctx, "INSERT INTO sparse_attachments VALUES(?,?,?,NULLIF(?,''),?,?,0)", m.VersionID, m.AttachmentID, m.ObjectID, w.Predecessor, w.Name, w.MIME); err != nil {
		return err
	}
	_, err = tx.ExecContext(ctx, "INSERT INTO sparse_assets VALUES(?,?,?)", m.AttachmentID, p.fieldID("manifest"), m.VersionID)
	return err
}
