package storage

import (
	"bytes"
	"context"
	"database/sql"
	"errors"
	"path/filepath"
	"slices"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

func resourcePathInside(path, root string) bool {
	relative, err := filepath.Rel(root, path)
	return err == nil && (relative == "." || relative != ".." && !strings.HasPrefix(relative, ".."+string(filepath.Separator)) && !filepath.IsAbs(relative))
}

func (s *Session) resourceSelection(ctx context.Context, query interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, identity DialogIdentity, slot string, write bool) error {
	if s.selection == nil || !contract.PluginKey(slot) || !contract.IsID(identity.WorkspaceID) || !contract.IsID(identity.PanelID) || !contract.PluginKey(identity.ViewKey) {
		return ErrForbidden
	}
	if err := s.currentSelection(ctx, query); err != nil {
		return err
	}
	declaration, err := contract.DecodePluginDeclaration(s.selection.descriptor)
	if err != nil {
		return err
	}
	allowed := false
	for _, capability := range declaration.RequiredCapabilities {
		if write {
			allowed = allowed || capability == "system.resources.select"
		} else {
			allowed = allowed || strings.HasPrefix(capability, "system.resources.")
		}
	}
	if !allowed || write && contract.IsReadOnly(ctx) {
		return ErrForbidden
	}
	return s.root.requireWorkspacePanel(ctx, s.owner, identity)
}
func (s *Session) resourceBindingKey(slot string) (string, error) {
	code := s.selection.digest
	if s.selection.source == PluginBundled {
		declaration, err := contract.DecodePluginDeclaration(s.selection.descriptor)
		if err != nil {
			return "", err
		}
		capabilities := []string{}
		for _, capability := range declaration.RequiredCapabilities {
			if strings.HasPrefix(capability, "system.resources.") {
				capabilities = append(capabilities, capability)
			}
		}
		slices.Sort(capabilities)
		// Software-only updates retain folder consent; changed resource capabilities require it again.
		code = digest([]byte(strings.Join(capabilities, "\x00")))
	}
	return "plugin-resource:" + s.selection.id + ":" + code + ":" + slot, nil
}
func (s *Session) readResourceBinding(ctx context.Context, query interface {
	QueryRowContext(context.Context, string, ...any) *sql.Row
}, identity DialogIdentity, slot string) (*platform.DirectoryGrant, *string, error) {
	key, err := s.resourceBindingKey(slot)
	if err != nil {
		return nil, nil, err
	}
	var kind sql.NullString
	var source sql.NullString
	var updated any
	err = query.QueryRowContext(ctx, "SELECT CASE WHEN binding_kind='localDirectory' THEN binding_kind END,CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=16384 THEN value_json END,CASE WHEN typeof(updated_at)='integer' THEN updated_at END FROM device_panel_bindings WHERE device_id=? AND panel_id=? AND binding_key=?", s.selection.device, identity.PanelID, key).Scan(&kind, &source, &updated)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil, nil
	}
	if err != nil {
		return nil, nil, err
	}
	stamp, validTime := updated.(int64)
	if !kind.Valid || kind.String != "localDirectory" || !source.Valid || !validTime || stamp < 0 {
		return nil, nil, ErrIncompatible
	}
	var grant platform.DirectoryGrant
	if contract.Decode([]byte(source.String), &grant) != nil || (!platform.ValidDirectoryGrant(grant) || !contract.IsID(grant.AuthorizationID)) {
		return nil, nil, ErrIncompatible
	}
	encoded, err := contract.MarshalJSON(grant)
	if err != nil || !bytes.Equal(encoded, []byte(source.String)) {
		return nil, nil, ErrIncompatible
	}
	return &grant, &source.String, nil
}
func (s *Session) ResourceBinding(ctx context.Context, identity DialogIdentity, slot string) (*platform.DirectoryGrant, error) {
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	if err := s.root.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	if err := s.resourceSelection(ctx, s.root.db["core"], identity, slot, false); err != nil {
		return nil, err
	}
	grant, _, err := s.readResourceBinding(ctx, s.root.db["core"], identity, slot)
	return grant, err
}
func (s *Session) ResourceBindingCurrent(ctx context.Context, identity DialogIdentity, slot string, expected *platform.DirectoryGrant) error {
	actual, err := s.ResourceBinding(ctx, identity, slot)
	if err != nil {
		return err
	}
	if !sameResourceGrant(actual, expected) {
		return ErrForbidden
	}
	return nil
}
func sameResourceGrant(a, b *platform.DirectoryGrant) bool {
	if a == nil || b == nil {
		return a == b
	}
	return *a == *b
}

// SetResourceBinding is trusted native composition; a guest never supplies a path or grant.
func (s *Session) SetResourceBinding(ctx context.Context, identity DialogIdentity, slot string, expected, next *platform.DirectoryGrant) (resultErr error) {
	if next != nil && (!platform.ValidDirectoryGrant(*next) || !contract.IsID(next.AuthorizationID) || resourcePathInside(next.Path, s.root.path)) {
		return ErrForbidden
	}
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	r := s.root
	if err := r.pluginRegistryCurrent(); err != nil {
		return err
	}
	tx, err := r.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := s.resourceSelection(ctx, tx, identity, slot, true); err != nil {
		return err
	}
	actual, previous, err := s.readResourceBinding(ctx, tx, identity, slot)
	if err != nil {
		return err
	}
	if !sameResourceGrant(actual, expected) {
		return ErrConflict
	}
	if sameResourceGrant(actual, next) {
		return nil
	}
	encoded, err := contract.MarshalJSON(next)
	if err != nil {
		return err
	}
	if len(encoded) > 16384 {
		return ErrBodyTooLarge
	}
	now := time.Now().Unix()
	if err := ensureLayoutDevice(ctx, tx, s.selection.device, now); err != nil {
		return err
	}
	key, err := s.resourceBindingKey(slot)
	if err != nil {
		return err
	}
	attempted := false
	defer func() {
		if attempted && resultErr != nil {
			resultErr = errors.Join(ErrUnknown, resultErr)
		}
	}()
	attempted = true
	var write sql.Result
	args := []any{s.selection.device, identity.PanelID, key}
	if next == nil {
		write, err = tx.ExecContext(ctx, "DELETE FROM device_panel_bindings WHERE device_id=? AND panel_id=? AND binding_key=? AND binding_kind='localDirectory' AND value_json=?", append(args, *previous)...)
	} else if previous == nil {
		write, err = tx.ExecContext(ctx, "INSERT INTO device_panel_bindings(device_id,panel_id,binding_key,binding_kind,value_json,updated_at) SELECT ?,?,?,'localDirectory',?,? WHERE NOT EXISTS(SELECT 1 FROM device_panel_bindings WHERE device_id=? AND panel_id=? AND binding_key=?)", s.selection.device, identity.PanelID, key, string(encoded), now, s.selection.device, identity.PanelID, key)
	} else {
		write, err = tx.ExecContext(ctx, "UPDATE device_panel_bindings SET value_json=?,updated_at=? WHERE device_id=? AND panel_id=? AND binding_key=? AND binding_kind='localDirectory' AND value_json=?", string(encoded), now, s.selection.device, identity.PanelID, key, *previous)
	}
	if err != nil {
		return err
	}
	count, err := write.RowsAffected()
	if err != nil || count != 1 {
		return errors.Join(ErrConflict, err)
	}
	if r.fail != nil {
		if err := r.fail("resource-binding-written"); err != nil {
			return err
		}
	}
	confirmed, _, err := s.readResourceBinding(ctx, tx, identity, slot)
	if err != nil || !sameResourceGrant(confirmed, next) {
		return errors.Join(ErrIncompatible, err)
	}
	if err := s.resourceSelection(ctx, tx, identity, slot, true); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return err
	}
	if r.fail != nil {
		if err := r.fail("resource-binding-committed"); err != nil {
			return err
		}
	}
	return s.currentSelection(ctx, r.db["core"])
}
