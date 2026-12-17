package storage

import (
	"context"
	"database/sql"
	"database/sql/driver"
	"errors"
	"io"
	"strings"

	sqlite3 "github.com/ncruces/go-sqlite3"
	sqlitedriver "github.com/ncruces/go-sqlite3/driver"
)

type syncConnector struct {
	driver.Connector
	initialize func(*sqlite3.Conn, *syncConnection) error
}

type sqliteConnection interface {
	sqlitedriver.Conn
	driver.ExecerContext
	driver.NamedValueChecker
}

type sqliteStatement interface {
	driver.Stmt
	driver.StmtExecContext
	driver.StmtQueryContext
	driver.NamedValueChecker
	Reset() error
	ClearBindings() error
}

type syncConnection struct {
	sqliteConnection
	idle      map[string]sqliteStatement
	unchanged func() bool
}

type syncStatement struct {
	sqliteStatement
	owner  *syncConnection
	query  string
	failed bool
}

func openSyncStore(name, uri string, initialize func(*sqlite3.Conn, *syncConnection) error) (*sql.DB, error) {
	if name != "core" && name != "state" && name != "runtime" || strings.Contains(uri, "mode=ro") {
		return sqlitedriver.Open(uri, func(conn *sqlite3.Conn) error { return initialize(conn, nil) })
	}
	connector, err := (&sqlitedriver.SQLite{}).OpenConnector(uri)
	if err != nil {
		return nil, err
	}
	return sql.OpenDB(syncConnector{connector, initialize}), nil
}

func (s syncConnector) Connect(ctx context.Context) (driver.Conn, error) {
	connection, err := s.Connector.Connect(ctx)
	if err != nil {
		return nil, err
	}
	sqlite, ok := connection.(sqliteConnection)
	if !ok {
		return nil, errors.Join(ErrIncompatible, connection.Close())
	}
	raw := sqlite.Raw()
	old := raw.SetInterrupt(ctx)
	managed := &syncConnection{sqliteConnection: sqlite, idle: make(map[string]sqliteStatement)}
	err = s.initialize(raw, managed)
	raw.SetInterrupt(old)
	if err != nil {
		return nil, errors.Join(err, connection.Close())
	}
	return managed, nil
}

func cacheableStatement(query string) bool {
	if len(query) > 4096 || strings.Contains(query, ";") {
		return false
	}
	switch query {
	case "SELECT reeflat_root_file_unchanged()",
		`SELECT "object_id","content_hash","relative_path","size","mime","created_at","updated_at","deleted_at" FROM "file_objects" WHERE "object_id"=? LIMIT 1`,
		`INSERT INTO "file_objects"("object_id","content_hash","relative_path","size","mime","created_at","updated_at","deleted_at") VALUES(?,?,?,?,?,?,?,?) ON CONFLICT("object_id") DO UPDATE SET "content_hash"=excluded."content_hash","relative_path"=excluded."relative_path","size"=excluded."size","mime"=excluded."mime","created_at"=excluded."created_at","updated_at"=excluded."updated_at","deleted_at"=excluded."deleted_at"`,
		`SELECT "revision","created_at","updated_at","deleted_at","file_id","module_key","file_extension","logical_path" FROM "managed_files" WHERE "file_id"=? LIMIT 1`,
		`INSERT INTO "managed_files"("revision","created_at","updated_at","deleted_at","file_id","module_key","file_extension","logical_path") VALUES(?,?,?,?,?,?,?,?) ON CONFLICT("file_id") DO UPDATE SET "revision"=excluded."revision","created_at"=excluded."created_at","updated_at"=excluded."updated_at","deleted_at"=excluded."deleted_at","module_key"=excluded."module_key","file_extension"=excluded."file_extension","logical_path"=excluded."logical_path"`,
		`SELECT "revision","created_at","updated_at","deleted_at","version_id","file_id","object_id","previous_version_id","request_id","request_digest","expected_state","content_deleted" FROM "managed_file_versions" WHERE "version_id"=? LIMIT 1`,
		`INSERT INTO "managed_file_versions"("revision","created_at","updated_at","deleted_at","version_id","file_id","object_id","previous_version_id","request_id","request_digest","expected_state","content_deleted") VALUES(?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT("version_id") DO UPDATE SET "revision"=excluded."revision","created_at"=excluded."created_at","updated_at"=excluded."updated_at","deleted_at"=excluded."deleted_at","file_id"=excluded."file_id","object_id"=excluded."object_id","previous_version_id"=excluded."previous_version_id","request_id"=excluded."request_id","request_digest"=excluded."request_digest","expected_state"=excluded."expected_state","content_deleted"=excluded."content_deleted"`,
		`SELECT "entity_id","data_class","owner_domain_key","entity_type_key","container_entity_id","purged_at" FROM "entity_ownerships" WHERE "entity_id"=? LIMIT 1`,
		`INSERT INTO "entity_ownerships"("entity_id","data_class","owner_domain_key","entity_type_key","container_entity_id","purged_at") VALUES(?,?,?,?,?,?) ON CONFLICT("entity_id") DO UPDATE SET "data_class"=excluded."data_class","owner_domain_key"=excluded."owner_domain_key","entity_type_key"=excluded."entity_type_key","container_entity_id"=excluded."container_entity_id","purged_at"=excluded."purged_at"`,
		"SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?",
		"INSERT INTO plugin_metadata VALUES('platform',?,?) ON CONFLICT(plugin_key,setting_key) DO UPDATE SET value=excluded.value",
		"SELECT revision,deleted,tombstone_stamp,fields,opaque,blobs,conflicts FROM sync_entity_clock WHERE domain=? AND type=? AND entity_id=?",
		writeSyncClockSQL,
		"SELECT owner_domain_key,entity_type_key,data_class,container_entity_id,purged_at FROM entity_ownerships WHERE entity_id=?",
		stateIdentitySQL,
		stateReadFenceSQL,
		versionStampSQL,
		"SELECT CASE WHEN length(CAST(value_json AS BLOB))<=131072 THEN value_json END FROM app_settings WHERE scope=? AND setting_key=?",
		`SELECT v.version_id,v.object_id,o.content_hash,coalesce(v.previous_version_id,'')
FROM managed_files f JOIN managed_file_versions v ON f.file_id=v.file_id AND f.revision=v.revision
JOIN file_objects o ON o.object_id=v.object_id WHERE f.file_id=?`,
		"INSERT INTO sparse_records(entity_id,collection,deleted,business_time,created_at,revision,payload,updated_at,deleted_at) VALUES(?,?,?,?,?,?,?,?,?)",
		"UPDATE plugin_file_projections SET revision=?,phase=?,descriptor=?,descriptor_hash=?,byte_count=? WHERE installation_id=? AND module_key=? AND file_id=? AND revision=? AND descriptor_hash=? AND phase=? AND descriptor=? AND byte_count=?",
		"SELECT module_key FROM managed_files WHERE file_id=?",
		"SELECT context_epoch,revision FROM domain_query_states WHERE domain_key=?",
		"INSERT INTO plugin_record_references VALUES(?,?,?,?,?,?)",
		"UPDATE domain_query_states SET revision=revision+1 WHERE domain_key=? AND revision<?",
		"SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type=? AND entity_id=?",
		"SELECT held_entries FROM sync_cursor WHERE space_id=? AND epoch=?",
		"UPDATE sync_cursor SET hlc_ms=?,hlc_logical=? WHERE space_id=? AND epoch=? AND (hlc_ms,hlc_logical)<(?,?)",
		"SELECT pending_entry,last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?",
		"SELECT last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?",
		"SELECT value_json FROM app_settings WHERE scope=? AND setting_key='sync-v1-binding'",
		"SELECT installation_id FROM plugin_file_projections WHERE module_key=? AND file_id=?",
		"SELECT relative_path,size FROM file_objects WHERE content_hash=? ORDER BY object_id LIMIT 1",
		"SELECT relative_path FROM file_objects WHERE object_id=?",
		"SELECT entity_type_key FROM entity_ownerships WHERE entity_id=? AND data_class='platform'",
		"SELECT coalesce(logical_path,'') FROM managed_files WHERE module_key=? AND file_id=?",
		"SELECT EXISTS(SELECT 1 FROM managed_files WHERE file_id=? AND module_key='platform' AND logical_path=? COLLATE NOCASE)",
		"INSERT INTO plugin_file_projections(installation_id,module_key,file_id,revision,phase,descriptor,descriptor_hash,byte_count) VALUES(?,?,?,?,?,?,?,?)",
		"SELECT domain_key,context_epoch,revision FROM domain_query_states ORDER BY domain_key",
		"UPDATE sync_cursor SET pending_entry=? WHERE space_id=? AND epoch=? AND last_applied_seq=? AND pending_entry IS NULL",
		"UPDATE sync_cursor SET last_applied_seq=?,pending_entry=NULL,last_confirmed_at=? WHERE space_id=? AND epoch=? AND last_applied_seq=? AND pending_entry=?",
		"SELECT total_changes(),(SELECT data_version FROM pragma_data_version),(SELECT schema_version FROM pragma_schema_version),reeflat_root_file_unchanged()",
		"SELECT " + projectionColumns + " FROM plugin_file_projections WHERE module_key=? AND file_id=?",
		managedFileLookupSQL + "f.file_id=? AND v.revision=f.revision",
		managedFileLookupSQL + "v.request_id=?",
		managedFileLookupSQL + "v.version_id=?":
		return true
	}
	return false
}

func (c *syncConnection) PrepareContext(ctx context.Context, query string) (driver.Stmt, error) {
	if !cacheableStatement(query) && (len(query) > 4096 || strings.Contains(query, ";") || !strings.HasPrefix(query, "SELECT ") || ctx.Value(sharedLookupKey{}) != query) {
		return c.sqliteConnection.PrepareContext(ctx, query)
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if stmt := c.idle[query]; stmt != nil {
		delete(c.idle, query)
		return &syncStatement{sqliteStatement: stmt, owner: c, query: query}, nil
	}
	prepared, err := c.sqliteConnection.PrepareContext(ctx, query)
	if err != nil {
		return nil, err
	}
	stmt, ok := prepared.(sqliteStatement)
	if !ok {
		return prepared, nil
	}
	return &syncStatement{sqliteStatement: stmt, owner: c, query: query}, nil
}

func (s *syncStatement) ExecContext(ctx context.Context, args []driver.NamedValue) (driver.Result, error) {
	result, err := s.sqliteStatement.ExecContext(ctx, args)
	s.failed = s.failed || err != nil || ctx.Err() != nil
	return result, err
}

type sqliteRows interface {
	driver.Rows
	driver.RowsColumnTypeDatabaseTypeName
	driver.RowsColumnTypeNullable
	driver.RowsColumnTypeScanType
}

type syncRows struct {
	sqliteRows
	statement *syncStatement
	ctx       context.Context
}

func (s *syncStatement) QueryContext(ctx context.Context, args []driver.NamedValue) (driver.Rows, error) {
	rows, err := s.sqliteStatement.QueryContext(ctx, args)
	typed, ok := rows.(sqliteRows)
	if err != nil || !ok {
		s.failed = true
		return rows, err
	}
	return &syncRows{typed, s, ctx}, nil
}

func (r *syncRows) Next(values []driver.Value) error {
	err := r.sqliteRows.Next(values)
	if err != nil && err != io.EOF {
		r.statement.failed = true
	}
	return err
}

func (r *syncRows) Close() error {
	err := r.sqliteRows.Close()
	if err != nil || r.ctx.Err() != nil {
		r.statement.failed = true
	}
	return err
}

func (s *syncStatement) Close() error {
	stmt := s.sqliteStatement
	if stmt == nil {
		return nil
	}
	s.sqliteStatement = nil
	if err := errors.Join(stmt.Reset(), stmt.ClearBindings()); err != nil {
		return errors.Join(err, stmt.Close())
	}
	if s.failed || len(s.owner.idle) >= 128 || s.owner.idle[s.query] != nil {
		return stmt.Close()
	}
	s.owner.idle[s.query] = stmt
	return nil
}

func (c *syncConnection) Close() error {
	var err error
	for _, stmt := range c.idle {
		err = errors.Join(err, stmt.Close())
	}
	clear(c.idle)
	return errors.Join(err, c.sqliteConnection.Close())
}
