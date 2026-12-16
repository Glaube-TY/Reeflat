package storage

import (
	"context"
	"database/sql"
	"errors"
	"os"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/contract"
	sqlite3 "github.com/ncruces/go-sqlite3"
	"github.com/ncruces/go-sqlite3/ext/fts5"
	"github.com/ncruces/go-sqlite3/util/vfsutil"
	"github.com/ncruces/go-sqlite3/vfs"
)

// The public file-control API exposes the actual VFS file, without reaching into driver internals.
func (r *Root) openSQLite(name, uri string) (*sql.DB, error) {
	if !vfs.SupportsFileLocking || !vfs.SupportsSharedMemory {
		return nil, ErrIncompatible
	}
	return openSyncStore(name, uri, func(connection *sqlite3.Conn, managed *syncConnection) error {
		if name == "core" {
			r.coreRevision.Add(1)
			connection.PreUpdateHook(func(change sqlite3.PreUpdateData) {
				if change.Schema != "main" || change.Table != "app_settings" {
					return
				}
				if change.Op != sqlite3.AUTH_INSERT {
					key, err := change.Old(1)
					if err != nil || strings.HasPrefix(key.Text(), installationPrefix) {
						r.coreRevision.Add(1)
						return
					}
				}
				if change.Op != sqlite3.AUTH_DELETE {
					key, err := change.New(1)
					if err != nil || strings.HasPrefix(key.Text(), installationPrefix) {
						r.coreRevision.Add(1)
					}
				}
			})
		}
		if name == "runtime" {
			r.runtimeConnection.Add(1)
			connection.PreUpdateHook(func(change sqlite3.PreUpdateData) {
				if change.Schema == "main" && change.Table == "plugin_file_projections" {
					r.projectionRevision.Add(1)
				}
			})
			if err := connection.CreateFunction("reeflat_path_matches", 2, sqlite3.DETERMINISTIC|sqlite3.DIRECTONLY,
				func(ctx sqlite3.Context, args ...sqlite3.Value) {
					ctx.ResultBool(strings.EqualFold(args[0].Text(), args[1].Text()))
				}); err != nil {
				return err
			}
		}
		if err := fts5.Register(connection); err != nil {
			return err
		}
		if name == "state" {
			r.stateConnection.Add(1)
			if err := connection.Exec("PRAGMA temp_store=MEMORY;PRAGMA recursive_triggers=ON"); err != nil {
				return err
			}
			var rollbacks int64
			var dirty bool
			connection.UpdateHook(func(_ sqlite3.AuthorizerActionCode, schema, table string, _ int64) {
				if schema == "main" {
					switch table {
					case "sync_entity_clock", "plugin_metadata", "sync_outbox", "sync_cursor", "hub_sync_log", "hub_sync_checkpoint":
						dirty = true
					}
				}
			})
			connection.CommitHook(func() bool { dirty = false; return true })
			connection.RollbackHook(func() {
				if dirty {
					rollbacks++
					dirty = false
				}
			})
			if err := connection.CreateFunction("reeflat_state_rollback", 0, sqlite3.DIRECTONLY, func(ctx sqlite3.Context, _ ...sqlite3.Value) { ctx.ResultInt64(rollbacks) }); err != nil {
				return err
			}
			if err := connection.CreateFunction("reeflat_plugin_record_values", 3, sqlite3.DIRECTONLY,
				func(ctx sqlite3.Context, args ...sqlite3.Value) {
					source, err := r.flexibleRecordBytes(args[0].Text(), args[1].Text(), args[2].Int64())
					if err != nil {
						ctx.ResultError(err)
						return
					}
					record, err := decodeFlexibleRecord(source)
					if err != nil {
						ctx.ResultError(err)
						return
					}
					value, err := contract.CanonicalJSON(record.Values)
					if err != nil {
						ctx.ResultError(err)
						return
					}
					ctx.ResultText(string(value))
				}); err != nil {
				return err
			}
		}
		connection.WALHook(func(conn *sqlite3.Conn, schema string, pages int) error {
			r.rotation.writes.Add(1)
			if r.trackWrites.Load() && (name == "core" || name == "state") {
				r.savedAt.Store(time.Now().UnixNano())
			}
			if pages >= 1000 {
				_, _, _ = conn.WALCheckpoint(schema, sqlite3.CHECKPOINT_PASSIVE)
			}
			return nil
		})
		file, err := connection.FileControl("main", sqlite3.FCNTL_FILE_POINTER)
		if err != nil {
			return err
		}
		openedFile, ok := file.(vfs.File)
		if !ok {
			return ErrIncompatible
		}
		physical, ok := vfsutil.UnwrapFile[interface {
			vfs.File
			Stat() (os.FileInfo, error)
		}](openedFile)
		if !ok {
			return ErrIncompatible
		}
		unchanged := func() bool {
			relative := r.storeFile(name)
			opened, openErr := physical.Stat()
			current, pathErr := r.dir.Lstat(relative)
			if openErr != nil || pathErr != nil || !current.Mode().IsRegular() || !os.SameFile(opened, current) {
				return false
			}
			file, err := r.dir.Open(relative)
			if err != nil {
				return false
			}
			held, statErr := file.Stat()
			if statErr == nil {
				statErr = checkLinkCount(file, held)
			}
			closeErr := file.Close()
			return statErr == nil && closeErr == nil && os.SameFile(opened, held)
		}
		if managed != nil {
			managed.unchanged = unchanged
		}
		return connection.CreateFunction("reeflat_root_file_unchanged", 0, sqlite3.DIRECTONLY,
			func(ctx sqlite3.Context, _ ...sqlite3.Value) {
				ctx.ResultBool(r.verifyDirectoryPins() == nil && unchanged())
			})
	})
}

func (r *Root) checkPinnedStore(ctx context.Context, name string) error {
	conn, err := r.db[name].Conn(ctx)
	if err != nil {
		return errors.Join(ErrIncompatible, err)
	}
	defer conn.Close()
	return conn.Raw(func(raw any) error {
		managed, ok := raw.(*syncConnection)
		if !ok || managed.unchanged == nil || !managed.unchanged() {
			return ErrIncompatible
		}
		return nil
	})
}

func requireOpenStore(db interface {
	QueryRow(string, ...any) *sql.Row
}) error {
	var unchanged int
	if err := db.QueryRow("SELECT reeflat_root_file_unchanged()").Scan(&unchanged); err != nil {
		return errors.Join(ErrIncompatible, err)
	}
	if unchanged != 1 {
		return ErrIncompatible
	}
	return nil
}
