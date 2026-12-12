package storage

import (
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"maps"
	"os"
	"strings"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

type migrationCount struct {
	Rows    int    `json:"rows"`
	Deleted int    `json:"deleted"`
	IDs     string `json:"orderedIdHash"`
	Records string `json:"recordHash"`
}

type migrationProof struct {
	Source    Snapshot                  `json:"coldBackup"`
	Target    string                    `json:"generation"`
	Before    map[string]migrationCount `json:"before"`
	After     map[string]migrationCount `json:"after"`
	Protected map[string]string         `json:"preservedTables"`
}

func fingerprintRecords(plan *RowPlan, records []any) (migrationCount, error) {
	result := migrationCount{Rows: len(records)}
	ids, values := sha256.New(), sha256.New()
	for _, item := range records {
		row := item.(map[string]any)
		record, err := plan.EncodeRow(row)
		if err != nil {
			return result, err
		}
		payload, err := contract.CanonicalJSON(record)
		if err != nil {
			return result, err
		}
		if row["deleted_at"] != nil {
			result.Deleted++
		}
		io.WriteString(ids, row[sqlField(plan.spec.idKey)].(string)+"\n")
		values.Write(payload)
		values.Write([]byte{'\n'})
	}
	result.IDs = hex.EncodeToString(ids.Sum(nil))
	result.Records = hex.EncodeToString(values.Sum(nil))
	return result, nil
}

func protectedTables(db *sql.DB, store string) (map[string]string, error) {
	items, err := schemaRows(db, `SELECT name FROM pragma_table_list WHERE schema='main' AND type='table' AND name NOT GLOB 'sqlite_*' ORDER BY name`)
	if err != nil {
		return nil, err
	}
	proofs := map[string]string{}
	for _, item := range items {
		table := item.(map[string]any)["name"].(string)
		if !sqlIdentifier.MatchString(table) {
			return nil, ErrIncompatible
		}
		if table == "store_generation" || table == "shared_state_schema_identity" || table == "index_metadata" || strings.HasPrefix(table, "module_") || table == "plugin_metadata" || table == "plugin_contracts" || table == "plugin_records" || table == "plugin_record_references" || table == "plugin_unique_keys" {
			continue
		}
		rows, err := db.Query("SELECT * FROM " + quoteSQL(table) + " NOT INDEXED")
		if err != nil {
			return nil, err
		}
		columns, err := rows.Columns()
		if err != nil {
			return nil, errors.Join(err, rows.Close())
		}
		hash := sha256.New()
		values, slots := make([]any, len(columns)), make([]any, len(columns))
		for i := range slots {
			slots[i] = &values[i]
		}
		for rows.Next() {
			if err := rows.Scan(slots...); err != nil {
				return nil, errors.Join(err, rows.Close())
			}
			for _, value := range values {
				switch source := value.(type) {
				case []byte:
					fmt.Fprintf(hash, "b%d:", len(source))
					hash.Write(source)
				case string:
					fmt.Fprintf(hash, "s%d:", len(source))
					io.WriteString(hash, source)
				default:
					fmt.Fprintf(hash, "%T:%v\n", value, value)
				}
			}
		}
		if err := errors.Join(rows.Err(), rows.Close()); err != nil {
			return nil, err
		}
		proofs[store+"."+table] = hex.EncodeToString(hash.Sum(nil))
	}
	return proofs, nil
}

func (receipt *migrationProof) verifyTables(db *sql.DB, store string, expected map[string]string) error {
	after, err := protectedTables(db, store)
	if err != nil || !maps.Equal(expected, after) {
		return errors.Join(ErrExternal, err)
	}
	maps.Copy(receipt.Protected, after)
	return nil
}

func (r *Root) migrationInventory() (map[string]inspectionFile, int64, error) {
	files, _, err := r.databaseInspectionFiles()
	if err != nil {
		return nil, 0, err
	}
	files = append(files, "reeflat.json")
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
