package storage

import (
	"context"
	"database/sql"
	"errors"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
)

// WorkspaceIndex contains locations, recency and application window preferences, never workspace content or credentials.
type WorkspaceIndex struct{ *ApplicationSettings }

type WorkspaceLocation struct {
	Path     string `json:"path"`
	SpaceID  string `json:"spaceId"`
	OpenedAt int64  `json:"openedAt"`
	SavedAt  string `json:"savedAt"`
	Recovery bool   `json:"recovery,omitempty"`
}

func OpenWorkspaceIndex(directory string) (*WorkspaceIndex, error) {
	settings, err := openApplicationDatabase(directory, "workspaces.sqlite", 1380338008,
		"CREATE TABLE workspaces(path_key TEXT PRIMARY KEY,path TEXT NOT NULL,space_id TEXT NOT NULL,opened_at INTEGER NOT NULL,saved_at INTEGER NOT NULL DEFAULT 0)")
	if err != nil {
		return nil, err
	}
	index := &WorkspaceIndex{ApplicationSettings: settings}
	if _, err := index.List(context.Background()); err != nil {
		_ = index.Close()
		return nil, err
	}
	return index, nil
}

func workspacePathKey(path string) string {
	path = filepath.Clean(path)
	if runtime.GOOS == "windows" {
		return strings.ToLower(path)
	}
	return path
}

func (index *WorkspaceIndex) List(ctx context.Context) ([]WorkspaceLocation, error) {
	index.mu.Lock()
	defer index.mu.Unlock()
	if err := index.pin.verify(); err != nil {
		return nil, err
	}
	rows, err := index.db.QueryContext(ctx, "SELECT path,space_id,opened_at,saved_at,0 AS recovery FROM workspaces ORDER BY recovery,CASE WHEN saved_at>0 THEN 1 ELSE 0 END DESC,saved_at DESC,opened_at DESC,path_key LIMIT 512")
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	items := []WorkspaceLocation{}
	for rows.Next() {
		var item WorkspaceLocation
		var saved int64
		if err := rows.Scan(&item.Path, &item.SpaceID, &item.OpenedAt, &saved, &item.Recovery); err != nil {
			return nil, err
		}
		if !filepath.IsAbs(item.Path) || !contract.IsID(item.SpaceID) || item.OpenedAt < 0 || saved < 0 {
			return nil, ErrIncompatible
		}
		item.SavedAt = strconv.FormatInt(saved, 10)
		items = append(items, item)
	}
	return items, rows.Err()
}

func (index *WorkspaceIndex) ExpectedID(ctx context.Context, path string) (string, error) {
	index.mu.Lock()
	defer index.mu.Unlock()
	if err := index.pin.verify(); err != nil {
		return "", err
	}
	var id string
	err := index.db.QueryRowContext(ctx, "SELECT space_id FROM workspaces WHERE path_key=?", workspacePathKey(path)).Scan(&id)
	if errors.Is(err, sql.ErrNoRows) {
		return "", nil
	}
	if err != nil || !contract.IsID(id) {
		return "", ErrIdentityLost
	}
	return id, nil
}

func (index *WorkspaceIndex) Remember(ctx context.Context, path, spaceID string) error {
	if !filepath.IsAbs(path) || !contract.IsID(spaceID) || len(path) > 8192 {
		return errors.New("invalid_argument")
	}
	index.mu.Lock()
	defer index.mu.Unlock()
	if err := index.pin.verify(); err != nil {
		return err
	}
	_, err := index.db.ExecContext(ctx, "INSERT INTO workspaces(path_key,path,space_id,opened_at,saved_at) VALUES(?,?,?,?,0) ON CONFLICT(path_key) DO UPDATE SET path=excluded.path,space_id=excluded.space_id,opened_at=excluded.opened_at,saved_at=CASE WHEN workspaces.space_id=excluded.space_id THEN workspaces.saved_at ELSE 0 END", workspacePathKey(path), filepath.Clean(path), spaceID, time.Now().UnixMilli())
	return err
}

func (index *WorkspaceIndex) Saved(ctx context.Context, path, spaceID, stamp string) error {
	saved, err := strconv.ParseInt(stamp, 10, 64)
	if err != nil || saved <= 0 || saved > time.Now().Add(time.Minute).UnixNano() || !contract.IsID(spaceID) {
		return errors.New("invalid_argument")
	}
	index.mu.Lock()
	defer index.mu.Unlock()
	if err := index.pin.verify(); err != nil {
		return err
	}
	_, err = index.db.ExecContext(ctx, "UPDATE workspaces SET saved_at=max(saved_at,?) WHERE path_key=? AND space_id=?", saved, workspacePathKey(path), spaceID)
	return err
}

func (index *WorkspaceIndex) Forget(ctx context.Context, path string) error {
	if !filepath.IsAbs(path) {
		return errors.New("invalid_argument")
	}
	index.mu.Lock()
	defer index.mu.Unlock()
	if err := index.pin.verify(); err != nil {
		return err
	}
	_, err := index.db.ExecContext(ctx, "DELETE FROM workspaces WHERE path_key=?", workspacePathKey(path))
	return err
}
