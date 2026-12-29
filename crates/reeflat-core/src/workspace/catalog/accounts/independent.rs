use super::*;

fn copy_rows(
    source: &Connection,
    destination: &Connection,
    table: &str,
    query: &str,
    values: impl rusqlite::Params,
) -> Result<()> {
    let mut select = source.prepare_cached(query)?;
    let columns = select.column_count();
    let placeholders = std::iter::repeat_n("?", columns)
        .collect::<Vec<_>>()
        .join(",");
    let mut insert =
        destination.prepare_cached(&format!("INSERT INTO {table} VALUES({placeholders})"))?;
    let mut rows = select.query(values)?;
    while let Some(row) = rows.next()? {
        for field in 0..columns {
            insert.raw_bind_parameter(
                field + 1,
                rusqlite::types::ToSqlOutput::Borrowed(row.get_ref(field)?),
            )?;
        }
        require(insert.raw_execute()? == 1, BAD)?;
    }
    Ok(())
}

fn copy_tables(source: &Connection, destination: &Connection, names: &str) -> Result<()> {
    for table in names.split_whitespace() {
        copy_rows(
            source,
            destination,
            table,
            &format!("SELECT * FROM {table}"),
            [],
        )?;
    }
    Ok(())
}

fn copy_commits(source: &Connection, destination: &Connection, device: &str) -> Result<()> {
    copy_rows(
        source,
        destination,
        "local_command_receipts",
        "SELECT ?,request_id,owner_domain_key,request_fingerprint,result_json,created_at FROM local_command_receipts",
        [device],
    )?;
    let mut commits = source.prepare("SELECT commit_seq,request_id,owner_domain_key,command_json,finished FROM local_commits ORDER BY commit_seq")?;
    let mut rows = commits.query([])?;
    let mut begin = destination.prepare("INSERT INTO local_commits VALUES(?,?,?,?,?,0)")?;
    let mut finish = destination
        .prepare("UPDATE local_commits SET finished=1 WHERE commit_seq=? AND finished=0")?;
    while let Some(row) = rows.next()? {
        let sequence: i64 = row.get(0)?;
        require(row.get::<_, i64>(4)? == 1, BAD)?;
        begin.execute(params![
            sequence,
            device,
            rusqlite::types::ToSqlOutput::Borrowed(row.get_ref(1)?),
            rusqlite::types::ToSqlOutput::Borrowed(row.get_ref(2)?),
            rusqlite::types::ToSqlOutput::Borrowed(row.get_ref(3)?)
        ])?;
        copy_rows(
            source,
            destination,
            "local_commit_edits",
            "SELECT * FROM local_commit_edits WHERE commit_seq=? ORDER BY edit_seq",
            [sequence],
        )?;
        require(finish.execute([sequence])? == 1, BAD)?;
    }
    Ok(())
}

fn copy_state(
    source: &Connection,
    destination: &mut Connection,
    original: &Generation,
    target: &Generation,
) -> Result<()> {
    let device = &target.device_id;
    let transaction = destination.transaction()?;
    transaction.execute_batch("PRAGMA defer_foreign_keys=ON;DELETE FROM sparse_clock;DELETE FROM plugin_metadata;DELETE FROM domain_query_states")?;
    copy_tables(
        source,
        &transaction,
        "sparse_groups sparse_clock sparse_ids sparse_catalog sparse_descriptions sparse_records
         sparse_items sparse_claims sparse_links sparse_history sparse_conflicts sparse_receipts
         sparse_objects sparse_attachments sparse_assets sparse_journal
         entity_ownerships workspaces workspace_panels file_objects platform_user_preferences
         managed_files managed_object_retirements managed_file_versions managed_file_branches
         domain_query_states file_payloads panel_removals record_collections
         plugin_unique_keys plugin_record_references sync_entity_clock",
    )?;
    copy_rows(
        source,
        &transaction,
        "workspace_moves",
        "SELECT op_id,workspace_id,position,logical_seq,writer_gen,left_id,right_id,CASE WHEN list_generation=? THEN ? ELSE list_generation END FROM workspace_moves",
        params![original.space_id, target.space_id],
    )?;
    transaction.execute_batch("DELETE FROM file_catalog_revisions")?;
    copy_tables(source, &transaction, "file_catalog_revisions")?;
    copy_rows(
        source,
        &transaction,
        "plugin_metadata",
        "SELECT * FROM plugin_metadata WHERE plugin_key<>'platform' OR setting_key NOT GLOB 'bucket-mark:*'",
        [],
    )?;
    transaction.execute("UPDATE plugin_metadata SET value=json_set(value,'$.parent',?1) WHERE plugin_key='platform' AND setting_key GLOB 'workspace-order:*' AND json_extract(value,'$.parent')=?2",params![target.space_id,original.space_id])?;
    copy_rows(
        source,
        &transaction,
        "hub_sync_checkpoint",
        "SELECT * FROM hub_sync_checkpoint WHERE checkpoint_seq=0",
        [],
    )?;
    copy_rows(
        source,
        &transaction,
        "sync_outbox",
        "SELECT q.* FROM sync_outbox q JOIN hub_sync_receipts r USING(request_id,server_seq,body_sha256) WHERE r.writer_id=? AND q.status='terminal' AND json_extract(CAST(r.result AS TEXT),'$.results[0].state')='conflict'",
        [&original.device_id],
    )?;
    copy_rows(
        source,
        &transaction,
        "hub_sync_receipts",
        "SELECT ?,r.request_id,r.body_sha256,r.result,r.server_seq FROM sync_outbox q JOIN hub_sync_receipts r USING(request_id,server_seq,body_sha256) WHERE r.writer_id=? AND q.status='terminal' AND json_extract(CAST(r.result AS TEXT),'$.results[0].state')='conflict'",
        params![device, original.device_id],
    )?;
    copy_commits(source, &transaction, device)?;
    transaction.commit()?;
    Ok(())
}

fn copy_local(
    core: &Connection,
    runtime: &Connection,
    original: &Generation,
    target: &mut Stores,
) -> Result<()> {
    let generation = &target.g;
    let settings = target.db[0].transaction()?;
    copy_rows(
        core,
        &settings,
        "devices",
        "SELECT ?,fingerprint_hash,display_name,platform,capabilities_json,created_at,last_seen_at,NULL,NULL FROM devices WHERE device_id=?",
        params![generation.device_id, original.device_id],
    )?;
    copy_rows(
        core,
        &settings,
        "device_workspace_layouts",
        "SELECT ?,workspace_id,panel_id,x,y,width,height,z_index,locked,view_config_json,updated_at FROM device_workspace_layouts WHERE device_id=?",
        params![generation.device_id, original.device_id],
    )?;
    copy_rows(
        core,
        &settings,
        "app_settings",
        "SELECT ?,setting_key,value_json,updated_at FROM app_settings WHERE scope=? AND setting_key IN ('activeWorkspaceId','sidebar-widths')",
        params![
            format!("device:{}", generation.device_id),
            format!("device:{}", original.device_id)
        ],
    )?;
    settings.commit()?;
    let drafts = target.db[3].transaction()?;
    copy_tables(
        runtime,
        &drafts,
        "editor_recovery_drafts plugin_dialog_drafts plugin_file_projections sparse_uploads",
    )?;
    for table in ["plugin_dialog_drafts", "plugin_file_projections"] {
        drafts.execute(
            &format!("UPDATE {table} SET installation_id=? WHERE installation_id=?"),
            params![generation.core_id, original.core_id],
        )?;
    }
    drafts.commit()?;
    Ok(())
}

fn local_file(name: &str) -> bool {
    if let Some(platform) = name.strip_prefix("files/.platform/") {
        return platform
            .strip_prefix("attachments/")
            .or_else(|| platform.strip_prefix("sync-blobs/durable/"))
            .is_some_and(valid_digest)
            || platform
                .strip_prefix("transfers/")
                .is_some_and(|file| valid_digest(file.strip_suffix(".ref").unwrap_or(file)));
    }
    name.starts_with("files/")
        || name.starts_with("plugins/")
        || name.starts_with("themes/")
        || name.starts_with("icons/")
}

fn copy_object(ctx: &Context, source: &Path, target: &Path) -> Result<()> {
    use std::io::Write;
    let mut input = open_file(source)?;
    let original = input.metadata()?;
    let directory = target.parent().ok_or(UNSAFE)?;
    backup::ensure_dir(directory)?;
    let pin = Pin::new(directory)?;
    let mut output = File::create_new(target)?;
    let mut buffer = vec![0; original.len().clamp(1, 256 << 10) as usize];
    let expected = source
        .parent()
        .filter(|directory| {
            ["attachments", "transfers", "durable"]
                .iter()
                .any(|name| directory.ends_with(name))
        })
        .and_then(|_| source.file_name())
        .and_then(|name| name.to_str())
        .filter(|hash| valid_digest(hash));
    let mut proof = expected.map(|_| ring::digest::Context::new(&ring::digest::SHA256));
    let mut remaining = original.len();
    while remaining != 0 {
        ctx.check_current().map_err(|_| DENIED)?;
        let size = remaining.min(buffer.len() as u64) as usize;
        input.read_exact(&mut buffer[..size])?;
        if let Some(digest) = &mut proof {
            digest.update(&buffer[..size]);
        }
        output.write_all(&buffer[..size])?;
        remaining -= size as u64;
    }
    require(
        input.metadata()?.len() == original.len()
            && input.metadata()?.modified()? == original.modified()?
            && paths::identity(&input)? == file_id(source)?,
        CHANGED,
    )?;
    if let Some(digest) = proof {
        require(
            expected == Some(attachments::hex_digest(digest).as_str()),
            BAD,
        )?;
    }
    output.sync_all()?;
    pin.sync()
}

impl Host {
    pub(in crate::workspace::catalog) fn independent_copy(&self, ctx: &Context) -> Result<Value> {
        require(
            !ctx.read_only
                && !ctx.external_agent
                && (ctx.transport.is_empty()
                    || ctx.transport == "http" && self.options.backend == "docker"),
            DENIED,
        )?;
        ctx.check_current().map_err(|_| DENIED)?;
        let _writer = self.root.snapshot_writer.lock().unwrap();
        let backup::Cut {
            path,
            g: original,
            db: [core, state, _, runtime],
            members: files,
            ..
        } = backup::Cut::capture(&self.root.inner)?;
        let secrets = self.root.inner.lock().unwrap().secrets.clone();

        require(
            !runtime.prepare("SELECT 1 FROM sparse_import UNION ALL SELECT 1 FROM sparse_uploads WHERE received<bytes UNION ALL SELECT 1 FROM plugin_file_uploads UNION ALL SELECT 1 FROM document_stages UNION ALL SELECT 1 FROM plugin_file_projections WHERE phase<>'ready' UNION ALL SELECT 1 FROM plugin_file_write_intents UNION ALL SELECT 1 FROM plugin_data_write_intents WHERE outcome='unknown' LIMIT 1")?.exists([])?,
            Error("local_history_pending"),
        )?;
        let parent = path.parent().ok_or(UNSAFE)?;
        let parent_pin = Pin::new(parent)?;
        let full = Error("insufficient_storage");
        let mut databases = 0_u64;
        for database in [&state, &runtime, &core] {
            let size: u64 = database.query_row(
                "SELECT (page_count-freelist_count)*page_size FROM pragma_page_count,pragma_freelist_count,pragma_page_size",
                [],
                |row| row.get(0),
            )?;
            databases = databases.checked_add(size).ok_or(full)?;
        }
        let mut objects = 0_u64;
        files.visit(false, |name, size, _| {
            if local_file(name) {
                ctx.check_current().map_err(|_| DENIED)?;
                objects = objects
                    .checked_add(size)
                    .and_then(|bytes| bytes.checked_add(4096))
                    .ok_or(full)?;
            }
            Ok(())
        })?;
        let required = databases
            .checked_add(databases.max(objects))
            .and_then(|bytes| bytes.checked_add(4 << 20))
            .ok_or(full)?;
        require(snapshots::available(parent)?.1 >= required, full)?;
        let mut stage = Staging::new(parent)?;
        let staged = Pin::new(&stage.path)?;
        let replica = Root::open(&stage.path, Intent::Blank, secrets)?;
        let generation = replica.generation();
        let target = parent.join(format!("reeflat-copy-{}", generation.space_id));
        destination(&target)?;
        require(!present(&target)?, CONFLICT)?;
        {
            let mut stores = replica.inner.lock().unwrap();
            copy_state(&state, &mut stores.db[1], &original, &generation)?;
            copy_local(&core, &runtime, &original, &mut stores)?;
            stores.refresh_publication()?;
            require(!stores.publication_configured, BAD)?;
            stores.check()?;
        }
        drop((core, state, runtime));
        drop(replica);
        let inspection = recovery::inspection_bytes(&generation.directory(&stage.path))?;
        require(
            snapshots::available(parent)?.1 >= objects.checked_add(inspection).ok_or(full)?,
            full,
        )?;
        files.checked_each(&path, |name| {
            if local_file(name) {
                copy_object(ctx, &path.join(name), &stage.path.join(name))?;
            }
            Ok(())
        })?;
        recovery::layout(&stage.path, &generation)?;
        recovery::inspect(&stage.path, &generation, true)?;
        let source = self.root.inner.lock().unwrap();
        require(
            source.g == original && !self.closed.load(Ordering::Acquire),
            CHANGED,
        )?;
        source.check()?;
        ctx.check_current().map_err(|_| DENIED)?;
        parent_pin.verify()?;
        staged.sync()?;
        drop(staged);
        require(!present(&target)?, CONFLICT)?;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        paths::rename_noreplace(&stage.path, &target)?;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        fs::rename(&stage.path, &target)?;
        stage.keep = true;
        parent_pin.sync()?;
        Ok(
            json!({"targetDir":target,"spaceId":generation.space_id,"deviceId":generation.device_id}),
        )
    }
}
