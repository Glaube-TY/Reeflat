package storage

import (
	"context"
	"database/sql"
	"database/sql/driver"
	"errors"
	"strings"

	sqlite3 "github.com/ncruces/go-sqlite3"
	sqlitedriver "github.com/ncruces/go-sqlite3/driver"
)

type syncConnector struct {
	driver.Connector
	initialize func(*sqlite3.Conn) error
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
	idle map[string]sqliteStatement
}

type syncStatement struct {
	sqliteStatement
	owner *syncConnection
	query string
}

func openSyncStore(name, uri string, initialize func(*sqlite3.Conn) error) (*sql.DB, error) {
	if name != "state" && name != "runtime" || strings.Contains(uri, "mode=ro") {
		return sqlitedriver.Open(uri, initialize)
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
	err = s.initialize(raw)
	raw.SetInterrupt(old)
	if err != nil {
		return nil, errors.Join(err, connection.Close())
	}
	return &syncConnection{sqlite, make(map[string]sqliteStatement)}, nil
}

func (c *syncConnection) PrepareContext(ctx context.Context, query string) (driver.Stmt, error) {
	if ctx.Value(syncSpanKey{}) == nil || len(query) > 4096 || !strings.Contains(query, "?") {
		return c.sqliteConnection.PrepareContext(ctx, query)
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if stmt := c.idle[query]; stmt != nil {
		delete(c.idle, query)
		return &syncStatement{stmt, c, query}, nil
	}
	prepared, err := c.sqliteConnection.PrepareContext(ctx, query)
	if err != nil {
		return nil, err
	}
	stmt, ok := prepared.(sqliteStatement)
	if !ok {
		return prepared, nil
	}
	return &syncStatement{stmt, c, query}, nil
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
	if len(s.owner.idle) >= 128 || s.owner.idle[s.query] != nil {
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
