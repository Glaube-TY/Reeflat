package storage

import (
	"bytes"
	_ "embed"
	"encoding/json"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

// Platform SQL is a data-format declaration, not a business runtime or plugin-supplied DDL.
//
//go:embed assets/platform.json
var platformDeclarations []byte

type platformStore struct {
	Statements  []string       "json:\"statements\""
	Description map[string]any "json:\"description\""
	canonical   []byte
}

type platformDefinition struct {
	universal  bool
	modules    map[string]*ModulePlan
	Format     int                       "json:\"format\""
	Provenance map[string]any            "json:\"provenance,omitempty\""
	Stores     map[string]*platformStore "json:\"stores\""
	State      struct {
		Contracts              map[string]any   "json:\"contracts\""
		Fingerprint            string           "json:\"fingerprint\""
		Adapters               []map[string]any "json:\"adapters\""
		TableOrder             []string         "json:\"tableOrder\""
		ModuleDescriptionsJSON string           "json:\"moduleDescriptionsJson\""
	} "json:\"state\""
}

var platformSchema = sync.OnceValues(func() (*platformDefinition, error) {
	decoder := json.NewDecoder(bytes.NewReader(platformDeclarations))
	decoder.UseNumber()
	var definition platformDefinition
	if err := decoder.Decode(&definition); err != nil {
		return nil, err
	}
	if definition.Format != 1 || len(definition.Stores) != 4 || definition.State.ModuleDescriptionsJSON != "{}" {
		return nil, ErrIncompatible
	}
	for _, key := range []string{"core", "state", "index", "runtime"} {
		store := definition.Stores[key]
		if store == nil || len(store.Statements) == 0 {
			return nil, ErrIncompatible
		}
		canonical, err := contract.CanonicalJSON(store.Description)
		if err != nil {
			return nil, err
		}
		store.canonical = canonical
	}
	hash, err := shapeFingerprint(definition.Stores["state"].canonical, definition.State.Contracts)
	if err != nil || hash != definition.State.Fingerprint {
		return nil, ErrIncompatible
	}
	return &definition, nil
})
