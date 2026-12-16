package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"errors"
	"io"
	"os"
	"strings"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

func (s *Session) journalFileInputs(ctx context.Context, tx *sql.Tx, control fileControl, current *fileRecord) ([]journalRow, error) {
	inputs := []journalRow{
		{wire: "platform:managed-file", id: control.FileID},
		{wire: "platform:managed-file-version", id: control.VersionID},
		{wire: "platform:entity-ownership", id: control.VersionID},
		{wire: "platform:file-object", id: control.ObjectID},
	}
	if current == nil {
		inputs = append(inputs, journalRow{wire: "platform:entity-ownership", id: control.FileID})
	} else {
		inputs = append(inputs, journalRow{wire: "platform:managed-file-version", id: current.control.VersionID})
	}
	if current == nil || current.control.ObjectID != control.ObjectID {
		inputs = append(inputs, journalRow{wire: "platform:entity-ownership", id: control.ObjectID})
		if current != nil {
			inputs = append(inputs, journalRow{wire: "platform:file-object", id: current.control.ObjectID})
		}
	}
	return s.root.captureJournalInputs(ctx, tx, inputs)
}

func (s *Session) appendFileJournal(ctx context.Context, tx *sql.Tx, control fileControl, created int64, inputs []journalRow, batch *[]journalRow) error {
	body, err := contract.CanonicalJSON(control.value())
	if err != nil {
		return err
	}
	command := journalCommand{request: control.RequestID, module: s.owner, fingerprint: recordRequestFingerprint(s.installation, s.owner, body), created: created}
	record, err := s.root.managedFileRecord(ctx, tx, s.owner, "v.request_id=?", control.RequestID)
	if err != nil {
		return err
	}
	receipt := commandReceipt{Outcome: "confirmed", FileVersion: &fileCommitReceipt{Control: control, Previous: record.previous, Created: created}}
	if batch != nil {
		*batch = append(*batch, inputs...)
		return s.root.insertCommandReceipt(ctx, tx, command, receipt, nil)
	}
	commit, err := s.root.appendLocalJournal(ctx, tx, command, receipt, inputs)
	if err != nil {
		return err
	}
	return s.root.insertCommandReceipt(ctx, tx, command, receipt, commit)
}

func (r *Root) verifyImmutableFileClosure(db sqlQueryer) error {
	return r.verifyFileObjectClosure(db, "SELECT relative_path,content_hash,size FROM file_objects", 4)
}

func (r *Root) verifyActiveFileObjectClosure(db sqlQueryer) error {
	return r.verifyFileObjectClosure(db,
		"SELECT o.relative_path,o.content_hash,o.size FROM file_objects o WHERE EXISTS ("+
			"SELECT 1 FROM managed_file_versions v JOIN managed_files f ON f.file_id=v.file_id AND f.revision=v.revision WHERE v.object_id=o.object_id)", 1)
}

func (r *Root) verifyFileObjectClosure(db sqlQueryer, query string, workers int) (resultErr error) {
	objects, err := schemaRows(db, query)
	if err != nil {
		return err
	}
	if len(objects) < 128 {
		workers = 1
	}
	type objectCheck struct {
		directory *os.Root
		id        string
		hash      string
		size      int64
	}
	checks := make([]objectCheck, 0, len(objects))
	directories := map[string]*os.Root{}
	defer func() {
		for _, directory := range directories {
			resultErr = errors.Join(resultErr, directory.Close())
		}
	}()
	for _, raw := range objects {
		object := raw.(map[string]any)
		location, pathOK := object["relative_path"].(string)
		expectedHash, hashOK := object["content_hash"].(string)
		expectedSize, sizeOK := sqlInteger(object["size"])
		parts := strings.Split(location, "/")
		if !pathOK || len(parts) != 4 || !machineKey(parts[0]) || parts[1] != ".reeflat" || parts[2] != "versions" || !contract.IsID(parts[3]) ||
			!hashOK || !bareHashPattern.MatchString(expectedHash) || !sizeOK || expectedSize < 0 || expectedSize > 256*1024*1024 {
			return ErrIncompatible
		}
		parent := "files/" + strings.Join(parts[:3], "/")
		directory := directories[parent]
		if directory == nil {
			if err := r.check(parent, false); err != nil {
				return err
			}
			opened, err := r.dir.OpenRoot(parent)
			if err != nil {
				return err
			}
			directory = opened
			directories[parent] = directory
		}
		checks = append(checks, objectCheck{directory: directory, id: parts[3], hash: expectedHash, size: expectedSize})
	}
	verify := func(checks []objectCheck) error {
		buffer := make([]byte, 32*1024)
		for _, check := range checks {
			if err := verifyImmutableObject(check.directory, check.id, check.size, check.hash, buffer); err != nil {
				return err
			}
		}
		return nil
	}
	if workers == 1 {
		if err := verify(checks); err != nil {
			return err
		}
	} else {
		var verification sync.WaitGroup
		failures := make([]error, workers)
		for worker := range workers {
			start, end := worker*len(checks)/workers, (worker+1)*len(checks)/workers
			verification.Go(func() { failures[worker] = verify(checks[start:end]) })
		}
		verification.Wait()
		if err := errors.Join(failures...); err != nil {
			return err
		}
	}
	for parent, directory := range directories {
		if err := r.check(parent, false); err != nil {
			return err
		}
		opened, openErr := directory.Stat(".")
		current, currentErr := r.dir.Lstat(parent)
		if openErr != nil || currentErr != nil || !os.SameFile(opened, current) {
			return errors.Join(ErrExternal, openErr, currentErr)
		}
	}
	return nil
}

func verifyImmutableObject(directory *os.Root, id string, expectedSize int64, expectedHash string, buffer []byte) (resultErr error) {
	initial, err := directory.Lstat(id)
	if err != nil || !initial.Mode().IsRegular() {
		return errors.Join(ErrIncompatible, err)
	}
	input, err := directory.Open(id)
	if err != nil {
		return err
	}
	defer func() { resultErr = errors.Join(resultErr, input.Close()) }()
	before, err := input.Stat()
	if err != nil || !os.SameFile(initial, before) || before.Size() != expectedSize {
		return errors.Join(ErrIncompatible, err)
	}
	if err := checkLinkCount(input, before); err != nil {
		return err
	}
	hash := sha256.New()
	size, readErr := io.CopyBuffer(hash, io.LimitReader(input, expectedSize+1), buffer)
	after, statErr := directory.Lstat(id)
	if err := errors.Join(readErr, statErr, singleLink(input)); err != nil {
		return err
	}
	if !after.Mode().IsRegular() || !os.SameFile(before, after) || before.Size() != after.Size() || !before.ModTime().Equal(after.ModTime()) || size != expectedSize || hex.EncodeToString(hash.Sum(nil)) != expectedHash {
		return ErrIncompatible
	}
	return nil
}
