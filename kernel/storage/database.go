package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"sync"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/ncruces/go-sqlite3/driver"
	"github.com/ncruces/go-sqlite3/ext/fts5"
)

func sqliteURI(file, mode string) string {
	path := url.URL{Path: filepath.ToSlash(file)}
	return "file:" + path.EscapedPath() + "?" + url.Values{"mode": {mode}}.Encode()
}

func (r *Root) databasePath(name string) (string, error) {
	if r.definition.Stores[name] == nil {
		return "", ErrIncompatible
	}
	relative := r.storeFile(name)
	for _, suffix := range []string{"", "-wal", "-shm", "-journal"} {
		if err := r.check(relative+suffix, true); err != nil {
			return "", err
		}
	}
	return filepath.Join(r.path, filepath.FromSlash(relative)), nil
}

func (r *Root) inspectDatabaseConnection(name string) (*sql.DB, error) {
	file, err := r.databasePath(name)
	if err != nil {
		return nil, err
	}
	// Dirty stores are admitted only through inspectDatabases and its protected recovery copy.
	for _, suffix := range []string{"-wal", "-shm", "-journal"} {
		if _, err := r.dir.Lstat(r.storeFile(name) + suffix); !errors.Is(err, os.ErrNotExist) {
			return nil, errors.Join(ErrIncompatible, err)
		}
	}
	// Even mode=ro can create WAL sidecars; only inspect a journal-free database as immutable.
	db, err := r.openSQLite(name, sqliteURI(file, "ro")+"&immutable=1")
	if err != nil {
		return nil, err
	}
	db.SetMaxOpenConns(1)
	if err := r.verifyStore(db, name); err != nil {
		return nil, errors.Join(err, db.Close())
	}
	return db, nil
}

func openIndependentStores(connect func(string) (*sql.DB, error)) ([4]*sql.DB, error) {
	var connections [4]*sql.DB
	var failures [4]error
	var opening sync.WaitGroup
	for index, name := range databaseNames {
		opening.Go(func() {
			connections[index], failures[index] = connect(name)
		})
	}
	opening.Wait()
	if err := errors.Join(failures[:]...); err != nil {
		for _, connection := range connections {
			if connection != nil {
				err = errors.Join(err, connection.Close())
			}
		}
		return [4]*sql.DB{}, err
	}
	return connections, nil
}

func (r *Root) openDatabase(name string, create bool) error {
	db, err := r.openDatabaseConnection(name, create)
	if err == nil {
		r.db[name] = db
	}
	return err
}

func (r *Root) openDatabaseConnection(name string, create bool) (_ *sql.DB, resultErr error) {
	file, err := r.databasePath(name)
	if err != nil {
		return nil, err
	}
	mode := "rw"
	if create {
		mode = "rwc"
	}
	db, err := r.openSQLite(name, sqliteURI(file, mode))
	if err != nil {
		return nil, err
	}
	defer func() {
		if resultErr != nil {
			resultErr = errors.Join(resultErr, db.Close())
		}
	}()
	db.SetMaxOpenConns(1)
	if err := requireOpenStore(db); err != nil {
		return nil, err
	}
	for _, pragma := range []string{"PRAGMA foreign_keys=ON", "PRAGMA recursive_triggers=ON",
		"PRAGMA journal_mode=WAL", "PRAGMA synchronous=FULL", "PRAGMA busy_timeout=1000"} {
		if _, err := db.Exec(pragma); err != nil {
			return nil, err
		}
	}
	if create {
		if err := r.initializeStore(db, name); err != nil {
			return nil, err
		}
	}
	if startup := r.startupAdmission; startup != nil && startup.cleanFiles != nil {
		if !r.cleanStoreUnchanged(name, startup.cleanFiles) {
			return nil, ErrExternal
		}
	} else if create || r.inspectedStoreImage(name) == "" {
		if err := r.verifyStore(db, name); err != nil {
			return nil, err
		}
	}
	return db, nil
}

func (r *Root) initializeStore(db *sql.DB, name string) error {
	tx, err := db.Begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()
	for _, statement := range r.definition.Stores[name].Statements {
		if _, err := tx.Exec(statement); err != nil {
			return err
		}
	}
	if _, err := tx.Exec("PRAGMA user_version=" + strconv.Itoa(r.storeVersion())); err != nil {
		return err
	}
	return tx.Commit()
}

func (r *Root) verifyStore(db *sql.DB, name string) error {
	if err := requireOpenStore(db); err != nil {
		return err
	}
	return r.verifyStoreContents(db, name)
}

func (r *Root) verifyStoreContents(db *sql.DB, name string) error {
	var version int
	if err := db.QueryRow("PRAGMA user_version").Scan(&version); err != nil {
		return err
	}
	if version != r.storeVersion() {
		return ErrIncompatible
	}
	description, err := schemaDescription(db)
	if err == nil && name == "state" && !bytes.Equal(description, r.definition.Stores[name].canonical) {
		return errStateLayout
	}
	if err != nil || !bytes.Equal(description, r.definition.Stores[name].canonical) {
		return errors.Join(ErrIncompatible, err)
	}
	var integrity string
	if err := db.QueryRow("PRAGMA quick_check").Scan(&integrity); err != nil || integrity != "ok" {
		return errors.Join(ErrIncompatible, err)
	}
	violations, err := schemaRows(db, "PRAGMA foreign_key_check")
	if err != nil || len(violations) != 0 {
		return errors.Join(ErrIncompatible, err)
	}
	return nil
}

func (r *Root) initializePlatform(welcome bool) error {
	coreID, err := contract.NewID()
	if err != nil {
		return err
	}
	stateID, err := contract.NewID()
	if err != nil {
		return err
	}
	now := time.Now().UTC()
	seconds := now.Unix()
	if _, err := r.db["core"].Exec("INSERT INTO core_metadata VALUES('core',?,?)", coreID, seconds); err != nil {
		return err
	}
	tx, err := r.db["state"].Begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if _, err := tx.Exec("INSERT INTO state_metadata VALUES('state',?,1,?,?)", stateID, seconds, seconds); err != nil {
		return err
	}
	if _, err := tx.Exec("INSERT INTO shared_state_schema_identity VALUES('shared-state',?,?)",
		r.definition.State.Fingerprint, r.definition.State.ModuleDescriptionsJSON); err != nil {
		return err
	}
	for _, domain := range append([]string{"platform"}, r.definition.moduleKeys()...) {
		epoch, err := contract.NewID()
		if err != nil {
			return err
		}
		if _, err := tx.Exec("INSERT INTO domain_query_states VALUES(?,?,0)", domain, epoch); err != nil {
			return err
		}
	}
	if r.definition.universal {
		for _, plan := range r.definition.modules {
			if _, err := tx.Exec("INSERT INTO plugin_contracts VALUES(?,?)", plan.key, string(plan.canonical)); err != nil {
				return err
			}
		}
	}
	if welcome {
		if err := initializeWelcomeWorkspace(tx, seconds); err != nil {
			return err
		}
	}
	if err := tx.Commit(); err != nil {
		return err
	}
	if err := r.bindIndex(r.db["index"], stateID, seconds); err != nil {
		return err
	}
	if _, err := r.db["runtime"].Exec("INSERT INTO runtime_metadata VALUES('runtime',1,?,0,'ready',NULL,?)", stateID, seconds); err != nil {
		return err
	}
	if err := r.initializeDeviceIdentity(seconds); err != nil {
		return err
	}
	if r.generation != nil {
		return r.initializeGeneration(now, coreID, stateID)
	}
	return r.writeManifest(now)
}

func (r *Root) bindIndex(db *sql.DB, stateID string, seconds int64) error {
	_, err := db.Exec("INSERT INTO index_metadata VALUES('index',1,?,?,'bound',?)", stateID, r.definition.State.Fingerprint, seconds)
	return err
}

func (r *Root) missingIndexImage() ([]byte, error) {
	for _, suffix := range []string{"", "-wal", "-shm", "-journal"} {
		if _, err := r.dir.Lstat(r.storeFile("index") + suffix); !errors.Is(err, os.ErrNotExist) {
			return nil, errors.Join(ErrIncompatible, err)
		}
	}
	for _, name := range []string{"core", "state", "runtime"} {
		db, err := r.inspectDatabaseConnection(name)
		if err != nil {
			return nil, err
		}
		if err := errors.Join(r.verifyStoreMetadata(db, name), db.Close()); err != nil {
			return nil, err
		}
	}
	index, err := driver.Open(":memory:", fts5.Register)
	if err != nil {
		return nil, err
	}
	defer index.Close()
	index.SetMaxOpenConns(1)
	if err := r.initializeStore(index, "index"); err != nil {
		return nil, err
	}
	if err := r.bindIndex(index, r.stateID, time.Now().Unix()); err != nil {
		return nil, err
	}
	if r.generation != nil {
		if err := r.generation.bind(index, "index", 1); err != nil {
			return nil, err
		}
	}
	if err := r.verifyStoreContents(index, "index"); err != nil {
		return nil, err
	}
	return sqliteImage(index)
}

func (r *Root) writeManifest(now time.Time) error {
	manifest, err := json.Marshal(map[string]any{
		"format": rootFormat, "formatVersion": rootFormatVersion,
		"createdAt": now.Truncate(time.Microsecond).Format("2006-01-02T15:04:05.000000Z"),
	})
	if err != nil {
		return err
	}
	return r.exclusiveWrite("reeflat.json", manifest)
}

func (r *Root) verifyStoreMetadata(db *sql.DB, name string) error {
	if r.generation != nil {
		if err := r.generation.verify(db, name); err != nil {
			return err
		}
	}
	switch name {
	case "core":
		if startup := r.startupAdmission; startup != nil && db == r.db["core"] && startup.writableCoreMatches {
			startup.coreReused = true
			return nil
		}
		var id string
		rows, err := schemaRows(db, "SELECT * FROM core_metadata")
		if err != nil || len(rows) != 1 {
			return ErrIncompatible
		}
		row := rows[0].(map[string]any)
		id, _ = row["database_id"].(string)
		if row["metadata_key"] != "core" || !contract.IsID(id) {
			return ErrIncompatible
		}
		r.coreID = id
		if err := r.readDeviceIdentity(db); err != nil {
			return err
		}
		if g := r.generation; g != nil && (g.Core != id || g.Space != r.spaceID || g.Device != r.localDeviceID) {
			return ErrGroupUnproven
		}
		if err := validateDeviceLayouts(db); err != nil {
			return err
		}
		if err := validateAccountSessionEnvelopes(db, r.localDeviceID); err != nil {
			return err
		}
		if err := validateAccountProofEnvelopes(db, r.localDeviceID); err != nil {
			return err
		}
	case "state":
		rows, err := schemaRows(db, "SELECT * FROM state_metadata")
		if err != nil || len(rows) != 1 {
			return ErrIncompatible
		}
		row := rows[0].(map[string]any)
		id, _ := row["database_id"].(string)
		if row["metadata_key"] != "state" || !contract.IsID(id) || id == r.coreID || row["shared_state_schema_version"] != int64(1) {
			return ErrIncompatible
		}
		r.stateID = id
		if g := r.generation; g != nil {
			if g.State != id {
				return ErrGroupUnproven
			}
			if err := r.loadRecordContracts(db); err != nil {
				return err
			}
			if err := r.verifyRecordConstraints(db); err != nil {
				return err
			}
		}
		identity, err := schemaRows(db, "SELECT * FROM shared_state_schema_identity")
		if err != nil || len(identity) != 1 {
			return ErrIncompatible
		}
		value := identity[0].(map[string]any)
		if value["singleton_key"] != "shared-state" || value["schema_shape_fingerprint"] != r.definition.State.Fingerprint ||
			value["module_descriptions_json"] != r.definition.State.ModuleDescriptionsJSON {
			return ErrIncompatible
		}
		queryStates, err := schemaRows(db, "SELECT * FROM domain_query_states")
		if err != nil || len(queryStates) != 1+len(r.definition.modules) {
			return ErrIncompatible
		}
		for _, raw := range queryStates {
			queryState := raw.(map[string]any)
			domain, _ := queryState["domain_key"].(string)
			queryEpoch, _ := queryState["context_epoch"].(string)
			queryRevision, revisionOK := sqlInteger(queryState["revision"])
			if domain != "platform" && r.definition.modules[domain] == nil || !contract.IsID(queryEpoch) ||
				!revisionOK || queryRevision < 0 || queryRevision > maxSafeInteger {
				return ErrIncompatible
			}
		}
		if reused, err := r.reuseStateInspection(db); reused || err != nil {
			return err
		}
		if startup := r.startupAdmission; startup != nil && startup.checkingState != "" {
			if reused, err := r.admitSealedState(db, startup.checkingState); reused || err != nil {
				startup.sealed = reused
				return err
			}
		}
		if err := r.validateLocalReceipts(db); err != nil {
			return err
		}
		if err := r.validateManagedGraph(db); err != nil {
			return err
		}
		if err := r.verifyImmutableFileClosure(db); err != nil {
			return err
		}
	case "index", "runtime":
		rows, err := schemaRows(db, "SELECT * FROM "+name+"_metadata")
		if err != nil || len(rows) != 1 {
			return ErrIncompatible
		}
		row := rows[0].(map[string]any)
		if row["metadata_key"] != name || row["source_state_database_id"] != r.stateID ||
			row[name+"_schema_version"] != int64(1) {
			return ErrIncompatible
		}
		if name == "runtime" {
			return validateProtectedFileInputs(db)
		}
		if row["source_shape_fingerprint"] != r.definition.State.Fingerprint || row["status"] != "bound" {
			return ErrIncompatible
		}
	}
	return nil
}

func (r *Root) admitPlatform() error {
	if err := r.inspectManifest(); err != nil {
		return err
	}
	return r.admitPlatformStores()
}

func (r *Root) admitPlatformStores() error {
	if startup := r.startupAdmission; startup != nil && startup.cleanFiles != nil {
		db := r.db["state"]
		if err := r.verifyImmutableFileClosure(db); err != nil {
			return err
		}
		proof, err := r.journalValidationState(context.Background(), db)
		if err != nil {
			return err
		}
		r.managedGraphCookie, r.stateCookie = &proof, proof.schemaVersion
		return nil
	}
	for _, name := range []string{"core", "state", "index", "runtime"} {
		db := r.db[name]
		if prior := r.inspectedStoreImage(name); prior != "" {
			matches := prior == inspectionImage(db)
			if !matches {
				if err := r.verifyStore(db, name); err != nil {
					return err
				}
			}
			if name == "core" {
				r.startupAdmission.writableCoreMatches = matches
			} else {
				r.startupAdmission.writableStateMatches = matches
			}
		}
		if err := r.verifyStoreMetadata(db, name); err != nil {
			return err
		}
	}
	return r.db["state"].QueryRow("PRAGMA schema_version").Scan(&r.stateCookie)
}

func (r *Root) inspectManifest() error {
	manifest, err := r.read("reeflat.json", 4096)
	if err != nil {
		return err
	}
	return r.chooseGeneration(manifest)
}

func validateManifest(manifest []byte) error {
	var value map[string]any
	if contract.Decode(manifest, &value) != nil || value["format"] != rootFormat {
		return ErrIncompatible
	}
	version, ok := value["formatVersion"].(json.Number)
	if !ok {
		return ErrIncompatible
	}
	format, err := version.Int64()
	if err != nil || format < 1 {
		return ErrIncompatible
	}
	if format != rootFormatVersion && format != currentFormat {
		return ErrUnsupportedFormat
	}
	if features, present := value["requiredFeatures"]; present {
		list, ok := features.([]any)
		if !ok || len(list) > 0 {
			return ErrUnsupportedFormat
		}
	}
	created, ok := value["createdAt"].(string)
	if !ok {
		return ErrIncompatible
	}
	if _, err := time.Parse(time.RFC3339Nano, created); err != nil {
		return ErrIncompatible
	}
	return nil
}
