package catalog

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"slices"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func decodeUserPackage(source []byte) (*contract.PackageEnvelope, *contract.PluginDeclaration, error) {
	pkg, err := contract.DecodeExtensionPackage(source)
	if err != nil {
		return nil, nil, err
	}
	declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
	if err != nil {
		return nil, nil, err
	}
	if source := declaration.StorageJSON(); source != nil {
		if _, err := storage.CompileModuleStorage(declaration.Key, source); err != nil {
			return nil, nil, err
		}
	}
	switch declaration.Key {
	case "platform", "reeflat-default", "kestrel-web", "reeflat-linear":
		return nil, nil, storage.ErrConflict
	}
	return pkg, declaration, nil
}

func checkUserPackageSelection(declaration *contract.PluginDeclaration, previous *storage.PluginInstallation) error {
	if slices.Contains(builtinKeys, declaration.Key) || previous != nil && previous.Source() != storage.PluginUser {
		return storage.ErrConflict
	}
	if previous != nil {
		before, err := contract.DecodePluginDeclaration(previous.Descriptor())
		if err != nil {
			return err
		}
		if !declaration.PreservesPublishedContract(before) {
			return storage.ErrConflict
		}
	}
	for _, view := range declaration.Views {
		if view.Kind == "component" {
			return storage.ErrForbidden
		}
	}
	return nil
}

type packageRequest struct {
	Enable           bool   `json:"enable,omitempty"`
	Kind             string `json:"kind,omitempty"`
	PackageBase64    string `json:"packageBase64"`
	ExpectedRevision *int64 `json:"expectedRevision,omitempty"`
	Key              string `json:"key,omitempty"`
	Context          string `json:"context,omitempty"`
}

func (h *Host) decodePackageRequest(input json.RawMessage) (packageRequest, []byte, error) {
	var request packageRequest
	if len(input) > 6*1024*1024 || contract.DecodePackageControl(input, &request) != nil || (request.Key != "" && !contract.PluginKey(request.Key)) || !validExtensionKind(request.Kind) {
		return request, nil, errors.New("invalid_argument")
	}
	if request.Context != "" && request.Context != h.catalogContext {
		return request, nil, storage.ErrConflict
	}
	if len(request.PackageBase64) > ((contract.MaxPluginPackageBytes+2)/3)*4 {
		return request, nil, storage.ErrBodyTooLarge
	}
	source, err := base64.StdEncoding.Strict().DecodeString(request.PackageBase64)
	if err != nil || len(source) > contract.MaxPluginPackageBytes || base64.StdEncoding.EncodeToString(source) != request.PackageBase64 {
		return request, nil, errors.New("invalid_argument")
	}
	if request.Kind != "" {
		_, declaration, err := decodeUserPackage(source)
		if err != nil {
			return request, nil, err
		}
		if declaration.ExtensionKind() != request.Kind {
			return request, nil, errors.New("invalid_argument")
		}
	}
	return request, source, nil
}
func (h *Host) inspectPackage(ctx context.Context, input json.RawMessage) (any, error) {
	request, source, err := h.decodePackageRequest(input)
	if err != nil {
		return nil, err
	}
	if request.ExpectedRevision != nil || request.Enable {
		return nil, errors.New("invalid_argument")
	}
	pkg, declaration, err := decodeUserPackage(source)
	if err != nil {
		return nil, err
	}
	if request.Key != "" && request.Key != declaration.Key {
		return nil, storage.ErrConflict
	}
	h.mutation.Lock()
	defer h.mutation.Unlock()
	if err := h.current(ctx); err != nil {
		return nil, err
	}
	previous, err := h.selected(ctx, declaration.Key)
	if err != nil {
		return nil, err
	}
	if err := checkUserPackageSelection(declaration, previous); err != nil {
		return nil, err
	}
	stored, versionErr := h.root.CheckPluginVersion(ctx, declaration)
	issue := versionFailure(declaration, versionErr)
	var revision *int64
	selected := false
	if previous != nil {
		value := previous.Revision()
		revision = &value
		selected = previous.Installed() && previous.Digest() == pkg.Digest()
		if selected && issue == nil && h.permitsExtension(previous) {
			if _, err := h.root.LoadPluginPackage(ctx, previous); err != nil {
				return nil, err
			}
		}
	}
	inspection := map[string]any{"format": declaration.Format, "minAppVersion": declaration.MinAppVersion, "storedDataSchemaVersion": stored, "issue": issue, "kind": declaration.ExtensionKind(), "key": declaration.Key, "name": declaration.Name, "version": declaration.Version, "digest": pkg.Digest(), "environments": declaration.Environments, "activationAvailable": h.activated.Load() && issue == nil && supported(declaration) == nil && h.supports(ctx, declaration.Environments), "expectedRevision": revision, "selected": selected, "installed": previous != nil && previous.Installed(), "context": h.catalogContext}
	if declaration.Runtime != "static" {
		inspection["dataSchemaVersion"] = declaration.DataSchemaVersion
	} else {
		inspection["appearance"] = declaration.Appearance
	}
	return inspection, nil
}
