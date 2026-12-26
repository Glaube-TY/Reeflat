use super::*;
use managed::{VersionMaterial, stage_record_asset};

const CURSOR_SCHEMA: &str = "CREATE TABLE consumers (epoch TEXT PRIMARY KEY, commit_seq INTEGER NOT NULL CHECK(commit_seq>=0), proof BLOB NOT NULL) STRICT;
CREATE TABLE send_tasks (epoch TEXT NOT NULL,local_order INTEGER NOT NULL,request_id TEXT NOT NULL,body_sha256 TEXT NOT NULL,attempted INTEGER NOT NULL CHECK(attempted IN (0,1)),PRIMARY KEY(epoch,local_order),UNIQUE(epoch,request_id)) STRICT;
CREATE TABLE held_pages (epoch TEXT PRIMARY KEY,after_seq INTEGER NOT NULL CHECK(after_seq>=0),body BLOB NOT NULL,body_sha256 TEXT NOT NULL) STRICT;";

#[derive(PartialEq, Eq)]
pub(super) struct SendTask {
    pub(super) order: i64,
    pub(super) request: String,
    pub(super) hash: String,
    attempted: bool,
}
impl SendTask {
    fn read(db: &Connection, epoch: &str) -> Result<Vec<Self>> {
        let mut rows=db.prepare("SELECT local_order,request_id,body_sha256,status='sent' FROM sync_outbox WHERE epoch=? AND status IN ('queued','sent') ORDER BY local_order LIMIT 128")?;
        Ok(rows
            .query_map([epoch], Self::from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    fn from_row(row: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            order: row.get(0)?,
            request: row.get(1)?,
            hash: row.get(2)?,
            attempted: row.get(3)?,
        })
    }
}

struct Consumer {
    db: Connection,
    scope: String,
    epoch: String,
    secrets: Arc<dyn SecretProtector>,
}

impl Consumer {
    fn open(
        base: &Path,
        g: &Generation,
        epoch: &str,
        secrets: Arc<dyn SecretProtector>,
    ) -> Result<Self> {
        let dir = g.directory(base);
        let path = dir.join("sync.sqlite");
        let pin = Pin::new(&dir)?;
        if !present(&path)? {
            File::create_new(&path)?;
            pin.sync()?;
        } else {
            open_file(&path)?;
        }
        let mut db = Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;PRAGMA synchronous=FULL;PRAGMA busy_timeout=250;",
        )?;
        if db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))? == 0 {
            require(
                !db.prepare("SELECT 1 FROM sqlite_master")?.exists([])?,
                INTEGRITY,
            )?;
            let tx = db.transaction()?;
            tx.execute_batch(CURSOR_SCHEMA)?;
            tx.pragma_update(None, "user_version", 1)?;
            tx.commit()?;
        }
        let expected = Connection::open_in_memory()?;
        expected.execute_batch(CURSOR_SCHEMA)?;
        require(
            db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))? == 1
                && database::shape(&db)? == database::shape(&expected)?
                && db.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))? == "ok",
            INTEGRITY,
        )?;
        pin.verify()?;
        Ok(Self {
            db,
            scope: format!(
                "local-commit-cursor:1:{}:{}:{}",
                g.state_id, g.generation, epoch
            ),
            epoch: epoch.into(),
            secrets,
        })
    }
    fn cursor(&self, boundary: i64, latest: i64) -> Result<i64> {
        let row = self
            .db
            .query_row(
                "SELECT commit_seq,proof FROM consumers WHERE epoch=?",
                [&self.epoch],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?;
        let Some((cursor, proof)) = row else {
            return Ok(boundary);
        };
        require(
            (boundary..=latest).contains(&cursor)
                && self.secrets.unprotect(&self.scope, &proof)? == cursor.to_le_bytes(),
            INTEGRITY,
        )?;
        Ok(cursor)
    }
    fn refresh_tasks(&mut self, tasks: Vec<SendTask>) -> Result<Vec<SendTask>> {
        let current = {
            let mut rows=self.db.prepare("SELECT local_order,request_id,body_sha256,attempted FROM send_tasks WHERE epoch=? ORDER BY local_order LIMIT 128")?;
            rows.query_map([&self.epoch], SendTask::from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if current == tasks {
            return Ok(current);
        }
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM send_tasks WHERE epoch=?", [&self.epoch])?;
        for task in tasks {
            tx.execute(
                "INSERT INTO send_tasks VALUES(?,?,?,?,?)",
                params![
                    self.epoch,
                    task.order,
                    task.request,
                    task.hash,
                    task.attempted
                ],
            )?;
        }
        tx.commit()?;
        let mut rows=self.db.prepare("SELECT local_order,request_id,body_sha256,attempted FROM send_tasks WHERE epoch=? ORDER BY local_order LIMIT 128")?;
        Ok(rows
            .query_map([&self.epoch], SendTask::from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    fn held(&self, after: i64) -> Result<Option<Vec<u8>>> {
        let row = self
            .db
            .query_row(
                "SELECT after_seq,body,body_sha256 FROM held_pages WHERE epoch=?",
                [&self.epoch],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((base, body, hash)) = row else {
            return Ok(None);
        };
        require(base <= after && digest(&body) == hash, INTEGRITY)?;
        Ok((base == after).then_some(body))
    }
    fn store_held(&self, after: i64, held: &[Value]) -> Result<()> {
        if let Some(raw) = self.held(after)? {
            let prior: Vec<Value> = serde_json::from_slice(&raw)?;
            require(held.starts_with(&prior), CONFLICT)?;
        }
        let bytes = encode(&held)?;
        require(bytes.len() <= MAX_HELD, LIMIT)?;
        self.db.execute(
            "INSERT OR REPLACE INTO held_pages VALUES(?,?,?,?)",
            params![self.epoch, after, bytes, digest(&bytes)],
        )?;
        Ok(())
    }
    fn advance(&self, previous: i64, next: i64) -> Result<()> {
        require(next > previous, INTEGRITY)?;
        let proof = self.secrets.protect(&self.scope, &next.to_le_bytes())?;
        require(self.db.execute("INSERT INTO consumers VALUES(?,?,?) ON CONFLICT(epoch) DO UPDATE SET commit_seq=excluded.commit_seq,proof=excluded.proof WHERE consumers.commit_seq=?",params![self.epoch,next,proof,previous])?==1,CONFLICT)
    }
}

impl Stores {
    pub(super) fn baseline_active(&self, epoch: &str) -> Result<bool> {
        Ok(self.db[0]
            .prepare(
                "SELECT 1 FROM app_settings WHERE scope=? AND setting_key=? AND value_json='true'",
            )?
            .exists(params![
                format!(
                    "local-commit-baseline:{}:{}:{}",
                    self.g.device_id, self.g.generation, self.g.state_id
                ),
                epoch
            ])?)
    }
    pub(super) fn set_baseline_active(&self, epoch: &str, active: bool) -> Result<()> {
        self.db[0].execute(
            "INSERT OR REPLACE INTO app_settings VALUES(?,?,?,?)",
            params![
                format!(
                    "local-commit-baseline:{}:{}:{}",
                    self.g.device_id, self.g.generation, self.g.state_id
                ),
                epoch,
                active.to_string(),
                now()
            ],
        )?;
        Ok(())
    }
    pub(super) fn baseline_has_local_edits(&self, epoch: &str) -> Result<bool> {
        Ok(self.baseline_active(epoch)?
            && local_history::latest(&self.db[1])? > self.history_boundary(epoch)?)
    }
    pub(in crate::workspace) fn history_scope(&self) -> String {
        format!(
            "local-commit-boundary:{}:{}:{}",
            self.g.device_id, self.g.generation, self.g.state_id
        )
    }
    fn saved_history_boundary(&self, epoch: &str) -> Result<Option<i64>> {
        let raw = self.db[0]
            .query_row(
                "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
                params![self.history_scope(), epoch],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        raw.map(|value| serde_json::from_str(&value).map_err(Error::from))
            .transpose()
    }
    fn dispatch_domain(&self, epoch: &str) -> String {
        format!(
            "local-commit:{}:{}:{}",
            self.g.state_id, self.g.generation, epoch
        )
    }
    pub(super) fn unprepared_history(&self, epoch: &str) -> Result<i64> {
        if !is_id(epoch)
            || self
                .publication_binding()?
                .is_none_or(|binding| binding["epoch"] != epoch)
        {
            return Ok(0);
        }
        let boundary = self.saved_history_boundary(epoch)?.unwrap_or(0);
        Ok(self.db[1].query_row(
            "SELECT count(*) FROM local_commits c WHERE c.device_id=?1 AND c.finished=1 AND c.commit_seq>?2 AND NOT EXISTS(SELECT 1 FROM hub_sync_checkpoint b WHERE b.checkpoint_seq=0 AND b.domain=?3 AND b.type='prepared-commit' AND b.entity_id=c.request_id) AND EXISTS(SELECT 1 FROM local_commit_edits e WHERE e.commit_seq=c.commit_seq AND ((e.entity_kind IN ('record-values','workbench-values') AND NOT EXISTS(SELECT 1 FROM sync_outbox o WHERE o.epoch=?4 AND o.request_id=c.request_id)) OR (e.entity_kind='managed-file-version' AND NOT EXISTS(SELECT 1 FROM sync_outbox o WHERE o.epoch=?4 AND o.request_id=json_extract(e.result_json,'$.request_id')))))",
            params![self.g.device_id, boundary, self.dispatch_domain(epoch), epoch],
            |row| row.get(0),
        )?)
    }
    pub(super) fn history_boundary(&self, epoch: &str) -> Result<i64> {
        if let Some(boundary) = self.saved_history_boundary(epoch)? {
            return Ok(boundary);
        }
        require(local_history::latest(&self.db[1])? == 0, PENDING)?;
        self.ensure_history_boundary(epoch)
    }
    pub(super) fn ensure_history_boundary(&self, epoch: &str) -> Result<i64> {
        let scope = self.history_scope();
        if let Some(boundary) = self.saved_history_boundary(epoch)? {
            return Ok(boundary);
        }
        let boundary = local_history::latest(&self.db[1])?;
        self.db[0].execute(
            "INSERT INTO app_settings VALUES(?,?,?,?)",
            params![scope, epoch, boundary.to_string(), now()],
        )?;
        Ok(boundary)
    }
}

struct Commit {
    sequence: i64,
    request: String,
    owner: String,
    records: Vec<Value>,
    workbench: Vec<Value>,
    files: Vec<(String, VersionMaterial)>,
}
impl Commit {
    fn read(base: &Path, g: &Generation, epoch: &str, after: i64) -> Result<Option<Self>> {
        let db = database::read_state(base, g)?;
        let read = db.unchecked_transaction()?;
        database::verify_generation(&read, 1, g)?;
        let group = read.query_row("SELECT commit_seq,request_id,owner_domain_key FROM local_commits WHERE commit_seq>? AND finished=1 AND device_id=? ORDER BY commit_seq LIMIT 1",params![after,g.device_id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional()?;
        let Some((sequence, request, owner)) = group else {
            return Ok(None);
        };
        let mut rows = read.prepare("SELECT entity_kind,result_json FROM local_commit_edits WHERE commit_seq=? AND entity_kind IN ('record-values','workbench-values','managed-file-version') ORDER BY edit_seq")?;
        let known = |id: &str| -> Result<bool> {
            let old = read
                .query_row(
                    "SELECT epoch FROM sync_outbox WHERE request_id=?",
                    [id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            require(old.as_ref().is_none_or(|value| value == epoch), CONFLICT)?;
            Ok(old.is_some())
        };
        let prior_group = known(&request)?;
        let mut records = vec![];
        let mut workbench = vec![];
        let mut files = vec![];
        for row in rows.query_map([sequence], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })? {
            let (kind, raw) = row?;
            let value: Value = serde_json::from_str(&raw)?;
            match kind.as_str() {
                "record-values" => {
                    if !prior_group {
                        records.push(value)
                    }
                }
                "workbench-values" => {
                    if !prior_group {
                        workbench.push(value)
                    }
                }
                "managed-file-version" => {
                    let id = text(&value, "request_id").to_owned();
                    if !known(&id)? {
                        files.push((id.clone(), VersionMaterial::read(&read, &id, true)?));
                    }
                }
                _ => return Err(INTEGRITY),
            }
        }
        Ok(Some(Self {
            sequence,
            request,
            owner,
            records,
            workbench,
            files,
        }))
    }

    fn stage(&mut self, base: &Path) -> Result<()> {
        for value in &self.records {
            stage_record_asset(base, &value["command"], &value["value"])?;
        }
        require(
            self.files
                .iter()
                .all(|(_, file)| file.size() <= MAX_OBJECT as i64),
            LIMIT,
        )?;
        for (_, file) in &mut self.files {
            file.stage(base)?;
        }
        Ok(())
    }

    fn draft(
        self,
        base: &Path,
        g: &Generation,
        epoch: &str,
        generation: &str,
    ) -> Result<Vec<BatchDraft>> {
        let db = database::read_state(base, g)?;
        let read = db.unchecked_transaction()?;
        database::verify_generation(&read, 1, g)?;
        let mut drafts = Vec::new();
        if !self.records.is_empty() || !self.workbench.is_empty() {
            let mut changes = Vec::new();
            let mut references = RecordReferences::new();
            for value in self.records {
                let command = &value["command"];
                let key = format!(
                    "{}:{}/{}",
                    self.owner,
                    text(command, "typeKey"),
                    text(command, "entityId")
                );
                references.insert(key, serde_json::from_value(value["references"].clone())?);
                changes.extend(Stores::record_changes_prepared(
                    &read,
                    Some(epoch),
                    &self.owner,
                    command,
                    value["value"].clone(),
                )?);
            }
            changes.extend(Stores::workbench_changes_from_rows(
                &read,
                Some(epoch),
                self.workbench,
            )?);
            if !changes.is_empty() {
                drafts.push(
                    BatchPreparation {
                        db: &read,
                        g,
                        epoch,
                        generation,
                        request: &self.request,
                        captured_references: Some(&references),
                    }
                    .draft(changes, None)?,
                );
            }
        }
        for (request, material) in self.files {
            let changes = material.changes(&read, Some(epoch))?;
            drafts.push(
                BatchPreparation {
                    db: &read,
                    g,
                    epoch,
                    generation,
                    request: &request,
                    captured_references: None,
                }
                .draft(changes, None)?,
            );
        }
        Ok(drafts)
    }
}

impl Root {
    pub(super) fn cache_held(
        &self,
        origin: &Generation,
        epoch: &str,
        after: i64,
        held: &[Value],
    ) -> Result<()> {
        let _consumer = self.history_consumer.lock().unwrap();
        let (base, g, secrets) = {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            require(
                stores.g == *origin
                    && !stores.offline
                    && cursor(&stores.db[1], &stores.g.space_id, epoch)?.2 == after,
                CONFLICT,
            )?;
            (
                stores.path.clone(),
                stores.g.clone(),
                stores.secrets.clone(),
            )
        };
        Consumer::open(&base, &g, epoch, secrets)?.store_held(after, held)
    }
    pub(super) fn read_held_cache(
        &self,
        origin: &Generation,
        epoch: &str,
        after: i64,
    ) -> Result<Option<Vec<u8>>> {
        let _consumer = self.history_consumer.lock().unwrap();
        let (base, g, secrets) = {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            require(
                stores.g == *origin && cursor(&stores.db[1], &stores.g.space_id, epoch)?.2 == after,
                CONFLICT,
            )?;
            (
                stores.path.clone(),
                stores.g.clone(),
                stores.secrets.clone(),
            )
        };
        if !present(&g.directory(&base).join("sync.sqlite"))? {
            return Ok(None);
        }
        Consumer::open(&base, &g, epoch, secrets)?.held(after)
    }
    pub(super) fn outgoing_page(
        &self,
        epoch: &str,
    ) -> Result<(Connection, Generation, Vec<SendTask>)> {
        let _consumer = self.history_consumer.lock().unwrap();
        let (base, g, secrets, active) = {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            let active = stores.publication_binding()?.is_some_and(|binding| {
                binding["epoch"] == epoch && binding["paused"] != true && binding["revoked"] != true
            });
            (
                stores.path.clone(),
                stores.g.clone(),
                stores.secrets.clone(),
                active,
            )
        };
        let db = database::read_state(&base, &g)?;
        database::verify_generation(&db, 1, &g)?;
        let tasks = SendTask::read(&db, epoch)?;
        let tasks = if active {
            Consumer::open(&base, &g, epoch, secrets)?.refresh_tasks(tasks)?
        } else {
            tasks
        };
        Ok((db, g, tasks))
    }
    pub(super) fn drain_history(&self, epoch: &str) -> Result<Option<i64>> {
        let _consumer = self.history_consumer.lock().unwrap();
        let (base, g, secrets, boundary, latest) = {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            let Some(binding) = stores.publication_binding()? else {
                return Ok(None);
            };
            if binding["epoch"] != epoch || binding["paused"] == true || binding["revoked"] == true
            {
                return Ok(None);
            }
            if stores.baseline_active(epoch)? || binding["publishBaseline"] == true {
                return Ok(None);
            }
            let boundary = stores.history_boundary(epoch)?;
            let latest = local_history::latest(&stores.db[1])?;
            (
                stores.path.clone(),
                stores.g.clone(),
                stores.secrets.clone(),
                boundary,
                latest,
            )
        };
        let sidecar = Consumer::open(&base, &g, epoch, secrets.clone())?;
        let mut cursor = sidecar.cursor(boundary, latest)?;
        if cursor == boundary {
            let db = database::read_state(&base, &g)?;
            database::verify_generation(&db, 1, &g)?;
            database::verify_merge_projection(&db)?;
        }
        for _ in 0..32 {
            let Some(mut commit) = Commit::read(&base, &g, epoch, cursor)? else {
                break;
            };
            commit.stage(&base)?;
            let generation = {
                let stores = self.inner.lock().unwrap();
                stores.check()?;
                require(stores.g == g, CONFLICT)?;
                let Some((active, generation)) = stores.publication()? else {
                    return Err(DENY);
                };
                require(active == epoch, CONFLICT)?;
                generation
            };
            let next = commit.sequence;
            let request = commit.request.clone();
            let drafts = commit.draft(&base, &g, epoch, &generation)?;
            let (prepared, public) = if drafts.is_empty() {
                (vec![], None)
            } else {
                let material = {
                    let core = database::read_role(&base, &g, 0)?;
                    database::verify_generation(&core, 0, &g)?;
                    SigningMaterial::read(&core)?
                };
                let key = material.open(&g, secrets.as_ref())?;
                let public = key.verifying_key().to_bytes();
                (
                    drafts
                        .into_iter()
                        .map(|draft| draft.sign(&key))
                        .collect::<Result<Vec<_>>>()?,
                    Some(public),
                )
            };
            {
                let mut stores = self.inner.lock().unwrap();
                stores.check()?;
                require(
                    stores.g == g && stores.publication()? == Some((epoch.into(), generation)),
                    CONFLICT,
                )?;
                if let Some(public) = public {
                    let latest:Vec<u8>=stores.db[0].query_row("SELECT signing_public_key FROM local_device_identity WHERE singleton_key='local'",[],|r|r.get(0))?;
                    require(latest == public, DENY)?;
                }
                let domain = stores.dispatch_domain(epoch);
                let body =
                    encode(&json!({"commitSeq":next,"requestId":request,"stateId":g.state_id}))?;
                let tx = stores.db[1].unchecked_transaction()?;
                for batch in prepared {
                    batch.enqueue(&tx, true, true)?;
                }
                tx.execute(
                    "INSERT OR IGNORE INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(0,?,'prepared-commit',?,?)",
                    params![domain, request, body],
                )?;
                let recorded: Vec<u8> = tx.query_row(
                    "SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type='prepared-commit' AND entity_id=?",
                    params![domain, request],
                    |row| row.get(0),
                )?;
                require(recorded == body, INTEGRITY)?;
                tx.commit()?;
                if public.is_some() {
                    stores.changed();
                }
            }
            sidecar.advance(cursor, next)?;
            cursor = next;
        }
        Ok(Some(cursor))
    }

    pub(super) fn history_drained(stores: &Stores, cursor: Option<i64>) -> Result<()> {
        if let Some(cursor) = cursor {
            require(local_history::latest(&stores.db[1])? <= cursor, PENDING)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn history_survives_derived_full_readonly_and_reopen() -> Result<()> {
    struct LargeProof;
    impl SecretProtector for LargeProof {
        fn kind(&self) -> &str {
            "fixture"
        }
        fn protect(&self, _scope: &str, _plain: &[u8]) -> Result<Vec<u8>> {
            Ok(vec![1; 32768])
        }
        fn unprotect(&self, _scope: &str, _sealed: &[u8]) -> Result<Vec<u8>> {
            Err(GROUP)
        }
    }
    struct Writer;
    impl records::Authority for Writer {
        fn current(&self) -> bool {
            true
        }
    }
    let (parent, proof, root) = crate::workspace::tests::create()?;
    let g = root.generation();
    let path = parent.path().join("active");
    let sidecar_path = g.directory(&path).join("sync.sqlite");
    let consumer = Consumer::open(&path, &g, &id()?, Arc::new(LargeProof))?;
    let pages = consumer
        .db
        .query_row("PRAGMA page_count", [], |row| row.get::<_, i64>(0))?;
    consumer.db.pragma_update(None, "max_page_count", pages)?;
    assert_eq!(consumer.advance(0, 1), Err(Error("insufficient_storage")));
    let file = id()?;
    {
        let session = root.record_session("notes", &id()?, true, true, &Writer)?;
        for (index, value) in ["A", "B", "A"].into_iter().enumerate() {
            session.execute(
                "files.write",
                &encode(
                    &json!({"fileId":file,"requestId":id()?,"expectedRevision":index,"text":value}),
                )?,
            )?;
        }
        assert_eq!(
            session.execute("files.read", &encode(&json!({"fileId":file,"revision":2}))?)?["contentBase64"],
            STANDARD.encode("B")
        );
    }
    struct DiskFull;
    impl Read for DiskFull {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::StorageFull.into())
        }
    }
    let blob = Blob {
        sha256: digest(b"AB"),
        bytes: Sequence(2),
    };
    assert_eq!(
        root.store_sync_object(&blob, b"A".as_slice().chain(DiskFull)),
        Err(Error("insufficient_storage"))
    );
    assert!(!present(&object(&path, &blob.sha256)?)?);
    println!("SQLITE_FULL and mid-transfer StorageFull: no partial object published");
    drop(consumer);
    let original = sidecar_path.metadata()?.permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&sidecar_path, readonly)?;
    let before = recovery::hash_file(&sidecar_path)?;
    drop(root);
    let reopened = Root::open(
        &path,
        Intent::Resume {
            expected: &g.space_id,
        },
        proof.clone(),
    )?;
    {
        let session = reopened.record_session("notes", &id()?, true, true, &Writer)?;
        for (index, value) in ["A", "B", "A"].into_iter().enumerate() {
            assert_eq!(
                session.execute(
                    "files.read",
                    &encode(&json!({"fileId":file,"revision":index+1}))?
                )?["contentBase64"],
                STANDARD.encode(value)
            );
        }
        session.execute(
            "files.write",
            &encode(&json!({"fileId":file,"requestId":id()?,"expectedRevision":3,"text":"D"}))?,
        )?;
    }
    drop(reopened);
    assert_eq!(recovery::hash_file(&sidecar_path)?, before);
    fs::set_permissions(&sidecar_path, original)?;
    fs::write(&sidecar_path, b"corrupt derived state")?;
    let reopened = Root::open(
        &path,
        Intent::Resume {
            expected: &g.space_id,
        },
        proof,
    )?;
    let session = reopened.record_session("notes", &id()?, true, true, &Writer)?;
    assert_eq!(
        session.execute("files.read", &encode(&json!({"fileId":file,"revision":4}))?)?["contentBase64"],
        STANDARD.encode("D")
    );
    assert_eq!(fs::read(&sidecar_path)?, b"corrupt derived state");
    println!(
        "derived SQLite full; four local file revisions verified; readonly and corrupt cache did not block original space reopen"
    );
    Ok(())
}
