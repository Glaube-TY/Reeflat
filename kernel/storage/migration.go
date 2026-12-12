package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"os"
	"path/filepath"

	"github.com/ncruces/go-sqlite3/driver"
	"github.com/ncruces/go-sqlite3/ext/fts5"
)

var ErrUpgradeFailed = errors.New("workspace_upgrade_failed")

func (r *Root) transferRecords(db *sql.DB, prior *platformDefinition, proof *migrationProof) error {
	tx, err := db.Begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()
	for _, statement := range recordDDL {
		if _, err := tx.Exec(statement); err != nil {
			return err
		}
	}
	for _, key := range prior.moduleKeys() {
		module := prior.modules[key]
		if _, err := tx.Exec("INSERT INTO plugin_contracts VALUES(?,?)", key, string(module.canonical)); err != nil {
			return err
		}
		for _, kind := range module.order {
			source := module.rows[kind]
			target := r.definition.modules[key].rows[kind]
			order := " ORDER BY " + quoteSQL(sqlField(source.spec.idKey))
			rows, err := schemaRows(tx, "SELECT * FROM "+source.source()+order)
			if err != nil {
				return err
			}
			before, err := fingerprintRecords(source, rows)
			if err != nil {
				return err
			}
			for _, item := range rows {
				if err := target.save(context.Background(), tx, item.(map[string]any), nil); err != nil {
					return err
				}
				if r.fail != nil {
					if err := r.fail("migrate-record"); err != nil {
						return err
					}
				}
			}
			copied, err := schemaRows(tx, "SELECT * FROM "+target.source()+order)
			if err != nil {
				return err
			}
			after, err := fingerprintRecords(target, copied)
			if err != nil || before != after {
				return errors.Join(ErrExternal, err)
			}
			proof.Before[source.WireType()] = before
			proof.After[target.WireType()] = after
		}
	}
	for _, key := range prior.moduleKeys() {
		for _, plan := range prior.modules[key].rows {
			if _, err := tx.Exec("DROP TABLE " + quoteSQL(plan.table)); err != nil {
				return err
			}
		}
	}
	if _, err := tx.Exec("UPDATE shared_state_schema_identity SET schema_shape_fingerprint=?,module_descriptions_json='{}' WHERE singleton_key='shared-state'", r.definition.State.Fingerprint); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return err
	}
	return r.setInitialLedgerPolicy(db, true)
}

func (r *Root) upgradeStore(name string, prior *platformDefinition, proof *migrationProof) (resultErr error) {
	file, err := r.databasePath(name)
	if err != nil {
		return err
	}
	db, err := driver.Open(sqliteURI(file, "rw"), fts5.Register)
	if err != nil {
		return err
	}
	defer func() { resultErr = errors.Join(resultErr, db.Close()) }()
	db.SetMaxOpenConns(1)
	for _, statement := range []string{"PRAGMA foreign_keys=OFF", "PRAGMA synchronous=FULL"} {
		if _, err := db.Exec(statement); err != nil {
			return err
		}
	}
	preserved, err := protectedTables(db, name)
	if err != nil {
		return err
	}
	if _, err = db.Exec(bindingDDL); err != nil {
		return err
	}
	if err := r.generation.bind(db, name, 0); err != nil {
		return err
	}
	switch name {
	case "state":
		if err := r.transferRecords(db, prior, proof); err != nil {
			return err
		}
	case "index":
		if _, err := db.Exec("UPDATE index_metadata SET source_shape_fingerprint=? WHERE metadata_key='index'", r.definition.State.Fingerprint); err != nil {
			return err
		}
	case "core":
		var pending bool
		if err := db.QueryRow("SELECT EXISTS(SELECT 1 FROM app_settings WHERE setting_key=?)", syncSwitchKey).Scan(&pending); err != nil || pending {
			return errors.Join(ErrSyncSwitchPending, err)
		}
	}
	if _, err := db.Exec("PRAGMA user_version=3"); err != nil {
		return err
	}
	if err := proof.verifyTables(db, name, preserved); err != nil {
		return err
	}
	if err := r.verifyStoreContents(db, name); err != nil {
		return err
	}
	if _, err := db.Exec("UPDATE store_generation SET committed=1 WHERE role=?", name); err != nil {
		return err
	}
	var busy, total, done int
	if err := db.QueryRow("PRAGMA wal_checkpoint(TRUNCATE)").Scan(&busy, &total, &done); err != nil || busy != 0 || total != done {
		return errors.Join(ErrConflict, err)
	}
	return nil
}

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

func (r *Root) buildGeneration(copyRoot *os.Root, prior *platformDefinition, proof *migrationProof) error {
	for _, name := range databaseNames {
		for _, suffix := range []string{"", "-wal"} {
			file := "database/" + name + ".sqlite" + suffix
			if _, err := copyRoot.Lstat(file); suffix != "" && errors.Is(err, os.ErrNotExist) {
				continue
			}
			input, err := copyRoot.Open(file)
			if err != nil {
				return err
			}
			output, err := r.dir.OpenFile(r.storeFile(name)+suffix, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
			if err != nil {
				return errors.Join(err, input.Close())
			}
			_, err = io.Copy(output, input)
			if err = errors.Join(err, input.Close(), output.Sync(), output.Close()); err != nil {
				return err
			}
		}
		if err := r.upgradeStore(name, prior, proof); err != nil {
			return fmt.Errorf("candidate %s: %w", name, err)
		}
	}
	if err := r.databasePin.synchronize(); err != nil {
		return err
	}
	if r.fail != nil {
		if err := r.fail("verify-generation"); err != nil {
			return err
		}
	}
	if err := r.inspectDatabases(); err != nil {
		return fmt.Errorf("candidate admission: %w", err)
	}
	if !maps.Equal(proof.Before, proof.After) {
		return ErrExternal
	}
	encoded, err := json.Marshal(proof)
	if err != nil {
		return err
	}
	return r.exclusiveWrite(r.storeDirectory()+"/migration.json", encoded)
}

func (r *Root) upgradeWorkspace() error {
	for _, name := range []string{spaceJoinStage, spaceJoinJournal, spaceJoinPrevious} {
		if _, err := r.dir.Lstat(name); !errors.Is(err, os.ErrNotExist) {
			return errors.Join(ErrConflict, err)
		}
	}
	original, err := r.read("reeflat.json", 4096)
	if err != nil {
		return err
	}
	var old generationManifest
	if json.Unmarshal(original, &old) != nil || old.Version != rootFormatVersion {
		return ErrIncompatible
	}
	source, size, err := r.migrationInventory()
	if err != nil {
		return err
	}
	for _, volume := range []string{r.path, os.TempDir()} {
		free, err := availableStorage(volume)
		if err != nil {
			return err
		}
		if free < uint64(size)*4+(64<<20) {
			return ErrInsufficientStorage
		}
	}
	work, err := os.MkdirTemp("", "reeflat-upgrade-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(work)
	target := filepath.Join(work, "cold")
	snapshot, err := r.captureSnapshot(context.Background(), target)
	if err != nil {
		return fmt.Errorf("cold backup: %w", err)
	}
	copyRoot, err := os.OpenRoot(target)
	if err != nil {
		return err
	}
	defer copyRoot.Close()
	if err := verifyColdCopy(copyRoot, source); err != nil {
		return fmt.Errorf("cold comparison: %w", err)
	}
	if r.fail != nil {
		if err := r.fail("after-cold-verification"); err != nil {
			return err
		}
	}
	group, err := newGeneration()
	if err != nil {
		return err
	}
	group.Space, group.Device, group.Core, group.State, group.Created = r.spaceID, r.localDeviceID, r.coreID, r.stateID, old.Created
	candidate := &Root{dir: r.dir, path: r.path, rootPin: r.rootPin, generation: group, nativeSecrets: r.nativeSecrets, fail: r.fail}
	plans := make([]*ModulePlan, 0, len(r.definition.modules))
	for _, module := range r.definition.modules {
		plans = append(plans, module)
	}
	definition, err := universalDefinition(plans)
	if err != nil {
		return err
	}
	if err := candidate.useSchema(definition); err != nil {
		return err
	}
	if err := candidate.newGenerationDirectory(); err != nil {
		return err
	}
	if err := candidate.pinStores(); err != nil {
		return err
	}
	defer func() {
		if candidate.databasePin != nil {
			candidate.databasePin.close()
		}
	}()
	proof := migrationProof{Source: snapshot, Target: group.Generation, Before: map[string]migrationCount{}, After: map[string]migrationCount{}, Protected: map[string]string{}}
	if err := candidate.buildGeneration(copyRoot, r.definition, &proof); err != nil {
		return err
	}
	_, verified, err := candidate.cleanDatabaseImages()
	if err != nil {
		return err
	}
	next, err := candidate.encodeGeneration()
	if err != nil {
		return err
	}
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(original, &fields); err != nil {
		return err
	}
	delete(fields, "joinReceipt")
	if err := json.Unmarshal(next, &fields); err != nil {
		return err
	}
	next, err = json.Marshal(fields)
	if err != nil || len(next) > 4096 {
		return errors.Join(ErrIncompatible, err)
	}
	if err := candidate.chooseGeneration(next); err != nil {
		return err
	}
	if r.fail != nil {
		if err := r.fail("before-generation-publish"); err != nil {
			return err
		}
	}
	if err := r.verifySource(source); err != nil {
		return err
	}
	if _, err := r.readSnapshot(snapshot.ID, true); err != nil {
		return err
	}
	_, final, err := candidate.cleanDatabaseImages()
	if err != nil || verified != final {
		return errors.Join(ErrExternal, err)
	}
	if err := candidate.inspectDatabases(); err != nil {
		return err
	}
	if err := candidate.publishGeneration(original, next); err != nil {
		return err
	}
	priorPin := r.databasePin
	r.generation, r.definition, r.sharedRows = group, candidate.definition, candidate.sharedRows
	r.databasePin, candidate.databasePin = candidate.databasePin, nil
	r.startupAdmission = &startupAdmission{}
	return priorPin.close()
}
