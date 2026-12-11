package storage

import (
	"context"
	"database/sql"
	"errors"
	"path/filepath"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	"github.com/Glaube-TY/Reeflat/kernel/platform"
)

func validProgram(program platform.LocalProgram) bool {
	return platform.ValidDirectoryGrant(program.Grant) && contract.IsID(program.Grant.AuthorizationID) && platform.ResourceEntryKey(program.EntryKey) && !strings.Contains(program.EntryKey, "/") && platform.ProgramExtension(filepath.Ext(program.EntryKey))
}
func (s *Session) programCurrent(ctx context.Context, db stateReader) error {
	if s.selection == nil {
		return ErrForbidden
	}
	if err := s.currentSelection(ctx, db); err != nil {
		return err
	}
	declaration, err := contract.DecodePluginDeclaration(s.selection.descriptor)
	if err != nil {
		return err
	}
	for _, cap := range declaration.RequiredCapabilities {
		if strings.HasPrefix(cap, "system.programs.") {
			return nil
		}
	}
	return ErrForbidden
}
func (s *Session) RegisterPrograms(ctx context.Context, programs []platform.LocalProgram) ([]platform.ProgramTarget, error) {
	if contract.IsReadOnly(ctx) || len(programs) < 1 || len(programs) > 20 {
		return nil, ErrForbidden
	}
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	if err := s.root.pluginRegistryCurrent(); err != nil {
		return nil, err
	}
	tx, err := s.root.db["core"].BeginTx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	if err := s.programCurrent(ctx, tx); err != nil {
		return nil, err
	}
	result := []platform.ProgramTarget{}
	seen := map[string]bool{}
	for _, program := range programs {
		if !validProgram(program) || resourcePathInside(program.Grant.Path, s.root.path) {
			return nil, ErrForbidden
		}
		key := filepath.Join(program.Grant.Path, program.EntryKey)
		if seen[key] {
			continue
		}
		seen[key] = true
		id, err := contract.NewID()
		if err != nil {
			return nil, err
		}
		body, err := contract.MarshalJSON(program)
		if err != nil {
			return nil, err
		}
		if _, err = tx.ExecContext(ctx, "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?)", "device:"+s.selection.device, "program:"+s.selection.id+":"+id, string(body), time.Now().Unix()); err != nil {
			return nil, err
		}
		title := strings.TrimSuffix(program.EntryKey, filepath.Ext(program.EntryKey))
		if title == "" {
			title = program.EntryKey
		}
		result = append(result, platform.ProgramTarget{TargetID: id, DisplayName: programDisplayName(title)})
	}
	if err := s.programCurrent(ctx, tx); err != nil {
		return nil, err
	}
	if err = tx.Commit(); err != nil {
		return nil, errors.Join(ErrUnknown, err)
	}
	return result, nil
}
func (s *Session) NativeProgram(ctx context.Context, id string) (platform.LocalProgram, error) {
	if !contract.IsID(id) {
		return platform.LocalProgram{}, ErrForbidden
	}
	s.root.mu.Lock()
	defer s.root.mu.Unlock()
	if err := s.root.pluginRegistryCurrent(); err != nil {
		return platform.LocalProgram{}, err
	}
	if err := s.programCurrent(ctx, s.root.db["core"]); err != nil {
		return platform.LocalProgram{}, err
	}
	var body string
	err := s.root.db["core"].QueryRowContext(ctx, "SELECT CASE WHEN typeof(value_json)='text' AND length(CAST(value_json AS BLOB))<=16384 THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?", "device:"+s.selection.device, "program:"+s.selection.id+":"+id).Scan(&body)
	if errors.Is(err, sql.ErrNoRows) {
		return platform.LocalProgram{}, ErrNotFound
	}
	if err != nil {
		return platform.LocalProgram{}, err
	}
	var program platform.LocalProgram
	if contract.Decode([]byte(body), &program) != nil || !validProgram(program) {
		return platform.LocalProgram{}, ErrIncompatible
	}
	canonical, err := contract.MarshalJSON(program)
	if err != nil || string(canonical) != body {
		return platform.LocalProgram{}, ErrIncompatible
	}
	return program, nil
}

// Keep a full twenty-target selection inside the shared response budget.
func programDisplayName(name string) string {
	for len(name) > 0 {
		body, err := contract.MarshalJSON(name)
		if err == nil && len(body) <= 256 {
			return name
		}
		_, size := utf8.DecodeLastRuneInString(name)
		name = name[:len(name)-size]
	}
	return "Program"
}
