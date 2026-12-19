package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
	"math"
	"regexp"
	"strings"
	"sync/atomic"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

const installationPrefix = "plugin-installation:"

var pluginDevicePattern = regexp.MustCompile("^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$")

type PluginSource string

const (
	PluginBundled PluginSource = "bundled"
	PluginUser    PluginSource = "user"
)

// PluginInstallation is the original retained device selection, not an execution grant.
type PluginInstallation struct {
	device, key, id, digest string
	revision                int64
	source                  PluginSource
	descriptor, encoded     []byte
	installed, enabled      bool
	plan                    *ModulePlan
}

func (p *PluginInstallation) ID() string           { return p.id }
func (p *PluginInstallation) Key() string          { return p.key }
func (p *PluginInstallation) Digest() string       { return p.digest }
func (p *PluginInstallation) Revision() int64      { return p.revision }
func (p *PluginInstallation) Source() PluginSource { return p.source }
func (p *PluginInstallation) Installed() bool      { return p.installed }
func (p *PluginInstallation) Enabled() bool        { return p.enabled }
func (p *PluginInstallation) Descriptor() []byte   { return bytes.Clone(p.descriptor) }
func (p *PluginInstallation) MarshalJSON() ([]byte, error) {
	if len(p.descriptor) == 0 {
		return nil, ErrIncompatible
	}
	return bytes.Clone(p.encoded), nil
}

func decodeInstallation(device, key string, source []byte) (*PluginInstallation, error) {
	var raw struct {
		Format         int             `json:"format"`
		InstallationID string          `json:"installationId"`
		Revision       int64           `json:"revision"`
		Descriptor     json.RawMessage `json:"descriptor"`
		Digest         string          `json:"digest"`
		Source         PluginSource    `json:"source"`
		Installed      bool            `json:"installed"`
		Enabled        bool            `json:"enabled"`
	}
	var fields map[string]any
	if len(source) > 128*1024 || contract.Decode(source, &fields) != nil || len(fields) != 8 || contract.Decode(source, &raw) != nil {
		return nil, ErrIncompatible
	}
	for _, name := range []string{"format", "installationId", "revision", "descriptor", "digest", "source", "installed", "enabled"} {
		if _, ok := fields[name]; !ok {
			return nil, ErrIncompatible
		}
	}
	decode := contract.DecodePluginDeclaration
	if raw.Source == PluginBundled {
		decode = contract.DecodeBundledSelection
	}
	declaration, err := decode(raw.Descriptor)
	if err != nil || declaration.Key != key || raw.Format != 1 || !contract.IsID(raw.InstallationID) || raw.Revision < 0 || !bareHashPattern.MatchString(raw.Digest) || raw.Source != PluginBundled && raw.Source != PluginUser || !raw.Installed && raw.Enabled {
		return nil, ErrIncompatible
	}
	plan, err := compilePluginStorage(declaration)
	if err != nil {
		return nil, ErrIncompatible
	}
	if _, ok := fields["installed"].(bool); !ok {
		return nil, ErrIncompatible
	}
	if _, ok := fields["enabled"].(bool); !ok {
		return nil, ErrIncompatible
	}
	if _, ok := fields["revision"].(json.Number); !ok {
		return nil, ErrIncompatible
	}
	return &PluginInstallation{plan: plan, device: device, key: key, id: raw.InstallationID, digest: raw.Digest, revision: raw.Revision, source: raw.Source, descriptor: declaration.Bytes(), encoded: bytes.Clone(source), installed: raw.Installed, enabled: raw.Enabled}, nil
}
func (r *Root) pluginRegistryCurrent() error {
	if r.closed.Load() {
		return ErrForbidden
	}
	if _, err := r.databasePath("core"); err != nil {
		return err
	}
	return r.verifyStore(r.db["core"], "core")
}

type installationSnapshot struct {
	device           string
	revision         uint64
	external, schema int64
	records          []*PluginInstallation
}

func (snapshot *installationSnapshot) copy() []*PluginInstallation {
	records := make([]*PluginInstallation, len(snapshot.records))
	for i, record := range snapshot.records {
		clone := *record
		clone.descriptor = bytes.Clone(record.descriptor)
		clone.encoded = bytes.Clone(record.encoded)
		records[i] = &clone
	}
	return records
}

func (r *Root) pluginInstallations(ctx context.Context, device string) ([]*PluginInstallation, error) {
	defer syncv1.Measure(ctx, "pluginInstallations")()
	if !pluginDevicePattern.MatchString(device) {
		return nil, ErrForbidden
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	current := &installationSnapshot{device: device, revision: r.coreRevision.Load()}
	if err = tx.QueryRowContext(ctx, "SELECT (SELECT data_version FROM pragma_data_version),(SELECT schema_version FROM pragma_schema_version)").Scan(&current.external, &current.schema); err != nil {
		return nil, err
	}
	if cache := r.installations.Load(); cache != nil && cache.device == device && cache.revision == current.revision && cache.external == current.external && cache.schema == current.schema {
		return cache.copy(), tx.Commit()
	}
	defer syncv1.Measure(ctx, "plugin.compile")()
	rows, err := tx.QueryContext(ctx, "SELECT setting_key,CASE WHEN length(CAST(value_json AS BLOB))<=131072 THEN value_json END FROM app_settings WHERE scope=? AND setting_key LIKE 'plugin-installation:%' ORDER BY setting_key LIMIT 129", "device:"+device)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	result := make([]*PluginInstallation, 0)
	seen := map[string]*PluginInstallation{}
	for rows.Next() {
		var key string
		var source sql.NullString
		if err := rows.Scan(&key, &source); err != nil {
			return nil, err
		}
		name := strings.TrimPrefix(key, installationPrefix)
		if !strings.HasPrefix(key, installationPrefix) || !contract.PluginKey(name) {
			continue
		}
		item, issue := decodeInstallation(device, name, []byte(source.String))
		if issue != nil {
			item = &PluginInstallation{device: device, key: name, encoded: []byte(source.String)}
		} else if duplicate := seen[item.id]; duplicate != nil {
			duplicate.plan, item.plan = nil, nil
			duplicate.descriptor, duplicate.enabled = nil, false
			item.descriptor, item.enabled = nil, false
		} else {
			seen[item.id] = item
		}
		result = append(result, item)
	}
	if err = rows.Err(); err != nil {
		return nil, err
	}
	if err = tx.Commit(); err != nil {
		return nil, err
	}
	current.records = result
	r.installations.Store(current)
	return current.copy(), nil
}
func (r *Root) PluginInstallations(ctx context.Context, device string) ([]*PluginInstallation, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	return r.pluginInstallations(ctx, device)
}

// SelectPlugin is trusted Host composition. Source is bound here, never read from package claims.
func (r *Root) SelectPlugin(ctx context.Context, device string, descriptor []byte, digest string, source PluginSource, expected *PluginInstallation) (*PluginInstallation, error) {
	return r.selectPlugin(ctx, device, descriptor, digest, source, expected, false)
}

func (r *Root) RegisterBundled(ctx context.Context, device string, descriptor []byte, digest string, expected *PluginInstallation) (*PluginInstallation, error) {
	if contract.IsReadOnly(ctx) {
		return nil, ErrForbidden
	}
	return r.selectPlugin(ctx, device, descriptor, digest, PluginBundled, expected, true)
}
func (r *Root) selectPlugin(ctx context.Context, device string, descriptor []byte, digest string, source PluginSource, expected *PluginInstallation, bundled bool) (*PluginInstallation, error) {
	declaration, err := contract.DecodePluginDeclaration(descriptor)
	if err != nil || !pluginDevicePattern.MatchString(device) || !bareHashPattern.MatchString(digest) || source != PluginBundled && source != PluginUser {
		return nil, ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.requirePluginStorage(declaration); err != nil {
		return nil, err
	}
	if _, err := r.CheckPluginVersion(ctx, declaration); err != nil {
		return nil, err
	}
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	records, err := r.pluginInstallations(ctx, device)
	if err != nil {
		return nil, err
	}
	var current *PluginInstallation
	for _, record := range records {
		if record.key == declaration.Key {
			current = record
		}
	}
	if !sameInstallation(current, expected) || expected != nil && expected.device != device {
		return nil, ErrConflict
	}
	if current != nil && current.source != source {
		return nil, ErrConflict
	}
	if current == nil && len(records) >= 128 {
		return nil, errors.New("installation_limit")
	}
	if current != nil && current.source == source {
		if bundled && current.installed && current.digest == digest && bytes.Equal(current.descriptor, declaration.Bytes()) {
			return current, nil
		}
		previous, err := contract.DecodePluginDeclaration(current.descriptor)
		if err != nil {
			return nil, errors.Join(ErrConflict, err)
		}
		if !declaration.PreservesInstallationContract(previous) || !bundled && !declaration.PreservesPublicAPIs(previous) {
			return nil, ErrConflict
		}
	}
	id, revision := "", int64(0)
	if current == nil {
		id, err = contract.NewID()
		if err != nil {
			return nil, err
		}
	} else {
		if current.revision == math.MaxInt64 {
			return nil, ErrConflict
		}
		id = current.id
		revision = current.revision + 1
	}
	enabled := false
	if bundled {
		enabled = current == nil || current.enabled
	}
	return r.storeInstallation(ctx, device, declaration.Key, id, revision, declaration.Bytes(), digest, source, true, enabled, current)
}
func (r *Root) SetPluginState(ctx context.Context, expected *PluginInstallation, installed, enabled bool) (*PluginInstallation, error) {
	if expected == nil || !installed && enabled {
		return nil, ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	records, err := r.pluginInstallations(ctx, expected.device)
	if err != nil {
		return nil, err
	}
	var current *PluginInstallation
	for _, record := range records {
		if record.key == expected.key {
			current = record
		}
	}
	if !sameInstallation(current, expected) || current.revision == math.MaxInt64 {
		return nil, ErrConflict
	}
	if enabled {
		declaration, err := contract.DecodePluginDeclaration(current.descriptor)
		if err != nil {
			return nil, err
		}
		if _, err = r.CheckPluginVersion(ctx, declaration); err != nil {
			return nil, err
		}
	}
	return r.storeInstallation(ctx, current.device, current.key, current.id, current.revision+1, current.descriptor, current.digest, current.source, installed, enabled, current)
}
func sameInstallation(a, b *PluginInstallation) bool {
	if a == nil || b == nil {
		return a == b
	}
	return a.device == b.device && a.key == b.key && a.revision == b.revision && a.id == b.id && bytes.Equal(a.encoded, b.encoded)
}
func (r *Root) storeInstallation(ctx context.Context, device, key, id string, revision int64, descriptor []byte, digest string, source PluginSource, installed, enabled bool, previous *PluginInstallation) (*PluginInstallation, error) {
	var declaration map[string]any
	if contract.Decode(descriptor, &declaration) != nil {
		return nil, ErrIncompatible
	}
	encoded, err := contract.CanonicalJSON(map[string]any{"format": 1, "installationId": id, "revision": revision, "descriptor": declaration, "digest": digest, "source": string(source), "installed": installed, "enabled": enabled})
	if err != nil {
		return nil, err
	}
	record, err := decodeInstallation(device, key, encoded)
	if err != nil {
		return nil, err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	var result sql.Result
	if previous == nil {
		result, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) SELECT ?,?,?,? WHERE NOT EXISTS(SELECT 1 FROM app_settings WHERE scope=? AND setting_key=?) AND (SELECT count(*) FROM app_settings WHERE scope=? AND setting_key LIKE 'plugin-installation:%')<128", "device:"+device, installationPrefix+key, string(encoded), time.Now().Unix(), "device:"+device, installationPrefix+key, "device:"+device)
	} else {
		// Compare retained record fields as well as revision; an out-of-band edit is never overwritten.
		var actual string
		err = tx.QueryRowContext(ctx, "SELECT CASE WHEN length(CAST(value_json AS BLOB))<=131072 THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?", "device:"+device, installationPrefix+key).Scan(&actual)
		if err != nil {
			return nil, err
		}
		decoded, err := decodeInstallation(device, key, []byte(actual))
		if err != nil || !sameInstallation(decoded, previous) {
			return nil, ErrConflict
		}
		result, err = tx.ExecContext(ctx, "UPDATE app_settings SET value_json=?,updated_at=? WHERE scope=? AND setting_key=? AND value_json=?", string(encoded), time.Now().Unix(), "device:"+device, installationPrefix+key, actual)
	}
	if err != nil {
		return nil, err
	}
	affected, err := result.RowsAffected()
	if err != nil || affected != 1 {
		return nil, ErrConflict
	}
	if previous != nil && (!installed || !previous.installed || previous.source != source) {
		if _, err := tx.ExecContext(ctx, "DELETE FROM device_panel_bindings WHERE device_id=? AND binding_key GLOB ?", device, "plugin-resource:"+previous.id+":*"); err != nil {
			return nil, err
		}
		if _, err := tx.ExecContext(ctx, "DELETE FROM app_settings WHERE scope=? AND json_extract(value_json,'$.installationId')=?", "external-files:"+key, previous.id); err != nil {
			return nil, err
		}
	}
	var readback string
	if err := tx.QueryRowContext(ctx, "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?", "device:"+device, installationPrefix+key).Scan(&readback); err != nil || readback != string(encoded) {
		return nil, ErrIncompatible
	}
	if err := tx.Commit(); err != nil {
		r.invalidatePlugin(device, key)
		return nil, errors.Join(ErrUnknown, err)
	}
	r.invalidatePlugin(device, key)
	return record, nil
}
func (r *Root) invalidatePlugin(device, key string) {
	if epoch := r.pluginEpochs[device+":"+key]; epoch != nil {
		epoch.Add(1)
	}
}
func (r *Root) PluginDependency(ctx context.Context, expected *PluginInstallation) (func() error, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	session, err := r.pluginSession(ctx, expected)
	if err != nil {
		return nil, err
	}
	if _, err := r.CheckPluginVersion(ctx, session.recordDeclaration); err != nil {
		return nil, err
	}
	return session.Current, nil
}

func (r *Root) pluginSession(ctx context.Context, current *PluginInstallation) (*Session, error) {
	if current == nil || !current.installed || !current.enabled {
		return nil, ErrForbidden
	}
	if err := r.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	if err := requireInstallationSelection(ctx, r.db["core"], current); err != nil {
		return nil, err
	}
	declaration, err := contract.DecodePluginDeclaration(current.descriptor)
	if err != nil {
		return nil, ErrForbidden
	}
	if issue := declaration.CompatibilityIssue(); issue != "" {
		return nil, errors.New(issue)
	}
	if err := r.checkPluginPlan(declaration, current.plan); err != nil {
		return nil, err
	}
	identity := current.device + ":" + current.key
	if r.pluginEpochs == nil {
		r.pluginEpochs = make(map[string]*atomic.Uint64)
	}
	epoch := r.pluginEpochs[identity]
	if epoch == nil {
		epoch = &atomic.Uint64{}
		r.pluginEpochs[identity] = epoch
	}
	return &Session{root: r, selection: current, owner: current.key, installation: current.id, epoch: epoch, generation: epoch.Load(), recordDeclaration: declaration}, nil
}

func (r *Root) BindPlugin(ctx context.Context, expected *PluginInstallation, references ...ReferenceSourceFactory) (*Session, error) {
	if len(references) > 1 {
		return nil, ErrForbidden
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	session, err := r.pluginSession(ctx, expected)
	if err != nil {
		return nil, err
	}
	declaration := session.recordDeclaration
	if err := r.bindPluginVersion(ctx, declaration); err != nil {
		return nil, err
	}
	session.cursorContext, err = contract.NewID()
	if err != nil {
		return nil, err
	}
	if len(references) == 1 {
		session.referenceSources = references[0]
	}
	session.entitySources = declaration.EntitySources
	session.entityIntents = declaration.EntitySourceIntents
	session.dataPlan = expected.plan
	session.read = declaration.Runtime != "static"
	session.write = session.read && !contract.IsReadOnly(ctx)
	session.configuration = declaration.Configuration
	if expected.source == PluginUser && session.write && !r.extensionRescue.Load() {
		if err := session.resumeExtensionFiles(ctx); err != nil {
			return nil, err
		}
	}
	return session, nil
}
