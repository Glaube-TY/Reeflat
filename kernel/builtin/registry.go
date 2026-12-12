// Package builtin contains only resources shipped with this software build.
package builtin

import (
	"maps"
	"slices"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func Included() bool { return len(compiledModules) > 0 }

type compiledAppearance struct {
	key, kind, source string
}

type Diagnostic struct {
	Key           string            `json:"key"`
	Kind          string            `json:"kind"`
	Name          map[string]string `json:"name"`
	Format        int               `json:"format"`
	SDK           int               `json:"sdk"`
	Version       string            `json:"version"`
	MinAppVersion string            `json:"minAppVersion"`
	Issue         string            `json:"issue"`
}

func inspect(key, kind, source string) (*contract.PackageEnvelope, Diagnostic) {
	result := Diagnostic{Key: key, Kind: kind, Name: map[string]string{"en": key, "zh": key}, Issue: "invalid_manifest"}
	pkg, err := decodeModule(source)
	if err != nil {
		return nil, result
	}
	declaration, err := contract.DecodePluginDeclaration(pkg.Declaration())
	if err != nil || declaration.Key != key || declaration.ExtensionKind() != kind {
		return nil, result
	}
	result.Name = declaration.Name
	result.Format = declaration.Format
	result.SDK = declaration.SDK
	result.Version = declaration.Version
	result.MinAppVersion = declaration.MinAppVersion
	result.Issue = declaration.CompatibilityIssue()
	return pkg, result
}

var registry = sync.OnceValues(func() ([]*contract.PackageEnvelope, []Diagnostic) {
	modules := make([]*contract.PackageEnvelope, 0, len(compiledModules))
	diagnostics := make([]Diagnostic, 0, len(compiledAppearances))
	for index, key := range compiledModuleKeys {
		var source string
		if index < len(compiledModules) {
			source = compiledModules[index]
		}
		pkg, result := inspect(key, "plugin", source)
		if pkg == nil {
			diagnostics = append(diagnostics, result)
		} else {
			modules = append(modules, pkg)
		}
	}
	for _, appearance := range compiledAppearances {
		_, result := inspect(appearance.key, appearance.kind, appearance.source)
		diagnostics = append(diagnostics, result)
	}
	return modules, diagnostics
})

func Available() []*contract.PackageEnvelope {
	modules, _ := registry()
	return slices.Clone(modules)
}

func Diagnostics() []Diagnostic {
	_, diagnostics := registry()
	results := slices.Clone(diagnostics)
	for index := range results {
		results[index].Name = maps.Clone(results[index].Name)
	}
	return results
}

func decodeModule(source string) (*contract.PackageEnvelope, error) {
	normalized, err := contract.NormalizeJSON([]byte(source))
	if err != nil {
		return nil, err
	}
	return contract.DecodePackageEnvelope(normalized)
}

func Modules() ([]*contract.PackageEnvelope, error) {
	modules := make([]*contract.PackageEnvelope, 0, len(compiledModules))
	for _, source := range compiledModules {
		pkg, err := decodeModule(source)
		if err != nil {
			return nil, err
		}
		modules = append(modules, pkg)
	}
	return modules, nil
}

// StoragePlans compiles only the package set selected by trusted software composition.
func StoragePlans(modules ...*contract.PackageEnvelope) ([]*storage.ModulePlan, error) {
	plans := []*storage.ModulePlan{}
	for _, module := range modules {
		if module == nil {
			return nil, storage.ErrDeclaration
		}
		declaration, err := contract.DecodePluginDeclaration(module.Declaration())
		if err != nil {
			return nil, err
		}
		if declaration.CompatibilityIssue() != "" {
			continue
		}
		if source := declaration.StorageJSON(); len(source) != 0 {
			plan, err := storage.CompileModuleStorage(declaration.Key, source)
			if err != nil {
				return nil, err
			}
			plans = append(plans, plan)
		}
	}
	return plans, nil
}
