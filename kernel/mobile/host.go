// Package mobile binds the same local Go Broker for Capacitor native adapters.
package mobile

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"

	"github.com/Glaube-TY/Reeflat/kernel/account"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/builtin"
	"github.com/Glaube-TY/Reeflat/kernel/catalog"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type Host struct {
	mu                    sync.RWMutex
	dir                   string
	secrets               platform.SecretProtector
	deviceName            string
	backend               string
	installationDirectory string
	safeMode              bool
	workbenchReady        func(*catalog.Host)
	notifications         Notifications
	network               NetworkProxy
	life                  context.Context
	cancel                context.CancelFunc
	mode                  string
	root                  *storage.Root
	api                   *broker.Broker
	plugins               *catalog.Host
	calls                 chan struct{}
	searches              broker.SearchCalls
	closed                atomic.Bool
	active                atomic.Pointer[catalog.Host]
}

// Open uses an app-owned directory and native secret protection, never renderer-supplied paths or keys.
func Open(directory, temporary string, secrets Secrets) (*Host, error) {
	return OpenWithDeviceName(directory, temporary, "", secrets)
}

func OpenWithDeviceName(directory, temporary, deviceName string, secrets Secrets) (*Host, error) {
	return OpenWithNotifications(directory, temporary, deviceName, secrets, nil)
}

func OpenWithNotifications(directory, temporary, deviceName string, secrets Secrets, notifications Notifications) (*Host, error) {
	initialize, err := AndroidFirstUse(directory, false)
	if err != nil {
		return nil, err
	}
	return OpenWithNetwork(directory, temporary, deviceName, secrets, notifications, nil, initialize, false)
}

func OpenWithNetwork(directory, temporary, deviceName string, secrets Secrets, notifications Notifications, network NetworkProxy, initialize, safeMode bool) (*Host, error) {
	if !filepath.IsAbs(directory) || !filepath.IsAbs(temporary) || temporary == directory || strings.HasPrefix(temporary, directory+string(filepath.Separator)) || secrets == nil || secrets.Kind() != "android-keystore" {
		return nil, platform.ErrInvalid
	}
	info, err := os.Lstat(temporary)
	if err != nil || !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
		return nil, platform.ErrInvalid
	}
	// Android's default /data/local/tmp is not writable by apps; SQLite spill files belong in the app cache.
	if err := os.Setenv("TMPDIR", temporary); err != nil {
		return nil, err
	}
	if err := os.Setenv("SQLITE_TMPDIR", temporary); err != nil {
		return nil, err
	}
	host, err := openOwnedHost(directory, filepath.Dir(directory), deviceName, "android", "mobile", nativeSecrets{secrets}, nil, notifications, network, initialize, safeMode)
	if err != nil {
		return nil, errors.New(storage.WorkspaceErrorCode(err))
	}
	return host, nil
}

func AndroidFirstUse(directory string, hasKey bool) (bool, error) {
	probe, err := storage.ProbeWorkspace(directory)
	if err != nil {
		return false, err
	}
	if !probe.Missing && !probe.Empty {
		return false, nil
	}
	if hasKey {
		return false, storage.ErrIdentityLost
	}
	if _, err := os.Lstat(filepath.Join(filepath.Dir(directory), "account-installation.key")); !errors.Is(err, os.ErrNotExist) {
		return false, storage.ErrIdentityLost
	}
	return true, nil
}

func OpenHosted(directory, installationDirectory, deviceName string, secrets platform.SecretProtector, workbenchReady func(*catalog.Host), safeMode bool) (*Host, error) {
	if !filepath.IsAbs(directory) || filepath.Clean(directory) != directory || !filepath.IsAbs(installationDirectory) ||
		secrets == nil || secrets.Kind() != "aes256-gcm" {
		return nil, platform.ErrInvalid
	}
	host, err := openOwnedHost(directory, installationDirectory, deviceName, "docker", "web", secrets, workbenchReady, nil, nil, false, safeMode)
	if err != nil {
		return nil, err
	}
	if host.mode == "create" {
		host.Close()
		return nil, storage.ErrIncompatible
	}
	return host, nil
}

func openOwnedHost(directory, installationDirectory, deviceName, backend, frontend string, secrets platform.SecretProtector, workbenchReady func(*catalog.Host), notifications Notifications, network NetworkProxy, initialize, safeMode bool) (*Host, error) {
	ctx := platform.WithFrontend(platform.WithBackend(context.Background(), backend), frontend)
	if frontend == "mobile" {
		client, err := contract.NewID()
		if err != nil {
			return nil, err
		}
		ctx = catalog.WithViewClient(ctx, client)
	}
	life, cancel := context.WithCancel(ctx)
	h := &Host{dir: directory, safeMode: safeMode, secrets: secrets, deviceName: deviceName, backend: backend, installationDirectory: installationDirectory, workbenchReady: workbenchReady, notifications: notifications, network: network, life: life, cancel: cancel, mode: "create", calls: make(chan struct{}, 32)}
	if err := h.open(initialize); err != nil {
		h.Close()
		return nil, err
	}
	return h, nil
}

func (h *Host) Invoke(request string) (string, error) {
	return encode(h.Handle(h.life, []byte(request)))
}

func (h *Host) Handle(ctx context.Context, request []byte) broker.Response {
	h.mu.RLock()
	defer h.mu.RUnlock()
	if h.closed.Load() || h.api == nil {
		return broker.Response{Code: "capability_unavailable"}
	}
	return h.api.Handle(ctx, request)
}

// Reply completes one native transport call; business operations still enter Invoke's Broker.
type Reply interface{ Resolve(response string) }

func (h *Host) Cancel(id string) bool {
	return h.searches.Cancel(id)
}

func (h *Host) Dispatch(request string, reply Reply) {
	if reply == nil {
		return
	}
	select {
	case h.calls <- struct{}{}:
		packet := []byte(request)
		ctx, finish, id := h.searches.Begin(h.life, packet)
		if finish == nil {
			<-h.calls
			response, _ := encode(broker.Response{ID: id, Code: "invalid_argument"})
			reply.Resolve(response)
			return
		}
		go func() {
			defer func() { <-h.calls }()
			defer finish()
			response, err := encode(h.Handle(ctx, packet))
			if err != nil {
				response, _ = encode(broker.Response{Code: "unknown"})
			}
			reply.Resolve(response)
		}()
	default:
		response, _ := encode(broker.Response{Code: "capability_unavailable"})
		reply.Resolve(response)
	}
}

func (h *Host) SetBackground(background bool) {
	h.mu.RLock()
	defer h.mu.RUnlock()
	if active := h.active.Load(); !h.closed.Load() && active != nil {
		active.SetLaunchBackground(background)
	}
}

func (h *Host) StartupStage(instance, attempt string) string {
	if active := h.active.Load(); active != nil && active.CheckStartup(instance, attempt) == nil {
		return active.StartupSnapshot().Stage
	}
	return ""
}

func (h *Host) StartupProgress() string {
	if active := h.active.Load(); active != nil {
		encoded, _ := json.Marshal(active.StartupSnapshot())
		return string(encoded)
	}
	return ""
}

func (h *Host) StartupAction(instance, space, attempt, action string) {
	if active := h.active.Load(); active != nil {
		active.StartupAction(instance, space, attempt, action)
	}
}

func (h *Host) ServiceReady() {
	if active := h.active.Load(); active != nil && h.backend == "docker" {
		go active.MonitorService(h.life)
	}
}

func (h *Host) ConfirmUpdate(target string) string {
	h.mu.RLock()
	defer h.mu.RUnlock()
	if h.closed.Load() || h.plugins == nil || h.backend != "android" {
		return ""
	}
	return h.plugins.ConfirmUpdate(h.life, target)
}

func (h *Host) PrepareUpdate(target string) string {
	h.mu.RLock()
	defer h.mu.RUnlock()
	if h.closed.Load() || h.plugins == nil || h.backend != "android" {
		return "update_snapshot_failed"
	}
	return h.plugins.PrepareUpdate(h.life, target)
}
func (h *Host) ReleaseUpdate() {
	h.mu.RLock()
	defer h.mu.RUnlock()
	if h.plugins != nil && h.backend == "android" {
		h.plugins.ReleaseUpdate()
	}
}

func (h *Host) Close() error {
	h.closed.Store(true)
	h.StopServing()
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.retire()
}

func (h *Host) StopServing() {
	h.cancel()
	if active := h.active.Load(); active != nil {
		active.CancelSyncTransfers()
		active.CloseSubscriptions()
	}
}

func (h *Host) retire() error {
	h.active.Store(nil)
	var err error
	if h.plugins != nil {
		h.plugins.FinishLaunch(true)
		err = h.plugins.Close()
	}
	if h.root != nil {
		err = errors.Join(err, h.root.Close())
	}
	h.root, h.plugins, h.api = nil, nil, nil
	return err
}

func (h *Host) open(initialize bool) error {
	root, err := storage.OpenWorkspace(h.dir, h.secrets, storage.WorkspaceIntent{Initialize: initialize, Welcome: builtin.Included()})
	if err != nil {
		return err
	}
	return h.attach(root)
}

func (h *Host) attach(root *storage.Root) error {
	client, err := account.NewServiceClient()
	if err != nil {
		root.Close()
		return err
	}
	installation, installationErr := account.LoadInstallation(h.life, h.installationDirectory, h.deviceName, h.backend, h.secrets)
	if installationErr == nil {
		installationErr = client.SetInstallation(installation)
	}
	if installationErr != nil {
		client.Close()
		client = nil
	}
	var system platform.System
	if h.notifications != nil {
		system = notificationSystem{System: platform.NewSystem(), bridge: h.notifications}
	}
	markerDirectory := h.installationDirectory
	if h.backend == "docker" {
		markerDirectory = filepath.Dir(h.dir)
	}
	launch := catalog.WithLaunchSafety(h.life, markerDirectory, root, h.safeMode)
	if client != nil {
		settingsDirectory := h.installationDirectory
		if h.backend == "docker" {
			settingsDirectory = filepath.Join(markerDirectory, ".reeflat-settings")
		}
		launch = catalog.WithExtensionSettings(launch, settingsDirectory, client.InstallationID())
	}
	plugins, err := catalog.NewWithAccount(launch, root, root.DeviceID(), system, h.secrets, client)
	h.mode = "workbench"
	if err != nil {
		if client != nil {
			client.Close()
		}
		root.Close()
		return err
	}
	plugins.SetBuiltinLoader(builtin.Available)
	plugins.ConfigureOutbound(h.installationDirectory, mobileSystemProxy(h.network))
	h.root, h.plugins, h.api = root, plugins, plugins.API(nil, true)
	h.active.Store(plugins)
	plugins.PrewarmStartup()
	h.trackNotificationPolicy(plugins)
	if h.workbenchReady != nil {
		h.workbenchReady(plugins)
	}
	return nil
}

func encode(value broker.Response) (string, error) {
	body, err := json.Marshal(value)
	return string(body), err
}
