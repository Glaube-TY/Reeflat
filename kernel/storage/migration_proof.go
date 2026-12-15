package storage

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"io"
	"io/fs"
	"maps"
	"os"
)

func (r *Root) verifySource(expected map[string]inspectionFile) error {
	current, _, err := r.migrationInventory()
	if err != nil {
		return err
	}
	if !maps.EqualFunc(expected, current, func(a, b inspectionFile) bool {
		return a.SHA256 == b.SHA256 && unchangedAdmissionFile(a.info, b.info)
	}) {
		return ErrExternal
	}
	return nil
}

func (r *Root) migrationInventory() (map[string]inspectionFile, int64, error) {
	files, _, err := r.databaseInspectionFiles()
	if err != nil {
		return nil, 0, err
	}
	files = append(files, "reeflat.json", generationFloor)
	for _, directory := range []string{"files", "themes", "plugins", "icons"} {
		if _, err := r.dir.Lstat(directory); errors.Is(err, os.ErrNotExist) && directory != "files" {
			continue
		}
		err := fs.WalkDir(r.dir.FS(), directory, func(path string, entry fs.DirEntry, err error) error {
			if err != nil {
				return err
			}
			if !entry.IsDir() {
				files = append(files, path)
			}
			return nil
		})
		if err != nil {
			return nil, 0, err
		}
	}
	result := make(map[string]inspectionFile, len(files))
	var total int64
	for _, name := range files {
		if err := r.check(name, false); err != nil {
			return nil, 0, err
		}
		record, err := hashSource(r.dir, name)
		if err != nil {
			return nil, 0, err
		}
		total += record.Bytes
		if total < 0 || total > 1<<56 {
			return nil, 0, ErrBodyTooLarge
		}
		result[name] = record
	}
	return result, total, nil
}

func hashSource(dir *os.Root, name string) (inspectionFile, error) {
	file, err := dir.Open(name)
	if err != nil {
		return inspectionFile{}, err
	}
	info, err := file.Stat()
	if err != nil || !info.Mode().IsRegular() || singleLink(file) != nil {
		return inspectionFile{}, errors.Join(ErrUnsafePath, err, file.Close())
	}
	sum := sha256.New()
	count, err := io.Copy(sum, file)
	current, statErr := dir.Lstat(name)
	if err = errors.Join(err, statErr, file.Close()); err != nil || count != info.Size() || !unchangedAdmissionFile(info, current) {
		return inspectionFile{}, errors.Join(ErrExternal, err)
	}
	return inspectionFile{Path: name, Bytes: count, SHA256: hex.EncodeToString(sum.Sum(nil)), info: info}, nil
}

func verifyColdCopy(dir *os.Root, expected map[string]inspectionFile) error {
	for name, proof := range expected {
		if name == serverKeyPath {
			continue
		}
		actual, err := hashSource(dir, name)
		if err != nil || proof.SHA256 != actual.SHA256 || proof.Bytes != actual.Bytes {
			return errors.Join(ErrExternal, err)
		}
	}
	return nil
}
