use super::*;

pub(in crate::workspace::sync::engine) fn check_baseline(
    db: &Connection,
    base: &Path,
) -> Result<()> {
    let mut select=db.prepare("SELECT entity_id FROM sync_entity_clock WHERE domain='platform' AND type=? ORDER BY entity_id")?;
    let mut workspaces = false;
    for kind in [
        "workspace",
        "workspace-panel",
        "user-preferences",
        "panel-clear",
    ] {
        for id in select.query_map([kind], |r| r.get::<_, String>(0))? {
            project_workbench(db, kind, &id?)?;
            workspaces |= kind == "workspace";
        }
    }
    if workspaces {
        position::project(db)?;
    }
    project_files(db, base)?;
    let mut select=db.prepare("SELECT domain,type,entity_id FROM sync_entity_clock WHERE domain<>'platform' AND json_type(CAST(fields AS TEXT),'$.reeflatCollectionSchema') IS NOT NULL ORDER BY type<>'reeflat-attachments',domain,type,entity_id")?;
    let records = select
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .map(|row| {
            let (domain, kind, key) = row?;
            let state = read_entity(db, &domain, &kind, &key)?;
            require(state["conflicts"] == json!([]), CONFLICT)?;
            Ok((Cow::Owned(state), None))
        });
    project_records(db, base, records)
}

fn project_files(db: &Connection, base: &Path) -> Result<()> {
    db.execute_batch("CREATE TEMP TABLE baseline_versions(
        id TEXT PRIMARY KEY,file TEXT NOT NULL,object TEXT NOT NULL,revision INTEGER NOT NULL,
        previous TEXT,active INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    INSERT INTO baseline_versions(id,file,object,revision,previous)
    SELECT entity_id,fields->>'$.fileId.value',fields->>'$.objectId.value',fields->>'$.revision.value',fields->>'$.previousVersionId.value'
    FROM (SELECT entity_id,CAST(fields AS TEXT) AS fields FROM sync_entity_clock WHERE domain='platform' AND type='managed-file-version');
    WITH RECURSIVE chosen(id) AS (
        SELECT v.id FROM baseline_versions v
        JOIN sync_entity_clock f ON f.domain='platform' AND f.type='managed-file' AND f.entity_id=v.file
        JOIN sync_entity_clock o ON o.domain='platform' AND o.type='file-object' AND o.entity_id=v.object
        WHERE v.revision=CAST(f.fields AS TEXT)->>'$.revision.value'
        AND CAST(o.fields AS TEXT)->>'$.contentHash.value'=CAST(f.fields AS TEXT)->>'$.body.value.sha256'
        UNION
        SELECT v.previous FROM chosen c JOIN baseline_versions v ON v.id=c.id WHERE v.previous IS NOT NULL
    ) UPDATE baseline_versions SET active=1 WHERE id IN (SELECT id FROM chosen);
    CREATE UNIQUE INDEX baseline_current ON baseline_versions(file,revision) WHERE active=1;")?;
    {
        let mut select=db.prepare("SELECT v.id,w.id FROM baseline_versions v LEFT JOIN baseline_versions w ON v.active=0 AND w.active=1 AND w.file=v.file AND w.revision=v.revision ORDER BY v.active DESC,v.file,v.revision")?;
        let mut rows = select.query([])?;
        while let Some(row) = rows.next()? {
            let version = row.get::<_, String>(0)?;
            let winner = row.get::<_, Option<String>>(1)?;
            project_version(db, base, &version, None, winner.as_deref())?;
        }
    }
    require(!db.prepare("SELECT 1 FROM sync_entity_clock e LEFT JOIN managed_files f ON f.file_id=e.entity_id WHERE e.domain='platform' AND e.type='managed-file' AND (f.file_id IS NULL OR f.revision IS NOT CAST(e.fields AS TEXT)->>'$.revision.value')")?.exists([])?,INTEGRITY)?;
    db.execute_batch("DROP TABLE baseline_versions")?;
    Ok(())
}
