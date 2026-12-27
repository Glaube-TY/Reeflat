use super::*;
use rusqlite::functions::FunctionFlags;

const CLAIMS: &str = "SELECT coalesce(max(file_id=?3),0),coalesce(max(file_id<>?3 AND reserved),0)
    FROM temp.projection_locations WHERE module_key=?1 AND folded=?2";

fn install(runtime: &Connection) -> Result<()> {
    runtime.create_scalar_function(
        "reeflat_location_key",
        1,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_INNOCUOUS,
        |ctx| Ok(ctx.get::<String>(0)?.to_lowercase()),
    )?;
    runtime.execute_batch(
        "CREATE TEMP TABLE projection_locations (
            module_key TEXT NOT NULL, file_id TEXT NOT NULL, slot TEXT NOT NULL,
            folded TEXT NOT NULL, reserved INTEGER NOT NULL,
            PRIMARY KEY(module_key,file_id,slot)
        ) WITHOUT ROWID;
        CREATE INDEX temp.projection_locations_lookup
            ON projection_locations(module_key,folded,file_id,reserved);
        CREATE TEMP TABLE projection_location_version (version INTEGER NOT NULL);
        CREATE TEMP VIEW projection_location_source AS
            SELECT p.module_key,p.file_id,k.key AS slot,reeflat_location_key(k.value) AS folded,
                   p.phase<>'ready' OR json_type(p.descriptor,'$.baseline.contentDeleted') IS NOT 'true' AS reserved
            FROM main.plugin_file_projections p CROSS JOIN json_each(p.descriptor) k
            WHERE k.key IN ('location','nextLocation') AND k.type='text' AND k.value<>'';
        CREATE TEMP TRIGGER projection_location_insert AFTER INSERT ON main.plugin_file_projections
        BEGIN
            DELETE FROM projection_locations WHERE module_key=NEW.module_key AND file_id=NEW.file_id;
            INSERT INTO projection_locations SELECT * FROM projection_location_source
            WHERE module_key=NEW.module_key AND file_id=NEW.file_id;
        END;
        CREATE TEMP TRIGGER projection_location_update AFTER UPDATE ON main.plugin_file_projections
        BEGIN
            DELETE FROM projection_locations WHERE module_key=OLD.module_key AND file_id=OLD.file_id;
            INSERT INTO projection_locations SELECT * FROM projection_location_source
            WHERE module_key=NEW.module_key AND file_id=NEW.file_id;
        END;
        CREATE TEMP TRIGGER projection_location_delete AFTER DELETE ON main.plugin_file_projections
        BEGIN
            DELETE FROM projection_locations WHERE module_key=OLD.module_key AND file_id=OLD.file_id;
        END;",
    )?;
    Ok(())
}

fn refresh(runtime: &Connection) -> Result<()> {
    let version: i64 = runtime
        .prepare_cached("PRAGMA main.data_version")?
        .query_row([], |row| row.get(0))?;
    if runtime
        .prepare_cached("SELECT 1 FROM temp.projection_location_version WHERE version=?")?
        .exists([version])?
    {
        return Ok(());
    }
    runtime.execute_batch(
        "DELETE FROM temp.projection_location_version;
         DELETE FROM temp.projection_locations;
         INSERT INTO temp.projection_locations SELECT * FROM temp.projection_location_source;",
    )?;
    runtime.execute(
        "INSERT INTO temp.projection_location_version VALUES(?)",
        [version],
    )?;
    Ok(())
}

pub(in crate::workspace) fn check(
    runtime: &Connection,
    module: &str,
    file: &str,
    name: &str,
) -> Result<bool> {
    let tx = runtime
        .is_autocommit()
        .then(|| runtime.unchecked_transaction())
        .transpose()?;
    if !runtime
        .prepare_cached("SELECT 1 FROM sqlite_temp_schema WHERE name='projection_locations'")?
        .exists([])?
    {
        install(runtime)?;
    }
    refresh(runtime)?;
    let (same, conflict): (bool, bool) = runtime
        .prepare_cached(CLAIMS)?
        .query_row(params![module, name.to_lowercase(), file], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
    if let Some(tx) = tx {
        tx.commit()?;
    }
    require(!conflict, CONFLICT)?;
    Ok(same)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(
        db: &Connection,
        file: &str,
        phase: &str,
        location: &str,
        next: &str,
        deleted: Value,
    ) -> Result<()> {
        let descriptor = json!({
            "location":location,"nextLocation":next,"baseline":{"contentDeleted":deleted}
        })
        .to_string();
        db.execute(
            "INSERT INTO plugin_file_projections VALUES('host','notes',?,1,?,?,?,?)
             ON CONFLICT(module_key,file_id) DO UPDATE SET revision=revision+1,phase=excluded.phase,
             descriptor=excluded.descriptor,descriptor_hash=excluded.descriptor_hash,
             byte_count=excluded.byte_count",
            params![
                file,
                phase,
                descriptor,
                digest(&descriptor),
                descriptor.len()
            ],
        )?;
        Ok(())
    }

    #[test]
    fn projection_locations_reserve_both_names_and_follow_rollback() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let db = super::super::connections(directory.path(), true)?;
        let runtime = &db[3];
        project(runtime, "a", "ready", "Ä/İ.md", "", json!(false))?;
        let alias = "ä/i\u{307}.md";
        assert!(check(runtime, "notes", "a", alias)?);
        assert_eq!(check(runtime, "notes", "b", alias), Err(CONFLICT));
        assert!(!check(runtime, "tasks", "b", alias)?);
        assert!(!check(runtime, "notes", "b", "a\u{308}/İ.md")?);
        {
            let tx = runtime.unchecked_transaction()?;
            project(&tx, "a", "preparing", alias, "Straße.md", json!(true))?;
            assert_eq!(check(&tx, "notes", "b", alias), Err(CONFLICT));
            assert_eq!(check(&tx, "notes", "b", "straße.md"), Err(CONFLICT));
            assert!(!check(&tx, "notes", "b", "STRASSE.md")?);
            tx.rollback()?;
        }
        assert!(!check(runtime, "notes", "b", "straße.md")?);
        project(runtime, "a", "published", alias, "", json!(true))?;
        assert_eq!(check(runtime, "notes", "b", alias), Err(CONFLICT));
        project(runtime, "a", "ready", alias, "", json!(1))?;
        assert_eq!(check(runtime, "notes", "b", alias), Err(CONFLICT));
        project(runtime, "a", "ready", alias, "", json!(true))?;
        assert!(!check(runtime, "notes", "b", alias)?);
        project(runtime, "b", "ready", alias, "", json!(false))?;
        assert_eq!(check(runtime, "notes", "a", alias), Err(CONFLICT));
        assert!(check(runtime, "notes", "b", alias)?);
        runtime.execute("DELETE FROM plugin_file_projections WHERE file_id='b'", [])?;
        assert!(!check(runtime, "notes", "c", alias)?);
        let plan: String = runtime.query_row(
            &format!("EXPLAIN QUERY PLAN {CLAIMS}"),
            ["notes", alias, "a"],
            |row| row.get(3),
        )?;
        assert!(plan.contains("SEARCH") && plan.contains("projection_locations_lookup"));
        Ok(())
    }

    #[test]
    fn projection_locations_rebuild_after_reopen_and_external_commit() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path();
        let writer = super::super::connect(path, 3, true)?;
        project(&writer, "a", "preparing", "old.md", "new.md", json!(false))?;
        let observer = super::super::connect(path, 3, false)?;
        install(&observer)?;
        assert_eq!(check(&observer, "notes", "b", "old.md"), Err(CONFLICT));
        assert_eq!(check(&observer, "notes", "b", "new.md"), Err(CONFLICT));
        project(&writer, "a", "ready", "new.md", "", json!(false))?;
        assert!(!check(&observer, "notes", "b", "old.md")?);
        assert!(check(&observer, "notes", "a", "new.md")?);
        drop(observer);
        drop(writer);
        let reader = Connection::open_with_flags(
            path.join("runtime.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        assert_eq!(
            reader.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))?,
            "ok"
        );
        assert!(
            !reader
                .prepare("SELECT 1 FROM sqlite_master WHERE name LIKE 'projection_location%'")?
                .exists([])?
        );
        Ok(())
    }
}
