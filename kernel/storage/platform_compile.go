package storage

import (
	"encoding/json"
	"errors"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/ncruces/go-sqlite3/driver"
	"github.com/ncruces/go-sqlite3/ext/fts5"
)

// CompilePlatformDeclaration is build tooling for trusted bundled SQL, never an SDK or Root mutation.
func CompilePlatformDeclaration(source []byte) ([]byte, error) {
	if len(source) > 4*1024*1024 {
		return nil, ErrDeclaration
	}
	var definition platformDefinition
	if err := contract.Decode(source, &definition); err != nil {
		return nil, err
	}
	if definition.Format != 1 || len(definition.Stores) != 4 || definition.State.ModuleDescriptionsJSON != "{}" {
		return nil, ErrDeclaration
	}
	for _, name := range []string{"core", "state", "index", "runtime"} {
		store := definition.Stores[name]
		if store == nil || len(store.Statements) == 0 || len(store.Statements) > 1024 {
			return nil, ErrDeclaration
		}
		db, err := driver.Open(":memory:", fts5.Register)
		if err != nil {
			return nil, err
		}
		db.SetMaxOpenConns(1)
		for _, statement := range store.Statements {
			if _, err = db.Exec(statement); err != nil {
				break
			}
		}
		var encoded []byte
		if err == nil {
			encoded, err = schemaDescription(db)
		}
		if err = errors.Join(err, db.Close()); err != nil {
			return nil, err
		}
		if err = contract.Decode(encoded, &store.Description); err != nil {
			return nil, err
		}
		store.canonical = encoded
	}
	var err error
	definition.State.Fingerprint, err = shapeFingerprint(definition.Stores["state"].canonical, definition.State.Contracts)
	if err != nil {
		return nil, err
	}
	encoded, err := json.Marshal(definition)
	if err != nil {
		return nil, err
	}
	var value any
	if err = contract.Decode(encoded, &value); err != nil {
		return nil, err
	}
	return contract.CanonicalJSON(value)
}
