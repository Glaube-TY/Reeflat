package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"sync"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/foundation"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

const sparseFeature = "sparse-records@1"

type storeFeatures string

const sparseFeatures storeFeatures = sparseFeature

func (f storeFeatures) Sparse() bool { return f == sparseFeatures }
func (f storeFeatures) MarshalJSON() ([]byte, error) {
	if f == "" {
		return []byte("[]"), nil
	}
	if !f.Sparse() {
		return nil, ErrUnsupportedFormat
	}
	return json.Marshal([]string{sparseFeature})
}
func (f *storeFeatures) UnmarshalJSON(raw []byte) error {
	if err := foundation.Open.CheckFeatures(raw, map[string]bool{sparseFeature: true}); err != nil {
		return errors.Join(ErrUnsupportedFormat, err)
	}
	var names []string
	if err := json.Unmarshal(raw, &names); err != nil {
		return err
	}
	*f = ""
	if len(names) > 0 {
		*f = sparseFeatures
	}
	return nil
}

var sparseSchema = sync.OnceValues(func() (*platformDefinition, error) {
	return buildUniversalSchema(map[string][]string{
		"state": {
			`CREATE TABLE sparse_groups(entity TEXT NOT NULL,field TEXT NOT NULL,group_id TEXT NOT NULL,PRIMARY KEY(entity,field)) STRICT`,
			`CREATE TABLE sparse_replica(singleton INTEGER PRIMARY KEY CHECK(singleton=1),binding TEXT NOT NULL,watermark INTEGER NOT NULL,proof TEXT NOT NULL) STRICT`,
			`CREATE TABLE sparse_journal(id TEXT PRIMARY KEY,request TEXT NOT NULL UNIQUE,envelope TEXT NOT NULL,pending INTEGER NOT NULL CHECK(pending IN (0,1)),isolation TEXT NOT NULL) STRICT`,
			`CREATE TABLE sparse_clock(singleton INTEGER PRIMARY KEY CHECK(singleton=1),revision INTEGER NOT NULL,catalog TEXT NOT NULL) STRICT`,
			`INSERT INTO sparse_clock VALUES(1,0,'')`,
			`CREATE TABLE sparse_editions(id TEXT PRIMARY KEY,version INTEGER NOT NULL UNIQUE) STRICT`,
			`CREATE TABLE sparse_ids(id TEXT PRIMARY KEY,kind TEXT NOT NULL,source TEXT NOT NULL,parent TEXT NOT NULL,created_by TEXT NOT NULL) STRICT`,
			`CREATE TABLE sparse_catalog(id TEXT PRIMARY KEY REFERENCES sparse_ids,body TEXT NOT NULL CHECK(json_valid(body)),version INTEGER NOT NULL) STRICT`,
			`CREATE TABLE sparse_descriptions(id TEXT NOT NULL REFERENCES sparse_ids,version INTEGER NOT NULL,body TEXT NOT NULL CHECK(json_valid(body)),PRIMARY KEY(id,version)) STRICT`,
			`CREATE TABLE sparse_records(entity_id TEXT PRIMARY KEY REFERENCES sparse_ids,collection TEXT NOT NULL REFERENCES sparse_catalog,deleted INTEGER NOT NULL CHECK(deleted IN (0,1)),business_time TEXT NOT NULL,created_at INTEGER NOT NULL,revision INTEGER NOT NULL CHECK(revision>0),payload TEXT NOT NULL CHECK(json_valid(payload))) STRICT`,
			`CREATE INDEX sparse_timeline ON sparse_records(collection,deleted,business_time,created_at,entity_id)`,
			`CREATE INDEX sparse_collection ON sparse_records(collection,deleted,entity_id)`,
			`CREATE TABLE sparse_items(entity TEXT NOT NULL REFERENCES sparse_records,field TEXT NOT NULL REFERENCES sparse_catalog,element TEXT NOT NULL REFERENCES sparse_ids,position INTEGER NOT NULL,body TEXT NOT NULL CHECK(json_valid(body)),PRIMARY KEY(entity,field,position),UNIQUE(element)) STRICT`,
			`CREATE TABLE sparse_claims(field TEXT NOT NULL REFERENCES sparse_catalog,normalized TEXT NOT NULL,entity TEXT NOT NULL REFERENCES sparse_records,PRIMARY KEY(field,normalized),UNIQUE(entity,field)) STRICT`,
			`CREATE TABLE sparse_links(entity TEXT NOT NULL REFERENCES sparse_records,field TEXT NOT NULL REFERENCES sparse_catalog,target TEXT NOT NULL REFERENCES sparse_records,PRIMARY KEY(entity,field,target)) STRICT`,
			`CREATE INDEX sparse_inbound ON sparse_links(target)`,
			`CREATE TABLE sparse_history(entity TEXT NOT NULL REFERENCES sparse_records,field TEXT NOT NULL REFERENCES sparse_catalog,revision INTEGER NOT NULL,body TEXT NOT NULL CHECK(json_valid(body)),PRIMARY KEY(entity,field,revision)) STRICT`,
			`CREATE TABLE sparse_conflicts(entity TEXT NOT NULL REFERENCES sparse_records,field TEXT NOT NULL REFERENCES sparse_catalog,head TEXT NOT NULL,body TEXT NOT NULL CHECK(json_valid(body)),PRIMARY KEY(entity,field,head)) STRICT`,
			`CREATE TABLE sparse_receipts(request TEXT PRIMARY KEY,digest TEXT NOT NULL,entity TEXT NOT NULL,revision INTEGER NOT NULL) STRICT`,
			`CREATE TABLE sparse_objects(object_id TEXT PRIMARY KEY REFERENCES sparse_ids,sha256 TEXT NOT NULL,bytes INTEGER NOT NULL CHECK(bytes BETWEEN 0 AND 67108864),layout TEXT NOT NULL) STRICT`,
			`CREATE TABLE sparse_attachments(version_id TEXT PRIMARY KEY REFERENCES sparse_ids,attachment TEXT NOT NULL REFERENCES sparse_ids,object_id TEXT NOT NULL REFERENCES sparse_objects,predecessor TEXT REFERENCES sparse_attachments,name TEXT NOT NULL,mime TEXT NOT NULL,deleted INTEGER NOT NULL CHECK(deleted IN (0,1))) STRICT`,
			`CREATE TABLE sparse_assets(entity TEXT NOT NULL REFERENCES sparse_records,field TEXT NOT NULL REFERENCES sparse_catalog,version_id TEXT NOT NULL REFERENCES sparse_attachments,PRIMARY KEY(entity,field,version_id)) STRICT`,
		},
		"index": {
			`CREATE TABLE sparse_projection(field TEXT PRIMARY KEY,revision INTEGER NOT NULL) STRICT`,
			`CREATE TABLE sparse_terms(field TEXT NOT NULL,kind TEXT NOT NULL,term TEXT NOT NULL,business_time TEXT NOT NULL,created_at INTEGER NOT NULL,entity_id TEXT NOT NULL,PRIMARY KEY(field,kind,term,business_time,created_at,entity_id)) STRICT`,
		},
		"runtime": {
			`CREATE TABLE sparse_import(singleton INTEGER PRIMARY KEY CHECK(singleton=1),target TEXT NOT NULL,base TEXT NOT NULL,cut TEXT NOT NULL,endpoint TEXT NOT NULL,phase TEXT NOT NULL) STRICT`,
			`CREATE TABLE sparse_uploads(request TEXT PRIMARY KEY,subject TEXT NOT NULL,dataset TEXT NOT NULL,attachment TEXT NOT NULL,version_id TEXT NOT NULL,object_id TEXT NOT NULL,sha256 TEXT NOT NULL,bytes INTEGER NOT NULL CHECK(bytes BETWEEN 0 AND 67108864),received INTEGER NOT NULL CHECK(received BETWEEN 0 AND bytes),prefix_hash TEXT NOT NULL,stage TEXT NOT NULL UNIQUE,lease INTEGER NOT NULL) STRICT`,
		},
	})
})

func (r *Root) useSparseSchema() error {
	if len(r.definition.modules) != 0 {
		return ErrIncompatible
	}
	base, err := sparseSchema()
	if err != nil {
		return err
	}
	definition := *base
	definition.modules = map[string]*ModulePlan{}
	return r.useSchema(&definition)
}

func OpenSparse(directory string, create bool, secrets platform.SecretProtector) (*Root, error) {
	return openRootWithOptions(directory, secrets, rootOpenOptions{create: create, sparse: true})
}

func (r *Root) sparseTx(ctx context.Context, write bool, run func(*sql.Tx) error) error {
	return r.sparseTransaction(ctx, write, false, run)
}
func (r *Root) sparseTransaction(ctx context.Context, write, replica bool, run func(*sql.Tx) error) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if write {
		if contract.IsReadOnly(ctx) {
			return ErrForbidden
		}
		if err := r.beginSharedWrite(ctx); err != nil {
			return err
		}
		defer r.sharedWrites.Unlock()
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed.Load() || r.generation == nil || !r.generation.Features.Sparse() {
		return ErrForbidden
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	tx, err := r.db["state"].BeginTx(ctx, &sql.TxOptions{ReadOnly: !write})
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err = r.guardState(ctx, tx); err != nil {
		return err
	}
	if write && !replica {
		var bound bool
		if err = tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM sparse_replica)").Scan(&bound); err != nil {
			return err
		}
		if bound {
			return ErrForbidden
		}
	}
	if err = run(tx); err != nil {
		return err
	}
	if !write {
		return nil
	}
	return r.commitSharedState(tx)
}
