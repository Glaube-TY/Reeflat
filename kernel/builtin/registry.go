// Package builtin contains only resources shipped with this software build.
package builtin

import (
	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/storage"
)

func Included() bool { return len(compiledModules) > 0 }

func Available() []*contract.PackageEnvelope {
	modules := make([]*contract.PackageEnvelope, 0, len(compiledModules))
	for _, source := range compiledModules {
		pkg, err := decodeModule(source)
		if err == nil {
			modules = append(modules, pkg)
		}
	}
	return modules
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
