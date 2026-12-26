use super::*;
pub(super) mod mobile;
fn relative(owner: &str, object: &str) -> Result<String> {
    require(plugin_key(owner) && leaf(owner) && is_id(object), UNSAFE)?;
    Ok(format!("{owner}/.reeflat/versions/{object}"))
}
fn row_change<'a>(
    projection: impl Into<Option<(&'a Connection, &'a str)>>,
    kind: &str,
    key: &str,
    row: Value,
    clock: (Sequence, u16),
    blobs: Vec<Blob>,
) -> Result<Change> {
    capture(
        projection.into(),
        ("platform", kind, key),
        row,
        clock,
        blobs,
    )
}
fn capture(
    projection: Option<(&Connection, &str)>,
    (domain, kind, key): (&str, &str, &str),
    row: Value,
    clock: (Sequence, u16),
    blobs: Vec<Blob>,
) -> Result<Change> {
    let current = match projection {
        Some((db, epoch)) => visible_entity(db, epoch, domain, kind, key)?,
        None => json!({"revision":"0"}),
    };
    let revision: Sequence = serde_json::from_value(current["revision"].clone())?;
    let mut fields = BTreeMap::new();
    for (field, value) in row.as_object().ok_or(BAD)? {
        let prior = &current["fields"][field];
        if prior.is_object() && prior["value"] == *value {
            continue;
        }
        let base = prior
            .get("clock")
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()?;
        fields.insert(
            field.clone(),
            FieldChange {
                value: value.clone(),
                base,
                clock,
            },
        );
    }
    Ok(Change {
        patch: None,
        domain: domain.into(),
        kind: kind.into(),
        entity_id: key.into(),
        op: "upsert".into(),
        base_revision: (revision.0 > 0).then_some(revision),
        fields,
        clock: None,
        blobs,
    })
}
fn retired_version(db: &Connection, version: &str) -> Result<bool> {
    Ok(is_id(version) && db.prepare("SELECT 1 FROM entity_ownerships WHERE entity_id=? AND entity_type_key='managed-file-version' AND purged_at IS NOT NULL")?.exists([version])?)
}
fn baseline_workbench_row(
    db: &Connection,
    request: &str,
    kind: &str,
    id: &str,
    boundary: i64,
) -> Result<Value> {
    let prior=db.query_row("SELECT prior_json FROM local_commit_edits WHERE commit_seq>? AND entity_kind=? AND entity_id=? ORDER BY edit_seq LIMIT 1",params![boundary,kind,id],|r|r.get::<_,Option<String>>(0)).optional()?;
    let Some(prior) = prior else {
        return Stores::workbench_rows(db, request, &[(kind, id.to_owned())], None)?
            .into_iter()
            .next()
            .ok_or(BAD);
    };
    let raw: Value = serde_json::from_str(&prior.ok_or(CONFLICT)?)?;
    let row = match kind {
        "workspace" => {
            let position=db.query_row("SELECT json_object('key',m.position,'logicalSeq',m.logical_seq,'writerGen',m.writer_gen,'opId',m.op_id,'leftId',m.left_id,'rightId',m.right_id,'listGeneration',m.list_generation) FROM workspace_moves m WHERE m.workspace_id=?1 AND NOT EXISTS(SELECT 1 FROM local_commit_edits e WHERE e.commit_seq>?2 AND e.entity_kind='workspace-move' AND e.entity_id=m.op_id) ORDER BY m.logical_seq DESC,m.writer_gen DESC,m.op_id DESC LIMIT 1",params![id,boundary],|r|r.get::<_,String>(0)).optional()?.map(|raw|serde_json::from_str::<Value>(&raw)).transpose()?.unwrap_or(json!({"key":raw["position"],"logicalSeq":0,"opId":id,"writerGen":id}));
            json!({"name":raw["name"],"created":raw["created_at"],"updated":raw["updated_at"],"removed":raw["deleted_at"],"placement":position})
        }
        "workspace-panel" => {
            json!({"workspaceId":raw["workspace_id"],"moduleKey":raw["module_key"],"viewKey":raw["view_key"],"created":raw["created_at"],"updated":raw["updated_at"],"removed":raw["deleted_at"]})
        }
        "user-preferences" => {
            json!({"revision":raw["revision"],"globalThemeKey":raw["global_theme_key"],"workspaceSidebarVisible":raw["workspace_sidebar_visible"],"panelHeadersVisible":raw["panel_headers_visible"],"created":raw["created_at"],"updated":raw["updated_at"]})
        }
        _ => return Err(INVALID),
    };
    Ok(json!({"kind":kind,"entityId":id,"row":row}))
}

struct BaselineRecord {
    owner: String,
    kind: String,
    entity: String,
    prior: Option<Value>,
}

fn baseline_record(db: &Connection, boundary: i64) -> Result<Option<BaselineRecord>> {
    let mut stmt=db.prepare("SELECT c.plugin_key,c.type_key,r.entity_id,r.deleted FROM sparse_records r JOIN record_collections c ON r.collection=c.collection WHERE NOT EXISTS(SELECT 1 FROM sync_entity_clock e WHERE e.domain=c.plugin_key AND e.type=c.type_key AND e.entity_id=r.entity_id) ORDER BY c.type_key<>'reeflat-attachments',r.created_at,r.entity_id")?;
    let mut candidates = stmt.query([])?;
    while let Some(row) = candidates.next()? {
        let owner: String = row.get(0)?;
        let kind: String = row.get(1)?;
        let entity: String = row.get(2)?;
        let deleted: bool = row.get(3)?;
        let prior=db.query_row("SELECT e.prior_json FROM local_commit_edits e JOIN local_commits c USING(commit_seq) WHERE e.commit_seq>?1 AND e.entity_kind='record-values' AND e.entity_id=?2 AND c.owner_domain_key=?3 ORDER BY e.edit_seq LIMIT 1",params![boundary,entity,owner],|r|r.get::<_,Option<String>>(0)).optional()?;
        match prior {
            None if !deleted => {
                return Ok(Some(BaselineRecord {
                    owner,
                    kind,
                    entity,
                    prior: None,
                }));
            }
            Some(Some(raw)) => {
                let value: Value = serde_json::from_str(&raw)?;
                if value["deletedAt"].is_null() {
                    return Ok(Some(BaselineRecord {
                        owner,
                        kind,
                        entity,
                        prior: Some(value),
                    }));
                }
            }
            _ => {}
        }
    }
    Ok(None)
}
impl Root {
    pub(in crate::workspace) fn preflight_workbench_baseline(&self) -> Result<bool> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        let db = &s.db[1];
        if !db.prepare("SELECT 1 FROM workspaces UNION ALL SELECT 1 FROM managed_files UNION ALL SELECT 1 FROM platform_user_preferences UNION ALL SELECT 1 FROM sparse_records")?.exists([])? {
            return Ok(false);
        }
        require(
            !db.prepare("SELECT 1 FROM sync_entity_clock UNION ALL SELECT 1 FROM sync_outbox UNION ALL SELECT 1 FROM hub_sync_log")?.exists([])?,
            CONFLICT,
        )?;
        let mut files = db.prepare("SELECT file_id,module_key,revision FROM managed_files")?;
        let mut versions = db.prepare(
            "SELECT v.revision,v.version_id,v.previous_version_id,o.object_id,o.relative_path,o.size,o.content_hash
             FROM managed_file_versions v LEFT JOIN file_objects o USING(object_id)
             WHERE v.file_id=? ORDER BY v.revision",
        )?;
        let mut files = files.query([])?;
        while let Some(file) = files.next()? {
            let owner: String = file.get(1)?;
            let head: i64 = file.get(2)?;
            let file_id = file.get::<_, String>(0)?;
            let mut rows = versions.query([&file_id])?;
            let (start, mut previous) = db.query_row(
                "SELECT revision,previous_version_id FROM managed_file_versions WHERE file_id=? ORDER BY revision LIMIT 1",
                [&file_id],
                |row| Ok((row.get::<_, i64>(0)?,row.get::<_,Option<String>>(1)?)),
            ).optional()?.ok_or(CONFLICT)?;
            require(
                (1..=head).contains(&start)
                    && if let Some(parent) = &previous {
                        start > 1 && retired_version(db, parent)?
                    } else {
                        start == 1
                    },
                CONFLICT,
            )?;
            for revision in start..=head {
                let row = rows.next()?.ok_or(CONFLICT)?;
                require(
                    row.get::<_, i64>(0)? == revision
                        && row.get::<_, Option<String>>(2)? == previous,
                    CONFLICT,
                )?;
                previous = Some(row.get::<_, String>(1)?);
                let object = row.get::<_, Option<String>>(3)?.ok_or(CONFLICT)?;
                let path = relative(&owner, &object).map_err(|_| CONFLICT)?;
                let size: i64 = row.get(5)?;
                require(
                    row.get::<_, String>(4)? == path && (0..=MAX_OBJECT as i64).contains(&size),
                    CONFLICT,
                )?;
                let actual = match database::payload(db, &object)? {
                    Some(bytes) => (bytes.len() as u64, digest(bytes)),
                    None => recovery::hash_file(&s.path.join("files").join(path))
                        .map_err(|_| CONFLICT)?,
                };
                require(actual == (size as u64, row.get(6)?), CONFLICT)?;
            }
            require(rows.next()?.is_none(), CONFLICT)?;
        }
        Ok(true)
    }
    pub(crate) fn stage_workbench_baseline(
        &self,
        binding: &Value,
        welcome: &Value,
    ) -> Result<bool> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        let epoch = text(binding, "epoch");
        require(
            s.sync_binding()? == *binding
                && matches!(text(binding, "role"), "client" | "hub")
                && binding["paused"] != true
                && (binding["role"] == "hub"
                    || welcome["epoch"] == epoch
                        && welcome["maintenance"]["stage"] == "active"
                        && welcome["maintenance"]["memberGeneration"]
                            == binding["memberGeneration"])
                && s.publication()?.is_some(),
            CONFLICT,
        )?;
        let boundary = s.history_boundary(epoch)?;
        s.set_baseline_active(epoch, true)?;
        let latest = if binding["role"] == "hub" {
            None
        } else {
            Some(serde_json::from_value::<Sequence>(
                welcome["latestSeq"].clone(),
            )?)
        };
        let db = &s.db[1];
        let (_, _, applied) = cursor(db, &s.g.space_id, epoch)?;
        let (confirmed,inflight):(i64,i64)=db.query_row("SELECT count(server_seq),count(*) FILTER(WHERE status='sent') FROM sync_outbox WHERE epoch=?",[epoch],|r|Ok((r.get(0)?,r.get(1)?)))?;
        require(
            latest.is_none_or(|latest| {
                applied <= latest.0 && latest.0 >= confirmed && latest.0 <= confirmed + inflight
            }),
            CONFLICT,
        )?;
        if latest.is_some_and(|latest| applied != latest.0)
            || db
                .prepare("SELECT 1 FROM sync_outbox WHERE epoch=? AND status<>'terminal'")?
                .exists([epoch])?
        {
            return Ok(true);
        }
        let tx = db.unchecked_transaction()?;
        for (kind, table, column) in [
            ("workspace", "workspaces", "workspace_id"),
            ("workspace-panel", "workspace_panels", "panel_id"),
            (
                "user-preferences",
                "platform_user_preferences",
                "preference_id",
            ),
        ] {
            let query = format!(
                "SELECT t.{column} FROM {table} t WHERE NOT EXISTS(SELECT 1 FROM local_commit_edits e WHERE e.commit_seq>?1 AND e.entity_kind=?2 AND e.entity_id=t.{column} AND e.prior_json IS NULL) EXCEPT SELECT entity_id FROM sync_entity_clock WHERE domain='platform' AND type=?2 ORDER BY 1 LIMIT 32"
            );
            let mut rows = tx.prepare(&query)?;
            let keys = rows
                .query_map(params![boundary, kind], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(rows);
            if !keys.is_empty() {
                let request = id()?;
                let snapshots = keys
                    .iter()
                    .map(|key| baseline_workbench_row(&tx, &request, kind, key, boundary))
                    .collect::<Result<Vec<_>>>()?;
                let changes = Stores::workbench_changes_from_rows(&tx, Some(epoch), snapshots)?;
                let (_, generation) = s.publication()?.ok_or(CONFLICT)?;
                if !changes.is_empty() {
                    s.signed_batch(epoch, &generation, &request, changes, None)?;
                }
                tx.commit()?;
                return Ok(true);
            }
        }
        let request:Option<String>=tx.query_row("SELECT request_id FROM managed_file_versions v WHERE NOT EXISTS (SELECT 1 FROM sync_entity_clock c WHERE c.domain='platform' AND c.type='managed-file-version' AND c.entity_id=v.version_id) AND NOT EXISTS(SELECT 1 FROM local_commit_edits e WHERE e.commit_seq>? AND e.entity_kind='managed-file-version' AND e.entity_id=v.version_id) ORDER BY file_id,revision LIMIT 1",[boundary],|r|r.get(0)).optional()?;
        if let Some(request) = &request {
            let (_, generation) = s.publication()?.ok_or(CONFLICT)?;
            s.signed_batch(
                epoch,
                &generation,
                request,
                s.version_changes(request, true, Some(epoch))?,
                None,
            )?;
        }
        if request.is_none()
            && let Some(BaselineRecord {
                owner,
                kind,
                entity,
                prior,
            }) = baseline_record(&tx, boundary)?
        {
            let (_, generation) = s.publication()?.ok_or(CONFLICT)?;
            let command = json!({"entityId":entity,"typeKey":kind,"operation":"create"});
            let changes = match prior {
                Some(row) => s.record_changes(Some(epoch), &owner, &command, row)?,
                None => s.record_snapshot(Some(epoch), &owner, &command)?,
            };
            s.signed_batch(epoch, &generation, &id()?, changes, None)?;
            tx.commit()?;
            return Ok(true);
        }
        tx.commit()?;
        if request.is_none() {
            s.set_baseline_active(epoch, false)?;
        }
        Ok(request.is_some())
    }
    pub(crate) fn mobile_baseline(&self, epoch: &str) -> Result<Option<String>> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        Ok(s.db[1].query_row("SELECT v.request_id FROM managed_files f JOIN managed_file_versions v ON f.file_id=v.file_id AND v.revision=f.revision WHERE f.module_key='platform' AND f.logical_path='settings/k-mobile-home.json' AND f.revision=1 AND f.deleted_at IS NULL AND NOT EXISTS(SELECT 1 FROM sync_entity_clock WHERE domain='platform' AND type='managed-file' AND entity_id=f.file_id) AND NOT EXISTS(SELECT 1 FROM sync_outbox WHERE epoch=? AND request_id=v.request_id)",[epoch],|r|r.get(0)).optional()?)
    }
    pub fn enqueue_file(&self, epoch: &str, generation: &str, request: &str) -> Result<Batch> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        let db = &s.db[1];
        let existing: Option<Vec<u8>> = db
            .query_row(
                "SELECT body FROM sync_outbox WHERE epoch=? AND request_id=?",
                [epoch, request],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = existing {
            return Ok(serde_json::from_slice(&raw)?);
        }
        s.check_sync_write(epoch)?;
        let origin = s.g.clone();
        let base = s.path.clone();
        drop(s);
        let mut material = {
            let db = database::read_state(&base, &origin)?;
            let read = db.unchecked_transaction()?;
            database::verify_generation(&read, 1, &origin)?;
            VersionMaterial::read(&read, request, false)?
        };
        material.stage(&base)?;
        self.queue_prepared(epoch, generation, request, None, move |s| {
            require(s.g == origin, CONFLICT)?;
            require(s.db[1].prepare("SELECT 1 FROM managed_file_versions v JOIN managed_files f ON f.file_id=v.file_id AND f.revision=v.revision WHERE v.request_id=? AND v.version_id=? AND v.object_id=? AND v.request_digest=?")?.exists(params![request,text(&material.version,"versionId"),text(&material.object,"objectId"),text(&material.version,"requestDigest")])?, CONFLICT)?;
            material.changes(&s.db[1], Some(epoch))
        })
    }
}
impl Stores {
    pub(in crate::workspace) fn record_changes(
        &self,
        epoch: Option<&str>,
        owner: &str,
        command: &Value,
        row: Value,
    ) -> Result<Vec<Change>> {
        stage_record_asset(&self.path, command, &row)?;
        Self::record_changes_prepared(&self.db[1], epoch, owner, command, row)
    }
    pub(super) fn record_changes_prepared(
        db: &Connection,
        epoch: Option<&str>,
        owner: &str,
        command: &Value,
        row: Value,
    ) -> Result<Vec<Change>> {
        let entity = text(command, "entityId");
        let kind = text(command, "typeKey");
        let clock = (Sequence(elapsed().as_millis() as i64), 0);
        let mut blobs = vec![];
        if kind == "reeflat-attachments" {
            let manifest: reeflat_contract::foundation::Manifest =
                serde_json::from_value(row["manifest"].clone())?;
            require(
                manifest.validate().is_ok() && manifest.attachment_id == entity,
                INVALID,
            )?;
            let blob = Blob {
                sha256: manifest.sha256,
                bytes: Sequence(manifest.bytes),
            };
            blobs.push(blob);
        }
        let mut record = capture(
            epoch
                .filter(|_| command["operation"] != "create")
                .map(|epoch| (db, epoch)),
            (owner, kind, entity),
            row,
            clock,
            blobs,
        )?;
        match text(command, "operation") {
            "delete" => {
                record.fields.clear();
                record.op = "delete".into();
                record.clock = Some(clock);
            }
            "restore" => record.op = "restore".into(),
            "check" => record.fields.clear(),
            "patch" => {
                let fields = command["values"]
                    .as_object()
                    .ok_or(INVALID)?
                    .keys()
                    .collect::<BTreeSet<_>>();
                record.patch = Some(json!({"readHeads":command["readHeads"],"fields":fields}));
            }
            _ => {}
        }
        let mut result = vec![record];
        if command["operation"] == "create" {
            result.push(row_change(None,"entity-ownership",entity,json!({"entityId":entity,"dataClass":"module","ownerDomainKey":owner,"entityTypeKey":kind,"deletedAt":null,"purgedAt":null}),clock,vec![])?);
        }
        Ok(result)
    }
    fn version_changes(
        &self,
        request: &str,
        historical: bool,
        epoch: Option<&str>,
    ) -> Result<Vec<Change>> {
        let mut material = VersionMaterial::read(&self.db[1], request, historical)?;
        material.stage(&self.path)?;
        material.changes(&self.db[1], epoch)
    }
}
pub(super) fn stage_record_asset(base: &Path, command: &Value, row: &Value) -> Result<()> {
    if command["typeKey"] == "reeflat-attachments" {
        let manifest: reeflat_contract::foundation::Manifest =
            serde_json::from_value(row["manifest"].clone())?;
        require(
            manifest.validate().is_ok() && manifest.attachment_id == text(command, "entityId"),
            INVALID,
        )?;
        let blob = Blob {
            sha256: manifest.sha256,
            bytes: Sequence(manifest.bytes),
        };
        import_object(
            base,
            &blob,
            open_file(&base.join("files/.platform/attachments").join(&blob.sha256))?,
        )?;
    }
    Ok(())
}
pub(super) struct VersionMaterial {
    file: Value,
    version: Value,
    object: Value,
    blob: Blob,
    payload: Option<Vec<u8>>,
}
impl VersionMaterial {
    pub(super) fn read(db: &Connection, request: &str, historical: bool) -> Result<Self> {
        let mut stmt=db.prepare("SELECT f.file_id,f.module_key,f.file_extension,f.logical_path,f.created_at,CASE WHEN v.revision=f.revision THEN f.updated_at ELSE v.created_at END,CASE WHEN v.revision=f.revision THEN f.deleted_at WHEN v.content_deleted=1 THEN v.created_at ELSE NULL END,v.revision,v.created_at,v.version_id,v.previous_version_id,v.request_digest,v.expected_state,v.content_deleted,o.object_id,o.content_hash,o.relative_path,o.size,o.mime,o.created_at,o.updated_at,o.deleted_at FROM managed_file_versions v JOIN managed_files f ON f.file_id=v.file_id AND (f.revision=v.revision OR ?2 AND v.revision<f.revision) JOIN file_objects o USING(object_id) WHERE v.request_id=?1")?;
        let mut rows = stmt.query(params![request, historical])?;
        let row = rows.next()?.ok_or(MISSING)?;
        let value = |index: usize| -> Result<Value> {
            use rusqlite::types::ValueRef;
            Ok(match row.get_ref(index)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Text(s) => json!(std::str::from_utf8(s).map_err(|_| BAD)?),
                _ => return Err(BAD),
            })
        };
        let file: String = row.get(0)?;
        let owner: String = row.get(1)?;
        let version: String = row.get(9)?;
        let object_id: String = row.get(14)?;
        let hash: String = row.get(15)?;
        let path = relative(&owner, &object_id)?;
        require(path == row.get::<_, String>(16)?, UNSAFE)?;
        let b = Blob {
            sha256: hash.clone(),
            bytes: Sequence(row.get(17)?),
        };
        let file_row = json!({"body":b,"fileId":file,"moduleKey":owner,"fileExtension":value(2)?,"path":value(3)?,"createdAt":value(4)?,"updatedAt":value(5)?,"deletedAt":value(6)?,"revision":value(7)?});
        let mut version_row = json!({"fileId":file,"objectId":object_id,"versionId":version,"previousVersionId":value(10)?,"requestDigest":value(11)?,"expectedState":value(12)?,"contentDeleted":value(13)?,"createdAt":value(8)?,"updatedAt":value(8)?,"deletedAt":null,"revision":value(7)?,"requestId":request});
        if historical && retired_version(db, text(&version_row, "previousVersionId"))? {
            version_row["retiredParent"] = json!(true);
        }
        let object_row = json!({"objectId":object_id,"contentHash":hash,"relativePath":path,"size":value(17)?,"mime":value(18)?,"createdAt":value(19)?,"updatedAt":value(20)?,"deletedAt":value(21)?});
        let payload = database::payload(db, &object_id)?;
        Ok(Self {
            file: file_row,
            version: version_row,
            object: object_row,
            blob: b,
            payload,
        })
    }
    pub(super) fn size(&self) -> i64 {
        self.blob.bytes.0
    }

    pub(super) fn stage(&mut self, base: &Path) -> Result<()> {
        let b = &self.blob;
        let mut source: Box<dyn Read> = if let Some(bytes) = self.payload.take() {
            require(bytes.len() as i64 == b.bytes.0, INTEGRITY)?;
            Box::new(std::io::Cursor::new(bytes))
        } else {
            let file = open_file(&base.join("files").join(text(&self.object, "relativePath")))?;
            require(file.metadata()?.len() == b.bytes.0 as u64, INTEGRITY)?;
            Box::new(file)
        };
        if self.file["moduleKey"] == "notes"
            && self.file["fileExtension"] == "md"
            && !text(&self.file, "path").starts_with("attachments/")
        {
            let mut contents = Vec::new();
            require(b.bytes.0 <= 4 << 20, Error("body_too_large"))?;
            std::io::Read::read_to_end(&mut (&mut source).take((4 << 20) + 1), &mut contents)?;
            require(digest(&contents) == b.sha256, INTEGRITY)?;
            note_revisions(&mut self.file, &contents);
            source = Box::new(std::io::Cursor::new(contents));
        }
        import_object(base, b, source)
    }
    pub(super) fn changes(self, db: &Connection, epoch: Option<&str>) -> Result<Vec<Change>> {
        let file = text(&self.file, "fileId").to_owned();
        let version = text(&self.version, "versionId").to_owned();
        let object_id = text(&self.object, "objectId").to_owned();
        let stamp = (Sequence(elapsed().as_millis() as i64), 0);
        Ok(vec![
            row_change(
                epoch.map(|epoch| (db, epoch)),
                "file-object",
                &object_id,
                self.object,
                stamp,
                vec![self.blob],
            )?,
            row_change(
                epoch.map(|epoch| (db, epoch)),
                "managed-file",
                &file,
                self.file,
                stamp,
                vec![],
            )?,
            row_change(
                epoch.map(|epoch| (db, epoch)),
                "managed-file-version",
                &version,
                self.version,
                stamp,
                vec![],
            )?,
        ])
    }
}
fn fields(db: &Connection, kind: &str, id: &str) -> Result<Value> {
    let v = read_entity(db, "platform", kind, id)?;
    require(
        v["revision"] != "0" && v["conflicts"] == json!([]),
        CONFLICT,
    )?;
    let mut row = json!({});
    for (key, field) in v["fields"].as_object().ok_or(BAD)? {
        row[key] = field["value"].clone()
    }
    Ok(row)
}
pub(super) fn materialize(db: &Connection, base: &Path, unit: &Unit, mobile: bool) -> Result<()> {
    for change in unit.changes.iter().filter(|c| {
        c.domain == "platform"
            && matches!(
                c.kind.as_str(),
                "workspace" | "workspace-panel" | "user-preferences" | "panel-clear"
            )
    }) {
        project_workbench(db, &change.kind, &change.entity_id)?;
    }
    for change in unit.changes.iter().filter(|c| c.domain != "platform") {
        let state = read_entity(db, &change.domain, &change.kind, &change.entity_id)?;
        if state["fields"].get("reeflatCollectionSchema").is_some()
            && state["conflicts"] == json!([])
        {
            if change.kind == "reeflat-attachments" && state["deleted"] != true {
                let manifest: reeflat_contract::foundation::Manifest =
                    serde_json::from_value(state["fields"]["manifest"]["value"].clone())?;
                require(
                    manifest.validate().is_ok()
                        && manifest.attachment_id == change.entity_id
                        && change.blobs.len() == 1
                        && change.blobs[0].sha256 == manifest.sha256
                        && change.blobs[0].bytes.0 == manifest.bytes,
                    INTEGRITY,
                )?;
                let dest = base
                    .join("files/.platform/attachments")
                    .join(&manifest.sha256);
                backup::ensure_dir(dest.parent().ok_or(UNSAFE)?)?;
                if !present(&dest)? {
                    let stage = Staging::new(dest.parent().ok_or(UNSAFE)?)?;
                    let file = stage.path.join(&manifest.sha256);
                    let mut output = File::create_new(&file)?;
                    std::io::copy(
                        &mut open_file(&object(base, &manifest.sha256)?)?,
                        &mut output,
                    )?;
                    output.sync_all()?;
                    drop(output);
                    require(
                        recovery::hash_file(&file)?
                            == (manifest.bytes as u64, manifest.sha256.clone()),
                        INTEGRITY,
                    )?;
                    std::fs::rename(file, &dest)?;
                }
                require(
                    recovery::hash_file(&dest)? == (manifest.bytes as u64, manifest.sha256),
                    INTEGRITY,
                )?;
            }
            records::apply_replica(db, &change.domain, &change.kind, &change.entity_id, &state)?;
        }
    }
    for c in unit
        .changes
        .iter()
        .filter(|c| c.domain == "platform" && c.kind == "managed-file-version")
    {
        let version = &c.entity_id;
        let v = fields(db, &c.kind, version)?;
        let file = text(&v, "fileId");
        let object_id = text(&v, "objectId");
        require(
            v["versionId"] == *version
                && is_id(file)
                && is_id(object_id)
                && is_id(text(&v, "requestId")),
            INVALID,
        )?;
        if read_entity(db, "platform", "managed-file", file)?["conflicts"] != json!([]) {
            continue;
        }
        let f = fields(db, "managed-file", file)?;
        let o = fields(db, "file-object", object_id)?;
        let owner = text(&f, "moduleKey");
        let name = text(&f, "path");
        let ext = text(&f, "fileExtension");
        let relative = relative(owner, object_id)?;
        require(
            mobile == (owner == "platform" && name == "settings/k-mobile-home.json")
                && f["fileId"] == file
                && o["objectId"] == object_id
                && o["relativePath"] == relative
                && ext.len() <= 16
                && ext
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                && (name.is_empty()
                    || name
                        .split('/')
                        .all(|part| leaf(part) && !part.starts_with('.'))),
            UNSAFE,
        )?;
        let hash = text(&o, "contentHash");
        let size = o["size"].as_i64().ok_or(INVALID)?;
        require(
            hash_valid(hash)
                && (0..=MAX_OBJECT as i64).contains(&size)
                && unit.changes.iter().any(|h| {
                    h.entity_id == object_id
                        && h.blobs
                            .iter()
                            .any(|b| b.sha256 == hash && b.bytes.0 == size)
                }),
            INTEGRITY,
        )?;
        let rev = v["revision"].as_i64().ok_or(INVALID)?;
        require(rev >= 1 && f["revision"] == rev, INVALID)?;
        let deleted = v["contentDeleted"] == 1 || v["contentDeleted"] == true;
        let control = json!({"contentDeleted":deleted,"contentHash":hash,"expectedRevision":rev-1,"expectedState":v["expectedState"],"fileExtension":ext,"fileId":file,"mime":o["mime"],"moduleKey":owner,"objectId":object_id,"requestId":v["requestId"],"size":size,"versionId":version});
        let mut control = control;
        if !name.is_empty() {
            control["path"] = json!(name)
        }
        let fingerprint = digest(canonical(&control)?);
        require(v["requestDigest"] == fingerprint, INTEGRITY)?;
        if db
            .prepare("SELECT 1 FROM managed_file_versions WHERE version_id=?1 AND request_digest=?2 UNION ALL SELECT 1 FROM managed_file_branches WHERE version_id=?1 AND request_digest=?2")?
            .exists([version, &fingerprint])?
        {
            continue;
        }
        let starts_history = v["retiredParent"] == true;
        let mut replaced_branch = false;
        let (rev, prior, fingerprint) = if starts_history {
            let previous = text(&v, "previousVersionId");
            require(
                rev > 1
                    && is_id(previous)
                    && previous != version
                    && !db
                        .prepare("SELECT 1 FROM managed_files WHERE file_id=?")?
                        .exists([file])?
                    && unit.changes.iter().any(|c| {
                        c.kind == "managed-file" && c.entity_id == file && c.base_revision.is_none()
                    }),
                CONFLICT,
            )?;
            db.execute("INSERT INTO entity_ownerships VALUES(?,'platform','platform','managed-file-version',NULL,?)",params![previous,now()])?;
            (rev, Some(previous.to_string()), fingerprint)
        } else if mobile {
            let current=db.query_row("SELECT f.revision,v.version_id FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision WHERE f.file_id=? AND f.module_key='platform' AND f.logical_path=? AND f.deleted_at IS NULL",params![file,name],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional()?;
            require(current.is_some() == (rev > 1), CONFLICT)?;
            let local = current.as_ref().map_or(0, |row| row.0);
            control["expectedRevision"] = json!(local);
            (
                local.checked_add(1).ok_or(LIMIT)?,
                current.map(|row| row.1),
                digest(canonical(&control)?),
            )
        } else {
            if rev > 1 {
                replaced_branch = preserve_local_branch(db, base, file, rev, &v)?;
            }
            let prior: Option<String> = db
            .query_row("SELECT v.version_id FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id WHERE f.file_id=? AND f.module_key=? AND v.revision=? AND (f.revision=v.revision OR ?4 AND f.revision=v.revision+1)", params![file, owner, rev - 1,replaced_branch], |r| r.get(0))
            .optional()?;
            require(
                v["previousVersionId"] == json!(prior) && prior.is_some() == (rev > 1),
                CONFLICT,
            )?;
            (rev, prior, fingerprint)
        };
        for (id, kind) in [
            (file, "managed-file"),
            (version.as_str(), "managed-file-version"),
            (object_id, "file-object"),
        ] {
            if id == file && rev > 1 && !starts_history {
                continue;
            }
            db.execute(
                "INSERT INTO entity_ownerships VALUES(?,'platform','platform',?,NULL,NULL)",
                params![id, kind],
            )?;
        }
        db.execute(
            "INSERT INTO file_objects VALUES(?,?,?,?,?,?,?,NULL)",
            params![
                object_id,
                hash,
                relative,
                size,
                o["mime"].as_str(),
                o["createdAt"].as_i64(),
                o["updatedAt"].as_i64()
            ],
        )?;
        require(
            db.execute(
                "INSERT INTO managed_files VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(file_id) DO UPDATE SET revision=excluded.revision,updated_at=excluded.updated_at,deleted_at=excluded.deleted_at,logical_path=excluded.logical_path WHERE module_key=excluded.module_key AND (revision=excluded.revision-1 OR ?9 AND revision=excluded.revision) AND file_extension=excluded.file_extension",
                params![rev, f["createdAt"].as_i64(), f["updatedAt"].as_i64(), f["deletedAt"].as_i64(), file, owner, ext, name,replaced_branch],
            )? == 1,
            CONFLICT,
        )?;
        db.execute(
            "INSERT INTO managed_file_versions VALUES(?,?,?,NULL,?,?,?,?,?,?,?,?)",
            params![
                rev,
                v["createdAt"].as_i64(),
                v["updatedAt"].as_i64(),
                version,
                file,
                object_id,
                prior,
                v["requestId"].as_str(),
                fingerprint,
                v["expectedState"].as_str(),
                deleted
            ],
        )?;
        let dest = base.join("files").join(&relative);
        backup::ensure_dir(dest.parent().ok_or(UNSAFE)?)?;
        if !present(&dest)? {
            let mut src = open_file(&object(base, hash)?)?;
            let mut output = File::create_new(&dest)?;
            std::io::copy(&mut src, &mut output)?;
            output.sync_all()?
        }
        require(
            recovery::hash_file(&dest)? == (size as u64, hash.into()),
            INTEGRITY,
        )?;
    }
    Ok(())
}
fn preserve_local_branch(
    db: &Connection,
    base: &Path,
    file: &str,
    revision: i64,
    incoming: &Value,
) -> Result<bool> {
    let local = db.query_row(
        "SELECT v.version_id,v.object_id,v.previous_version_id,o.content_hash,o.size,q.body FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN file_objects o USING(object_id) JOIN sync_outbox q ON q.request_id=v.request_id JOIN sync_pending p ON p.local_order=q.local_order AND p.epoch=q.epoch WHERE f.file_id=? AND f.revision=? AND p.entity_key='platform:managed-file/'||f.file_id AND q.status='terminal' AND q.server_seq IS NOT NULL",
        params![file, revision],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, Blob { sha256: r.get(3)?, bytes: Sequence(r.get(4)?) }, r.get::<_, Vec<u8>>(5)?)),
    ).optional()?;
    let Some((version, object, parent, blob, encoded)) = local else {
        return Ok(false);
    };
    let queued: Batch = serde_json::from_slice(&encoded)?;
    require(
        incoming["previousVersionId"] == parent
            && queued.units.iter().any(|unit| {
                unit.changes
                    .iter()
                    .any(|c| c.entity_id == version && c.kind == "managed-file-version")
                    && unit
                        .changes
                        .iter()
                        .any(|c| c.entity_id == object && c.blobs.contains(&blob))
            }),
        CONFLICT,
    )?;
    verify_object(base, &blob)?;
    let actual = if let Some(bytes) = database::payload(db, &object)? {
        (bytes.len() as u64, digest(&bytes))
    } else {
        let relative: String = db.query_row(
            "SELECT relative_path FROM file_objects WHERE object_id=?",
            [&object],
            |r| r.get(0),
        )?;
        require(relative.split('/').all(leaf), UNSAFE)?;
        recovery::hash_file(&base.join("files").join(relative))?
    };
    require(
        actual == (blob.bytes.0 as u64, blob.sha256.clone()),
        INTEGRITY,
    )?;
    let successor = text(incoming, "versionId");
    require(is_id(successor) && successor != version, INTEGRITY)?;
    require(db.execute("INSERT INTO managed_file_branches SELECT v.*,? FROM managed_file_versions v WHERE version_id=?",params![successor,version])?==1,INTEGRITY)?;
    require(
        db.execute(
            "DELETE FROM managed_file_versions WHERE version_id=?",
            [&version],
        )? == 1,
        INTEGRITY,
    )?;
    Ok(true)
}
pub(in crate::workspace::sync) fn branch_summary(entity: &Value) -> Result<Value> {
    let id = text(entity, "entityId");
    let domain = text(entity, "domain");
    let kind = text(entity, "type");
    let mut current = json!({});
    for (name, cell) in entity["fields"].as_object().ok_or(BAD)? {
        if name != "reeflatCollectionSchema" {
            current[name] = cell["value"].clone();
        }
    }
    let mut versions = vec![
        json!({"local":true,"transactionId":id,"content":current,"deleted":entity["deleted"]}),
    ];
    for branch in entity["conflicts"].as_array().ok_or(BAD)? {
        let mut content = current.clone();
        for (name, cell) in branch["incoming"].as_object().ok_or(BAD)? {
            if name != "reeflatCollectionSchema" {
                content[name] = cell["value"].clone();
            }
        }
        versions.push(json!({"local":false,"transactionId":branch["requestId"],"content":content,"deleted":branch["operation"]=="delete"}));
    }
    Ok(
        json!({"fileId":id,"moduleKey":domain,"name":format!("{domain} / {kind} / {id}"),"type":kind,"versions":versions,"fingerprint":format!("sha256:{}",digest(encode(entity)?))}),
    )
}

pub(in crate::workspace::sync) fn branch_choice(
    entity: &Value,
    choice: &Value,
    clock: (Sequence, u16),
) -> Result<Change> {
    let summary = branch_summary(entity)?;
    require(
        summary["fingerprint"] == choice["conflictFingerprint"]
            && choice.get("blob").is_none()
            && entity["conflicts"]
                .as_array()
                .is_some_and(|v| !v.is_empty()),
        CONFLICT,
    )?;
    let selected = summary["versions"]
        .as_array()
        .ok_or(BAD)?
        .iter()
        .find(|v| v["transactionId"] == choice["transactionId"])
        .ok_or(CONFLICT)?;
    let revision: Sequence = serde_json::from_value(entity["revision"].clone())?;
    let mut fields = BTreeMap::new();
    let deleted = selected["deleted"] == true;
    if !deleted {
        for (name, value) in selected["content"].as_object().ok_or(BAD)? {
            if name == "placement" {
                continue;
            }
            let value = if name == "revision" {
                json!(
                    entity["fields"]["revision"]["value"]
                        .as_i64()
                        .ok_or(BAD)?
                        .checked_add(1)
                        .ok_or(BAD)?
                )
            } else {
                value.clone()
            };
            let base = serde_json::from_value(entity["fields"][name]["clock"].clone())?;
            fields.insert(name.clone(), FieldChange { value, base, clock });
        }
    }
    let mut blobs = vec![];
    if entity["type"] == "reeflat-attachments" && !deleted {
        let m = &selected["content"]["manifest"];
        blobs.push(Blob {
            sha256: text(m, "sha256").into(),
            bytes: Sequence(m["bytes"].as_i64().ok_or(BAD)?),
        });
    }
    Ok(Change {
        domain: text(entity, "domain").into(),
        kind: text(entity, "type").into(),
        entity_id: text(entity, "entityId").into(),
        op: if deleted {
            "delete"
        } else if entity["deleted"] == true {
            "restore"
        } else {
            "upsert"
        }
        .into(),
        base_revision: Some(revision),
        fields,
        clock: deleted.then_some(clock),
        blobs,
        patch: None,
    })
}

fn versions(db: &Connection, device: &str, file: &str) -> Result<(Value, Vec<Blob>)> {
    let entity = read_entity(db, "platform", "managed-file", file)?;
    let branches = entity["conflicts"].as_array().ok_or(BAD)?;
    require(!branches.is_empty(), CONFLICT)?;
    let (owner, path, mut versions, local) = db.query_row(
        "SELECT f.module_key,f.logical_path,v.request_id,v.version_id,v.revision,o.size,v.content_deleted,o.content_hash FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN file_objects o USING(object_id) WHERE f.file_id=?",
        [file],
        |r| {
            let size = r.get::<_, i64>(5)?;
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                vec![json!({"transactionId":r.get::<_,String>(2)?,"versionId":r.get::<_,String>(3)?,"deviceId":device,"local":true,"revision":r.get::<_,i64>(4)?,"size":size,"deleted":r.get::<_,bool>(6)?})],
                Blob { sha256: r.get(7)?, bytes: Sequence(size) },
            ))
        },
    )?;
    let mut blobs = vec![local];
    let rev: Sequence = serde_json::from_value(entity["revision"].clone())?;
    for branch in branches {
        let request = &branch["requestId"];
        if versions[0]["transactionId"] == *request {
            continue;
        }
        let blob: Blob = serde_json::from_value(branch["incoming"]["body"]["value"].clone())?;
        versions.push(json!({"transactionId":request,"versionId":request,"deviceId":"","local":false,"revision":rev.0,"size":blob.bytes.0,"deleted":branch["kind"]=="delete_edit"&&branch["incoming"]==json!({})}));
        blobs.push(blob)
    }
    if owner == "platform" && path == "settings/k-mobile-home.json" {
        (versions, blobs) =
            mobile::choices(db, branches, file, text(&versions[0], "transactionId"))?;
    }
    let fingerprint = format!("sha256:{}", digest(encode(branches)?));
    Ok((
        json!({"fileId":file,"moduleKey":owner,"name":path.rsplit('/').next().unwrap_or("."),"versions":versions,"fingerprint":fingerprint}),
        blobs,
    ))
}
fn choice_blob(db: &Connection, choice: &Value) -> Result<Blob> {
    let (item, blobs) = versions(db, "", text(choice, "fileId"))?;
    require(
        item["fingerprint"] == choice["conflictFingerprint"],
        CONFLICT,
    )?;
    let index = item["versions"]
        .as_array()
        .ok_or(BAD)?
        .iter()
        .position(|v| v["transactionId"] == choice["transactionId"])
        .ok_or(CONFLICT)?;
    if let Some(blob) = choice.get("blob") {
        let selected: Blob = serde_json::from_value(blob.clone())?;
        require(
            (1..=4 << 20).contains(&selected.bytes.0) && hash_valid(&selected.sha256),
            INVALID,
        )?;
        return Ok(selected);
    }
    Ok(blobs[index].clone())
}
pub(super) fn verify_choice(db: &Connection, choice: &Value, u: &Unit) -> Result<()> {
    if u.changes.len() == 1 && u.changes[0].kind != "managed-file" {
        let change = &u.changes[0];
        let entity = read_entity(db, &change.domain, &change.kind, &change.entity_id)?;
        let clock = change
            .clock
            .or_else(|| change.fields.values().next().map(|f| f.clock))
            .ok_or(INVALID)?;
        return require(
            encode(&branch_choice(&entity, choice, clock)?)? == encode(change)?,
            CONFLICT,
        );
    }
    let blob = choice_blob(db, choice)?;
    let projection = u
        .changes
        .iter()
        .find(|c| c.kind == "managed-file" && c.entity_id == choice["fileId"])
        .ok_or(INVALID)?;
    let current = read_entity(db, "platform", "managed-file", &projection.entity_id)?;
    require(
        json!(projection.base_revision) == current["revision"]
            && projection
                .fields
                .get("body")
                .is_some_and(|f| f.value == json!(blob))
            && projection.blobs.len() == 1
            && json!(projection.blobs[0]) == json!(blob),
        CONFLICT,
    )
}
impl Root {
    pub(crate) fn mobile_heads(&self) -> Result<Option<(Value, Value)>> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        let db = &s.db[1];
        let Some(file)=db.query_row("SELECT file_id FROM managed_files WHERE module_key='platform' AND logical_path='settings/k-mobile-home.json' AND deleted_at IS NULL",[],|r|r.get::<_,String>(0)).optional()? else{return Ok(None)};
        let state = read_entity(db, "platform", "managed-file", &file)?;
        let conflicts = state["conflicts"].as_array().ok_or(BAD)?;
        if conflicts.is_empty() {
            return Ok(None);
        }
        let (item, _) = versions(db, &s.g.device_id, &file)?;
        let heads = mobile::active_heads(db, conflicts, &file)?;
        let read_document = |change: &Change| -> Result<Value> {
            let blob: Blob =
                serde_json::from_value(change.fields.get("body").ok_or(BAD)?.value.clone())?;
            require(blob.bytes.0 <= 8192, BAD)?;
            verify_object(&s.path, &blob)?;
            let document: Value =
                serde_json::from_reader(open_file(&object(&s.path, &blob.sha256)?)?.take(8193))?;
            require(hash_valid(text(&document, "priorState")), BAD)?;
            Ok(document["value"].clone())
        };
        let mut common: Option<Vec<String>> = None;
        let mut branches = vec![];
        let mut hashes = vec![];
        for head in heads {
            let record = transaction(db, &head)?.ok_or(BAD)?;
            let unit: Unit = serde_json::from_value(record["Unit"].clone())?;
            let Some(change) = unit.changes.iter().find(|c| {
                c.domain == "platform" && c.kind == "managed-file" && c.entity_id == file
            }) else {
                continue;
            };
            let key = change.key();
            let mut parents = Vec::new();
            let mut cursor = unit
                .transaction
                .dependencies
                .iter()
                .find(|d| d.key == key)
                .ok_or(BAD)?
                .head
                .clone();
            while !cursor.is_empty() {
                require(parents.len() < 4096 && !parents.contains(&cursor), BAD)?;
                let record = transaction(db, &cursor)?.ok_or(BAD)?;
                let parent: Unit = serde_json::from_value(record["Unit"].clone())?;
                parents.push(cursor);
                cursor = parent
                    .transaction
                    .dependencies
                    .iter()
                    .find(|d| d.key == key)
                    .ok_or(BAD)?
                    .head
                    .clone();
            }
            if let Some(earlier) = common.as_mut() {
                earlier.retain(|id| parents.contains(id));
            } else {
                common = Some(parents);
            }
            branches.push(json!({"head":head,"writerId":unit.transaction.writer_id,"requestId":unit.transaction.request_id,"value":read_document(change)?}));
            hashes.push(head);
        }
        require(hashes.len() >= 2, BAD)?;
        let fingerprint = digest(format!("mobile-home\0{}", hashes.join("\0")));
        let choice = json!({"fileId":file,"conflictFingerprint":item["fingerprint"],"transactionId":item["versions"][0]["transactionId"]});
        let prior = common.as_ref().and_then(|ids| ids.first()).ok_or(BAD)?;
        let record = transaction(db, prior)?.ok_or(BAD)?;
        let parent: Unit = serde_json::from_value(record["Unit"].clone())?;
        let value = read_document(
            parent
                .changes
                .iter()
                .find(|c| c.domain == "platform" && c.kind == "managed-file" && c.entity_id == file)
                .ok_or(BAD)?,
        )?;
        Ok(Some((
            json!({"value":value,"state":fingerprint,"conflict":{"heads":hashes,"fingerprint":fingerprint,"branches":branches}}),
            choice,
        )))
    }
    pub(crate) fn file_conflicts(&self, target: &Value) -> Result<Value> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        let db = &s.db[1];
        let mut items = vec![];
        let mut stmt = db.prepare("SELECT file_id,logical_path FROM sync_entity_clock JOIN managed_files ON entity_id=file_id WHERE domain='platform' AND type='managed-file' AND json_array_length(CAST(conflicts AS TEXT))>0 ORDER BY file_id")?;
        for pair in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (file, name) = pair?;
            if [("fileId", &file), ("path", &name)]
                .iter()
                .any(|(key, value)| {
                    !text(target, key).is_empty() && text(target, key) != value.as_str()
                })
            {
                continue;
            }
            items.push(versions(db, &s.g.device_id, &file)?.0)
        }
        if text(target, "path").is_empty() {
            let mut rows=db.prepare("SELECT domain,type,entity_id FROM sync_entity_clock WHERE (domain!='platform' OR type IN ('workspace','workspace-panel','user-preferences')) AND json_array_length(CAST(conflicts AS TEXT))>0 ORDER BY domain,type,entity_id")?;
            let mut cursor = rows.query([])?;
            while let Some(row) = cursor.next()? {
                let id: String = row.get(2)?;
                if text(target, "fileId").is_empty() || target["fileId"] == id {
                    items.push(branch_summary(&read_entity(
                        db,
                        &row.get::<_, String>(0)?,
                        &row.get::<_, String>(1)?,
                        &id,
                    )?)?);
                }
            }
        }
        Ok(json!({"unresolved":items.len(),"items":items}))
    }
    pub(crate) fn file_choice(&self, selection: &Value) -> Result<Blob> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        if selection["transactionId"].is_null() {
            let db = &s.db[1];
            let file = text(selection, "fileId");
            let (item, _) = versions(db, "", file)?;
            require(
                item["fingerprint"] == selection["conflictFingerprint"],
                CONFLICT,
            )?;
            let entity = read_entity(db, "platform", "managed-file", file)?;
            let revision = entity["conflicts"][0]["incoming"]["revision"]["value"]
                .as_i64()
                .ok_or(Error("not_found"))?;
            return db.query_row(
                "SELECT o.content_hash,o.size FROM managed_file_versions v JOIN file_objects o USING(object_id) WHERE v.file_id=? AND v.revision=?-1",
                params![file, revision],
                |r| Ok(Blob { sha256: r.get(0)?, bytes: Sequence(r.get(1)?) }),
            ).optional()?.ok_or(Error("not_found"));
        }
        choice_blob(&s.db[1], selection)
    }
    pub(crate) fn queue_choice(
        &self,
        epoch: &str,
        generation: &str,
        request: &str,
        choice: Value,
    ) -> Result<Batch> {
        let target = self.file_conflicts(&json!({"fileId":choice["fileId"]}))?;
        if let Some(item) =
            target["items"].as_array().ok_or(BAD)?.iter().find(|v| {
                v["fingerprint"] == choice["conflictFingerprint"] && v["type"].is_string()
            })
        {
            let entity = self.entity(
                text(item, "moduleKey"),
                text(item, "type"),
                text(item, "fileId"),
            )?;
            let change = branch_choice(
                &entity,
                &choice,
                (Sequence(elapsed().as_millis() as i64), 0),
            )?;
            return self.queue_unit(epoch, generation, request, vec![change], Some(choice));
        }
        let blob = self.file_choice(&choice)?;
        self.sync_object(&blob)?;
        let file = text(&choice, "fileId");
        let s = self.inner.lock().unwrap();
        s.check()?;
        let db = &s.db[1];
        let current = read_entity(db, "platform", "managed-file", file)?;
        let stamp = (Sequence(elapsed().as_millis() as i64), 0);
        let mut change = row_change(
            (db, epoch),
            "managed-file",
            file,
            json!({}),
            stamp,
            vec![blob.clone()],
        )?;
        change.fields.insert(
            "body".into(),
            FieldChange {
                clock: stamp,
                base: serde_json::from_value(current["fields"]["body"]["clock"].clone())?,
                value: json!(blob),
            },
        );
        let mut changes = vec![change];
        if current["fields"]["body"]["value"] != json!(blob) {
            let (owner, name, ext, rev, previous, mime) = db.query_row(
                "SELECT f.module_key,f.logical_path,f.file_extension,f.revision,v.version_id,o.mime FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN file_objects o USING(object_id) WHERE f.file_id=?",
                [file],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, Option<String>>(5)?)),
            )?;
            let object = id()?;
            let version = id()?;
            let time = now();
            let mut control = json!({"contentDeleted":false,"contentHash":blob.sha256,"expectedRevision":rev,"expectedState":null,"fileExtension":ext,"fileId":file,"mime":mime,"moduleKey":owner,"objectId":object,"requestId":request,"size":blob.bytes.0,"versionId":version});
            if !name.is_empty() {
                control["path"] = json!(name)
            }
            let fingerprint = digest(canonical(&control)?);
            let row = json!({"fileId":file,"objectId":object,"versionId":version,"previousVersionId":previous,"requestDigest":fingerprint,"expectedState":null,"contentDeleted":false,"createdAt":time,"updatedAt":time,"deletedAt":null,"revision":rev+1,"requestId":request});
            let reference = json!({"objectId":object,"contentHash":blob.sha256,"relativePath":relative(&owner,&object)?,"size":blob.bytes.0,"mime":mime,"createdAt":time,"updatedAt":time,"deletedAt":null});
            changes[0].fields.extend(
                row_change(
                    (db, epoch),
                    "managed-file",
                    file,
                    json!({"revision":rev+1,"updatedAt":time,"deletedAt":null}),
                    stamp,
                    vec![],
                )?
                .fields,
            );
            changes.push(row_change(
                (db, epoch),
                "file-object",
                &object,
                reference,
                stamp,
                vec![blob],
            )?);
            changes.push(row_change(
                (db, epoch),
                "managed-file-version",
                &version,
                row,
                stamp,
                vec![],
            )?)
        }
        drop(s);
        self.queue_unit(epoch, generation, request, changes, Some(choice))
    }
}

impl Stores {
    fn workbench_changes(
        &self,
        request: &str,
        changed: &[(&str, String)],
        input: Option<&Value>,
        epoch: Option<&str>,
    ) -> Result<Vec<Change>> {
        Self::workbench_changes_from_rows(
            &self.db[1],
            epoch,
            Self::workbench_rows(&self.db[1], request, changed, input)?,
        )
    }
    pub(in crate::workspace) fn workbench_rows(
        db: &Connection,
        request: &str,
        changed: &[(&str, String)],
        input: Option<&Value>,
    ) -> Result<Vec<Value>> {
        let mut rows = Vec::new();
        for (kind, key) in changed {
            if *kind == "panel-clear" {
                rows.push(json!({"kind":kind,"entityId":request,"row":serde_json::from_str::<Value>(key)?}));
                continue;
            }
            let query = match *kind {
                "workspace" => {
                    "SELECT json_object('name',name,'created',created_at,'updated',updated_at,'removed',deleted_at) FROM workspaces WHERE workspace_id=?"
                }
                "workspace-panel" => {
                    "SELECT json_object('workspaceId',workspace_id,'moduleKey',module_key,'viewKey',view_key,'created',created_at,'updated',updated_at,'removed',deleted_at) FROM workspace_panels WHERE panel_id=?"
                }
                "user-preferences" => {
                    "SELECT json_object('revision',revision,'globalThemeKey',global_theme_key,'workspaceSidebarVisible',workspace_sidebar_visible,'panelHeadersVisible',panel_headers_visible,'created',created_at,'updated',updated_at) FROM platform_user_preferences WHERE preference_id=?"
                }
                _ => return Err(INVALID),
            };
            let body: String = db.query_row(query, [key], |r| r.get(0))?;
            let mut row: Value = serde_json::from_str(&body)?;
            if *kind == "workspace" {
                row["placement"] = position::placement(db, key)?;
                if let Some(input) = input
                    && input["action"] == "rename"
                {
                    row["name"] = input["name"].clone();
                }
            }
            let observed = input
                .filter(|v| *kind == "workspace" && v["action"] == "rename")
                .map(|v| v["observedName"].clone())
                .unwrap_or(Value::Null);
            rows.push(json!({"kind":kind,"entityId":key,"row":row,"observedName":observed}));
        }
        Ok(rows)
    }
    pub(super) fn workbench_changes_from_rows(
        db: &Connection,
        epoch: Option<&str>,
        rows: Vec<Value>,
    ) -> Result<Vec<Change>> {
        let mut changes = Vec::new();
        for row in rows {
            let mut change = row_change(
                epoch.map(|epoch| (db, epoch)),
                text(&row, "kind"),
                text(&row, "entityId"),
                row["row"].clone(),
                (Sequence(elapsed().as_millis() as i64), 0),
                vec![],
            )?;
            if row["observedName"].is_string() {
                change.patch = Some(json!({"observedName":row["observedName"]}));
            }
            if change.kind == "panel-clear"
                || change
                    .fields
                    .keys()
                    .any(|name| !derived(&change, name) || name == "placement")
            {
                changes.push(change)
            }
        }
        Ok(changes)
    }
    pub(in crate::workspace) fn migration_batches(
        &self,
        destination: &str,
    ) -> Result<Vec<(String, Vec<Change>)>> {
        self.check()?;
        let db = &self.db[1];
        let mut batches = Vec::new();
        for (kind, sql) in [
            (
                "workspace",
                "SELECT workspace_id FROM workspaces ORDER BY position,workspace_id",
            ),
            (
                "workspace-panel",
                "SELECT panel_id FROM workspace_panels ORDER BY panel_id",
            ),
        ] {
            let mut stmt = db.prepare(sql)?;
            for key in stmt.query_map([], |row| row.get::<_, String>(0))? {
                let request = id()?;
                let mut changes = self.workbench_changes(&request, &[(kind, key?)], None, None)?;
                for change in &mut changes {
                    if let Some(placement) = change.fields.get_mut("placement")
                        && placement.value["logicalSeq"] != 0
                    {
                        require(
                            placement.value["listGeneration"] == self.g.space_id,
                            INVALID,
                        )?;
                        placement.value["listGeneration"] = json!(destination);
                    }
                }
                batches.push((request, changes));
            }
        }
        let mut files=db.prepare("SELECT v.request_id FROM managed_file_versions v JOIN managed_files f USING(file_id) WHERE f.module_key<>'platform' ORDER BY file_id,v.revision")?;
        for request in files.query_map([], |r| r.get::<_, String>(0))? {
            let request = request?;
            let changes = self.version_changes(&request, true, None)?;
            batches.push((request, changes));
        }
        let mut records=db.prepare("SELECT c.plugin_key,c.type_key,r.entity_id FROM sparse_records r JOIN record_collections c ON r.collection=c.collection WHERE r.deleted=0 ORDER BY c.type_key<>'reeflat-attachments',r.created_at,r.entity_id")?;
        let mut rows = records.query([])?;
        while let Some(row) = rows.next()? {
            let owner: String = row.get(0)?;
            let command = json!({"operation":"create","typeKey":row.get::<_,String>(1)?,"entityId":row.get::<_,String>(2)?});
            batches.push((id()?, self.record_snapshot(None, &owner, &command)?));
        }
        require(!batches.is_empty(), CONFLICT)?;
        Ok(batches)
    }
}

fn project_workbench(db: &Connection, kind: &str, key: &str) -> Result<()> {
    let entity = read_entity(db, "platform", kind, key)?;
    if entity["conflicts"] != json!([]) {
        if kind == "workspace" {
            let placement = position::placement(db, key)?;
            db.execute(
                "UPDATE workspaces SET position=?1 WHERE workspace_id=?2 AND position<>?1",
                params![text(&placement, "key"), key],
            )?;
        }
        if kind != "user-preferences" {
            db.execute(
                "UPDATE domain_query_states SET revision=revision+1 WHERE domain_key='platform'",
                [],
            )?;
        }
        return Ok(());
    }
    let row = fields(db, kind, key)?;
    if kind == "panel-clear" {
        preferences::clear_panels(db, &row)?;
        db.execute(
            "UPDATE domain_query_states SET revision=revision+1 WHERE domain_key='platform'",
            [],
        )?;
        return Ok(());
    }
    let created = row["created"].as_i64().ok_or(INVALID)?;
    let updated = row["updated"].as_i64().ok_or(INVALID)?;
    let removed = row["removed"].as_i64();
    require(
        (0..=253402300799).contains(&updated)
            && (0..=updated).contains(&created)
            && (row["removed"].is_null() || removed == Some(updated)),
        INVALID,
    )?;
    let owner=db.query_row("SELECT entity_type_key FROM entity_ownerships WHERE entity_id=? AND owner_domain_key='platform' AND purged_at IS NULL",[key],|r|r.get::<_,String>(0)).optional()?;
    if let Some(old) = owner {
        require(old == kind, CONFLICT)?
    } else {
        database::reserve(db, key, kind)?;
    }
    match kind {
        "user-preferences" => {
            let revision = row["revision"].as_i64().ok_or(INVALID)?;
            let theme = text(&row, "globalThemeKey");
            let sidebar = row["workspaceSidebarVisible"].as_i64().ok_or(INVALID)?;
            let headers = row["panelHeadersVisible"].as_i64().ok_or(INVALID)?;
            require(
                revision > 0
                    && matches!(sidebar, 0 | 1)
                    && matches!(headers, 0 | 1)
                    && service::valid_preferences(
                        &json!({"id":key,"revision":revision,"globalThemeKey":theme,"panelHeadersVisible":headers==1,"workspaceSidebarVisible":sidebar==1}),
                    ),
                INVALID,
            )?;
            db.execute("INSERT INTO platform_user_preferences VALUES(?,?,?,NULL,?,'user',?,?,?) ON CONFLICT(preference_id) DO UPDATE SET revision=excluded.revision,updated_at=excluded.updated_at,global_theme_key=excluded.global_theme_key,workspace_sidebar_visible=excluded.workspace_sidebar_visible,panel_headers_visible=excluded.panel_headers_visible WHERE excluded.revision>=revision",params![revision,created,updated,key,theme,sidebar,headers])?;
            return Ok(());
        }
        "workspace" => {
            let name = text(&row, "name");
            let placement = position::placement(db, key)
                .or_else(|_| Ok::<_, Error>(row["placement"].clone()))?;
            let position = text(&placement, "key");
            require(
                !name.trim().is_empty() && name.len() <= 4096 && !position.is_empty(),
                INVALID,
            )?;
            db.execute("INSERT INTO workspaces VALUES(?,?,NULL,?,?,?,?) ON CONFLICT(workspace_id) DO UPDATE SET name=excluded.name,position=excluded.position,updated_at=excluded.updated_at,deleted_at=excluded.deleted_at",params![key,name,position,created,updated,removed])?;
        }
        "workspace-panel" => {
            let parent = text(&row, "workspaceId");
            let module = text(&row, "moduleKey");
            let view = text(&row, "viewKey");
            require(
                is_id(parent) && plugin_key(module) && plugin_key(view),
                INVALID,
            )?;
            require(db.execute("INSERT INTO workspace_panels VALUES(?,?,?,?,?,?,?) ON CONFLICT(panel_id) DO UPDATE SET workspace_id=excluded.workspace_id,updated_at=excluded.updated_at,deleted_at=excluded.deleted_at WHERE module_key=excluded.module_key AND view_key=excluded.view_key",params![key,parent,module,view,created,updated,removed])?==1,CONFLICT)?;
            db.execute("UPDATE workspace_panels SET updated_at=max(updated_at,removed_at),deleted_at=max(updated_at,removed_at) FROM panel_removals r WHERE workspace_panels.panel_id=? AND r.panel_id=workspace_panels.panel_id AND r.workspace_id=workspace_panels.workspace_id",[key])?;
        }
        _ => return Err(INVALID),
    }
    db.execute(
        "UPDATE domain_query_states SET revision=revision+1 WHERE domain_key='platform'",
        [],
    )?;
    Ok(())
}
