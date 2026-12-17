package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const generationPurpose = "reeflat-workspace-generation:1"

var ErrInsufficientStorage = errors.New("insufficient_storage")

func (r *Root) FormatVersion() int { return currentFormat }

func (r *Root) SnapshotsSupported() bool { return r.generation != nil }

const generationFolder = "database/generations"
const generationFloor = "database/format-workspace-1"

func (r *Root) checkWorkspaceLayout() error {
	if err := r.verifyGenerationFormat(); err != nil {
		return err
	}
	for _, name := range []string{"database/format-3", ".reeflat-creating", spaceJoinPrevious} {
		if _, err := r.dir.Lstat(name); !errors.Is(err, os.ErrNotExist) {
			return errors.Join(ErrGroupUnproven, err)
		}
	}
	for _, name := range databaseNames {
		for _, suffix := range []string{"", "-wal", "-shm", "-journal"} {
			if _, err := r.dir.Lstat("database/" + name + ".sqlite" + suffix); !errors.Is(err, os.ErrNotExist) {
				return errors.Join(ErrGroupUnproven, err)
			}
		}
	}
	for _, name := range []string{cleanAdmissionPath, admissionSealPath} {
		if _, err := r.admissionSeal(name); err != nil && !errors.Is(err, os.ErrNotExist) {
			return err
		}
	}
	return nil
}

func (r *Root) rememberGenerationFormat() error {
	if _, err := r.dir.Lstat(generationFloor); errors.Is(err, os.ErrNotExist) {
		return r.exclusiveWrite(generationFloor, nil)
	} else if err != nil {
		return err
	}
	return r.verifyGenerationFormat()
}

func (r *Root) verifyGenerationFormat() error {
	marker, err := r.read(generationFloor, 256)
	if err != nil || len(marker) != 0 && string(marker) != rootFormat {
		return errors.Join(ErrGroupUnproven, err)
	}
	return nil
}

type storeGeneration struct {
	Features storeFeatures `json:"requiredFeatures,omitempty"`

	Format      string `json:"format"`
	Version     int    `json:"formatVersion"`
	Created     string `json:"createdAt"`
	Generation  string `json:"generation"`
	Group       string `json:"storeGroupId"`
	Space       string `json:"spaceId"`
	Device      string `json:"deviceId"`
	Core        string `json:"coreId"`
	State       string `json:"stateId"`
	JoinReceipt string `json:"joinReceipt,omitempty"`
}

type generationManifest struct {
	storeGeneration
	Seal []byte `json:"seal,omitempty"`
}

func newGeneration() (*storeGeneration, error) {
	id, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	group, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	return &storeGeneration{Format: rootFormat, Version: currentFormat, Generation: id, Group: group}, nil
}

func (r *Root) storeDirectory() string {
	return generationFolder + "/" + r.generation.Generation
}

func (r *Root) storeFile(name string) string { return r.storeDirectory() + "/" + name + ".sqlite" }

func (r *Root) useSchema(definition *platformDefinition) error {
	adapters, err := platformSharedAdapters(definition)
	if err != nil {
		return err
	}
	r.definition = definition
	r.sharedRows = make(map[string]sharedRowAdapter, len(adapters))
	for _, adapter := range adapters {
		r.sharedRows[adapter.wireType] = adapter
	}
	return nil
}

func (r *Root) newGenerationDirectory() error {
	if err := r.ensureDirectory(generationFolder); err != nil {
		return err
	}
	if err := r.dir.Mkdir(r.storeDirectory(), 0700); err != nil {
		return err
	}
	return errors.Join(r.synchronizeDirectory("database"), r.synchronizeDirectory(generationFolder))
}

func (r *Root) pinStores() error {
	if err := r.check(r.storeDirectory(), false); err != nil {
		return err
	}
	pin, err := pinDirectory(filepath.Join(r.path, filepath.FromSlash(r.storeDirectory())), true)
	if err != nil {
		return err
	}
	r.databasePin = pin
	return r.verifyDirectoryPins()
}

func (g *storeGeneration) bind(db interface {
	Exec(string, ...any) (sql.Result, error)
}, name string, committed int) error {
	_, err := db.Exec("INSERT INTO store_generation VALUES(?,?,?,?,?,?,?,?)", name, g.Space, g.Device, g.Generation, g.Group, g.Core, g.State, committed)
	return err
}

func (g *storeGeneration) verify(db *sql.DB, name string) error {
	var valid bool
	err := db.QueryRow(`SELECT count(*)=1 AND count(*) FILTER (WHERE role=? AND space_id=? AND device_id=? AND generation=? AND store_group_id=? AND core_id=? AND state_id=? AND committed=1)=1 FROM store_generation`, name, g.Space, g.Device, g.Generation, g.Group, g.Core, g.State).Scan(&valid)
	if err != nil || !valid {
		return errors.Join(ErrGroupUnproven, err)
	}
	return nil
}

func (r *Root) encodeGeneration() ([]byte, error) {
	manifest := generationManifest{storeGeneration: *r.generation}
	if r.nativeSecrets == nil {
		return nil, ErrGroupUnproven
	}
	source, err := json.Marshal(r.generation)
	if err != nil {
		return nil, err
	}
	manifest.Seal, err = r.nativeSecrets.Protect(context.Background(), source, generationPurpose)
	if err != nil || len(manifest.Seal) == 0 {
		return nil, errors.Join(ErrGroupUnproven, err)
	}
	return json.Marshal(manifest)
}

func (r *Root) chooseGeneration(source []byte) error {
	if err := validateManifest(source); err != nil {
		return err
	}
	var manifest generationManifest
	if err := json.Unmarshal(source, &manifest); err != nil {
		return ErrIncompatible
	}
	if manifest.Format != rootFormat || manifest.Version != currentFormat {
		return ErrUnsupportedFormat
	}
	g := manifest.storeGeneration
	identifiers := make(map[string]bool)
	for _, id := range []string{g.Generation, g.Group, g.Core, g.State, g.Space, g.Device} {
		if !contract.IsID(id) || identifiers[id] {
			return ErrGroupUnproven
		}
		identifiers[id] = true
	}
	if r.generation != nil && *r.generation != g {
		return ErrGroupUnproven
	}
	if r.nativeSecrets == nil || len(manifest.Seal) == 0 {
		return ErrGroupUnproven
	}
	plain, err := r.nativeSecrets.Unprotect(context.Background(), manifest.Seal, generationPurpose)
	if err != nil {
		return errors.Join(ErrGroupUnproven, err)
	}
	expected, err := json.Marshal(g)
	if err != nil || !bytes.Equal(plain, expected) {
		return ErrGroupUnproven
	}
	if r.generation != nil {
		return nil
	}
	if g.Features.Sparse() {
		if err := r.useSparseSchema(); err != nil {
			return err
		}
	}
	r.generation = &g
	return nil
}

func (r *Root) missingGeneration() error {
	if err := r.check(generationFolder, false); err != nil || r.nativeSecrets == nil {
		return ErrGroupUnproven
	}
	for _, name := range []string{spaceJoinJournal, spaceJoinStage} {
		if _, err := r.dir.Lstat(name); !errors.Is(err, os.ErrNotExist) {
			return ErrGroupUnproven
		}
	}
	proof, ok := r.readCleanSeal()
	if !ok || len(proof.Original) == 0 || digest(proof.Original) != proof.Manifest || r.chooseGeneration(proof.Original) != nil || r.generation == nil {
		return ErrGroupUnproven
	}
	return nil
}

func (r *Root) initializeGeneration(now time.Time, core, state string) error {
	if err := r.readDeviceIdentity(r.db["core"]); err != nil {
		return err
	}
	g := r.generation
	g.Space, g.Device, g.Core, g.State = r.spaceID, r.localDeviceID, core, state
	g.Created = now.Truncate(time.Microsecond).Format("2006-01-02T15:04:05.000000Z")
	for _, name := range databaseNames {
		if err := g.bind(r.db[name], name, 1); err != nil {
			return err
		}
	}
	if err := r.setInitialLedgerPolicy(r.db["state"]); err != nil {
		return err
	}
	encoded, err := r.encodeGeneration()
	if err != nil {
		return err
	}
	if err := r.databasePin.synchronize(); err != nil {
		return err
	}
	return r.exclusiveWrite("reeflat.json", encoded)
}

func (r *Root) publishGeneration(previous, next []byte, phase *coldStage) error {
	if err := r.verifyDirectoryPins(); err != nil {
		return err
	}
	path := ".reeflat-manifest-" + r.generation.Generation
	if err := r.exclusiveWrite(path, next); err != nil {
		return err
	}
	current, err := r.read("reeflat.json", 4096)
	if err != nil || !bytes.Equal(current, previous) {
		return errors.Join(ErrExternal, err)
	}
	if err = r.dir.Rename(path, "reeflat.json"); err != nil {
		return err
	}
	phase.begin("parent_sync")
	if err = r.synchronizeDirectory("."); err != nil {
		return errors.Join(ErrUnknown, err)
	}
	return nil
}
