package storage

import (
	"archive/zip"
	"context"
	"crypto/ed25519"
	"crypto/sha256"
	"database/sql"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"os"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

const differenceDirectory = "database/sync-differences"
const differenceLimit = 256 << 20
const differenceChunk = 8192

type syncReturnRequest struct {
	ID       string           `json:"id"`
	Status   string           `json:"status"`
	Sequence *syncv1.Sequence `json:"sequence"`
	Original []byte           `json:"original"`
}

type syncReturnArchive struct {
	Format     int                 `json:"format"`
	SpaceID    string              `json:"spaceId"`
	Epoch      string              `json:"epoch"`
	DeviceID   string              `json:"deviceId"`
	DecisionID string              `json:"decisionId,omitempty"`
	After      syncv1.Sequence     `json:"after"`
	Requests   []syncReturnRequest `json:"requests"`
	Drafts     []json.RawMessage   `json:"drafts"`
	Objects    map[string]int64    `json:"objects"`
}

const acceptedDifferences = "files/.platform/sync-differences"

func differenceName(id string) string { return differenceDirectory + "/" + id + ".zip" }

func acceptedDifference(id string) string { return acceptedDifferences + "/" + id + ".zip" }

func (r *Root) differenceFile(id string, flags int) (*os.File, error) {
	if !contract.IsID(id) {
		return nil, ErrForbidden
	}
	create := flags&os.O_CREATE != 0
	name := differenceName(id)
	if create {
		if err := r.ensureDirectory(differenceDirectory); err != nil {
			return nil, err
		}
	} else if flags&os.O_APPEND == 0 {
		if _, err := r.dir.Lstat(name); errors.Is(err, os.ErrNotExist) {
			name = acceptedDifference(id)
		}
	}
	if err := r.check(name, create); err != nil {
		return nil, err
	}
	file, err := r.dir.OpenFile(name, flags, 0600)
	if err != nil {
		return nil, err
	}
	if err := singleLink(file); err != nil {
		file.Close()
		return nil, err
	}
	return file, nil
}

func (r *Root) ReadSyncDifference(ctx context.Context, id string, offset int64) (map[string]any, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	file, err := r.differenceFile(id, os.O_RDONLY)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return nil, err
	}
	if offset < 0 || offset >= info.Size() || info.Size() > differenceLimit {
		return nil, ErrForbidden
	}
	piece := make([]byte, min(info.Size()-offset, differenceChunk))
	if _, err := file.ReadAt(piece, offset); err != nil {
		return nil, err
	}
	return map[string]any{"chunk": base64.StdEncoding.EncodeToString(piece), "size": info.Size()}, nil
}

func (r *Root) UploadSyncDifference(ctx context.Context, epoch, id string, offset int64, chunk string) (map[string]any, error) {
	if contract.IsReadOnly(ctx) || r.recoveryOffline || len(chunk) > base64.StdEncoding.EncodedLen(differenceChunk) {
		return nil, ErrForbidden
	}
	piece, err := base64.StdEncoding.Strict().DecodeString(chunk)
	if err != nil || len(piece) == 0 || len(piece) > differenceChunk || offset < 0 || offset > differenceLimit-int64(len(piece)) {
		return nil, ErrBodyTooLarge
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil || binding == nil || binding.Role != "hub" || binding.Epoch != epoch {
		return nil, ErrForbidden
	}
	flags := os.O_WRONLY | os.O_APPEND
	if id == "" {
		if offset != 0 || r.validateHubAdministrator(ctx, epoch) != nil {
			return nil, ErrForbidden
		}
		id, err = contract.NewID()
		if err != nil {
			return nil, err
		}
		flags |= os.O_CREATE | os.O_EXCL
	} else {
		if !contract.IsID(id) {
			return nil, ErrForbidden
		}
		decision, err := readSyncDecision(ctx, r.db["state"], epoch)
		if err != nil {
			return nil, err
		}
		for _, item := range decision.Imports {
			if item.ID == id {
				return nil, ErrConflict
			}
		}
	}
	file, err := r.differenceFile(id, flags)
	if err != nil {
		return nil, err
	}
	info, err := file.Stat()
	if err != nil || info.Size() != offset {
		file.Close()
		return nil, ErrConflict
	}
	written, err := file.Write(piece)
	if err = errors.Join(err, file.Close()); err != nil {
		return nil, err
	}
	return map[string]any{"id": id, "offset": offset + int64(written)}, nil
}

func (archive *syncReturnArchive) recordRequest(request syncReturnRequest) error {
	var batch syncv1.Batch
	if !contract.IsID(request.ID) || len(request.Original) > syncv1.MaxBatchBytes || json.Unmarshal(request.Original, &batch) != nil || batch.RequestID != request.ID || batch.Epoch != archive.Epoch || len(batch.Units) == 0 {
		return ErrIncompatible
	}
	add := func(ref syncv1.BlobRef) error {
		if size, ok := archive.Objects[ref.SHA256]; !ref.Valid() || ok && size != int64(ref.Bytes) {
			return ErrIncompatible
		}
		archive.Objects[ref.SHA256] = int64(ref.Bytes)
		return nil
	}
	for _, unit := range batch.Units {
		if choice := unit.FileResolution; choice != nil && choice.Blob != nil {
			if err := add(*choice.Blob); err != nil {
				return err
			}
		}
		for _, change := range unit.Changes {
			for _, ref := range change.Blobs {
				if err := add(ref); err != nil {
					return err
				}
			}
		}
	}
	return nil
}

func (r *Root) localDifference(ctx context.Context, epoch string) (syncReturnArchive, error) {
	archive := syncReturnArchive{Format: 1, SpaceID: r.spaceID, DeviceID: r.localDeviceID, Epoch: epoch, Objects: map[string]int64{}}
	decision, err := readSyncDecision(ctx, r.db["state"], epoch)
	if err != nil {
		return archive, err
	}
	archive.DecisionID = decision.DecisionID
	archive.After, err = r.SyncAfterSeq(ctx, epoch)
	if err != nil {
		return archive, err
	}
	cut := archive.After
	if decision.DecisionID != "" {
		cut = min(cut, decision.SealSeq)
	}
	rows, err := r.db["state"].QueryContext(ctx, "SELECT request_id,status,server_seq,body,body_sha256 FROM sync_outbox WHERE epoch=? AND (status<>'terminal' OR server_seq IS NULL OR server_seq>?) ORDER BY local_order", epoch, cut)
	if err != nil {
		return archive, err
	}
	defer rows.Close()
	var total int
	for rows.Next() {
		var request syncReturnRequest
		var hash string
		if err := rows.Scan(&request.ID, &request.Status, &request.Sequence, &request.Original, &hash); err != nil {
			return archive, err
		}
		total += len(request.Original)
		if total > differenceLimit/2 {
			return archive, ErrBodyTooLarge
		}
		if digest(request.Original) != hash {
			return archive, ErrIncompatible
		}
		if err := archive.recordRequest(request); err != nil {
			return archive, err
		}
		archive.Requests = append(archive.Requests, request)
	}
	if err := rows.Err(); err != nil {
		return archive, err
	}
	for _, query := range []string{"SELECT * FROM editor_recovery_drafts ORDER BY draft_id", "SELECT * FROM plugin_dialog_drafts WHERE phase!='delivered' ORDER BY draft_id"} {
		drafts, err := queryRows(ctx, r.db["runtime"], query)
		if err != nil {
			return archive, err
		}
		for _, draft := range drafts {
			body, err := json.Marshal(draft)
			if err != nil {
				return archive, err
			}
			archive.Drafts = append(archive.Drafts, body)
		}
	}
	return archive, nil
}

func differenceMessage(manifest []byte) []byte {
	return []byte("reeflat-workspace-sync:1:offline-difference\n" + digest(manifest))
}

func (r *Root) ExportSyncDifference(ctx context.Context, epoch string) (map[string]any, error) {
	if contract.IsReadOnly(ctx) || r.recoveryOffline {
		return nil, ErrForbidden
	}
	if err := r.beginSharedWrite(ctx); err != nil {
		return nil, err
	}
	defer r.sharedWrites.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil || binding == nil || binding.Role != "client" || binding.Epoch != epoch {
		return nil, ErrForbidden
	}
	archive, err := r.localDifference(ctx, epoch)
	if err != nil {
		return nil, err
	}
	manifest, err := json.Marshal(archive)
	if err != nil {
		return nil, err
	}
	total := int64(len(manifest))
	names := make([]string, 0, len(archive.Objects))
	for hash, size := range archive.Objects {
		names = append(names, hash)
		total += size
	}
	if total > differenceLimit || len(names) > 16384 {
		return nil, ErrBodyTooLarge
	}
	slices.Sort(names)
	signature, err := r.signSyncBytes(ctx, differenceMessage(manifest))
	if err != nil {
		return nil, err
	}
	id, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	file, err := r.differenceFile(id, os.O_WRONLY|os.O_CREATE|os.O_EXCL)
	if err != nil {
		return nil, err
	}
	ready := false
	defer func() {
		file.Close()
		if !ready {
			_ = r.dir.Remove(differenceName(id))
		}
	}()
	writer := zip.NewWriter(file)
	for _, entry := range []struct {
		name    string
		content []byte
	}{{"manifest.json", manifest}, {"signature", signature}} {
		destination, err := writer.Create(entry.name)
		if err != nil {
			return nil, err
		}
		if _, err := destination.Write(entry.content); err != nil {
			return nil, err
		}
	}
	for _, name := range names {
		destination, err := writer.Create("objects/" + name)
		if err != nil {
			return nil, err
		}
		stream, size, err := r.SyncGetBlob(ctx, syncv1.Peer{Epoch: epoch, DeviceID: r.localDeviceID}, name)
		if err != nil {
			return nil, err
		}
		hash := sha256.New()
		written, err := io.Copy(io.MultiWriter(destination, hash), io.LimitReader(stream, size+1))
		if err = errors.Join(err, stream.Close()); err != nil {
			return nil, err
		}
		if written != size || size != archive.Objects[name] || hex.EncodeToString(hash.Sum(nil)) != name {
			return nil, ErrIncompatible
		}
	}
	if err := writer.Close(); err != nil {
		return nil, err
	}
	if err := file.Sync(); err != nil {
		return nil, err
	}
	info, err := file.Stat()
	if err != nil {
		return nil, err
	}
	if info.Size() > differenceLimit {
		return nil, ErrBodyTooLarge
	}
	if err := file.Close(); err != nil {
		return nil, err
	}
	ready = true
	return map[string]any{"id": id, "size": info.Size(), "path": differenceName(id)}, nil
}

func readDifferencePart(entry *zip.File, name string, limit int64) ([]byte, error) {
	if entry.Name != name || entry.UncompressedSize64 > uint64(limit) || !entry.Mode().IsRegular() {
		return nil, ErrIncompatible
	}
	stream, err := entry.Open()
	if err != nil {
		return nil, err
	}
	defer stream.Close()
	body, err := io.ReadAll(io.LimitReader(stream, limit+1))
	if err != nil || int64(len(body)) > limit {
		return nil, ErrIncompatible
	}
	return body, nil
}

func (r *Root) verifySyncDifference(ctx context.Context, decision SyncMaintenance, id string) (syncReturnArchive, string, error) {
	var archive syncReturnArchive
	file, err := r.differenceFile(id, os.O_RDWR)
	if err != nil {
		return archive, "", err
	}
	defer file.Close()
	if err := file.Sync(); err != nil {
		return archive, "", err
	}
	info, err := file.Stat()
	if err != nil || info.Size() > differenceLimit {
		return archive, "", ErrBodyTooLarge
	}
	reader, err := zip.NewReader(file, info.Size())
	if err != nil || len(reader.File) < 2 || len(reader.File) > 16386 {
		return archive, "", ErrIncompatible
	}
	body, err := readDifferencePart(reader.File[0], "manifest.json", differenceLimit)
	if err != nil || json.Unmarshal(body, &archive) != nil || archive.Format != 1 || archive.SpaceID != r.spaceID || archive.Epoch != decision.Epoch || archive.DecisionID != "" && archive.DecisionID != decision.DecisionID || archive.After < 0 {
		return archive, "", ErrIncompatible
	}
	signature, err := readDifferencePart(reader.File[1], "signature", ed25519.SignatureSize)
	if err != nil {
		return archive, "", err
	}
	member, err := r.readSyncMember(ctx, r.db["core"], decision.Epoch, archive.DeviceID)
	if err != nil || member.Revoked {
		return archive, "", ErrForbidden
	}
	retired := false
	for _, item := range decision.Members {
		if item.State == "retired" && item.Generation == member.Generation && item.DeviceID == archive.DeviceID {
			retired = true
		}
	}
	key, err := base64.RawURLEncoding.Strict().DecodeString(member.PublicKey)
	if !retired || err != nil || len(key) != ed25519.PublicKeySize || !ed25519.Verify(key, differenceMessage(body), signature) {
		return archive, "", ErrForbidden
	}
	required := syncReturnArchive{Epoch: archive.Epoch, Objects: map[string]int64{}}
	for _, request := range archive.Requests {
		if err := required.recordRequest(request); err != nil {
			return archive, "", err
		}
	}
	if len(required.Objects) != len(archive.Objects) || len(reader.File) != 2+len(required.Objects) {
		return archive, "", ErrIncompatible
	}
	total := int64(len(body))
	for _, entry := range reader.File[2:] {
		if len(entry.Name) != len("objects/")+64 {
			return archive, "", ErrIncompatible
		}
		name := entry.Name[len("objects/"):]
		size, ok := required.Objects[name]
		declared, known := archive.Objects[name]
		total += size
		if !ok || !known || declared != size || total > differenceLimit {
			return archive, "", ErrIncompatible
		}
		content, err := readDifferencePart(entry, "objects/"+name, size)
		if err != nil || int64(len(content)) != size || digest(content) != name {
			return archive, "", ErrIncompatible
		}
		delete(required.Objects, name)
	}
	return archive, digest(body), nil
}

func (r *Root) ImportSyncDifference(ctx context.Context, epoch, decisionID, id string) error {
	return r.mutateSyncDecision(ctx, "hub", epoch, func(tx *sql.Tx, decision *SyncMaintenance, review SyncSwitchReview) error {
		if decision.Stage != "active" || decision.DecisionID != decisionID || r.validateHubAdministrator(ctx, epoch) != nil {
			return ErrForbidden
		}
		archive, hash, err := r.verifySyncDifference(ctx, *decision, id)
		if err != nil {
			return err
		}
		for _, item := range decision.Imports {
			if item.Hash == hash {
				return nil
			}
		}
		count := len(archive.Drafts)
		for _, request := range archive.Requests {
			hash := digest(request.Original)
			receipt, err := r.syncReceipt(ctx, tx, archive.DeviceID, request.ID, hash)
			if err != nil {
				return err
			}
			if receipt != nil {
				continue
			}
			key := "sync-return:" + epoch + ":" + archive.DeviceID + ":" + request.ID
			var existing string
			err = tx.QueryRowContext(ctx, "SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?", key).Scan(&existing)
			if err == nil {
				if existing != hash {
					return ErrConflict
				}
				continue
			}
			if !errors.Is(err, sql.ErrNoRows) {
				return err
			}
			if _, err := tx.ExecContext(ctx, "INSERT INTO plugin_metadata VALUES('platform',?,?)", key, hash); err != nil {
				return err
			}
			count++
		}
		if err := r.ensureDirectory(acceptedDifferences); err != nil {
			return err
		}
		if _, err := r.dir.Lstat(acceptedDifference(id)); errors.Is(err, os.ErrNotExist) {
			if err := r.dir.Rename(differenceName(id), acceptedDifference(id)); err != nil {
				return err
			}
		} else if err != nil {
			return err
		} else if _, err := r.dir.Lstat(differenceName(id)); !errors.Is(err, os.ErrNotExist) {
			return ErrConflict
		}
		if err := r.synchronizeDirectory(acceptedDifferences); err != nil {
			return err
		}
		decision.Imports = append(decision.Imports, SyncDifferenceSummary{ID: id, DeviceID: archive.DeviceID, Count: count, Hash: hash})
		return nil
	})
}
