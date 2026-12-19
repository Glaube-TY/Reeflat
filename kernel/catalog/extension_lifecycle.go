package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/broker"
	"github.com/Glaube-TY/Reeflat/kernel/builtin"
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/runner"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

type extensionFailure struct {
	Stage  string `json:"stage"`
	Code   string `json:"code"`
	digest string
}

func (issue extensionFailure) dependencyUnavailable() bool {
	return issue.Stage == "load" && issue.Code == "dependency_unavailable"
}

func (issue extensionFailure) recoverable() bool {
	return issue.dependencyUnavailable() || issue.Stage == "run" && issue.Code == "runtime_failed" || issue.Stage == "load" && issue.Code == "extension_timeout"
}

func versionFailure(declaration *contract.PluginDeclaration, err error) *extensionFailure {
	if code := declaration.CompatibilityIssue(); code != "" {
		return &extensionFailure{Stage: "parse", Code: code}
	}
	if err == nil {
		return nil
	}
	code := "migration_required"
	if errors.Is(err, storage.ErrDataVersionTooHigh) {
		code = "data_version_too_high"
	}
	return &extensionFailure{Stage: "migrate", Code: code}
}

func (h *Host) SetBuiltinLoader(loader func() []*contract.PackageEnvelope) {
	h.mutation.Lock()
	defer h.mutation.Unlock()
	h.loadBuiltins = loader
}

func (h *Host) ActivateExtensions(ctx context.Context) error {
	h.mutation.Lock()
	defer h.mutation.Unlock()
	if err := h.current(ctx); err != nil {
		return err
	}
	if h.activated.Load() {
		return nil
	}
	h.startupStage("builtins", 1, "")
	records, err := h.prepareBuiltins(ctx)
	if err != nil {
		return err
	}
	h.activated.Store(true)
	h.activateRecords(ctx, records)
	if h.preparing.Load() {
		return nil
	}
	if h.SafeMode() {
		err = h.root.ReplayTransactions(ctx)
	} else {
		h.startupStage("extensions", 2, "")
		err = h.activateThirdParty(ctx)
	}
	if err != nil {
		h.activated.Store(false)
	}
	return err
}

func (h *Host) prepareBuiltins(ctx context.Context) ([]*storage.PluginInstallation, error) {
	records, err := h.root.PluginInstallations(ctx, h.device)
	if err != nil {
		return nil, err
	}
	if h.loadBuiltins != nil {
		records, err = h.registerBundled(ctx, records, h.loadBuiltins())
		if err != nil {
			return nil, err
		}
	}
	builtins := records[:0]
	for _, record := range records {
		if record.Source() == storage.PluginBundled {
			builtins = append(builtins, record)
		}
	}
	return builtins, nil
}

func (h *Host) activateThirdParty(ctx context.Context) error {
	_, issues, err := h.root.ReconcileExtensions(ctx, h.device)
	if err != nil {
		return err
	}
	h.updateExtensionIssues(issues)
	records, err := h.root.PluginInstallations(ctx, h.device)
	if err != nil {
		return err
	}
	return h.refresh(ctx, records, "")
}

func (h *Host) setFailure(key, digest, stage, code string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.faults[key] = extensionFailure{Stage: stage, Code: code, digest: digest}
}

func (h *Host) updateExtensionIssues(issues map[string]error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	for key := range h.extensionIssues {
		if h.unavailable[key] != nil {
			delete(h.faults, key)
			delete(h.unavailable, key)
		}
	}
	h.extensionIssues = extensionIssueCodes(issues)
	for key, err := range issues {
		var blocked *storage.ExtensionVersionIssue
		if errors.As(err, &blocked) {
			h.unavailable[key] = blocked.Declaration
			h.faults[key] = *versionFailure(blocked.Declaration, blocked.Cause)
		}
	}
}

func (h *Host) activationIssue(record *storage.PluginInstallation) *extensionFailure {
	h.mu.Lock()
	defer h.mu.Unlock()
	if issue, found := h.faults[record.Key()]; found && (issue.digest == "" || issue.digest == record.Digest()) {
		return &issue
	}
	return nil
}

func (h *Host) activateOne(parent context.Context, record *storage.PluginInstallation) {
	if !h.permitsExtension(record) || !record.Installed() || !record.Enabled() {
		return
	}
	stage := "parse"
	ctx, cancel := context.WithTimeout(parent, 10*time.Second)
	defer cancel()
	defer func() {
		if recover() != nil {
			h.detach(record.Key())
			h.setFailure(record.Key(), record.Digest(), stage, "runtime_failed")
		}
	}()
	reject := func(err error, code string) {
		if errors.Is(err, context.DeadlineExceeded) || errors.Is(ctx.Err(), context.DeadlineExceeded) {
			code = "extension_timeout"
		}
		h.setFailure(record.Key(), record.Digest(), stage, code)
	}
	if h.AutoActivationSuppressed(record.Key(), record.Digest()) {
		stage = "load"
		reject(nil, "runtime_failed")
		return
	}
	declaration, err := contract.DecodePluginDeclaration(record.Descriptor())
	if err != nil {
		if errors.Is(err, contract.ErrUnsupportedDeclaration) {
			reject(err, "unsupported_format")
		} else {
			reject(err, "invalid_manifest")
		}
		return
	}
	if code := declaration.CompatibilityIssue(); code != "" {
		reject(nil, code)
		return
	}
	stage = "load"
	if err := supported(declaration); err != nil {
		reject(err, "load_failed")
		return
	}
	if _, err = h.requiredProviders(ctx, declaration); err != nil {
		reject(err, "dependency_unavailable")
		return
	}
	if _, err = h.root.CheckPluginVersion(ctx, declaration); err != nil {
		stage = "migrate"
		reject(err, versionFailure(declaration, err).Code)
		return
	}
	finish := h.TrackActivation(record.Key(), record.Digest(), stage)
	defer func() { finish() }()
	if _, err = h.packageFor(ctx, record); err != nil {
		code := "load_failed"
		if errors.Is(err, storage.ErrPackageReinstall) {
			code = storage.ErrPackageReinstall.Error()
		}
		reject(err, code)
		return
	}
	finish()
	finish = func() {}
	stage = "migrate"
	finish = h.TrackActivation(record.Key(), record.Digest(), stage)
	if err := h.root.RequirePluginStorage(declaration); err != nil {
		reject(err, "migration_required")
		return
	}
	queued, err := h.root.RecoverInstallationJobs(ctx, record)
	if err != nil {
		reject(err, "migration_required")
		return
	}
	if err = h.attach(ctx, record, queued); err != nil {
		if errors.Is(err, runner.ErrUnavailable) {
			reject(err, "dependency_unavailable")
		} else {
			reject(err, "migration_required")
		}
		return
	}
	if err = ctx.Err(); err != nil {
		h.detach(record.Key())
		reject(err, "extension_timeout")
	}
}

func (h *Host) extensionHealthDefinitions() []broker.Definition {
	return []broker.Definition{
		{Descriptor: broker.Descriptor{OperationID: "platform.extensions.rescue", DomainOperationKey: "write", Available: h.snapshotAccess}, Call: h.rescueExtension},
		{Descriptor: broker.Descriptor{OperationID: "platform.plugins.compatibility", DomainOperationKey: "read"}, Call: func(ctx context.Context, input json.RawMessage) (any, error) {
			var request struct {
				Minimum *string `json:"minAppVersion"`
			}
			if contract.Decode(input, &request) != nil {
				return nil, errors.New("invalid_argument")
			}
			result := map[string]any{"appVersion": contract.CurrentAppVersion()}
			if request.Minimum != nil {
				result["issue"] = contract.CheckAppVersion(contract.CurrentAppVersion(), *request.Minimum)
			} else if h.activated.Load() {
				result["builtins"] = builtin.Diagnostics()
			}
			return result, nil
		}},
		{Descriptor: broker.Descriptor{OperationID: "platform.plugins.report-failure", DomainOperationKey: "write", Available: h.snapshotAccess}, Call: h.reportFailure},
	}
}

func (h *Host) rescueExtension(ctx context.Context, input json.RawMessage) (any, error) {
	var request struct {
		Context   string `json:"context"`
		Key       string `json:"key"`
		Version   string `json:"version"`
		Uninstall bool   `json:"uninstall"`
	}
	if contract.Decode(input, &request) != nil || !contract.PluginKey(request.Key) || !contract.IsID(request.Version) {
		return nil, errors.New("invalid_argument")
	}
	h.mutation.Lock()
	defer h.mutation.Unlock()
	if err := h.write(ctx); err != nil {
		return nil, err
	}
	h.mu.Lock()
	damaged := h.extensionIssues[request.Key] == storage.ErrPackageReinstall.Error()
	h.mu.Unlock()
	if !h.SafeMode() && !damaged || request.Context != h.catalogContext {
		return nil, storage.ErrConflict
	}
	record, err := h.selected(ctx, request.Key)
	if err != nil {
		return nil, err
	}
	_, err = h.root.RescueExtension(ctx, request.Key, request.Version, record, !request.Uninstall)
	if err == nil && !h.SafeMode() {
		h.detach(request.Key)
		err = h.reconcileExtensions(ctx)
	}
	return map[string]bool{"ok": err == nil}, err
}

func (h *Host) reportFailure(ctx context.Context, input json.RawMessage) (any, error) {
	var request struct {
		Key      string `json:"key"`
		ID       string `json:"installationId"`
		Revision int64  `json:"revision"`
		Stage    string `json:"stage"`
		Code     string `json:"code"`
	}
	if contract.Decode(input, &request) != nil || request.Stage != "load" && request.Stage != "run" || request.Code != "extension_timeout" && request.Code != "load_failed" && request.Code != "runtime_failed" {
		return nil, errors.New("invalid_argument")
	}
	if err := h.write(ctx); err != nil {
		return nil, err
	}
	h.mutation.Lock()
	defer h.mutation.Unlock()
	h.mu.Lock()
	b := h.bindings[request.Key]
	h.mu.Unlock()
	if b == nil || b.record.ID() != request.ID || b.record.Revision() != request.Revision {
		return nil, storage.ErrConflict
	}
	b.failRuntime()
	h.setFailure(request.Key, b.record.Digest(), request.Stage, request.Code)
	return map[string]bool{"ok": true}, nil
}
