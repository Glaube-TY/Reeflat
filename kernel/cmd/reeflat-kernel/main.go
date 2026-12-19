package main

import (
	"context"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"net/http"
	"os"
	"os/signal"
	"path/filepath"
	"runtime"
	"slices"
	"syscall"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/account"
	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/builtin"
	"github.com/Glaube-TY/Reeflat/kernel/catalog"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/internal/buildinfo"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func resolveServerSecret(dir string, createMode bool) (platform.SecretProtector, []byte, error) {
	if p := platform.NewSecretProtector(); p != nil {
		return p, nil, nil
	}
	if envKey := os.Getenv("REEFLAT_SERVER_KEY"); envKey != "" {
		var keyBytes []byte
		if len(envKey) == 64 {
			var err error
			keyBytes, err = hex.DecodeString(envKey)
			if err != nil {
				return nil, nil, fmt.Errorf("invalid REEFLAT_SERVER_KEY hex: %w", err)
			}
		} else if len(envKey) == 32 {
			keyBytes = []byte(envKey)
		} else {
			return nil, nil, fmt.Errorf("REEFLAT_SERVER_KEY must be 32 bytes or 64 hex characters")
		}
		p, err := platform.NewAESSecretProtector(keyBytes)
		return p, nil, err
	}
	keyPath := filepath.Join(dir, "files", ".platform", "server.key")
	if data, err := os.ReadFile(keyPath); err == nil {
		if len(data) != 32 {
			return nil, nil, fmt.Errorf("corrupt server key at %s", keyPath)
		}
		p, err := platform.NewAESSecretProtector(data)
		return p, nil, err
	} else if !errors.Is(err, os.ErrNotExist) {
		return nil, nil, err
	}
	if !createMode {
		return nil, nil, fmt.Errorf("server secret key missing for existing root at %s; refusing to generate new identity", keyPath)
	}
	key := make([]byte, 32)
	if _, err := rand.Read(key); err != nil {
		return nil, nil, fmt.Errorf("failed to generate random secret key: %w", err)
	}
	p, err := platform.NewAESSecretProtector(key)
	if err != nil {
		return nil, nil, err
	}
	return p, key, nil
}

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func run() error {
	directory := flag.String("isolated-root", "", "explicit isolated validation Root")
	productRoot := flag.String("root", "", "explicit user-selected workspace directory")
	indexDirectory := flag.String("workspace-index", "", "private desktop workspace location index")
	installationDirectory := flag.String("account-installation-dir", "", "private account installation directory")
	create := flag.Bool("create", false, "initialize a new empty workspace")
	autoCreate := flag.Bool("auto-create", false, "open a provisioned workspace; first use requires --create")
	expectedSpace := flag.String("indexed-space", "", "workspace identity reported by the desktop index")
	selection := flag.String("directory-selection", "", "explicit desktop folder selection")
	owner := flag.String("fixture-owner", "", "trusted fixture caller binding; not a guest identity field")
	readOnly := flag.Bool("read-only", false, "bind a read-only fixture caller")
	worker := flag.Bool("system-worker", false, "private main-owned native worker; no Data Root")
	httpAlias := flag.String("http-alias-addr", "", "additional address for the same HTTP service")
	httpRedirect := flag.String("http-redirect-addr", "", "HTTP entry that redirects to the HTTPS workbench")
	hashPassword := flag.Bool("hash-web-password", false, "read Web password from stdin and write its salted verifier")
	httpAddr := flag.String("http-addr", "", "HTTP listening address for Web UI and broker API (e.g. 127.0.0.1:8787)")
	backend := flag.String("backend", runtime.GOOS, "kernel backend: windows/linux/darwin/android/ios/harmony/docker")
	webDir := flag.String("web-dir", "", "directory containing built Web UI static assets")
	tlsCert := flag.String("tls-cert", "", "host-owned HTTPS certificate")
	tlsKey := flag.String("tls-key", "", "host-owned HTTPS private key")
	healthcheck := flag.Bool("healthcheck", false, "check only the configured local service health")
	useBridge := flag.Bool("system-bridge", false, "private native bridge controlled by desktop main")
	desktopLocalAPI := flag.Bool("desktop-http", false, "private desktop loopback transport")
	initialNotificationPolicy := flag.String("notification-policy", "", "private initial native notification policy")
	notificationInstallation := flag.String("notification-installation", "", "private installation notification management over stdin")
	safeMode := flag.Bool("safe-mode", false, "start without third-party extensions")
	showVersion := flag.Bool("version", false, "show the release version and channel")
	flag.Parse()
	if *backend == "docker" && os.Getenv("REEFLAT_SAFE_MODE") == "1" {
		*safeMode = true
	}
	if *selection != "" && (runtime.GOOS != "windows" || !*useBridge || !*desktopLocalAPI || *productRoot == "" ||
		*create || *autoCreate || *readOnly || *owner != "" || *selection != "selected") {
		return errors.New("invalid desktop folder selection")
	}
	if *showVersion {
		if flag.NFlag() != 1 || flag.NArg() != 0 {
			return errors.New("version cannot open a runtime")
		}
		_, err := fmt.Fprintf(os.Stdout, "Reeflat %s (%s)\n", buildinfo.Version, buildinfo.Channel)
		return err
	}
	if *notificationInstallation != "" {
		if flag.NFlag() != 1 || flag.NArg() != 0 || !filepath.IsAbs(*notificationInstallation) {
			return errors.New("invalid notification installation arguments")
		}
		return serveNotificationInstallation(*notificationInstallation)
	}
	if *hashPassword {
		if flag.NFlag() != 1 || flag.NArg() != 0 {
			return fmt.Errorf("password hashing cannot open a runtime")
		}
		return writeWebPassword(os.Stdin, os.Stdout)
	}
	if *healthcheck {
		address := os.Getenv("REEFLAT_HEALTH_URL")
		if address == "" {
			address = "http://127.0.0.1:8787/health"
		}
		client := &http.Client{Timeout: 5 * time.Second}
		if *tlsCert != "" {
			certificate, err := os.ReadFile(*tlsCert)
			if err != nil {
				return err
			}
			roots := x509.NewCertPool()
			if !roots.AppendCertsFromPEM(certificate) {
				return errors.New("invalid HTTPS health certificate")
			}
			client.Transport = &http.Transport{TLSClientConfig: &tls.Config{MinVersion: tls.VersionTLS12, RootCAs: roots}}
		}
		response, err := client.Get(address)
		if err != nil {
			return err
		}
		defer response.Body.Close()
		if response.StatusCode != http.StatusOK {
			return fmt.Errorf("service is not healthy")
		}
		return nil
	}
	listenHTTP := func(server *http.Server) error {
		life, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
		defer stop()
		return serveWeb(life, server, *httpAlias, *httpRedirect, *tlsCert, *tlsKey)
	}
	if *indexDirectory != "" {
		if *directory != "" || *productRoot != "" || *worker || *create || *autoCreate || *useBridge || *owner != "" || flag.NArg() != 0 {
			return fmt.Errorf("workspace index cannot open a data runtime")
		}
		return serveWorkspaceIndex(*indexDirectory)
	}
	if *initialNotificationPolicy != "" && (!*useBridge || *productRoot == "") {
		return errors.New("notification policy requires a native product workspace")
	}
	ordinary := *productRoot != ""
	if ordinary {
		if *directory != "" || !filepath.IsAbs(*productRoot) {
			return fmt.Errorf("invalid product workspace arguments")
		}
		*directory = *productRoot
	}
	if *worker {
		if *directory != "" || *owner != "" || *create || *readOnly || *useBridge || flag.NArg() != 0 {
			return fmt.Errorf("system worker cannot open a Root")
		}
		bridge := newSystemBridge()
		bridge.workerCalls = map[string]context.CancelFunc{}
		return serveWithSystem(context.Background(), os.Stdin, os.Stdout, systemWorkerHandle(platform.NewSystem(), bridge), bridge)
	}
	if *directory == "" || flag.NArg() != 0 {
		return fmt.Errorf("an explicit --root or --isolated-root is required")
	}
	if runtime.GOOS == "windows" && ordinary && *useBridge && !*readOnly {
		compilerContext, cancelCompiler := context.WithCancel(context.Background())
		defer cancelCompiler()
		go func() {
			if engine, err := runner.New(compilerContext); err == nil {
				engine.Close()
			}
		}()
	}
	createMode := *create
	if *autoCreate && !createMode {
		probe, err := storage.ProbeWorkspace(*directory)
		if err != nil {
			return err
		}
		if probe.Missing || probe.Empty {
			return storage.ErrIdentityLost
		}
	}
	secrets, pendingKey, err := resolveServerSecret(*directory, createMode)
	if err != nil {
		return err
	}
	if runtime.GOOS == "linux" && *backend == "docker" && *directory == "/data/root" && *httpAddr != "" &&
		ordinary && !*readOnly && !*useBridge && *owner == "" {
		if err := os.Setenv("TMPDIR", filepath.Dir(*directory)); err != nil {
			return err
		}
		if createMode {
			initial, err := openProductWorkspace(*directory, "", secrets, true, false, false, pendingKey)
			if err != nil {
				return err
			}
			if err := initial.Close(); err != nil {
				return err
			}
		}
		privateDirectory := *installationDirectory
		if privateDirectory == "" {
			privateDirectory = filepath.Join(*directory, "files", ".platform")
		}
		return serveHostedDocker(*directory, privateDirectory, *httpAddr, *webDir, *tlsCert, *httpAlias, secrets, listenHTTP, *safeMode)
	}
	var root *storage.Root
	if ordinary {
		root, err = openProductWorkspace(*directory, *expectedSpace, secrets, createMode, *selection != "", *useBridge && *desktopLocalAPI, pendingKey)
	} else {
		plans, planErr := builtin.StoragePlans(builtin.Available()...)
		if planErr != nil {
			return planErr
		}
		root, err = storage.OpenIsolatedWithNative(*directory, createMode, secrets, plans...)
	}
	if err != nil {
		if ordinary && *useBridge && *desktopLocalAPI {
			_ = json.NewEncoder(os.Stdout).Encode(map[string]any{"id": "workspace-open-error", "ok": false, "code": storage.WorkspaceErrorCode(err)})
		}
		return err
	}
	if ordinary && *backend == "docker" && createMode && *httpAddr == "" && !*useBridge {
		return root.Close()
	}
	defer root.Close()
	if !ordinary && len(pendingKey) > 0 {
		keyPath := filepath.Join(*directory, "files", ".platform", "server.key")
		if err := os.WriteFile(keyPath, pendingKey, 0600); err != nil {
			return fmt.Errorf("failed to persist server secret key: %w", err)
		}
	}
	var session *storage.Session
	if *owner != "" {
		session, err = root.BindIsolated(*owner, true, !*readOnly)
		if err != nil {
			return err
		}
	}
	var system platform.System
	var bridge *systemBridge
	if *useBridge {
		bridge = newSystemBridge()
		system = bridge
	}
	accountClient, err := account.NewServiceClient()
	if err != nil {
		return err
	}
	if !*readOnly && slices.Contains(contract.Backends, *backend) && (ordinary || *installationDirectory != "") {
		privateDirectory := *installationDirectory
		if privateDirectory == "" {
			privateDirectory = filepath.Join(*directory, "files", ".platform")
		}
		deviceName, _ := os.Hostname()
		if *backend == "docker" {
			deviceName = "Reeflat Docker"
		}
		installation, installationErr := account.LoadInstallation(context.Background(), privateDirectory, deviceName, *backend, secrets)
		if installationErr == nil {
			installationErr = accountClient.SetInstallation(installation)
		}
		if installationErr != nil {
			accountClient.Close()
			accountClient = nil
			fmt.Fprintln(os.Stderr, "Account installation identity unavailable")
		}
	}
	if accountClient != nil {
		defer accountClient.Close()
	}
	device := "migration-fixture"
	if ordinary {
		device = root.DeviceID()
	}
	var catalogHost *catalog.Host
	if !slices.Contains(contract.Backends, *backend) {
		return errors.New("invalid backend")
	}
	launch := platform.WithBackend(context.Background(), *backend)
	var immediate []*contract.PackageEnvelope
	managedLaunch := ordinary && !*readOnly
	if managedLaunch {
		markerDirectory := *installationDirectory
		if markerDirectory == "" {
			markerDirectory = filepath.Join(*directory, "database")
		}
		launch = catalog.WithLaunchSafety(launch, markerDirectory, root, *safeMode)
		if accountClient != nil {
			settingsDirectory := *installationDirectory
			if *backend == "docker" {
				settingsDirectory = filepath.Join(filepath.Dir(*directory), ".reeflat-settings")
			}
			launch = catalog.WithExtensionSettings(launch, settingsDirectory, accountClient.InstallationID())
		}
	} else {
		immediate = builtin.Available()
	}
	catalogHost, err = catalog.NewWithAccount(launch, root, device, system, secrets, accountClient, immediate...)
	if err != nil {
		return err
	}
	defer catalogHost.Close()
	if managedLaunch {
		catalogHost.SetBuiltinLoader(builtin.Available)
		if *useBridge {
			catalogHost.PrewarmStartup()
		}
		if !*useBridge {
			serviceLife, stopService := context.WithCancel(launch)
			defer stopService()
			if err := catalogHost.StartHeadless(serviceLife); err != nil {
				return err
			}
		}
	}
	catalogHost.ConfigureOutbound(*installationDirectory, platform.SystemNetworkProxy())
	if bridge != nil {
		if *initialNotificationPolicy != "" {
			var policy storage.NotificationPolicy
			if contract.Decode([]byte(*initialNotificationPolicy), &policy) != nil {
				return platform.ErrInvalid
			}
			if err := catalogHost.ApplyNotificationPolicy(policy); err != nil {
				return err
			}
		}
		bridge.applyNotificationPolicy = catalogHost.ApplyNotificationPolicy
	}
	host := catalogHost.API(session, !*readOnly)
	if slices.Contains([]string{"windows", "darwin", "linux"}, runtime.GOOS) && *backend == runtime.GOOS && ordinary && *useBridge && !*readOnly && *installationDirectory != "" {
		catalogHost.EnableHubHosting(externalAgentHandler(webAPI{host.Handle}))
	}
	ctx := context.Background()
	if *readOnly {
		ctx = contract.WithReadOnly(ctx)
	}
	if *httpAddr != "" {
		options, err := webAccessOptions(*httpAddr, *webDir)
		if err != nil {
			return err
		}
		options.Handle = func(ctx context.Context, source []byte) broker.Response {
			if *readOnly {
				ctx = contract.WithReadOnly(ctx)
			}
			return host.Handle(ctx, source)
		}
		options.CancelSync = catalogHost.CancelSyncTransfers
		options.CancelEvents = catalogHost.CloseSubscriptions
		options.CloseViews = catalogHost.CloseViewClient
		err = listenHTTP(newHTTPServer(options))
		catalogHost.FinishLaunch(err == nil)
		return err
	}
	root.TrackWrites()
	handle := func(ctx context.Context, source []byte) broker.Response {
		response := host.Handle(ctx, source)
		response.SavedAt = root.SavedAt()
		response.SpaceID = root.SpaceID()
		return response
	}
	beforeDrain := []func(){catalogHost.CancelSyncTransfers, catalogHost.CloseSubscriptions}
	if *desktopLocalAPI {
		if !ordinary || !*useBridge || *readOnly || runtime.GOOS != "windows" {
			return errors.New("desktop loopback requires a writable Windows workspace")
		}
		service := &desktopHTTP{}
		handle = service.wrap(handle, root)
		beforeDrain = append([]func(){service.close}, beforeDrain...)
	}
	if managedLaunch && bridge != nil {
		ordinaryCall := handle
		handle = func(ctx context.Context, packet []byte) broker.Response {
			if len(packet) <= 512 {
				var command struct {
					Format int    `json:"format"`
					ID     string `json:"id"`
					Action string `json:"nativeUpdate"`
					Target string `json:"target"`
				}
				if contract.Decode(packet, &command) == nil && command.Format == 1 && command.Action != "" && command.ID != "" {
					response := broker.Response{ID: command.ID, SpaceID: root.SpaceID()}
					switch command.Action {
					case "background":
						catalogHost.SetLaunchBackground(true)
					case "inspect":
						response.Result = catalogHost.UpdateActivity()
					case "confirm":
						response.Result = catalogHost.ConfirmUpdate(ctx, command.Target)
					case "prepare":
						response.Code = catalogHost.PrepareUpdate(ctx, command.Target)
					case "release":
						catalogHost.ReleaseUpdate()
					default:
						response.Code = "invalid_argument"
					}
					response.OK = response.Code == ""
					response.SavedAt = root.SavedAt()
					return response
				}
			}
			return ordinaryCall(ctx, packet)
		}
	}
	err = serveWithSystem(ctx, os.Stdin, os.Stdout, handle, bridge, beforeDrain...)
	catalogHost.FinishLaunch(err == nil && (bridge == nil || bridge.cleanExit))
	return closeWorkspace(err, catalogHost, root, ordinary && *useBridge, json.NewEncoder(os.Stdout))
}

func closeWorkspace(err error, host interface{ Close() error }, root *storage.Root, receipt bool, output *json.Encoder) error {
	err = errors.Join(err, host.Close(), root.Close())
	if receipt {
		err = errors.Join(err, output.Encode(broker.Response{ID: "workspace-final-save", OK: err == nil, SavedAt: root.SavedAt(), SpaceID: root.SpaceID()}))
	}
	return err
}
