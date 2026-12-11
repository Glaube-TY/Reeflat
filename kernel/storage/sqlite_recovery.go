package storage

import (
	"bytes"
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/ncruces/go-sqlite3/driver"
	"github.com/ncruces/go-sqlite3/ext/serdes"
)

const maxSQLiteInspectionBytes int64 = 512 * 1024 * 1024

var databaseNames = []string{"core", "state", "index", "runtime"}

type inspectionFile struct {
	Path   string `json:"path"`
	Bytes  int64  `json:"bytes"`
	SHA256 string `json:"sha256"`
	info   os.FileInfo
}

func (r *Root) databaseInspectionFiles() ([]string, bool, error) {
	files := []string{}
	dirty := false
	for _, name := range databaseNames {
		if _, err := r.databasePath(name); err != nil {
			return nil, false, err
		}
		for _, suffix := range []string{"", "-wal", "-shm", "-journal"} {
			path := "database/" + name + ".sqlite" + suffix
			_, err := r.dir.Lstat(path)
			if errors.Is(err, os.ErrNotExist) && suffix != "" {
				continue
			}
			if err != nil {
				return nil, false, err
			}
			if suffix == "-journal" {
				return nil, false, ErrIncompatible
			}
			files = append(files, path)
			dirty = dirty || suffix != ""
		}
	}
	return files, dirty, nil
}
func (r *Root) copyInspectionFile(source, target string, remaining int64) (inspectionFile, error) {
	var proof inspectionFile
	if err := r.check(source, false); err != nil {
		return proof, err
	}
	input, err := r.dir.Open(source)
	if err != nil {
		return proof, err
	}
	defer input.Close()
	info, err := input.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() < 0 || info.Size() > remaining {
		return proof, errors.Join(ErrBodyTooLarge, err)
	}
	output, err := r.dir.OpenFile(target, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		return proof, err
	}
	hash := sha256.New()
	size, copyErr := io.Copy(io.MultiWriter(output, hash), io.LimitReader(input, remaining+1))
	err = errors.Join(copyErr, output.Sync(), output.Close())
	if err != nil {
		return proof, err
	}
	current, err := r.dir.Stat(source)
	if err != nil || size != info.Size() || !os.SameFile(info, current) {
		return proof, ErrExternal
	}
	return inspectionFile{Path: source, Bytes: size, SHA256: hex.EncodeToString(hash.Sum(nil)), info: info}, nil
}
func (r *Root) recheckInspectionFiles(expected []inspectionFile) error {
	files, _, err := r.databaseInspectionFiles()
	if err != nil || len(files) != len(expected) {
		return errors.Join(ErrExternal, err)
	}
	for index, proof := range expected {
		if files[index] != proof.Path {
			return ErrExternal
		}
		input, err := r.dir.Open(proof.Path)
		if err != nil {
			return err
		}
		info, statErr := input.Stat()
		hash := sha256.New()
		size, readErr := io.Copy(hash, io.LimitReader(input, proof.Bytes+1))
		closeErr := input.Close()
		if err = errors.Join(statErr, readErr, closeErr); err != nil {
			return err
		}
		if !os.SameFile(proof.info, info) || size != proof.Bytes || hex.EncodeToString(hash.Sum(nil)) != proof.SHA256 {
			return ErrExternal
		}
	}
	return nil
}

// inspectDatabases validates a quiescent, Root-locked copy before SQLite may recover the original WAL.
func (r *Root) inspectDatabases() (resultErr error) {
	files, dirty, err := r.databaseInspectionFiles()
	if err != nil {
		return err
	}
	if !dirty {
		connections, err := openIndependentStores(r.inspectDatabaseConnection)
		if err != nil {
			return err
		}
		defer func() {
			for _, db := range connections {
				resultErr = errors.Join(resultErr, db.Close())
			}
		}()
		for index, name := range databaseNames {
			if err = r.inspectStoreMetadata(connections[index], name); err != nil {
				return err
			}
		}
		return nil
	}
	id, err := contract.NewID()
	if err != nil {
		return err
	}
	directory := "files/.platform/recovery/sqlite-inspection-" + id
	if err = r.dir.Mkdir(directory, 0700); err != nil {
		return err
	}
	pins := []*directoryPin{}
	defer func() {
		for index := len(pins) - 1; index >= 0; index-- {
			resultErr = errors.Join(resultErr, pins[index].close())
		}
		if resultErr == nil {
			resultErr = r.dir.RemoveAll(directory)
		}
	}()
	for _, name := range []string{directory, directory + "/source", directory + "/source/database", directory + "/database"} {
		if err = r.ensureDirectory(name); err != nil {
			return err
		}
		pin, err := pinDirectory(filepath.Join(r.path, filepath.FromSlash(name)), true)
		if err != nil {
			return err
		}
		pins = append(pins, pin)
	}
	proofs := []inspectionFile{}
	remaining := maxSQLiteInspectionBytes
	for _, path := range files {
		proof, err := r.copyInspectionFile(path, directory+"/source/"+path, remaining)
		if err != nil {
			return err
		}
		proofs = append(proofs, proof)
		remaining -= proof.Bytes
	}
	if err = r.synchronizeDirectory(directory + "/source/database"); err != nil {
		return err
	}
	if err = r.synchronizeDirectory("files/.platform/recovery"); err != nil {
		return err
	}
	if err = r.recheckInspectionFiles(proofs); err != nil {
		return err
	}
	manifest, err := json.Marshal(map[string]any{"format": 1, "kind": "sqlite-recovery-inspection", "files": proofs, "completeArchive": false})
	if err != nil {
		return err
	}
	if err = r.exclusiveWrite(directory+"/captured.json", manifest); err != nil {
		return err
	}
	for _, proof := range proofs {
		name := filepath.Base(proof.Path)
		if filepath.Ext(name) == ".sqlite" || len(name) > 4 && name[len(name)-4:] == "-wal" {
			copied, err := r.copyInspectionFile(directory+"/source/"+proof.Path, directory+"/database/"+name, proof.Bytes)
			if err != nil {
				return err
			}
			if copied.Bytes != proof.Bytes || copied.SHA256 != proof.SHA256 {
				return ErrExternal
			}
		}
	}
	for _, name := range databaseNames {
		wal, err := r.dir.Open(directory + "/database/" + name + ".sqlite-wal")
		if err == nil {
			info, statErr := wal.Stat()
			if statErr == nil {
				var index []byte
				index, statErr = readWALIndex(r.dir, directory+"/source/database/"+name+".sqlite-shm")
				if statErr == nil {
					statErr = validateInspectionWAL(wal, info.Size(), index)
				}
			}
			err = errors.Join(statErr, wal.Close())
			if err != nil {
				return err
			}
		} else if !errors.Is(err, os.ErrNotExist) {
			return err
		}
	}
	path := filepath.Join(r.path, filepath.FromSlash(directory))
	dir, err := os.OpenRoot(path)
	if err != nil {
		return err
	}
	shadow := &Root{path: path, dir: dir, db: make(map[string]*sql.DB), definition: r.definition}
	defer func() { resultErr = errors.Join(resultErr, shadow.Close()) }()
	shadow.rootPin, err = pinDirectory(path, true)
	if err != nil {
		return err
	}
	shadow.databasePin, err = pinDirectory(filepath.Join(path, "database"), true)
	if err != nil {
		return err
	}
	for _, name := range databaseNames {
		if err = shadow.openDatabase(name, false); err != nil {
			return err
		}
		// SQL reads the recovered copy; immutable business objects remain pinned in the original Root.
		if err = r.inspectStoreMetadata(shadow.db[name], name); err != nil {
			return err
		}
	}
	if err = r.recheckInspectionFiles(proofs); err != nil {
		return err
	}
	verified, err := json.Marshal(map[string]any{"format": 1, "kind": "sqlite-recovery-inspection", "schemaShapeFingerprint": r.definition.State.Fingerprint, "stateDatabaseId": r.stateID, "dataSpaceId": r.spaceID, "deviceId": r.localDeviceID, "sourceUnchanged": true, "completeArchive": false})
	if err != nil {
		return err
	}
	if err = r.exclusiveWrite(directory+"/verified.json", verified); err != nil {
		return err
	}
	return r.synchronizeDirectory(directory)
}

// Digest the committed SQLite image, including WAL pages, through SQLite itself.
func inspectionImage(db *sql.DB) string {
	image, err := sqliteImage(db)
	if err != nil {
		return ""
	}
	return digest(image)
}

func sqliteImage(db *sql.DB) ([]byte, error) {
	ctx := context.Background()
	var pages, size int64
	err := db.QueryRow("SELECT page_count, page_size FROM pragma_page_count, pragma_page_size").Scan(&pages, &size)
	if err != nil || pages <= 0 || size <= 0 {
		return nil, errors.Join(ErrIncompatible, err)
	}
	if pages > (64*1024*1024)/size {
		return nil, ErrBodyTooLarge
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	var image []byte
	err = conn.Raw(func(raw any) error {
		var err error
		image, err = serdes.Serialize(raw.(driver.Conn).Raw(), "main")
		return err
	})
	if err != nil {
		return nil, err
	}
	if len(image) < 100 {
		return nil, ErrIncompatible
	}
	if len(image) > 64*1024*1024 {
		return nil, ErrBodyTooLarge
	}
	return image, nil
}

func (r *Root) inspectStoreMetadata(db *sql.DB, name string) error {
	startup := r.startupAdmission
	if startup == nil || name != "core" && name != "state" {
		return r.verifyStoreMetadata(db, name)
	}
	before := inspectionImage(db)
	if name == "state" {
		startup.checkingState = before
		startup.checkingDB = db
		defer func() {
			startup.checkingState = ""
			startup.checkingDB = nil
		}()
	}
	if err := r.verifyStoreMetadata(db, name); err != nil {
		return err
	}
	if before == "" || before != inspectionImage(db) {
		startup.sealed = false
		return nil
	}
	if name == "core" {
		startup.inspectedCore = before
	} else {
		startup.inspectedState = before
	}
	return nil
}

func (r *Root) reuseStateInspection(db *sql.DB) (bool, error) {
	startup := r.startupAdmission
	if startup == nil || db != r.db["state"] || !startup.coreReused || !startup.writableStateMatches {
		return false, nil
	}
	after, err := r.journalValidationState(context.Background(), db)
	if err != nil {
		return false, err
	}
	startup.proof = after
	r.managedGraphCookie = &after
	return true, nil
}

// SQLite's documented WAL framing/checksum, https://sqlite.org/fileformat2.html#walformat .
func validateInspectionWAL(input io.Reader, size int64, indexes ...[]byte) error {
	if size == 0 {
		return nil
	}
	if size < 32 || size > maxSQLiteInspectionBytes {
		return ErrIncompatible
	}
	header := make([]byte, 32)
	if _, err := io.ReadFull(input, header); err != nil {
		return err
	}
	magic := binary.BigEndian.Uint32(header)
	page := binary.BigEndian.Uint32(header[8:])
	if magic != 0x377f0682 && magic != 0x377f0683 || binary.BigEndian.Uint32(header[4:]) != 3007000 || page < 512 || page > 65536 || page&(page-1) != 0 || (size-32)%int64(page+24) != 0 {
		return ErrIncompatible
	}
	var order binary.ByteOrder = binary.LittleEndian
	if magic == 0x377f0683 {
		order = binary.BigEndian
	}
	a, b := walChecksum(order, header[:24], 0, 0)
	if a != binary.BigEndian.Uint32(header[24:]) || b != binary.BigEndian.Uint32(header[28:]) {
		return ErrIncompatible
	}
	frame := make([]byte, page+24)
	var index []byte
	if len(indexes) == 1 {
		index = validWALIndex(indexes[0], header, page)
	}
	native := binary.NativeEndian
	emptyCommit := index != nil && native.Uint32(index[16:]) == 0 && native.Uint32(index[20:]) > 0
	lastCommitted, checkedCommit, damagedTail := false, false, false
	var staleSalt []byte
	var unsealedTail bool
	var unsealedHeader [20]byte
	for remaining, position := size-32, uint32(1); remaining > 0; remaining, position = remaining-int64(len(frame)), position+1 {
		if _, err := io.ReadFull(input, frame); err != nil {
			return err
		}
		pageNumber := binary.BigEndian.Uint32(frame)
		// Reused WALs can retain several older checkpoint generations after the committed prefix.
		if !bytes.Equal(frame[8:16], header[16:24]) {
			if (!lastCommitted && !checkedCommit && !emptyCommit) || pageNumber == 0 {
				return ErrIncompatible
			}
			// SQLite leaves the salts and checksums empty until it seals overwritten spill frames.
			if emptyCommit && staleSalt == nil && pageNumber > 1 && bytes.Equal(frame[4:24], unsealedHeader[:]) {
				unsealedTail = true
				continue
			}
			newer := staleSalt
			if newer == nil {
				newer = header[16:24]
			}
			if !bytes.Equal(newer, frame[8:16]) {
				age := binary.BigEndian.Uint32(newer[:4]) - binary.BigEndian.Uint32(frame[8:12])
				if age == 0 || age >= 1<<31 || bytes.Equal(newer[4:], frame[12:16]) {
					return ErrIncompatible
				}
				staleSalt = append([]byte(nil), frame[8:16]...)
			}
			continue
		}
		pages := binary.BigEndian.Uint32(frame[4:8])
		if staleSalt != nil || unsealedTail || pageNumber == 0 || emptyCommit && (pages != 0 || pageNumber == 1) {
			return ErrIncompatible
		}
		if !damagedTail {
			a, b = walChecksum(order, frame[:8], a, b)
			a, b = walChecksum(order, frame[24:], a, b)
			damagedTail = a != binary.BigEndian.Uint32(frame[16:]) || b != binary.BigEndian.Uint32(frame[20:])
		}
		if damagedTail {
			if (!checkedCommit && !emptyCommit) || pages != 0 {
				return ErrIncompatible
			}
			continue
		}
		lastCommitted = pages != 0
		if lastCommitted {
			checkedCommit = index != nil && position == native.Uint32(index[16:]) &&
				pages == native.Uint32(index[20:]) && a == native.Uint32(index[24:]) && b == native.Uint32(index[28:])
		}
	}
	return nil
}

func walChecksum(order binary.ByteOrder, data []byte, a, b uint32) (uint32, uint32) {
	for len(data) > 0 {
		a += order.Uint32(data) + b
		b += order.Uint32(data[4:]) + a
		data = data[8:]
	}
	return a, b
}

func readWALIndex(dir *os.Root, path string) ([]byte, error) {
	input, err := dir.Open(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	header := make([]byte, 96)
	_, readErr := io.ReadFull(input, header)
	if errors.Is(readErr, io.EOF) || errors.Is(readErr, io.ErrUnexpectedEOF) {
		header, readErr = nil, nil
	}
	return header, errors.Join(readErr, input.Close())
}

// Both wal-index headers must agree with the verified commit before tolerating a torn tail.
func validWALIndex(index, wal []byte, page uint32) []byte {
	if len(index) != 96 || !bytes.Equal(index[:48], index[48:]) {
		return nil
	}
	native := binary.NativeEndian
	a, b := walChecksum(native, index[:40], 0, 0)
	pageSize := uint32(native.Uint16(index[14:]))
	if pageSize == 1 {
		pageSize = 65536
	}
	if native.Uint32(index) != 3007000 || index[12] != 1 || index[13] != wal[3]&1 || pageSize != page ||
		!bytes.Equal(index[32:40], wal[16:24]) || a != native.Uint32(index[40:]) || b != native.Uint32(index[44:]) {
		return nil
	}
	return index[:48]
}
