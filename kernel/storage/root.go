package storage

import (
	"bytes"
	"context"
	"crypto/rand"
	"database/sql"
	"errors"
	"fmt"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"io"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
)

var (
	ErrUnsafePath   = errors.New("unsafe_path")
	ErrIncompatible = errors.New("incompatible_root")
	ErrForbidden    = errors.New("forbidden")
	ErrConflict     = errors.New("conflict")
	ErrNotFound     = errors.New("not_found")
	ErrUnknown      = errors.New("unknown")
	ErrExternal     = errors.New("external_change")
	ErrRootInUse    = errors.New("root_in_use")

	ErrDirectoryConfirmationRequired = errors.New("directory_confirmation_required")
	ErrUnsupportedFormat             = fmt.Errorf("unsupported_format: %w", ErrIncompatible)
)

const fixtureMarker = "Reeflat isolated Go migration fixture; format 1\n"

// Root is private storage authority, never a plugin SDK object.
type Root struct {
	rotation        snapshotRotation
	UpdateGate      UpdateGate
	indexWorkers    sync.WaitGroup
	cancelIndex     context.CancelFunc
	recoveryOffline bool
	mu              sync.Mutex
	attachments     sparseStorage
	sharedWrites    sync.Mutex
	peerWork        sync.Mutex

	path        string
	dir         *os.Root
	lock        *os.File
	deviceUse   io.Closer
	rootPin     *directoryPin
	databasePin *directoryPin
	db          map[string]*sql.DB
	closed      atomic.Bool
	trackWrites atomic.Bool
	savedAt     atomic.Int64

	generation    *storeGeneration
	definition    *platformDefinition
	coreID        string
	stateID       string
	spaceID       string
	localDeviceID string
	sharedRows    map[string]sharedRowAdapter
	projection    atomic.Pointer[ProjectionContract]
	nativeSecrets platform.SecretProtector
	joinIdentity  *spaceJoinPlan

	publicationIO      chan struct{}
	recordGroups       syncGroupControl
	fileGroups         syncGroupControl
	stateConnection    atomic.Uint64
	runtimeConnection  atomic.Uint64
	projectionRevision atomic.Uint64
	projectionQuota    atomic.Pointer[projectionTotals]
	installations      atomic.Pointer[installationSnapshot]
	coreRevision       atomic.Uint64
	startupAdmission   *startupAdmission
	sealOnClose        bool

	stateCookie        int64
	pluginEpochs       map[string]*atomic.Uint64
	fileIndex          *fileIndexState
	fileCollections    map[string]fileCollectionObservation
	flexibleIndex      *flexibleRecordIndex
	managedGraphCookie *journalValidation
	stateSignals       map[chan []SyncStateEvent]struct{}
	stateGeneration    uint64
	syncSwitch         atomic.Pointer[SyncSwitchPlan]
	syncModeChanged    atomic.Bool

	conflictEpoch int64
	conflictCount int64

	// Tests inject failures at real cross-resource commit boundaries.
	fail func(string) error
}

var isolatedSecrets = sync.OnceValues(func() (platform.SecretProtector, error) {
	if native := platform.NewSecretProtector(); native != nil {
		return native, nil
	}
	key := make([]byte, 32)
	defer clear(key)
	rand.Read(key)
	return platform.NewAESSecretProtector(key)
})

// OpenIsolated is the explicitly marked validation entry point; ordinary spaces use Open.
func OpenIsolated(directory string, create bool, modules ...*ModulePlan) (*Root, error) {
	secrets, err := isolatedSecrets()
	if err != nil {
		return nil, err
	}
	return OpenIsolatedWithNative(directory, create, secrets, modules...)
}

// OpenIsolatedWithNative supplies host-owned secret protection before cold admission.
func OpenIsolatedWithNative(directory string, create bool, secrets platform.SecretProtector, modules ...*ModulePlan) (*Root, error) {
	return openRoot(directory, create, secrets, true, false, modules...)
}

func Open(directory string, create bool, secrets platform.SecretProtector, modules ...*ModulePlan) (*Root, error) {
	return openRoot(directory, create, secrets, false, false, modules...)
}

type rootOpenOptions struct {
	sparse                       bool
	fail                         func(string) error
	create, fixture, inspectOnly bool
	workspace                    *WorkspaceIntent
	identity                     *spaceJoinPlan
}

func openRoot(directory string, create bool, secrets platform.SecretProtector, fixture, inspectOnly bool, modules ...*ModulePlan) (*Root, error) {
	return openRootWithOptions(directory, secrets, rootOpenOptions{create: create, fixture: fixture, inspectOnly: inspectOnly}, modules...)
}

func openRootWithOptions(directory string, secrets platform.SecretProtector, options rootOpenOptions, modules ...*ModulePlan) (_ *Root, resultErr error) {
	create, fixture, inspectOnly, identity := options.create, options.fixture, options.inspectOnly, options.identity
	if secrets == nil {
		return nil, ErrGroupUnproven
	}
	definition, err := universalDefinition(modules)
	if err != nil {
		return nil, err
	}
	absolute, err := filepath.Abs(directory)
	if err != nil {
		return nil, err
	}
	for current := filepath.Dir(absolute); ; current = filepath.Dir(current) {
		info, err := os.Lstat(current)
		if err != nil || !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
			return nil, ErrUnsafePath
		}
		if !fixture && identity == nil && current != absolute {
			if _, err := os.Lstat(filepath.Join(current, "reeflat.json")); !errors.Is(err, os.ErrNotExist) {
				return nil, ErrUnsafePath
			}
		}
		if filepath.Dir(current) == current {
			break
		}
	}
	createdDirectory := false
	if create {
		if _, err := os.Lstat(absolute); errors.Is(err, os.ErrNotExist) {
			if err := os.Mkdir(absolute, 0700); err != nil {
				return nil, err
			}
			createdDirectory = true
		} else if err != nil {
			return nil, err
		}
	}
	for current := absolute; ; current = filepath.Dir(current) {
		info, err := os.Lstat(current)
		if err != nil || !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
			return nil, ErrUnsafePath
		}
		if filepath.Dir(current) == current {
			break
		}
	}
	dir, err := os.OpenRoot(absolute)
	if err != nil {
		return nil, err
	}
	root := &Root{fail: options.fail, path: absolute, dir: dir, db: make(map[string]*sql.DB), nativeSecrets: secrets, joinIdentity: identity}
	root.startupAdmission = &startupAdmission{}
	defer func() {
		root.startupAdmission = nil
		if resultErr != nil {
			root.Close()
		}
	}()
	if err := root.useSchema(definition); err != nil {
		return nil, err
	}
	root.rootPin, err = pinDirectory(absolute, true)
	if err != nil {
		return nil, err
	}
	if createdDirectory {
		parent, err := pinDirectory(filepath.Dir(absolute), true)
		if err != nil {
			return nil, err
		}
		if err := errors.Join(parent.synchronize(), parent.close()); err != nil {
			return nil, err
		}
	}
	var snapshot string
	selected := options.workspace != nil && options.workspace.Selected
	if create {
		snapshot, err = root.newDirectorySnapshot(selected)
		if err != nil {
			return nil, err
		}
		if snapshot != "" {
			if err := root.approve(options.workspace, "initialize"); err != nil {
				return nil, err
			}
			if current, err := root.newDirectorySnapshot(selected); err != nil || current != snapshot {
				return nil, errors.Join(ErrExternal, err)
			}
		}
		if fixture {
			if err := root.exclusiveWrite(".reeflat-migration-fixture", []byte(fixtureMarker)); err != nil {
				return nil, err
			}
		}
	}
	repairManifest := false
	if fixture {
		marker, err := root.read(".reeflat-migration-fixture", 1024)
		if err != nil || string(marker) != fixtureMarker {
			return nil, ErrIncompatible
		}
	} else if !create {
		if _, err := dir.Lstat(".reeflat-migration-fixture"); !errors.Is(err, os.ErrNotExist) {
			return nil, ErrIncompatible
		}
	}
	if !create {
		manifestErr := root.inspectManifest()
		if manifestErr != nil && !errors.Is(manifestErr, os.ErrNotExist) {
			return nil, manifestErr
		}
		if err := root.checkWorkspaceLayout(); err != nil {
			return nil, err
		}
		if manifestErr != nil {
			if fixture || inspectOnly {
				return nil, manifestErr
			}
			if !selected {
				return nil, ErrGroupUnproven
			}
			if err := root.missingGeneration(); err != nil {
				return nil, err
			}
			if _, dirty, err := root.databaseInspectionFiles(); err != nil || dirty {
				return nil, ErrGroupUnproven
			}
			repairManifest = true
			root.startupAdmission = nil
		}
		if !inspectOnly && options.sparse != root.generation.Features.Sparse() {
			return nil, ErrUnsupportedFormat
		}
		if err := root.checkPendingJoin(); err != nil {
			return nil, err
		}
	}
	if err := root.check(".kernel.lock", true); err != nil {
		return nil, err
	}
	lockFlags := os.O_RDWR
	if create {
		lockFlags |= os.O_CREATE | os.O_EXCL
	} else if !repairManifest {
		if _, err := dir.Lstat(".kernel.lock"); errors.Is(err, os.ErrNotExist) {
			if _, dirty, err := root.databaseInspectionFiles(); err != nil || dirty {
				return nil, ErrIncompatible
			}
			if err := root.inspectDatabases(); err != nil {
				return nil, err
			}
			if options.workspace != nil && options.workspace.ExpectedID != "" && options.workspace.ExpectedID != root.spaceID {
				return nil, ErrIdentityLost
			}
			root.startupAdmission = &startupAdmission{}
			lockFlags |= os.O_CREATE | os.O_EXCL
		}
	}
	root.lock, err = dir.OpenFile(".kernel.lock", lockFlags, 0600)
	if err != nil {
		if create && errors.Is(err, os.ErrExist) {
			return nil, ErrRootInUse
		}
		return nil, err
	}
	if err := singleLink(root.lock); err != nil {
		return nil, err
	}
	if err := lockFile(root.lock); err != nil {
		return nil, fmt.Errorf("%w: %w", ErrRootInUse, err)
	}
	if create && !fixture {
		if current, err := root.newDirectorySnapshot(selected); err != nil || current != snapshot {
			return nil, errors.Join(ErrExternal, err)
		}
		if err := root.exclusiveWrite(".reeflat-creating", []byte(rootFormat)); err != nil {
			return nil, err
		}
	}
	for _, name := range []string{"database", "plugins", "themes", "files", "files/.platform", "files/.platform/recovery", "files/.platform/transfers"} {
		if create {
			if err := root.dir.Mkdir(name, 0700); err != nil {
				return nil, err
			}
		}
		if err := root.check(name, false); err != nil {
			if !create && !inspectOnly && (name == "plugins" || name == "themes") && errors.Is(err, os.ErrNotExist) {
				continue
			}
			return nil, err
		}
		if info, err := dir.Stat(name); err != nil || !info.IsDir() {
			return nil, ErrIncompatible
		}
	}
	if _, err := root.dir.Lstat(recoveryMarker); err == nil {
		if err := root.check(recoveryMarker, false); err != nil {
			return nil, err
		}
		root.recoveryOffline = true
	} else if !errors.Is(err, os.ErrNotExist) {
		return nil, err
	}
	if create {
		root.generation, err = newGeneration()
		if err != nil {
			return nil, err
		}
		if options.sparse {
			root.generation.Features = sparseFeatures
			if err = root.useSparseSchema(); err != nil {
				return nil, err
			}
		}
		if err = root.newGenerationDirectory(); err != nil {
			return nil, err
		}
	}
	if err = root.pinStores(); err != nil {
		return nil, err
	}
	if create {
		for _, name := range []string{".", "files", "files/.platform"} {
			if err := root.synchronizeDirectory(name); err != nil {
				return nil, err
			}
		}
	}
	if !create {
		if repairManifest {
			if err := root.recoverManifest(options.workspace); err != nil {
				return nil, err
			}
		}
		if err := root.inspectManifest(); err != nil {
			return nil, err
		}
		// Inspect all stores before allowing any writable connection or journal change.
		var indexImage []byte
		if err := root.inspectDatabases(); err != nil {
			if inspectOnly || repairManifest || fixture || !errors.Is(err, os.ErrNotExist) {
				return nil, err
			}
			root.startupAdmission = nil
			indexImage, err = root.missingIndexImage()
			if err != nil {
				return nil, err
			}
		}
		if options.workspace != nil && options.workspace.ExpectedID != "" && options.workspace.ExpectedID != root.spaceID {
			return nil, ErrIdentityLost
		}
		if inspectOnly {
			return root, nil
		}
		if !fixture {
			if err := root.acquireDeviceUse(); err != nil {
				return nil, err
			}
		}
		if indexImage != nil {
			if err := root.exclusiveWrite(root.storeFile("index"), indexImage); err != nil {
				return nil, err
			}
			if err := root.inspectDatabases(); err != nil {
				return nil, err
			}
		}
		if !fixture {
			if err := root.consumeCleanAdmission(); err != nil {
				return nil, err
			}
		}
	}
	if create {
		for _, name := range databaseNames {
			if err := root.openDatabase(name, true); err != nil {
				return nil, err
			}
		}
		if options.workspace != nil && len(options.workspace.ServerKey) > 0 {
			if err := root.installServerKey(options.workspace.ServerKey); err != nil {
				return nil, err
			}
		}
		if err := root.initializePlatform(!fixture && identity == nil && options.workspace != nil && options.workspace.Welcome); err != nil {
			return nil, err
		}
		root.joinIdentity = nil
		if !fixture {
			if err := root.readDeviceIdentity(root.db["core"]); err != nil {
				return nil, err
			}
			if err := root.acquireDeviceUse(); err != nil {
				return nil, err
			}
		}
	} else {
		connections, err := openIndependentStores(func(name string) (*sql.DB, error) {
			return root.openDatabaseConnection(name, false)
		})
		if err != nil {
			return nil, err
		}
		for index, name := range databaseNames {
			root.db[name] = connections[index]
		}
	}
	if err := root.databasePin.synchronize(); err != nil {
		return nil, err
	}
	if err := root.admitPlatform(); err != nil {
		return nil, err
	}
	if err := root.rememberGenerationFormat(); err != nil {
		return nil, err
	}
	if err := root.loadSyncSwitch(context.Background()); err != nil {
		return nil, err
	}
	if !create && !inspectOnly && !root.recoveryOffline {
		if err := root.applyPendingSpaceJoin(context.Background(), modules...); err != nil {
			return nil, err
		}
	}
	if err := root.flushRetiredFileObjects(context.Background()); err != nil {
		return nil, err
	}
	root.rememberStateAdmission()
	for _, directory := range []string{"database", "files/.platform"} {
		if err := root.markDeviceLocal(directory); err != nil {
			return nil, err
		}
	}
	for _, directory := range []string{"plugins", "themes"} {
		if err := root.ensureDirectory(directory); err != nil {
			return nil, err
		}
		if err := root.unmarkSharedDirectory(directory); err != nil {
			return nil, err
		}
	}
	if create && !fixture {
		if err := dir.Remove(".reeflat-creating"); err != nil {
			return nil, err
		}
		if err := root.synchronizeDirectory("."); err != nil {
			return nil, err
		}
	}
	root.sealOnClose = !fixture && root.nativeSecrets != nil
	return root, nil
}

func (r *Root) acquireDeviceUse() error {
	use, err := lockDevice(digest([]byte(r.spaceID + "\n" + r.localDeviceID)))
	if err != nil {
		return fmt.Errorf("%w: %w", ErrRootInUse, err)
	}
	r.deviceUse = use
	return nil
}

func (r *Root) Path() string {
	return r.path
}

func (r *Root) DeviceID() string { return r.localDeviceID }
func (r *Root) TrackWrites()     { r.trackWrites.Store(true) }
func (r *Root) SavedAt() string  { return strconv.FormatInt(r.savedAt.Load(), 10) }

func (r *Root) SpaceID() string {
	return r.spaceID
}

func (r *Root) Close() error {
	if r.rotation.cancel != nil {
		r.rotation.cancel()
		<-r.rotation.stopped
	}
	r.rotation.mu.Lock()
	defer r.rotation.mu.Unlock()
	r.attachments.gate.Lock()
	defer r.attachments.gate.Unlock()
	r.mu.Lock()
	defer r.mu.Unlock()
	for r.publicationIO != nil {
		done := r.publicationIO
		r.mu.Unlock()
		<-done
		r.mu.Lock()
	}
	if r.closed.Swap(true) {
		return nil
	}
	if r.cancelIndex != nil {
		r.cancelIndex()
	}
	r.mu.Unlock()
	r.indexWorkers.Wait()
	r.mu.Lock()
	for observer := range r.stateSignals {
		close(observer)
	}
	clear(r.stateSignals)
	var failures []error
	if r.flexibleIndex != nil {
		for _, projection := range r.flexibleIndex.scopes {
			if projection.db != nil {
				failures = append(failures, projection.db.Close())
			}
		}
		r.flexibleIndex = nil
	}
	seal := r.prepareCleanAdmission()
	for _, db := range r.db {
		failures = append(failures, db.Close())
	}
	if seal != nil && errors.Join(failures...) == nil {
		r.saveCleanAdmission(*seal)
	}
	if r.lock != nil {
		failures = append(failures, r.lock.Close())
	}
	if r.deviceUse != nil {
		failures = append(failures, r.deviceUse.Close())
	}
	if r.dir != nil {
		failures = append(failures, r.dir.Close())
	}
	for _, pin := range []*directoryPin{r.databasePin, r.rootPin} {
		if pin != nil {
			failures = append(failures, pin.close())
		}
	}
	return errors.Join(failures...)
}

func (r *Root) check(name string, missing bool) error {
	if err := r.verifyDirectoryPins(); err != nil {
		return err
	}
	if name == "" || filepath.IsAbs(name) || strings.ContainsAny(name, "\\:\x00") {
		return ErrUnsafePath
	}
	parts := strings.Split(name, "/")
	for i, part := range parts {
		if part == "" || part == "." || part == ".." {
			return ErrUnsafePath
		}
		info, err := r.dir.Lstat(strings.Join(parts[:i+1], "/"))
		if errors.Is(err, os.ErrNotExist) && missing {
			return nil
		}
		if err != nil {
			return err
		}
		if info.Mode()&os.ModeSymlink != 0 || !info.IsDir() && !info.Mode().IsRegular() {
			return ErrUnsafePath
		}
		if info.Mode().IsRegular() {
			file, err := r.dir.Open(strings.Join(parts[:i+1], "/"))
			if err != nil {
				return err
			}
			err = singleLink(file)
			closeErr := file.Close()
			if err != nil || closeErr != nil {
				return errors.Join(err, closeErr)
			}
		}
	}
	return nil
}

func (r *Root) read(name string, max int64) ([]byte, error) {
	if err := r.check(name, false); err != nil {
		return nil, err
	}
	file, err := r.dir.Open(name)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	if err := singleLink(file); err != nil {
		return nil, err
	}
	content, err := io.ReadAll(io.LimitReader(file, max+1))
	if err != nil || int64(len(content)) > max {
		return nil, errors.Join(err, errors.New("file_limit_exceeded"))
	}
	return content, nil
}

func (r *Root) exclusiveWrite(name string, content []byte) (resultErr error) {
	if err := r.check(name, true); err != nil {
		return err
	}
	parent, err := pinDirectory(filepath.Join(r.path, filepath.Dir(filepath.FromSlash(name))), true)
	if err != nil {
		return err
	}
	defer func() { resultErr = errors.Join(resultErr, parent.close()) }()
	if err := r.check(name, true); err != nil {
		return err
	}
	file, err := r.dir.OpenFile(name, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		return err
	}
	if err := singleLink(file); err != nil {
		file.Close()
		return err
	}
	_, writeErr := io.Copy(file, bytes.NewReader(content))
	syncErr := file.Sync()
	if err := errors.Join(writeErr, syncErr, file.Close()); err != nil {
		return err
	}
	if r.fail != nil {
		if err := r.fail("directory-sync"); err != nil {
			return err
		}
	}
	return parent.synchronize()
}

func (r *Root) verifyDirectoryPins() error {
	pin := r.rootPin
	if r.databasePin != nil {
		// The database pin also holds every ancestor of the Root.
		pin = r.databasePin
	}
	if err := pin.verify(); err != nil {
		return err
	}
	held, err := r.rootPin.file().Stat()
	current, currentErr := r.dir.Stat(".")
	if err != nil || currentErr != nil || !os.SameFile(held, current) {
		return ErrUnsafePath
	}
	if r.databasePin != nil {
		depth := 2 + strings.Count(r.storeDirectory(), "/")
		if len(pin.nodes) < depth || !os.SameFile(held, pin.nodes[len(pin.nodes)-depth].identity) {
			return ErrUnsafePath
		}
		held = pin.nodes[len(pin.nodes)-1].identity
		current, currentErr = r.dir.Stat(r.storeDirectory())
		if currentErr != nil || !os.SameFile(held, current) {
			return ErrUnsafePath
		}
	}
	return nil
}

func (r *Root) synchronizeDirectory(name string) (resultErr error) {
	if err := r.verifyDirectoryPins(); err != nil {
		return err
	}
	pin, err := pinDirectory(filepath.Join(r.path, filepath.FromSlash(name)), true)
	if err != nil {
		return err
	}
	defer func() { resultErr = errors.Join(resultErr, pin.close()) }()
	if err := r.verifyDirectoryPins(); err != nil {
		return err
	}
	return pin.synchronize()
}

func (r *Root) ensureDirectory(name string) (resultErr error) {
	if err := r.check(name, true); err != nil {
		return err
	}
	if info, err := r.dir.Lstat(name); err == nil {
		if !info.IsDir() {
			return ErrIncompatible
		}
		return nil
	} else if !errors.Is(err, os.ErrNotExist) {
		return err
	}
	parent, err := pinDirectory(filepath.Join(r.path, filepath.Dir(filepath.FromSlash(name))), true)
	if err != nil {
		return err
	}
	defer func() { resultErr = errors.Join(resultErr, parent.close()) }()
	if err := r.check(name, true); err != nil {
		return err
	}
	created := false
	if err := r.dir.Mkdir(name, 0700); err == nil {
		created = true
	} else if !errors.Is(err, os.ErrExist) {
		return err
	}
	if err := r.check(name, false); err != nil {
		return err
	}
	info, err := r.dir.Stat(name)
	if err != nil || !info.IsDir() {
		return ErrUnsafePath
	}
	if created {
		return parent.synchronize()
	}
	return nil
}
