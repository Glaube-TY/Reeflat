package storage

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/Glaube-TY/Reeflat/kernel/syncv1"
)

type derivedSource struct {
	table, remove, add, seed string
}

type derivedIndex struct {
	name, stage, schema string
	sources             []derivedSource
}

func (index derivedIndex) ensure(ctx context.Context, tx *sql.Tx) error {
	var present bool
	if err := tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM temp.sqlite_schema WHERE type='table' AND name=?)", index.name+"_proof").Scan(&present); err != nil {
		return err
	}
	var version, cookie, rollback int64
	if err := tx.QueryRowContext(ctx, "SELECT (SELECT data_version FROM pragma_data_version),(SELECT schema_version FROM pragma_schema_version),reeflat_state_rollback()").Scan(&version, &cookie, &rollback); err != nil {
		return err
	}
	proof := "temp." + index.name + "_proof"
	if present {
		var valid bool
		if err := tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM "+proof+" WHERE version=? AND cookie=? AND rollback_id=?) AND (SELECT count(*) FROM temp.sqlite_schema WHERE type='trigger' AND name GLOB ?)=?", version, cookie, rollback, index.name+"_*", 3*len(index.sources)).Scan(&valid); err != nil {
			return err
		}
		if valid {
			return nil
		}
	}
	defer syncv1.Measure(ctx, index.stage)()
	var script strings.Builder
	fmt.Fprintf(&script, "DROP TABLE IF EXISTS %s;CREATE TEMP TABLE %s_proof(version,cookie,rollback_id);%s;", proof, index.name, index.schema)
	for _, source := range index.sources {
		for _, event := range []string{"INSERT", "DELETE", "UPDATE"} {
			name := index.name + "_" + source.table + "_" + event
			fmt.Fprintf(&script, "DROP TRIGGER IF EXISTS temp.%s;CREATE TEMP TRIGGER %s AFTER %s ON main.%s BEGIN ", name, name, event, source.table)
			if event != "INSERT" {
				script.WriteString(source.remove + ";")
			}
			if event != "DELETE" {
				script.WriteString(source.add + ";")
			}
			script.WriteString("END;")
		}
		script.WriteString(source.seed + ";")
	}
	if _, err := tx.ExecContext(ctx, script.String()); err != nil {
		return errors.Join(ErrIncompatible, err)
	}
	_, err := tx.ExecContext(ctx, "INSERT INTO "+proof+" VALUES(?,?,?)", version, cookie, rollback)
	return err
}

func blobSource(table string, paths ...string) derivedSource {
	build := func(seed bool) string {
		var selects []string
		for _, path := range paths {
			from, row := "", "NEW."
			if seed {
				from, row = "main."+table+" AS source", "source."
			}
			fragment := strings.ReplaceAll(path, "@", row)
			if from != "" {
				fragment = strings.Replace(fragment, " FROM ", " FROM "+from+",", 1)
			}
			selects = append(selects, "SELECT '"+table+"',"+row+"rowid,"+fragment)
		}
		return "INSERT INTO blob_refs(source,owner,epoch,space,hash) " + strings.Join(selects, " UNION ALL ")
	}
	return derivedSource{table, "DELETE FROM blob_refs WHERE source='" + table + "' AND owner=OLD.rowid", build(false), build(true)}
}

var blobReferences = derivedIndex{
	name: "blob_refs", stage: "blob.fullscan",
	schema: `DROP TABLE IF EXISTS temp.blob_refs;
 CREATE TEMP TABLE blob_refs(source TEXT,owner INTEGER,epoch TEXT,space TEXT,hash TEXT);
 CREATE INDEX temp.blob_by_owner ON blob_refs(source,owner);
 CREATE INDEX temp.blob_by_hash ON blob_refs(hash,epoch,space)`,
	sources: []derivedSource{
		blobSource("sync_entity_clock",
			"'','',ref.value->>'sha256' FROM json_each(CAST(@blobs AS TEXT)) ref",
			"'','',ref.value->>'sha256' FROM json_each(CAST(@conflicts AS TEXT)) branch,json_each(branch.value,'$.blobs') ref"),
		blobSource("plugin_metadata",
			"coalesce(json_extract(@value,'$.Unit.transaction.epoch'),''),coalesce(json_extract(@value,'$.Unit.transaction.spaceId'),''),ref.value->>'sha256' FROM json_each(@value,'$.Unit.changes') c,json_each(c.value,'$.blobs') ref WHERE @plugin_key='platform' AND @setting_key GLOB 'v2tx:*'"),
		blobSource("sync_outbox",
			"@epoch,'',ref.value FROM json_each(json_array(json_extract(CAST(@body AS TEXT),'$.units[0].fileResolution.blob.sha256'))) ref WHERE @status IN ('queued','sent','blocked') AND ref.value IS NOT NULL"),
		blobSource("hub_sync_log",
			"'','',ref.value->>'sha256' FROM json_each(CAST(@body AS TEXT),'$.units') unit,json_each(unit.value,'$.changes') entity,json_each(entity.value,'$.blobs') ref WHERE @published=1",
			"'','',ref.value->>'sha256' FROM json_each(CAST(@body AS TEXT),'$.units') unit,json_each(unit.value,'$.changes') entity,json_each(entity.value,'$.conflicts') branch,json_each(branch.value,'$.blobs') ref WHERE @published=1"),
		blobSource("hub_sync_checkpoint",
			"'','',ref.value->>'sha256' FROM json_each(CAST(@body AS TEXT),'$.blobs') ref",
			"'','',ref.value->>'sha256' FROM json_each(CAST(@body AS TEXT),'$.conflicts') branch,json_each(branch.value,'$.blobs') ref"),
	},
}

func (r *Root) retainedBlob(ctx context.Context, db stateReader, hash string) (bool, error) {
	binding, err := r.ReadSyncBinding(ctx)
	if err != nil {
		return false, err
	}
	epoch := ""
	if binding != nil {
		epoch = binding.Epoch
	}
	tx, ok := db.(*sql.Tx)
	if !ok {
		tx, err = r.db["state"].BeginTx(ctx, nil)
		if err != nil {
			return false, err
		}
		defer tx.Rollback()
	}
	if err = blobReferences.ensure(ctx, tx); err != nil {
		return false, err
	}
	var retained bool
	started := time.Now()
	if err = tx.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM temp.blob_refs WHERE hash=? AND epoch IN ('',?) AND space IN ('',?))", hash, epoch, r.spaceID).Scan(&retained); err != nil {
		return false, err
	}
	if !ok {
		err = tx.Commit()
	}
	if retained {
		syncv1.RecordElapsed(ctx, "blob.retained.fast", started)
	} else if err == nil {
		syncv1.RecordElapsed(ctx, "blob.unreferenced.fast", started)
	}
	return retained, err
}

func statusSource(table, columns, condition string) derivedSource {
	aggregate := func(source string, sign string) string {
		from := ""
		if source == "item" {
			from = " FROM main." + table + " AS item"
		}
		query := strings.ReplaceAll("SELECT "+columns+from+" WHERE "+condition, "@", source+".")
		return "INSERT INTO sync_counts(space,epoch,domain,state,amount) SELECT space,epoch,domain,state," + sign + "sum(amount) FROM (" + query + ") WHERE amount<>0 GROUP BY space,epoch,domain,state ON CONFLICT(space,epoch,domain,state) DO UPDATE SET amount=amount+excluded.amount"
	}
	return derivedSource{table, aggregate("OLD", "-") + ";DELETE FROM sync_counts WHERE amount=0", aggregate("NEW", ""), aggregate("item", "")}
}

var syncCounts = derivedIndex{
	name: "sync_counts", stage: "status.fullscan",
	schema: `DROP TABLE IF EXISTS temp.sync_counts;
 CREATE TEMP TABLE sync_counts(space TEXT,epoch TEXT,domain TEXT,state TEXT NOT NULL,amount INTEGER NOT NULL,PRIMARY KEY(space,epoch,domain,state)) WITHOUT ROWID;
 CREATE INDEX temp.empty_counts ON sync_counts(amount) WHERE amount=0`,
	sources: []derivedSource{
		statusSource("sync_entity_clock", "'' AS space,'' AS epoch,'' AS domain,'attention' AS state,1 AS amount", "json_array_length(CAST(@conflicts AS TEXT))>0"),
		statusSource("sync_outbox", "'' AS space,@epoch AS epoch,'' AS domain,'send' AS state,1 AS amount", "@status!='terminal'"),
		statusSource("sync_cursor", "@space_id AS space,@epoch AS epoch,'' AS domain,'receive' AS state,(CASE WHEN @pending_entry IS NULL THEN 0 WHEN json_valid(CAST(@pending_entry AS TEXT)) THEN coalesce(json_array_length(CAST(@pending_entry AS TEXT),'$.Items'),1) ELSE 1 END)+coalesce(json_array_length(CAST(@held_entries AS TEXT)),0) AS amount", "1"),
		statusSource("plugin_metadata", `coalesce(json_extract(@value,'$.Unit.transaction.spaceId'),'') AS space,
 coalesce(json_extract(@value,'$.Unit.transaction.epoch'),'') AS epoch,
 coalesce(json_extract(@value,'$.Unit.rule'),'') AS domain,'tx:'||json_extract(@value,'$.State') AS state,1 AS amount`, "@plugin_key='platform' AND @setting_key GLOB 'v2tx:*'"),
	},
}
