use super::*;
use std::borrow::Cow;
mod baseline;
pub(super) use baseline::check_baseline;
#[cfg(test)]
pub(in crate::workspace::sync) mod documents;
pub(super) mod mobile;
pub(in crate::workspace::sync) mod references;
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
        if prior.is_object()
            && prior["value"] == *value
            && !(domain == "platform" && kind == "managed-file" && field == "assetReferences")
        {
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
            let position=db.query_row("SELECT json_object('key',m.position,'logicalSeq',m.logical_seq,'writerGen',m.writer_gen,'opId',m.op_id,'leftId',m.left_id,'rightId',m.right_id,'listGeneration',m.list_generation) FROM workspace_moves m WHERE m.workspace_id=?1 AND NOT EXISTS(SELECT 1 FROM local_commit_edits e WHERE e.commit_seq>?2 AND e.entity_kind='workspace-move' AND e.entity_id=m.op_id) ORDER BY m.logical_seq DESC,m.writer_gen DESC,m.op_id DESC LIMIT 1",params![id,boundary],|r|r.get::<_,String>(0)).optional()?.map(|raw|serde_json::from_str::<Value>(&raw)).transpose()?.unwrap_or(json!({"key":"8","logicalSeq":0,"opId":id,"writerGen":id}));
            let position = position::attach(db, position)?;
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

#[derive(Default, Serialize, Deserialize, PartialEq)]
struct FilePosition {
    file: String,
    revision: i64,
    #[serde(default)]
    documents: bool,
    #[serde(default)]
    record: i64,
    #[serde(default)]
    phase: u8,
}
impl FilePosition {
    fn load(db: &Connection, epoch: &str) -> Result<Self> {
        let raw:Option<Vec<u8>>=db.query_row("SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type='file-position' AND entity_id='baseline'",[epoch],|r|r.get(0)).optional()?;
        raw.map(|bytes| serde_json::from_slice(&bytes).map_err(Error::from))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    fn page(
        &mut self,
        db: &Connection,
        base: &Path,
        scope: Option<(&str, i64, &str)>,
    ) -> Result<Option<(String, Vec<Change>)>> {
        let mut select=db.prepare_cached("SELECT v.request_id,v.file_id,v.revision,f.logical_path FROM managed_file_versions v JOIN managed_files f USING(file_id) WHERE (v.file_id,v.revision)>(?1,?2) AND (f.module_key='notes' AND f.file_extension='md' AND f.logical_path NOT LIKE 'attachments/%')=?5 AND ((?3 IS NULL AND f.module_key<>'platform') OR (?3 IS NOT NULL AND NOT EXISTS(SELECT 1 FROM sync_entity_clock c WHERE c.domain='platform' AND c.type='managed-file-version' AND c.entity_id=v.version_id) AND CASE WHEN substr(f.logical_path,1,8)='imports/' THEN NOT EXISTS(SELECT 1 FROM local_commits c WHERE c.device_id=?4 AND c.request_id=v.request_id AND c.commit_seq>?3) ELSE NOT EXISTS(SELECT 1 FROM local_commit_edits e WHERE e.commit_seq>?3 AND e.entity_kind='managed-file-version' AND e.entity_id=v.version_id) END)) ORDER BY v.file_id,v.revision LIMIT 32")?;
        let mut rows = select.query(params![
            self.file,
            self.revision,
            scope.map(|p| p.1),
            scope.map(|p| p.2),
            self.documents
        ])?;
        let mut changes = Vec::new();
        let mut length = 0usize;
        let mut request = None;
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            let file: String = row.get(1)?;
            let grouped = row.get::<_, String>(3)?.starts_with("imports/");
            if request.is_some() && (file == self.file || !grouped) {
                break;
            }
            let mut material = VersionMaterial::read(db, &key, true)?;
            material.stage(base)?;
            let next = material.changes(db, scope.map(|p| p.0))?;
            let encoded = encode(&next)?.len();
            if request.is_some() && length + encoded > 128 << 10 {
                break;
            }
            length += encoded;
            request.get_or_insert(key);
            changes.extend(next);
            self.file = file;
            self.revision = row.get(2)?;
            if !grouped {
                break;
            }
        }
        if request.is_none() && !self.documents {
            self.documents = true;
            self.file.clear();
            self.revision = 0;
            return self.page(db, base, scope);
        }
        Ok(request.map(|key| (key, changes)))
    }
}
impl FilePosition {
    fn record_page(
        &mut self,
        db: &Connection,
        base: &Path,
        epoch: &str,
        boundary: i64,
    ) -> Result<Option<(String, Vec<Change>)>> {
        let mut changes = Vec::<Change>::new();
        let mut length = 0;
        let mut select=db.prepare("SELECT c.plugin_key,c.type_key,r.entity_id,r.deleted,r.rowid FROM sparse_records r CROSS JOIN record_collections c ON r.collection=c.collection WHERE r.rowid>?1 AND (c.type_key<>'reeflat-attachments')=?2 AND NOT EXISTS(SELECT 1 FROM sync_entity_clock e WHERE e.domain=c.plugin_key AND e.type=c.type_key AND e.entity_id=r.entity_id) ORDER BY r.rowid")?;
        let mut history=db.prepare("SELECT e.prior_json FROM local_commit_edits e JOIN local_commits c USING(commit_seq) WHERE e.commit_seq>?1 AND e.entity_kind='record-values' AND e.entity_id=?2 AND c.owner_domain_key=?3 ORDER BY e.edit_seq LIMIT 1")?;
        while self.phase < 2 {
            let mut rows = select.query(params![self.record, self.phase])?;
            while let Some(row) = rows.next()? {
                let owner: String = row.get(0)?;
                let kind: String = row.get(1)?;
                let entity: String = row.get(2)?;
                let command = json!({"operation":"create","typeKey":kind,"entityId":entity});
                let prior = history
                    .query_row(params![boundary, entity, owner], |r| {
                        r.get::<_, Option<String>>(0)
                    })
                    .optional()?;
                let image = match prior {
                    None if !row.get::<_, bool>(3)? => {
                        Some(Stores::migration_record(db, &owner, &command)?)
                    }
                    Some(Some(raw)) => {
                        let value: Value = serde_json::from_str(&raw)?;
                        value["deletedAt"].is_null().then_some(value)
                    }
                    _ => None,
                };
                if let Some(image) = image {
                    stage_record_asset(base, &command, &image)?;
                    let next =
                        Stores::record_changes_prepared(db, Some(epoch), &owner, &command, image)?;
                    let bytes = encode(&next)?.len();
                    if !changes.is_empty()
                        && (changes[0].domain != owner
                            || changes.len() + next.len() > 64
                            || length + bytes > 128 << 10)
                    {
                        return Ok(Some((id()?, changes)));
                    }
                    length += bytes;
                    changes.extend(next);
                }
                self.record = row.get(4)?;
            }
            self.phase += 1;
            self.record = 0;
            if !changes.is_empty() {
                return Ok(Some((id()?, changes)));
            }
        }
        Ok(None)
    }
}
impl Root {
    pub(in crate::workspace) fn preflight_workbench_baseline(&self) -> Result<bool> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        let base = s.path.clone();
        let origin = s.g.clone();
        drop(s);
        let reader = database::read_state(&base, &origin)?;
        let snapshot = reader.unchecked_transaction()?;
        let db = &*snapshot;
        database::verify_generation(db, 1, &origin)?;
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
                require(row.get::<_, String>(4)? == path && size >= 0, CONFLICT)?;
                let actual = match database::payload(db, &object)? {
                    Some(bytes) => (bytes.len() as u64, digest(bytes)),
                    None => {
                        recovery::hash_file(&base.join("files").join(path)).map_err(|_| CONFLICT)?
                    }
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
            s.publication_binding()?.as_ref() == Some(binding)
                && matches!(text(binding, "role"), "client" | "hub" | "bucket")
                && binding["paused"] != true
                && (matches!(text(binding, "role"), "hub" | "bucket")
                    || welcome["epoch"] == epoch
                        && welcome["maintenance"]["stage"] == "active"
                        && welcome["maintenance"]["memberGeneration"]
                            == binding["memberGeneration"])
                && s.publication()?.is_some(),
            CONFLICT,
        )?;
        let boundary = s.history_boundary(epoch)?;
        if !s.baseline_active(epoch)? {
            s.set_baseline_active(epoch, true)?;
        }
        let latest = if matches!(text(binding, "role"), "hub" | "bucket") {
            None
        } else {
            Some(serde_json::from_value::<Sequence>(
                welcome["latestSeq"].clone(),
            )?)
        };
        let db = &s.db[1];
        let (_, _, applied) = cursor(db, &s.g.space_id, epoch)?;
        if let Some(latest) = &latest {
            let (confirmed,inflight):(i64,i64)=db.query_row("SELECT count(server_seq),count(*) FILTER(WHERE status='sent') FROM sync_outbox WHERE epoch=?",[epoch],|r|Ok((r.get(0)?,r.get(1)?)))?;
            require(
                applied <= latest.0 && latest.0 >= confirmed && latest.0 <= confirmed + inflight,
                CONFLICT,
            )?;
        }
        if latest.is_some_and(|latest| applied != latest.0)
            || db
                .prepare("SELECT 1 FROM sync_outbox WHERE epoch=? AND status IN ('queued','sent','blocked')")?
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
        tx.commit()?;
        let base = s.path.clone();
        let origin = s.g.clone();
        let secrets = s.secrets.clone();
        let (_, generation) = s.publication()?.ok_or(CONFLICT)?;
        drop(s);
        let reader = database::read_state(&base, &origin)?;
        let snapshot = reader.unchecked_transaction()?;
        database::verify_generation(&snapshot, 1, &origin)?;
        let mut position = FilePosition::load(&snapshot, epoch)?;
        let previous = encode(&position)?;
        let mut page = None;
        if position.phase == 0 && position.record == 0 {
            page = position.page(&snapshot, &base, Some((epoch, boundary, &origin.device_id)))?;
        }
        if page.is_none() {
            page = position.record_page(&snapshot, &base, epoch, boundary)?;
        }
        if let Some((request, changes)) = page {
            let draft = BatchPreparation {
                db: &snapshot,
                g: &origin,
                epoch,
                generation: &generation,
                request: &request,
                captured_references: None,
            }
            .draft(changes, None)?;
            snapshot.commit()?;
            let core = database::read_role(&base, &origin, 0)?;
            database::verify_generation(&core, 0, &origin)?;
            let key = SigningMaterial::read(&core)?.open(&origin, secrets.as_ref())?;
            let batch = draft.sign(&key, &base)?;
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            require(
                stores.g == origin && stores.publication()? == Some((epoch.into(), generation)),
                CONFLICT,
            )?;
            let tx = stores.db[1].unchecked_transaction()?;
            require(
                encode(&FilePosition::load(&tx, epoch)?)? == previous,
                CONFLICT,
            )?;
            batch.enqueue(&tx, true, true)?;
            tx.execute("INSERT OR REPLACE INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(0,?,'file-position','baseline',?)",params![epoch,encode(&position)?])?;
            tx.commit()?;
            return Ok(true);
        }
        snapshot.commit()?;
        let s = self.inner.lock().unwrap();
        s.check()?;
        require(
            s.g == origin && s.publication()? == Some((epoch.into(), generation)),
            CONFLICT,
        )?;
        require(
            encode(&FilePosition::load(&s.db[1], epoch)?)? == previous,
            CONFLICT,
        )?;
        s.set_baseline_active(epoch, false)?;
        Ok(false)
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
        windows::register(
            base,
            &blob,
            &format!(".platform/attachments/{}", blob.sha256),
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
    pub(super) fn imported(&self) -> Option<(&str, usize)> {
        let payload = self.payload.as_ref()?;
        text(&self.file, "path")
            .starts_with("imports/")
            .then(|| (text(&self.file, "fileId"), payload.len()))
    }
    pub(super) fn size(&self) -> i64 {
        self.blob.bytes.0
    }

    pub(super) fn stage(&mut self, base: &Path) -> Result<()> {
        let b = &self.blob;
        let markdown = self.file["moduleKey"] == "notes"
            && self.file["fileExtension"] == "md"
            && !text(&self.file, "path").starts_with("attachments/");
        if text(&self.file, "path").starts_with("imports/")
            && let Some(content) = &self.payload
        {
            require(
                content.len() <= 65536
                    && content.len() as i64 == b.bytes.0
                    && digest(content) == b.sha256,
                INTEGRITY,
            )?;
            if markdown {
                references::scan(&mut self.file, content.as_slice(), b)?;
            }
            self.object["packedContent"] = json!(B64.encode(content));
            return Ok(());
        }
        let relative = text(&self.object, "relativePath");
        if self.payload.is_none() && b.bytes.0 > 65536 {
            if markdown {
                let source = open_file(&base.join("files").join(relative))?;
                references::scan(&mut self.file, source, b)?;
            }
            return windows::register(base, b, relative);
        }
        if let Some(content) = &self.payload {
            require(content.len() as i64 == b.bytes.0, INTEGRITY)?;
            import_object(base, b, content.as_slice())?;
        } else {
            let source = open_file(&base.join("files").join(relative))?;
            require(source.metadata()?.len() == b.bytes.0 as u64, INTEGRITY)?;
            import_object(base, b, source)?;
        }
        if markdown {
            references::scan(&mut self.file, verified_object(base, b)?, b)?;
        }
        Ok(())
    }
    pub(super) fn changes(self, db: &Connection, epoch: Option<&str>) -> Result<Vec<Change>> {
        let file = text(&self.file, "fileId").to_owned();
        let version = text(&self.version, "versionId").to_owned();
        let object_id = text(&self.object, "objectId").to_owned();
        let blobs = if self.object.get("packedContent").is_some() {
            vec![]
        } else {
            vec![self.blob]
        };
        let stamp = (Sequence(elapsed().as_millis() as i64), 0);
        Ok(vec![
            row_change(
                epoch.map(|epoch| (db, epoch)),
                "file-object",
                &object_id,
                self.object,
                stamp,
                blobs,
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
pub(super) fn materialize(
    db: &Connection,
    base: &Path,
    unit: &Unit,
    mobile: bool,
    projections: Option<&[Value]>,
) -> Result<()> {
    for change in unit.changes.iter().filter(|c| {
        c.domain == "platform"
            && matches!(
                c.kind.as_str(),
                "workspace" | "workspace-panel" | "user-preferences" | "panel-clear"
            )
    }) {
        project_workbench(db, &change.kind, &change.entity_id)?;
    }
    if unit
        .changes
        .iter()
        .any(|change| change.domain == "platform" && change.kind == "workspace")
    {
        position::project(db)?;
    }
    let records = unit
        .changes
        .iter()
        .enumerate()
        .filter(|(_, c)| c.domain != "platform")
        .map(|(index, change)| {
            let state = match projections {
                Some(rows) => Cow::Borrowed(rows.get(index).ok_or(BAD)?),
                None => Cow::Owned(read_entity(
                    db,
                    &change.domain,
                    &change.kind,
                    &change.entity_id,
                )?),
            };
            Ok((state, Some(change.blobs.as_slice())))
        });
    project_records(db, base, records)?;
    for c in unit
        .changes
        .iter()
        .filter(|c| c.domain == "platform" && c.kind == "managed-file-version")
    {
        project_version(db, base, &c.entity_id, Some((unit, mobile)), None)?;
    }
    Ok(())
}
fn project_records<'a>(
    db: &Connection,
    base: &Path,
    rows: impl Iterator<Item = Result<(Cow<'a, Value>, Option<&'a [Blob]>)>>,
) -> Result<()> {
    let mut installed = None;
    for row in rows {
        let (state, blobs) = row?;
        if state["fields"].get("reeflatCollectionSchema").is_none()
            || state["conflicts"] != json!([])
        {
            continue;
        }
        let owner = text(&state, "domain");
        let kind = text(&state, "type");
        let id = text(&state, "entityId");
        if kind == "reeflat-attachments" && state["deleted"] != true {
            let manifest: reeflat_contract::foundation::Manifest =
                serde_json::from_value(state["fields"]["manifest"]["value"].clone())?;
            let blob = Blob {
                sha256: manifest.sha256.clone(),
                bytes: Sequence(manifest.bytes),
            };
            require(
                manifest.validate().is_ok()
                    && manifest.attachment_id == id
                    && match blobs {
                        Some(list) => list == std::slice::from_ref(&blob),
                        None => serde_json::from_value::<Vec<Blob>>(state["blobs"].clone())?
                            .contains(&blob),
                    },
                INTEGRITY,
            )?;
            windows::project(
                base,
                &blob,
                &format!(".platform/attachments/{}", manifest.sha256),
            )?;
        }
        records::apply_replica(db, &mut installed, owner, kind, id, &state)?;
    }
    Ok(())
}
fn project_version(
    db: &Connection,
    base: &Path,
    version: &str,
    source: Option<(&Unit, bool)>,
    branch: Option<&str>,
) -> Result<()> {
    let v = fields(db, "managed-file-version", version)?;
    let file = text(&v, "fileId");
    let object_id = text(&v, "objectId");
    require(
        v["versionId"] == version
            && is_id(file)
            && is_id(object_id)
            && is_id(text(&v, "requestId")),
        INVALID,
    )?;
    if read_entity(db, "platform", "managed-file", file)?["conflicts"] != json!([]) {
        return require(source.is_some(), CONFLICT);
    }
    let f = fields(db, "managed-file", file)?;
    let o = fields(db, "file-object", object_id)?;
    let owner = text(&f, "moduleKey");
    let name = text(&f, "path");
    let ext = text(&f, "fileExtension");
    let relative = relative(owner, object_id)?;
    let mobile = owner == "platform" && name == "settings/k-mobile-home.json";
    require(
        source.is_none_or(|(_, expected)| mobile == expected)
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
    let packed = if let Some(content) = o.get("packedContent") {
        require(
            name.starts_with("imports/") && (0..=65536).contains(&size),
            INVALID,
        )?;
        let encoded = content
            .as_str()
            .filter(|s| s.len() <= 87384)
            .ok_or(INVALID)?;
        let bytes = B64.decode(encoded).map_err(|_| INVALID)?;
        require(
            bytes.len() as i64 == size && digest(&bytes) == hash,
            INTEGRITY,
        )?;
        Some(bytes)
    } else {
        None
    };
    let blob = Blob {
        sha256: hash.to_owned(),
        bytes: Sequence(size),
    };
    require(hash_valid(hash) && size >= 0, INTEGRITY)?;
    let declared;
    let objects = if let Some((unit, _)) = source {
        &unit
            .changes
            .iter()
            .find(|h| h.domain == "platform" && h.kind == "file-object" && h.entity_id == object_id)
            .ok_or(INTEGRITY)?
            .blobs
    } else {
        declared = serde_json::from_value::<Vec<Blob>>(
            read_entity(db, "platform", "file-object", object_id)?["blobs"].take(),
        )?;
        &declared
    };
    require(
        if packed.is_some() {
            objects.is_empty()
        } else {
            objects.as_slice() == std::slice::from_ref(&blob)
        },
        INTEGRITY,
    )?;
    let rev = v["revision"].as_i64().ok_or(INVALID)?;
    let current = f["revision"].as_i64().ok_or(INVALID)?;
    require(
        rev >= 1 && (current == rev || source.is_none() && rev < current),
        INVALID,
    )?;
    if source.is_none() {
        references::check_version(
            db,
            base,
            &f,
            &v,
            &blob,
            packed.as_deref(),
            branch.is_none() && current == rev,
        )?;
    }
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
            return Ok(());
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
                && source.is_none_or(|(unit, _)| {
                    unit.changes.iter().any(|c| {
                        c.kind == "managed-file" && c.entity_id == file && c.base_revision.is_none()
                    })
                }),
            CONFLICT,
        )?;
        db.prepare_cached("INSERT INTO entity_ownerships VALUES(?,'platform','platform','managed-file-version',NULL,?)")?.execute(params![previous,now()])?;
        (rev, Some(previous.to_string()), fingerprint)
    } else if let Some(winner) = branch {
        let previous = text(&v, "previousVersionId");
        require(rev>1 && is_id(previous) && db.prepare_cached("SELECT 1 FROM managed_file_versions WHERE version_id=? AND file_id=? AND revision=? AND previous_version_id=?")?.exists(params![winner,file,rev,previous])?,CONFLICT)?;
        (rev, Some(previous.to_owned()), fingerprint)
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
        if rev > 1 && source.is_some() {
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
        (version, "managed-file-version"),
        (object_id, "file-object"),
    ] {
        if id == file && rev > 1 && !starts_history {
            continue;
        }
        db.prepare_cached(
            "INSERT INTO entity_ownerships VALUES(?,'platform','platform',?,NULL,NULL)",
        )?
        .execute(params![id, kind])?;
    }
    db.prepare_cached("INSERT INTO file_objects VALUES(?,?,?,?,?,?,?,NULL)")?
        .execute(params![
            object_id,
            hash,
            relative,
            size,
            o["mime"].as_str(),
            o["createdAt"].as_i64(),
            o["updatedAt"].as_i64()
        ])?;
    let insert = if branch.is_some() {
        "INSERT INTO managed_file_branches VALUES(?,?,?,NULL,?,?,?,?,?,?,?,?,?)"
    } else {
        require(
            db.prepare_cached("INSERT INTO managed_files VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(file_id) DO UPDATE SET revision=excluded.revision,updated_at=excluded.updated_at,deleted_at=excluded.deleted_at,logical_path=excluded.logical_path WHERE module_key=excluded.module_key AND (revision=excluded.revision-1 OR ?9 AND revision=excluded.revision) AND file_extension=excluded.file_extension")?.execute(params![rev, f["createdAt"].as_i64(), f["updatedAt"].as_i64(), f["deletedAt"].as_i64(), file, owner, ext, name,replaced_branch],
            )? == 1,
            CONFLICT,
        )?;
        "INSERT INTO managed_file_versions VALUES(?,?,?,NULL,?,?,?,?,?,?,?,?)"
    };
    let mut statement = db.prepare_cached(insert)?;
    let params = params![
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
        deleted,
        branch
    ];
    let count = statement.parameter_count();
    statement.execute(&params[..count])?;
    if let Some(content) = packed {
        db.prepare_cached("INSERT INTO file_payloads VALUES(?,?)")?
            .execute(params![object_id, content])?;
    } else {
        windows::project(base, &blob, &relative)?;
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
        "SELECT v.version_id,v.object_id,v.previous_version_id,o.content_hash,o.size,q.body FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN file_objects o USING(object_id) JOIN sync_outbox q ON q.request_id=v.request_id JOIN sync_pending p ON p.local_order=q.local_order AND p.epoch=q.epoch WHERE f.file_id=? AND f.revision=? AND p.entity_key='platform:managed-file/'||f.file_id AND ((q.status='terminal' AND q.server_seq IS NOT NULL) OR (q.status IN ('queued','sent') AND EXISTS(SELECT 1 FROM plugin_metadata WHERE plugin_key='platform' AND setting_key='bucket-mark:'||q.epoch)))",
        params![file, revision],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, Blob { sha256: r.get(3)?, bytes: Sequence(r.get(4)?) }, r.get::<_, Vec<u8>>(5)?)),
    ).optional()?;
    let Some((version, object, parent, blob, encoded)) = local else {
        return Ok(false);
    };
    let queued: Batch = serde_json::from_slice(&encoded)?;
    let packed = database::payload(db, &object)?;
    require(
        incoming["previousVersionId"] == parent
            && queued.units.iter().any(|unit| {
                unit.changes
                    .iter()
                    .any(|c| c.entity_id == version && c.kind == "managed-file-version")
                    && unit.changes.iter().any(|c| {
                        c.entity_id == object
                            && match &packed {
                                Some(bytes) if c.fields.contains_key("packedContent") => {
                                    c.blobs.is_empty()
                                        && c.fields["packedContent"].value == B64.encode(bytes)
                                }
                                _ => c.blobs.contains(&blob),
                            }
                    })
            }),
        CONFLICT,
    )?;
    let actual = if let Some(bytes) = packed {
        (bytes.len() as u64, digest(&bytes))
    } else {
        verify_object(base, &blob)?;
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
            selected.bytes.0 >= 0 && hash_valid(&selected.sha256),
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
        let mut parents = BTreeSet::new();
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
            parents.insert(mobile::parent(&unit, &change.key())?);
            branches.push(json!({"head":head,"writerId":unit.transaction.writer_id,"requestId":unit.transaction.request_id,"value":read_document(change)?}));
            hashes.push(head);
        }
        require(hashes.len() >= 2, BAD)?;
        let fingerprint = digest(format!("mobile-home\0{}", hashes.join("\0")));
        let choice = json!({"fileId":file,"conflictFingerprint":item["fingerprint"],"transactionId":item["versions"][0]["transactionId"]});
        let parent = mobile::ancestor(db, &file, parents)?;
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
        let blob = self.selected_blob(selection)?;
        if blob.bytes.0 > 65536
            || selection.get("blob").is_some()
            || self.sync_object(&blob).is_ok()
        {
            return Ok(blob);
        }
        let (base, origin) = {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            (stores.path.clone(), stores.g.clone())
        };
        let db = database::read_state(&base, &origin)?;
        let read = db.unchecked_transaction()?;
        database::verify_generation(&read, 1, &origin)?;
        let file = text(selection, "fileId");
        let (entry, _) = versions(&read, "", file)?;
        require(
            entry["fingerprint"] == selection["conflictFingerprint"],
            CONFLICT,
        )?;
        let mut content:Option<Vec<u8>>=read.query_row("SELECT p.content FROM managed_file_versions v JOIN file_objects o USING(object_id) JOIN file_payloads p USING(object_id) WHERE v.file_id=? AND o.content_hash=? AND o.size=? LIMIT 1",params![file,blob.sha256,blob.bytes.0],|r|r.get(0)).optional()?;
        if content.is_none() {
            let entity = read_entity(&read, "platform", "managed-file", file)?;
            if let Some(branch) = entity["conflicts"]
                .as_array()
                .ok_or(BAD)?
                .iter()
                .find(|b| b["requestId"] == selection["transactionId"])
            {
                let recorded = transaction(&read, text(branch, "id"))?.ok_or(CONFLICT)?;
                let unit: Unit = serde_json::from_value(recorded["Unit"].clone())?;
                for change in unit.changes {
                    if change.kind == "file-object"
                        && change
                            .fields
                            .get("contentHash")
                            .is_some_and(|v| v.value == blob.sha256)
                        && let Some(field) = change.fields.get("packedContent")
                    {
                        content = Some(
                            B64.decode(field.value.as_str().ok_or(INVALID)?)
                                .map_err(|_| INVALID)?,
                        );
                        break;
                    }
                }
            }
        }
        if let Some(bytes) = content {
            require(
                bytes.len() as i64 == blob.bytes.0 && digest(&bytes) == blob.sha256,
                INTEGRITY,
            )?;
            import_object(&base, &blob, bytes.as_slice())?;
        }
        require(self.generation() == origin, CONFLICT)?;
        Ok(blob)
    }
    fn selected_blob(&self, selection: &Value) -> Result<Blob> {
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
        self.queue_choice_checked(epoch, generation, request, choice, None)
    }
    pub(crate) fn queue_choice_checked(
        &self,
        epoch: &str,
        generation: &str,
        request: &str,
        choice: Value,
        expected_base: Option<&str>,
    ) -> Result<Batch> {
        let target = self.file_conflicts(&json!({"fileId":choice["fileId"]}))?;
        if let Some(item) =
            target["items"].as_array().ok_or(BAD)?.iter().find(|v| {
                v["fingerprint"] == choice["conflictFingerprint"] && v["type"].is_string()
            })
        {
            require(expected_base.is_none(), INVALID)?;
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
        let source = self.sync_object(&blob)?;
        let file = text(&choice, "fileId");
        let markdown = {
            let s = self.inner.lock().unwrap();
            s.check()?;
            s.db[1].prepare_cached("SELECT 1 FROM managed_files WHERE file_id=? AND module_key='notes' AND file_extension='md' AND logical_path NOT LIKE 'attachments/%'")?.exists([file])?
        };
        let mut revisions = json!({});
        if markdown {
            references::scan(&mut revisions, source, &blob)?;
        }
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
            revisions["revision"] = json!(rev + 1);
            revisions["updatedAt"] = json!(time);
            revisions["deletedAt"] = Value::Null;
            if markdown {
                for part in ["bodyRevision", "metadataRevision"] {
                    if current["fields"].get(part).is_some() && revisions.get(part).is_none() {
                        revisions[part] = Value::Null;
                    }
                }
            }
            changes[0].fields.extend(
                row_change((db, epoch), "managed-file", file, revisions, stamp, vec![])?.fields,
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
        self.queue_prepared(epoch, generation, request, Some(choice.clone()), |stores| {
            if let Some(expected) = expected_base {
                let (version,local)=stores.db[1].query_row("SELECT v.version_id,v.request_id FROM managed_files f JOIN managed_file_versions v ON f.file_id=v.file_id AND f.revision=v.revision WHERE f.file_id=?",[file],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?)))?;
                require(attachments::merge_base(&version,&local,text(&choice,"conflictFingerprint"))?==expected, CONFLICT)?;
            }
            Ok(changes)
        })
    }
}

impl Stores {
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
    #[cfg(test)]
    pub(in crate::workspace) fn migration_batches(
        &self,
        destination: &str,
    ) -> Result<Vec<(String, Vec<Change>)>> {
        let mut batches = Vec::new();
        self.check()?;
        Self::visit_migration(
            &self.db[1],
            &self.path,
            &self.g,
            destination,
            |request, changes| {
                batches.push((request, changes));
                Ok(())
            },
        )?;
        Ok(batches)
    }
    pub(in crate::workspace) fn visit_migration(
        db: &Connection,
        base: &Path,
        source: &Generation,
        destination: &str,
        mut emit: impl FnMut(String, Vec<Change>) -> Result<()>,
    ) -> Result<()> {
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
                let mut changes = Self::workbench_changes_from_rows(
                    db,
                    None,
                    Self::workbench_rows(db, &request, &[(kind, key?)], None)?,
                )?;
                for change in &mut changes {
                    if let Some(placement) = change.fields.get_mut("placement")
                        && placement.value["logicalSeq"] != 0
                    {
                        if placement.value["listGeneration"] == source.space_id {
                            placement.value["listGeneration"] = json!(destination);
                        } else {
                            require(
                                placement.value["basis"]["generation"]
                                    == placement.value["listGeneration"],
                                INVALID,
                            )?;
                            if placement.value["basis"]["parent"] == source.space_id {
                                placement.value["basis"]["parent"] = json!(destination);
                            }
                        }
                    }
                }
                emit(request, changes)?;
            }
        }
        let mut position = FilePosition::default();
        while let Some((request, changes)) = position.page(db, base, None)? {
            emit(request, changes)?;
        }
        let mut records=db.prepare("SELECT c.plugin_key,c.type_key,r.entity_id FROM sparse_records r JOIN record_collections c ON r.collection=c.collection WHERE r.deleted=0 ORDER BY c.type_key<>'reeflat-attachments',r.created_at,r.entity_id")?;
        let mut rows = records.query([])?;
        let mut group = Vec::<Change>::new();
        let mut bytes = 0;
        while let Some(row) = rows.next()? {
            let owner: String = row.get(0)?;
            let command = json!({"operation":"create","typeKey":row.get::<_,String>(1)?,"entityId":row.get::<_,String>(2)?});
            let row = Self::migration_record(db, &owner, &command)?;
            stage_record_asset(base, &command, &row)?;
            let next = Self::record_changes_prepared(db, None, &owner, &command, row)?;
            let length = encode(&next)?.len();
            if !group.is_empty()
                && (group[0].domain != owner
                    || group.len() + next.len() > 64
                    || bytes + length > 128 << 10)
            {
                emit(id()?, std::mem::take(&mut group))?;
                bytes = 0;
            }
            group.extend(next);
            bytes += length;
        }
        if !group.is_empty() {
            emit(id()?, group)?;
        }
        Ok(())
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
