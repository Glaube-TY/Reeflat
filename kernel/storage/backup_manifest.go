package storage

import (
	"archive/zip"
	"bufio"
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"io/fs"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/foundation"
)

const backupIndexPath = "backup_members.ndjson"
const maxBackupMembers = 262144
const maxIndexBytes = 64 << 20
const maxBackupMetadata = 64 << 10

// ErrBackupUpgradeRequired reports recognized backup metadata that needs a newer client.
var ErrBackupUpgradeRequired = errors.New("upgrade_required")

type backupMember struct {
	Path   string `json:"path"`
	Bytes  int64  `json:"bytes"`
	SHA256 string `json:"sha256"`
}
type backupIndex = backupMember

func validBackupMember(name string) bool {
	if len(name) > 4096 || !fs.ValidPath(name) || !backupRootEntry(name) || strings.EqualFold(name, serverKeyPath) {
		return false
	}
	for _, part := range strings.Split(name, "/") {
		if !validFileLeaf(part) {
			return false
		}
	}
	return true
}
func validBackupDigest(s string) bool {
	b, err := hex.DecodeString(s)
	return err == nil && len(b) == sha256.Size && hex.EncodeToString(b) == s
}
func writeBackupIndex(zw *zip.Writer, members []backupMember) (backupIndex, error) {
	dst, err := zw.Create(backupIndexPath)
	if err != nil {
		return backupIndex{}, err
	}
	h := sha256.New()
	w := io.MultiWriter(h, dst)
	var size int64
	for _, m := range members {
		b, err := json.Marshal(m)
		if err != nil {
			return backupIndex{}, err
		}
		b = append(b, '\n')
		size += int64(len(b))
		if size > maxIndexBytes {
			return backupIndex{}, ErrIncompatible
		}
		if _, err = w.Write(b); err != nil {
			return backupIndex{}, err
		}
	}
	return backupIndex{backupIndexPath, size, hex.EncodeToString(h.Sum(nil))}, nil
}

// Check all control records and the ZIP directory before creating a staging directory.
// Metadata cannot hash itself. Its bounded descriptor covers the complete detached index.
func readBackupManifest(ctx context.Context, z *zip.Reader) (BackupMetadata, map[string]backupMember, error) {
	fail := func(err error) (BackupMetadata, map[string]backupMember, error) {
		return BackupMetadata{}, nil, errors.Join(ErrIncompatible, err)
	}
	if len(z.File) < 3 || len(z.File) > maxBackupMembers+2 {
		return fail(nil)
	}
	files := make(map[string]*zip.File, len(z.File))
	folded := make(map[string]bool, len(z.File))
	for _, f := range z.File {
		low := strings.ToLower(f.Name)
		if folded[low] || !f.Mode().IsRegular() || f.UncompressedSize64 > 1<<40 || (f.Name != backupMetadataPath && f.Name != backupIndexPath && !validBackupMember(f.Name)) {
			return fail(ErrUnsafePath)
		}
		files[f.Name] = f
		folded[low] = true
	}
	mf, idx := files[backupMetadataPath], files[backupIndexPath]
	if mf == nil || idx == nil || mf.UncompressedSize64 == 0 || mf.UncompressedSize64 > maxBackupMetadata || idx.UncompressedSize64 > maxIndexBytes {
		return fail(nil)
	}
	mr, err := mf.Open()
	if err != nil {
		return fail(err)
	}
	raw, err := io.ReadAll(io.LimitReader(mr, maxBackupMetadata+1))
	if err = errors.Join(err, mr.Close()); err != nil || len(raw) > maxBackupMetadata {
		return fail(err)
	}
	// Skip optional display properties only in this envelope, never in security structures.
	var fields map[string]json.RawMessage
	if err := contract.Decode(raw, &fields); err != nil {
		return fail(err)
	}
	for k := range fields {
		switch k {
		case "format", "schema", "minAppVersion", "scope", "encryption", "requiredFeatures", "backupId", "dataSpaceId", "createdAt", "filesCount", "snapshot", "memberIndex":
		default:
			delete(fields, k)
		}
	}
	if err := foundation.Restore.CheckFeatures(fields["requiredFeatures"], map[string]bool{contract.SparseRecordsFeature: true}); err != nil {
		if errors.Is(err, foundation.ErrUnsupported) {
			return fail(ErrBackupUpgradeRequired)
		}
		return fail(err)
	}
	var m BackupMetadata
	filtered, err := json.Marshal(fields)
	if err != nil {
		return fail(err)
	}
	if err = contract.Decode(filtered, &m); err != nil {
		return fail(err)
	}
	if m.Format != "reeflat-backup" || m.Schema != 1 || m.Scope != "workspace-full" || m.Encryption != "none" || !m.Features.Sparse() || m.CreatedAt <= 0 || !contract.IsID(m.BackupID) || !contract.IsID(m.DataSpaceID) || m.MemberIndex.Path != backupIndexPath || m.MemberIndex.Bytes != int64(idx.UncompressedSize64) || !validBackupDigest(m.MemberIndex.SHA256) || m.FilesCount != len(files)-2 {
		return fail(nil)
	}
	order, ok := contract.CompareReleaseVersions(contract.CurrentAppVersion(), m.MinAppVersion)
	if !ok {
		return fail(nil)
	}
	if order < 0 {
		return fail(ErrBackupUpgradeRequired)
	}
	ir, err := idx.Open()
	if err != nil {
		return fail(err)
	}
	defer ir.Close()
	h := sha256.New()
	sc := bufio.NewScanner(io.TeeReader(io.LimitReader(backupReader{ctx, ir}, maxIndexBytes+1), h))
	sc.Buffer(make([]byte, 4096), 32<<10)
	members := make(map[string]backupMember, len(files)-2)
	for sc.Scan() {
		if len(members) >= m.FilesCount {
			return fail(nil)
		}
		var x backupMember
		line := sc.Bytes()
		var shape map[string]json.RawMessage
		if err := contract.Decode(line, &shape); err != nil || len(shape) != 3 || shape["bytes"] == nil || bytes.Equal(shape["bytes"], []byte("null")) || shape["path"] == nil || shape["sha256"] == nil || contract.Decode(line, &x) != nil {
			return fail(nil)
		}
		zf := files[x.Path]
		if zf == nil || !validBackupMember(x.Path) || x.Bytes < 0 || uint64(x.Bytes) != zf.UncompressedSize64 || !validBackupDigest(x.SHA256) {
			return fail(nil)
		}
		if _, duplicate := members[x.Path]; duplicate {
			return fail(nil)
		}
		members[x.Path] = x
	}
	if err = sc.Err(); err != nil || len(members) != m.FilesCount || hex.EncodeToString(h.Sum(nil)) != m.MemberIndex.SHA256 {
		return fail(err)
	}
	return m, members, nil
}
