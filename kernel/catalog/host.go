// Package catalog connects the retained installation selection to one Broker directory.
package catalog

import (
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"runtime"
	"slices"
	"strings"
	"sync"
	"sync/atomic"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/agent"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/lanpeer"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
	"github.com/Glaube-TY/Reeflat/kernel/syncpeer"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type Host struct {
	syncMetrics       syncv1.Metrics
	syncProgress      atomic.Pointer[syncProgress]
	agent             *agent.Service
	backend           string
	safety            *launchSafety
	startup           startupTask
	settings          extensionSettings
	trusted           atomic.Bool
	loadBuiltins      func() []*contract.PackageEnvelope
	activated         atomic.Bool
	faults            map[string]extensionFailure
	unavailable       map[string]*contract.PluginDeclaration
	extensionIssues   map[string]string
	extensionStamp    string
	system            platform.System
	secrets           platform.SecretProtector
	account           *account.Client
	accountMu         sync.Mutex
	accountBrowser    *accountBrowserFlow
	accountLimit      *accountLoginLimit
	syncAccount       atomic.Pointer[syncAccountAccess]
	hubHost           *embeddedHubHost
	lanLife           context.Context
	lanCancel         context.CancelFunc
	syncService       atomic.Pointer[syncAuthority]
	syncClientRunning atomic.Bool
	coldPending       atomic.Bool
	updateMu          sync.Mutex
	syncWake          chan struct{}
	syncNetworkMu     sync.Mutex
	spaceJoinMu       sync.Mutex
	syncLinkCancel    context.CancelFunc
	syncRoute         atomic.Pointer[syncRouteStatus]
	relay             *relayRuntime
	peerAddress       atomic.Pointer[syncpeer.LANAddress]
	peerHandler       atomic.Pointer[lanpeer.Server]
	root              *storage.Root
	apiAccess         *storage.PluginAPIAccess
	device            string
	directory         *broker.Directory
	mu                sync.Mutex
	mutation          sync.Mutex
	bindings          map[string]*binding
	bundled           map[string]*contract.PackageEnvelope
	catalogContext    string
	searchKey         string
	engineMu          sync.Mutex
	engine            *runner.Engine
	closed            atomic.Bool
	reminders         notificationState
	controls          []*broker.Registration
	background        *backgroundHub
}
type binding struct {
	host             *Host
	record           *storage.PluginInstallation
	declaration      *contract.PluginDeclaration
	session          *storage.Session
	providers        []*storage.Session
	registration     *broker.Registration
	mu               sync.Mutex
	service          *runner.Service
	life             context.Context
	cancel           context.CancelFunc
	closed           atomic.Bool
	busy             atomic.Int32
	dirty            atomic.Bool
	backgroundFailed atomic.Bool
	failureHandled   atomic.Bool
}

func newHost(ctx context.Context, root *storage.Root, device string, system platform.System, secrets platform.SecretProtector, accountClient *account.Client) (*Host, error) {
	current, err := contract.NewID()
	if err != nil {
		return nil, err
	}
	backend := platform.Backend(ctx)
	if backend == "" {
		backend = runtime.GOOS
	}
	h := &Host{backend: backend, root: root, device: device, system: system, secrets: secrets, account: accountClient, directory: broker.NewDirectory(), bindings: make(map[string]*binding), bundled: make(map[string]*contract.PackageEnvelope), catalogContext: current, syncWake: make(chan struct{}, 1), relay: &relayRuntime{}}
	root.SetEntitlementAuthority(accountClient)
	h.directory.UpdateGate = &root.UpdateGate
	h.searchKey = rand.Text()
	h.safety = launchSafetyFrom(ctx)
	h.startupStage("kernel", 0, "")
	h.settings, _ = ctx.Value(extensionSettingsKey{}).(extensionSettings)
	if status, err := h.trustPreference(ctx, "", ""); err == nil {
		h.trusted.Store(status.Value == "trusted")
	}
	h.faults = make(map[string]extensionFailure)
	h.unavailable = make(map[string]*contract.PluginDeclaration)
	h.agent = agent.New(root.AgentStorage(device), secrets, agentDomain{h}, current)
	h.background = newBackgroundHub(h)
	h.lanLife, h.lanCancel = context.WithCancel(context.Background())
	if accountClient != nil && secrets != nil {
		if stored, err := root.ReadAccountSession(ctx, secrets, accountClient.Origin()); err == nil {
			h.setSyncAccount(stored.Session)
		}
	}
	return h, nil
}

func (h *Host) ConfigureOutbound(directory string, system platform.NetworkProxy) {
	h.agent.ConfigureOutbound(directory, system)
}

func New(ctx context.Context, root *storage.Root, device string, bundled ...*contract.PackageEnvelope) (*Host, error) {
	return NewWithSystem(ctx, root, device, nil, bundled...)
}

func NewWithSystem(ctx context.Context, root *storage.Root, device string, system platform.System, bundled ...*contract.PackageEnvelope) (*Host, error) {
	return NewWithNative(ctx, root, device, system, platform.NewSecretProtector(), bundled...)
}

func NewWithNative(ctx context.Context, root *storage.Root, device string, system platform.System, secrets platform.SecretProtector, bundled ...*contract.PackageEnvelope) (*Host, error) {
	return NewWithAccount(ctx, root, device, system, secrets, nil, bundled...)
}

func NewWithAccount(ctx context.Context, root *storage.Root, device string, system platform.System, secrets platform.SecretProtector, accountClient *account.Client, bundled ...*contract.PackageEnvelope) (*Host, error) {
	if err := root.RequireRuntime(); err != nil {
		return nil, err
	}
	host, err := newHost(ctx, root, device, system, secrets, accountClient)
	if err != nil {
		return nil, err
	}
	access, err := root.ReadPluginAPIAccess(ctx, device)
	if err != nil {
		host.Close()
		return nil, err
	}
	host.apiAccess = &access
	if err := root.RecoverNotifications(ctx); err != nil {
		host.Close()
		return nil, err
	}
	host.SetBuiltinLoader(func() []*contract.PackageEnvelope { return bundled })
	host.root.SetProjectionContract(&storage.ProjectionContract{BeginReplay: beginProjectionReplay, Local: host.validateLocalProjection, Available: host.projectionAvailable, Describe: host.describeProjection, EditField: host.editField, BlockDependents: host.blockDependents, PairFile: host.transferCandidate, PairKeys: transferAccountKeys, CheckPair: checkTransferPair})
	if err := host.registerControl(); err != nil {
		host.Close()
		return nil, err
	}
	if host.safety == nil {
		if err := host.ActivateExtensions(ctx); err != nil {
			host.Close()
			return nil, err
		}
		if err := host.initializeCold(ctx); err != nil {
			host.Close()
			return nil, err
		}
	} else if !host.SafeMode() {
		binding, err := host.coldBinding(ctx)
		if err != nil {
			host.Close()
			return nil, err
		}
		if binding != nil {
			host.coldPending.Store(true)
			return host, nil
		}
	}
	if err := host.startServices(ctx); err != nil {
		host.Close()
		return nil, err
	}
	return host, nil
}

func (host *Host) startServices(ctx context.Context) error {
	if err := host.background.start(); err != nil {
		return err
	}
	host.coldPending.Store(false)
	if access := host.syncAccount.Load(); access != nil && access.life != nil {
		host.resumeAccountSync(access.life)
	}
	host.startRelay(ctx)
	go host.watchAccountLogin()
	return nil
}
func (h *Host) current(ctx context.Context) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if h.closed.Load() {
		return storage.ErrForbidden
	}
	return nil
}

// API is trusted composition for the isolated Host owner; network/account issuers are an M6 gate.
func (h *Host) API(session *storage.Session, manage bool) *broker.Broker {
	return h.directory.Bind(session, func(d broker.Descriptor) bool {
		if d.Provider != "" {
			return d.APIContractKey != ""
		}
		if d.OperationID == "identity.allocate" || d.OperationID == "system.status" || d.OperationID == "system.environment" {
			return manage
		}
		if d.OperationID == "platform.views.interact" || d.OperationID == "platform.views.menu.invoke" || strings.HasPrefix(d.OperationID, "platform.search.") {
			return manage && session == nil
		}
		if strings.HasPrefix(d.OperationID, "platform.extensions.") || strings.HasPrefix(d.OperationID, "platform.safety.") || strings.HasPrefix(d.OperationID, "platform.plugins.configuration.") || d.OperationID == "platform.plugins.report-failure" || agentOperationID(d.OperationID) || d.OperationID == "platform.backup.snapshots" || d.OperationID == "platform.backup.recover" {
			return manage && session == nil
		}
		if strings.HasPrefix(d.OperationID, "platform.settings.shared.") || strings.HasPrefix(d.OperationID, "platform.ui.") || strings.HasPrefix(d.OperationID, "platform.storage.") || strings.HasPrefix(d.OperationID, "platform.local-api.") || strings.HasPrefix(d.OperationID, "platform.account.") || strings.HasPrefix(d.OperationID, "platform.sync.") || strings.HasPrefix(d.OperationID, "platform.system.actions.") || strings.HasPrefix(d.OperationID, "platform.events.") || strings.HasPrefix(d.OperationID, "platform.notifications.") || strings.HasPrefix(d.OperationID, "platform.plugins.") || strings.HasPrefix(d.OperationID, "platform.views.") || strings.HasPrefix(d.OperationID, "platform.dialogs.") || strings.HasPrefix(d.OperationID, "platform.workspaces.") || strings.HasPrefix(d.OperationID, "platform.backup.") {
			return manage
		}
		if strings.HasPrefix(d.OperationID, "files.") || strings.HasPrefix(d.OperationID, "data.") {
			return session != nil
		}
		return false
	})
}
func (h *Host) Install(ctx context.Context, source []byte, expectedRevision *int64) (*storage.PluginInstallation, error) {
	return h.install(ctx, source, expectedRevision, "", false)
}
func (h *Host) install(ctx context.Context, source []byte, expectedRevision *int64, expectedKey string, enable bool) (*storage.PluginInstallation, error) {
	h.mutation.Lock()
	defer h.mutation.Unlock()
	if err := h.write(ctx); err != nil {
		return nil, err
	}
	pkg, declaration, err := decodeUserPackage(source)
	if err != nil {
		return nil, err
	}
	if !h.activated.Load() || h.SafeMode() || !h.trusted.Load() {
		return nil, storage.ErrForbidden
	}
	if _, err := h.root.CheckPluginVersion(ctx, declaration); err != nil {
		return nil, err
	}
	if expectedKey != "" && declaration.Key != expectedKey {
		return nil, storage.ErrConflict
	}
	if err := h.reconcileExtensions(ctx); err != nil {
		return nil, err
	}
	previous, err := h.selected(ctx, declaration.Key)
	if err != nil {
		return nil, err
	}
	if err := checkUserPackageSelection(declaration, previous); err != nil {
		return nil, err
	}
	if !matchesRevision(previous, expectedRevision) {
		return nil, storage.ErrConflict
	}
	if err := h.root.CheckPluginPackage(ctx, pkg, declaration); err != nil {
		return nil, err
	}
	if enable {
		if previous != nil && previous.Installed() || h.AutoActivationSuppressed(declaration.Key, pkg.Digest()) {
			return nil, storage.ErrConflict
		}
		if err := supported(declaration); err != nil {
			return nil, err
		}
		if _, err := h.requiredProviders(ctx, declaration); err != nil {
			return nil, err
		}
	}
	if err := h.root.PublishExtension(ctx, pkg, true, enable); err != nil {
		return nil, err
	}
	if err := h.reconcileExtensions(ctx); err != nil {
		return nil, errors.Join(storage.ErrUnknown, err)
	}
	selected, err := h.selected(ctx, declaration.Key)
	if err != nil {
		return nil, err
	}
	if selected == nil || !selected.Installed() || selected.Digest() != pkg.Digest() || selected.Enabled() != enable {
		return nil, storage.ErrConflict
	}
	if enable {
		return selected, nil
	}
	h.detach(selected.Key())
	return selected, h.refreshAfterMutation(ctx, selected.Key())
}
func matchesRevision(record *storage.PluginInstallation, expected *int64) bool {
	if record == nil {
		return expected == nil
	}
	return expected != nil && *expected == record.Revision()
}
func (h *Host) selected(ctx context.Context, key string) (*storage.PluginInstallation, error) {
	records, err := h.root.PluginInstallations(ctx, h.device)
	if err != nil {
		return nil, err
	}
	for _, record := range records {
		if record.Key() == key {
			return record, nil
		}
	}
	return nil, nil
}
func (h *Host) SetEnabled(ctx context.Context, key string, revision int64, enabled bool) (*storage.PluginInstallation, error) {
	h.mutation.Lock()
	defer h.mutation.Unlock()
	if err := h.write(ctx); err != nil {
		return nil, err
	}
	record, err := h.selected(ctx, key)
	if err != nil {
		return nil, err
	}
	if record == nil || record.Revision() != revision || !record.Installed() || enabled && (!h.available(record) || h.AutoActivationSuppressed(key, record.Digest())) {
		return nil, storage.ErrConflict
	}
	if h.SafeMode() && record.Source() == storage.PluginUser {
		return h.root.RescueExtension(ctx, key, "", record, true)
	}
	if enabled {
		declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
		if err != nil {
			return nil, err
		}
		if _, err := h.root.CheckPluginVersion(ctx, declaration); err != nil {
			return nil, err
		}
		if err := supported(declaration); err != nil {
			return nil, err
		}
		if err := h.root.RequirePluginStorage(declaration); err != nil {
			return nil, err
		}
		if _, err := h.requiredProviders(ctx, declaration); err != nil {
			return nil, err
		}
		if _, err := h.packageFor(ctx, record); err != nil {
			return nil, err
		}
	}
	var selected *storage.PluginInstallation
	if record.Source() == storage.PluginUser {
		if err := h.root.PublishExtensionState(ctx, record, true, enabled); err != nil {
			return nil, err
		}
		if err := h.reconcileExtensions(ctx); err != nil {
			return nil, errors.Join(storage.ErrUnknown, err)
		}
		selected, err = h.selected(ctx, key)
	} else {
		selected, err = h.root.SetPluginState(ctx, record, true, enabled)
	}
	if err != nil {
		return nil, err
	}
	h.detach(key)
	if !enabled && selected != nil && !selected.Enabled() && selected.Digest() == record.Digest() {
		h.mu.Lock()
		if issue := h.faults[key]; issue.digest == record.Digest() && issue.recoverable() {
			delete(h.faults, key)
		}
		h.mu.Unlock()
	}
	return selected, h.refreshAfterMutation(ctx, selected.Key())
}
func (h *Host) Uninstall(ctx context.Context, key string, revision int64) (*storage.PluginInstallation, error) {
	h.mutation.Lock()
	defer h.mutation.Unlock()
	if err := h.write(ctx); err != nil {
		return nil, err
	}
	record, err := h.selected(ctx, key)
	if err != nil {
		return nil, err
	}
	if record == nil || record.Revision() != revision || !record.Installed() || record.Source() != storage.PluginUser {
		return nil, storage.ErrConflict
	}
	if h.SafeMode() {
		return h.root.RescueExtension(ctx, key, "", record, false)
	}
	if err := h.root.PublishExtensionState(ctx, record, false, false); err != nil {
		return nil, err
	}
	if err := h.reconcileExtensions(ctx); err != nil {
		return nil, errors.Join(storage.ErrUnknown, err)
	}
	selected, err := h.selected(ctx, key)
	if err != nil {
		return nil, err
	}
	h.detach(key)
	return selected, h.refreshAfterMutation(ctx, selected.Key())
}
func supported(declaration *contract.PluginDeclaration) error {
	if issue := declaration.CompatibilityIssue(); issue != "" {
		return errors.New(issue)
	}
	for _, capability := range declaration.RequiredCapabilities {
		if capability != "system.desktop.read" && capability != "system.desktop.open" && capability != "system.desktop.context-menu" && capability != "system.programs.select" && capability != "system.programs.read" && capability != "system.programs.open" && capability != "system.programs.context-menu" && capability != "system.links.icon" && capability != "system.resources.context-menu" && capability != "system.resources.open" && capability != "system.resources.select" && capability != "system.resources.read" && capability != "system.applications.read" && capability != "system.applications.open" && capability != "system.links.open" && capability != "system.files.open" && capability != "notifications.publish" && capability != "entities.publish" && capability != "entities.read" && capability != "entities.open" && capability != "data.own.read" && capability != "data.own.write" && capability != "files.own.read" && capability != "files.own.write" && capability != "files.own.search" && capability != "api.changes.publish" && capability != "calendar.sources.read" && capability != "jobs.own" && capability != "ui.dialog" {
			return runner.ErrUnavailable
		}
	}
	return nil
}
func operationID(provider, key string) string {
	return provider + "/" + key
}
func (h *Host) attach(ctx context.Context, record *storage.PluginInstallation) error {
	if !h.available(record) {
		return storage.ErrForbidden
	}
	declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
	if err != nil {
		return err
	}
	if err := supported(declaration); err != nil {
		return err
	}
	// The selected installation binds capabilities to its own approved namespaces.
	var b *binding
	session, err := h.root.BindPlugin(ctx, record, slices.Contains(declaration.RequiredCapabilities, "files.own.read"), slices.Contains(declaration.RequiredCapabilities, "files.own.write"), func(ctx context.Context, intent string) (storage.ReferenceSourceSet, error) {
		return h.referenceSources(ctx, b, intent)
	})
	if err != nil {
		return err
	}
	providers, err := h.requiredProviders(ctx, declaration)
	if err != nil {
		return err
	}
	guards := make([]*storage.Session, 0, len(providers))
	for _, provider := range providers {
		guard, err := h.root.BindPlugin(ctx, provider, false, false)
		if err != nil {
			return err
		}
		guards = append(guards, guard)
	}
	life, cancel := context.WithCancel(context.Background())
	b = &binding{host: h, record: record, declaration: declaration, session: session, providers: guards, life: life, cancel: cancel}
	definitions := make([]broker.Definition, 0, len(declaration.Operations))
	for _, op := range declaration.Operations {
		input, _ := op.InputSchema.MarshalJSON()
		output, _ := op.OutputSchema.MarshalJSON()
		apiKey := ""
		var transports []string
		for _, api := range declaration.ProvidedAPIs {
			for _, key := range api.Operations {
				if key == op.Key {
					apiKey = api.APIContractKey
					transports = slices.Clone(api.Transports)
				}
			}
		}
		definitions = append(definitions, broker.Definition{Descriptor: broker.Descriptor{Available: func(ctx context.Context) bool {
			return h.supports(ctx, declaration.Environments, op.Environments) && h.externalPluginAllowed(ctx, record, op.Key)
		}, Environments: op.Environments, OperationID: operationID(declaration.Key, op.Key), DomainOperationKey: op.DomainOperationKey, Provider: declaration.Key, OperationKey: op.Key, APIContractKey: apiKey, Watchable: apiKey != "" && op.DomainOperationKey == "read" && slices.Contains(declaration.RequiredCapabilities, "api.changes.publish"), Transports: transports, Description: op.Description, InputSchema: input, OutputSchema: output, Agent: op.Agent}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			if broker.Transport(ctx) != "" {
				ctx = broker.WithCurrent(ctx, func(context.Context) error {
					if !h.pluginAPIAllowed(record.ID(), op.Key) {
						return storage.ErrForbidden
					}
					return nil
				})
			}
			return b.invoke(ctx, op.Key, input)
		}})
	}
	if len(definitions) > 0 {
		b.registration, err = h.directory.Register(definitions, b.current)
		if err != nil {
			b.close()
			return err
		}
	}
	h.mu.Lock()
	if h.closed.Load() || h.bindings[record.Key()] != nil {
		h.mu.Unlock()
		b.close()
		return storage.ErrConflict
	}
	h.bindings[record.Key()] = b
	h.mu.Unlock()
	if err := errors.Join(h.background.addIntervals(b), h.background.addJobs(b), h.background.addNotifications(b)); err != nil {
		h.detach(record.Key())
		return err
	}
	return nil
}
func (b *binding) current(ctx context.Context) error {
	if !b.host.activated.Load() || !b.host.permitsExtension(b.record) || b.closed.Load() || b.host.closed.Load() || b.backgroundFailed.Load() || b.host.extensionBlocked(b.record.Key()) {
		return storage.ErrForbidden
	}
	if err := b.session.Current(); err != nil {
		return err
	}
	for _, provider := range b.providers {
		if provider.Current() != nil {
			return runner.ErrUnavailable
		}
	}
	return ctx.Err()
}
func (b *binding) invoke(ctx context.Context, key string, input json.RawMessage) (result any, failure error) {
	defer func() {
		if recover() != nil {
			b.failRuntime()
			result, failure = nil, runner.ErrExecution
		}
	}()
	ctx = broker.WithTransport(ctx, "")
	op, ok := b.declaration.Operation(key)
	if !ok || !b.host.supports(ctx, b.declaration.Environments, op.Environments) {
		return nil, errors.New("capability_unavailable")
	}
	if contract.IsReadOnly(ctx) && op.DomainOperationKey == "write" {
		return nil, storage.ErrForbidden
	}
	value, err := runner.DecodeServiceValue(input)
	if err != nil || !op.InputSchema.Accepts(value) {
		return nil, runner.ErrInput
	}
	ctx, err = b.nativePanel(ctx, key, input)
	if err != nil {
		return nil, err
	}
	stack, _ := ctx.Value(pluginStackKey{}).([]string)
	if len(stack) >= 8 || slices.Contains(stack, b.record.Key()) {
		return nil, runner.ErrUnavailable
	}
	ctx = context.WithValue(withSourceChecks(ctx), pluginStackKey{}, append(append([]string{}, stack...), b.record.Key()))
	if err := b.current(ctx); err != nil {
		return nil, err
	}
	b.busy.Add(1)
	defer b.finishCall()
	if op.HostedCollection != nil {
		return b.invokeCollection(ctx, op.HostedCollection, input, value.(map[string]any))
	}
	service, err := b.runtime(ctx)
	if err != nil {
		if ctx.Err() == nil && (errors.Is(err, runner.ErrExecution) || errors.Is(err, runner.ErrLimit) || errors.Is(err, context.DeadlineExceeded)) {
			b.failRuntime()
		}
		return nil, err
	}
	output, err := service.Invoke(ctx, key, input)
	b.settleRuntime(service)
	if err != nil {
		return nil, err
	}
	if err := errors.Join(b.current(ctx), sourceChecksCurrent(ctx)); err != nil {
		if op, ok := b.declaration.Operation(key); ok && op.DomainOperationKey == "write" {
			return nil, storage.ErrUnknown
		}
		return nil, err
	}
	return json.RawMessage(output), nil
}
func (b *binding) settleRuntime(service *runner.Service) {
	if service == nil || !service.Closed() {
		return
	}
	if service.Faulted() {
		b.failRuntime()
		return
	}
	b.mu.Lock()
	if b.service == service {
		b.service = nil
	}
	b.mu.Unlock()
}
func (b *binding) runtime(parent context.Context) (*runner.Service, error) {
	if b.declaration.Runtime != "ecmascript" {
		return nil, runner.ErrUnavailable
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if err := b.current(parent); err != nil {
		return nil, err
	}
	if b.service != nil {
		return b.service, nil
	}
	ctx, cancel := context.WithCancel(parent)
	defer cancel()
	stop := context.AfterFunc(b.life, cancel)
	defer stop()
	pkg, err := b.host.packageFor(ctx, b.record)
	if err != nil {
		return nil, err
	}
	source, ok := pkg.Resource(b.declaration.Entry)
	if !ok {
		return nil, storage.ErrIncompatible
	}
	engine, err := b.host.executionEngine(ctx)
	if err != nil {
		return nil, err
	}
	api := b.host.directory.Bind(b.session, func(d broker.Descriptor) bool {
		return d.Provider == "" && (d.OperationID == "identity.allocate" || strings.HasPrefix(d.OperationID, "system.") || strings.HasPrefix(d.OperationID, "files.") || strings.HasPrefix(d.OperationID, "data.") || strings.HasPrefix(d.OperationID, "config.") || strings.HasPrefix(d.OperationID, "api.") || strings.HasPrefix(d.OperationID, "entities.") || strings.HasPrefix(d.OperationID, "jobs.") || d.OperationID == "ui.dialog.open" || d.OperationID == "ui.view.context" || d.OperationID == "ui.view.state.read" || d.OperationID == "ui.view.state.write" || strings.HasPrefix(d.OperationID, "notifications."))
	})
	startService := engine.NewService
	if b.record.Source() == storage.PluginBundled && b.declaration.Key == "accounting" {
		startService = engine.NewBulkService
	}
	service, err := startService(ctx, b.declaration, string(source), func(ctx context.Context, method string, input json.RawMessage) runner.HostReply {
		if err := b.current(ctx); err != nil {
			return runner.HostReply{Code: "capability_unavailable"}
		}
		if watch, _ := ctx.Value(watchDeliveryKey{}).(*apiWatch); watch != nil {
			if err := watch.current(ctx); err != nil {
				return runner.HostReply{Code: "forbidden"}
			}
		}
		result, err := api.Invoke(context.WithValue(ctx, pluginBindingKey{}, b), method, input)
		if err != nil {
			if errors.Is(err, storage.ErrUnknown) || err.Error() == "plugin_outcome_unknown" {
				b.dirty.Store(true)
			}
			return runner.HostReply{Code: broker.ErrorCode(err)}
		}
		value, err := contract.MarshalJSON(result)
		if err != nil {
			return runner.HostReply{Code: "capability_unavailable"}
		}
		effect, _ := result.(broker.FileEffect)
		config, _ := result.(broker.ConfigurationEffect)
		records, _ := result.(broker.RecordEffect)
		if effect.Changed || config.Changed || records.Changed || method == "api.event.publish" || method == "ui.view.state.write" || method == "system.resources.options" || slices.Contains([]string{"jobs.enqueue", "jobs.cancel", "jobs.forget"}, method) {
			b.dirty.Store(true)
		}
		return runner.HostReply{Value: value, FileChanged: effect.Changed, ConfigurationChanged: config.Changed}
	})
	if err != nil {
		return nil, err
	}
	if err := b.current(ctx); err != nil {
		service.Close()
		return nil, err
	}
	b.service = service
	return service, nil
}
func (h *Host) executionEngine(ctx context.Context) (*runner.Engine, error) {
	h.engineMu.Lock()
	defer h.engineMu.Unlock()
	if err := h.current(ctx); err != nil {
		return nil, err
	}
	if h.engine == nil {
		engine, err := runner.New(context.Background())
		if err != nil {
			return nil, err
		}
		h.engine = engine
	}
	return h.engine, nil
}
func (b *binding) close() {
	if b.closed.Swap(true) {
		return
	}
	b.cancel()
	b.host.background.retire(b)
	if b.registration != nil {
		b.registration.Close()
	}
	b.mu.Lock()
	if b.service != nil {
		b.service.Close()
	}
	b.mu.Unlock()
	b.session.Revoke()
}
func (h *Host) detach(key string) {
	h.mu.Lock()
	b := h.bindings[key]
	delete(h.bindings, key)
	h.mu.Unlock()
	if b != nil {
		b.close()
	}
}

// CancelSyncTransfers stops owned network work while accepted local writes drain on stdio EOF.
func (h *Host) CancelSyncTransfers() { h.lanCancel() }

func (h *Host) Close() error {
	if h.closed.Swap(true) {
		return nil
	}
	h.CancelSyncTransfers()
	h.stopRelay()
	if h.agent != nil {
		h.agent.Close()
	}
	if h.hubHost != nil {
		<-h.hubHost.done
	}
	h.stopSyncAuthority(h.syncService.Load())
	if h.account != nil {
		h.account.Close()
	}
	if h.background != nil {
		h.background.close()
	}
	h.mu.Lock()
	bindings := h.bindings
	h.bindings = make(map[string]*binding)
	h.mu.Unlock()
	for _, b := range bindings {
		b.close()
	}
	h.background.mu.Lock()
	started := h.background.started
	h.background.mu.Unlock()
	if started {
		<-h.background.done
	}
	h.background.notificationWorkers.Wait()
	for _, control := range h.controls {
		control.Close()
	}
	h.engineMu.Lock()
	defer h.engineMu.Unlock()
	if h.engine != nil {
		return h.engine.Close()
	}
	return nil
}
func (h *Host) registerControl() error {
	if err := h.registerDefinitions(h.storageAPIDefinitions()); err != nil {
		return err
	}
	definitions := h.apiDefinitions()
	definitions = append(definitions, h.safetyDefinitions()...)
	definitions = append(definitions, h.extensionTrustDefinitions()...)
	definitions = append(definitions, h.extensionHealthDefinitions()...)
	definitions = append(definitions, h.agentDefinitions()...)
	definitions = append(definitions, h.calendarDefinitions()...)
	definitions = append(definitions, h.subscriptionDefinitions()...)
	definitions = append(definitions, h.pluginAPIAccessDefinitions()...)
	definitions = append(definitions, h.extensionSyncDefinitions()...)
	definitions = append(definitions, h.systemDefinitions()...)
	definitions = append(definitions, h.resourceDefinitions()...)
	definitions = append(definitions, h.systemActionDefinitions()...)
	definitions = append(definitions, h.navigationDefinitions()...)
	definitions = append(definitions, h.entityDefinitions()...)
	definitions = append(definitions, h.notificationDefinitions()...)
	definitions = append(definitions, h.notificationCenterDefinitions()...)
	definitions = append(definitions, h.configurationDefinitions()...)
	definitions = append(definitions, h.appearanceDefinitions()...)
	definitions = append(definitions, h.workspaceDefinitions()...)
	definitions = append(definitions, h.workspacePreferenceDefinitions()...)
	definitions = append(definitions, h.sharedSettingDefinitions()...)
	definitions = append(definitions, h.sidebarDefinitions()...)
	definitions = append(definitions, h.mobileNavigationDefinitions()...)
	definitions = append(definitions, h.workspaceRecoveryDefinitions()...)
	definitions = append(definitions, h.backupDefinitions()...)
	definitions = append(definitions, h.accountDefinitions()...)
	definitions = append(definitions, h.syncIdentityDefinitions()...)
	definitions = append(definitions, h.hubConnectionDefinitions()...)
	definitions = append(definitions, h.relayDefinitions()...)
	definitions = append(definitions, h.hubHostDefinitions()...)
	definitions = append(definitions, h.syncConflictDefinitions()...)
	definitions = append(definitions, h.workspaceLayoutDefinitions()...)
	definitions = append(definitions, h.watchDefinitions()...)
	definitions = append(definitions, h.jobDefinitions()...)
	definitions = append(definitions, h.dialogDefinitions()...)
	definitions = append(definitions, h.viewDefinitions()...)
	definitions = append(definitions, h.searchDefinitions()...)
	definitions = append(definitions, h.dialogTransportDefinitions()...)
	definitions = append(definitions, []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.plugins.list", DomainOperationKey: "read",
			Description: "List installed extensions with catalog context and revisions. Use nextCursor for later pages.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"kind":{"enum":["plugin","theme","icons"]},"limit":{"type":"integer","minimum":1,"maximum":16},"cursor":{"type":"string"}},"additionalProperties":false}`)}, Call: h.managementList},
		{Descriptor: broker.Descriptor{OperationID: "identity.allocate", DomainOperationKey: "read",
			Description: "Allocate a UUIDv7 for use in operation parameters.", InputSchema: json.RawMessage(agentEmpty)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			if string(input) != "null" && string(input) != "{}" {
				return nil, errors.New("invalid_argument")
			}
			return contract.NewID()
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.plugins.inspect", DomainOperationKey: "read",
			Description: "Validate an extension package and read its installation plan.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"kind":{"enum":["plugin","theme","icons"]},"packageBase64":{"type":"string"}},"required":["packageBase64"],"additionalProperties":false}`)}, Call: h.inspectPackage},
		{Descriptor: broker.Descriptor{OperationID: "platform.plugins.install", DomainOperationKey: "write",
			Description: "Install or update the inspected package using its extension key, context and expected revision.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"kind":{"enum":["plugin","theme","icons"]},"packageBase64":{"type":"string"},"key":{"type":"string"},"context":{"type":"string"},"expectedRevision":{"type":"integer"},"enable":{"type":"boolean"}},"required":["packageBase64","key","context"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			request, source, err := h.decodePackageRequest(input)
			if err != nil {
				return nil, err
			}
			return h.install(ctx, source, request.ExpectedRevision, request.Key, request.Enable)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.plugins.enable", DomainOperationKey: "write",
			Description: "Enable or disable an installed extension using its current installation revision.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"key":{"type":"string"},"revision":{"type":"integer"},"enabled":{"type":"boolean"}},"required":["key","revision","enabled"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Key      string `json:"key"`
				Revision *int64 `json:"revision"`
				Enabled  *bool  `json:"enabled"`
			}
			if contract.Decode(input, &args) != nil {
				return nil, errors.New("invalid_argument")
			}
			if !contract.PluginKey(args.Key) || args.Revision == nil || args.Enabled == nil {
				return nil, errors.New("invalid_argument")
			}
			return h.SetEnabled(ctx, args.Key, *args.Revision, *args.Enabled)
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.plugins.uninstall", DomainOperationKey: "write",
			Description: "Uninstall an extension using its current installation revision. Retain owned business data.",
			InputSchema: json.RawMessage(`{"type":"object","properties":{"key":{"type":"string"},"revision":{"type":"integer"}},"required":["key","revision"],"additionalProperties":false}`)}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var args struct {
				Key      string `json:"key"`
				Revision *int64 `json:"revision"`
			}
			if contract.Decode(input, &args) != nil {
				return nil, errors.New("invalid_argument")
			}
			if !contract.PluginKey(args.Key) || args.Revision == nil {
				return nil, errors.New("invalid_argument")
			}
			return h.Uninstall(ctx, args.Key, *args.Revision)
		}},
	}...)
	return h.registerDefinitions(definitions)
}
func (h *Host) registerDefinitions(definitions []broker.Definition) error {
	for i, definition := range definitions {
		if definition.Agent == nil {
			definitions[i].Agent = platformApproval(definition.OperationID)
		}
		if syncAccountRequired(definition.Descriptor.OperationID) {
			definitions[i].Call = h.withSyncAccount(definition.Call)
		}
	}
	for start := 0; start < len(definitions); start += broker.MaxRegistrationOperations {
		control, err := h.directory.Register(definitions[start:min(start+broker.MaxRegistrationOperations, len(definitions))], h.current)
		if err != nil {
			return err
		}
		h.controls = append(h.controls, control)
	}
	return nil
}

func (h *Host) write(ctx context.Context) error {
	if contract.IsReadOnly(ctx) {
		return storage.ErrForbidden
	}
	return h.current(ctx)
}
