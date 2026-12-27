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
    pub(super) fn read(
        db: &Connection,
        epoch: &str,
        after: i64,
        through: i64,
    ) -> Result<Vec<Self>> {
        let mut rows=db.prepare("SELECT local_order,request_id,body_sha256,status='sent' FROM sync_outbox WHERE epoch=? AND local_order>? AND local_order<=? AND status IN ('queued','sent') ORDER BY local_order LIMIT 256")?;
        Ok(rows
            .query_map(params![epoch, after, through], Self::from_row)?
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

pub(super) fn read_retained(
    base: &Path,
    g: &Generation,
    secrets: &dyn SecretProtector,
) -> Result<(Connection, PathBuf)> {
    let path = g.directory(base).join("sync.sqlite");
    require(
        !open_file(&path)?.metadata()?.permissions().readonly(),
        INTEGRITY,
    )?;
    let db = Connection::open_with_flags(
        &path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let expected = Connection::open_in_memory()?;
    expected.execute_batch(CURSOR_SCHEMA)?;
    require(
        db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))? == 1
            && database::shape(&db)? == database::shape(&expected)?,
        INTEGRITY,
    )?;
    {
        let mut stmt = db.prepare("SELECT epoch,commit_seq,proof FROM consumers")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let epoch: String = r.get(0)?;
            let scope = format!(
                "local-commit-cursor:1:{}:{}:{}",
                g.state_id, g.generation, epoch
            );
            require(
                secrets.unprotect(&scope, &r.get::<_, Vec<u8>>(2)?)?
                    == r.get::<_, i64>(1)?.to_le_bytes(),
                INTEGRITY,
            )?;
        }
        let mut stmt = db.prepare("SELECT body,body_sha256 FROM held_pages")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            require(
                digest(r.get::<_, Vec<u8>>(0)?) == r.get::<_, String>(1)?,
                INTEGRITY,
            )?;
        }
    }
    Ok((db, path))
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
            let mut rows=self.db.prepare("SELECT local_order,request_id,body_sha256,attempted FROM send_tasks WHERE epoch=? ORDER BY local_order LIMIT 256")?;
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
        let mut rows=self.db.prepare("SELECT local_order,request_id,body_sha256,attempted FROM send_tasks WHERE epoch=? ORDER BY local_order LIMIT 256")?;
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
            "SELECT count(*) FROM local_commits c NOT INDEXED WHERE c.device_id=?1 AND c.finished=1 AND c.commit_seq>?2 AND NOT EXISTS(SELECT 1 FROM hub_sync_checkpoint b WHERE b.checkpoint_seq=0 AND b.domain=?3 AND b.type='prepared-commit' AND b.entity_id=c.request_id) AND EXISTS(SELECT 1 FROM local_commit_edits e WHERE e.commit_seq=c.commit_seq AND ((e.entity_kind IN ('record-values','workbench-values') AND NOT EXISTS(SELECT 1 FROM sync_outbox o WHERE o.epoch=?4 AND o.request_id=c.request_id)) OR (e.entity_kind='managed-file-version' AND NOT EXISTS(SELECT 1 FROM sync_outbox o WHERE o.epoch=?4 AND o.request_id=json_extract(e.result_json,'$.request_id')))))",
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
    members: Vec<(i64, String)>,
    sequence: i64,
    request: String,
    owner: String,
    records: Vec<Value>,
    workbench: Vec<Value>,
    files: Vec<(String, VersionMaterial)>,
}
impl Commit {
    fn imported(&self) -> Option<(&str, usize)> {
        let [(key, file)] = self.files.as_slice() else {
            return None;
        };
        if !self.records.is_empty() || !self.workbench.is_empty() || *key != self.request {
            return None;
        }
        file.imported()
    }

    fn page(
        db: &Connection,
        g: &Generation,
        epoch: &str,
        domain: &str,
        after: i64,
    ) -> Result<Option<Self>> {
        let read = db.unchecked_transaction()?;
        database::verify_generation(&read, 1, g)?;
        let Some(mut group) = Self::read(&read, g, epoch, domain, after)? else {
            return Ok(None);
        };
        if let Some((file, mut bytes)) = group.imported() {
            let mut files = BTreeSet::from([file.to_owned()]);
            while group.members.len() < 32 && bytes < 48 << 10 {
                let Some(next) = Self::read(&read, g, epoch, domain, group.sequence)? else {
                    break;
                };
                let Some((id, length)) = next.imported() else {
                    break;
                };
                if group.owner != next.owner
                    || bytes + length > 48 << 10
                    || !files.insert(id.to_owned())
                {
                    break;
                }
                group.sequence = next.sequence;
                group.members.extend(next.members);
                group.files.extend(next.files);
                bytes += length;
            }
        }
        Ok(Some(group))
    }

    fn read(
        read: &Connection,
        g: &Generation,
        epoch: &str,
        domain: &str,
        after: i64,
    ) -> Result<Option<Self>> {
        let group = read.query_row("SELECT commit_seq,request_id,owner_domain_key FROM local_commits NOT INDEXED WHERE commit_seq>? AND finished=1 AND device_id=? ORDER BY commit_seq LIMIT 1",params![after,g.device_id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional()?;
        let Some((sequence, request, owner)) = group else {
            return Ok(None);
        };
        let members = vec![(sequence, request.clone())];
        let proof:Option<Vec<u8>>=read.query_row("SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type='prepared-commit' AND entity_id=?",params![domain,request],|r|r.get(0)).optional()?;
        if let Some(proof) = proof {
            let expected =
                encode(&json!({"commitSeq":sequence,"requestId":request,"stateId":g.state_id}))?;
            require(proof == expected, INTEGRITY)?;
            return Ok(Some(Self {
                sequence,
                request,
                owner,
                members,
                records: vec![],
                workbench: vec![],
                files: vec![],
            }));
        }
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
                        files.push((id.clone(), VersionMaterial::read(read, &id, true)?));
                    }
                }
                _ => return Err(INTEGRITY),
            }
        }
        Ok(Some(Self {
            members,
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
        require(self.files.iter().all(|(_, file)| file.size() >= 0), LIMIT)?;
        for (_, file) in &mut self.files {
            file.stage(base)?;
        }
        Ok(())
    }

    fn draft(
        self,
        db: &Connection,
        g: &Generation,
        epoch: &str,
        generation: &str,
    ) -> Result<Vec<BatchDraft>> {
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
        if self.members.len() > 1 {
            let mut changes = Vec::new();
            for (_, material) in self.files {
                changes.extend(material.changes(&read, Some(epoch))?);
            }
            drafts.push(
                BatchPreparation {
                    db: &read,
                    g,
                    epoch,
                    generation,
                    request: &self.request,
                    captured_references: None,
                }
                .draft(changes, None)?,
            );
            return Ok(drafts);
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
        let tasks = SendTask::read(&db, epoch, 0, i64::MAX)?;
        let tasks = if active {
            Consumer::open(&base, &g, epoch, secrets)?.refresh_tasks(tasks)?
        } else {
            tasks
        };
        Ok((db, g, tasks))
    }
    pub(super) fn projection_slot(&self) -> std::sync::MutexGuard<'_, Stores> {
        let wait = std::time::Instant::now();
        while wait.elapsed() < std::time::Duration::from_millis(25) {
            if !self.records_waiting()
                && let Ok(stores) = self.inner.try_lock()
            {
                return stores;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        self.inner.lock().unwrap()
    }
    pub(in crate::workspace::sync) fn drain_history(&self, epoch: &str) -> Result<Option<i64>> {
        let _consumer = self.history_consumer.lock().unwrap();
        let (base, g, secrets, boundary, latest, domain, publication) = {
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
                stores.dispatch_domain(epoch),
                stores.publication()?,
            )
        };
        let sidecar = Consumer::open(&base, &g, epoch, secrets.clone())?;
        let mut cursor = sidecar.cursor(boundary, latest)?;
        if cursor == latest && cursor != boundary {
            return Ok(Some(cursor));
        }
        let db = database::read_state(&base, &g)?;
        if cursor == boundary {
            database::verify_generation(&db, 1, &g)?;
            database::verify_merge_projection(&db)?;
        }
        let initial = cursor;
        let writes = || self.writes.next.load(std::sync::atomic::Ordering::Relaxed);
        let mut observed = writes();
        let mut projection_time = std::time::Duration::ZERO;
        let mut signing = None;
        let mut remaining = 32usize;
        while remaining > 0 && cursor < latest {
            let Some(mut commit) = Commit::page(&db, &g, epoch, &domain, cursor)? else {
                break;
            };
            commit.stage(&base)?;
            let (active, generation) = publication.as_ref().ok_or(DENY)?;
            require(active == epoch, CONFLICT)?;
            let mut next = commit.sequence;
            let mut members = commit.members.clone();
            let mut drafts = commit.draft(&db, &g, epoch, generation)?;
            if let [first] = drafts.as_slice()
                && first.unit.changes.len() == 1
                && first.unit.changes[0].domain != "platform"
            {
                let mut barrier = gaps::Barrier::default();
                barrier.defer(&first.unit);
                let mut bytes = encode(&first.unit)?.len();
                while members.len() < remaining.min(4) && next < latest && bytes < 48 << 10 {
                    let Some(candidate) = Commit::page(&db, &g, epoch, &domain, next)? else {
                        break;
                    };
                    if candidate.records.len() != 1
                        || !candidate.workbench.is_empty()
                        || !candidate.files.is_empty()
                    {
                        break;
                    }
                    let sequence = candidate.sequence;
                    let request = candidate.request.clone();
                    let following = candidate.draft(&db, &g, epoch, generation)?;
                    let [draft] = following.as_slice() else {
                        break;
                    };
                    bytes = bytes.saturating_add(encode(&draft.unit)?.len());
                    if bytes > 48 << 10 || barrier.blocked(&draft.unit) {
                        break;
                    }
                    barrier.defer(&draft.unit);
                    drafts.extend(following);
                    members.push((sequence, request));
                    next = sequence;
                }
            }
            remaining = remaining.saturating_sub(members.len());
            let (prepared, public) = if drafts.is_empty() {
                (vec![], None)
            } else {
                if signing.is_none() {
                    let core = database::read_role(&base, &g, 0)?;
                    database::verify_generation(&core, 0, &g)?;
                    signing = Some(SigningMaterial::read(&core)?.open(&g, secrets.as_ref())?);
                }
                let key = signing.as_ref().ok_or(DENY)?;
                let public = key.verifying_key().to_bytes();
                (
                    drafts
                        .into_iter()
                        .map(|draft| draft.sign(key))
                        .collect::<Result<Vec<_>>>()?,
                    Some(public),
                )
            };
            if cursor != initial && writes() != observed {
                let allowance = (projection_time * 32).min(std::time::Duration::from_millis(64));
                let started = std::time::Instant::now();
                while let Some(left) = allowance.checked_sub(started.elapsed()) {
                    let before = writes();
                    std::thread::sleep(left.min(std::time::Duration::from_millis(10)));
                    if writes() == before {
                        break;
                    }
                }
            }
            {
                let mut stores = self.projection_slot();
                let held = std::time::Instant::now();
                observed = writes();
                stores.check()?;
                require(
                    stores.g == g && stores.publication()? == publication,
                    CONFLICT,
                )?;
                if let Some(public) = public {
                    let latest:Vec<u8>=stores.db[0].query_row("SELECT signing_public_key FROM local_device_identity WHERE singleton_key='local'",[],|r|r.get(0))?;
                    require(latest == public, DENY)?;
                }
                let tx = stores.db[1].unchecked_transaction()?;
                for batch in prepared {
                    batch.enqueue(&tx, true, true)?;
                }
                for (sequence, request) in members {
                    let body = encode(
                        &json!({"commitSeq":sequence,"requestId":request,"stateId":g.state_id}),
                    )?;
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
                }
                tx.commit()?;
                if public.is_some() {
                    stores.changed();
                }
                projection_time = held.elapsed();
            }
            cursor = next;
        }
        if cursor > initial {
            sidecar.advance(initial, cursor)?;
        }
        Ok(Some(cursor))
    }

    pub(in crate::workspace::sync) fn history_drained(
        stores: &Stores,
        cursor: Option<i64>,
    ) -> Result<()> {
        if let Some(cursor) = cursor {
            require(local_history::latest(&stores.db[1])? <= cursor, PENDING)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn retention_refuses_incomplete_or_unverified_reader_state() -> Result<()> {
    let (parent, proof, root) = crate::workspace::tests::create()?;
    let base = parent.path().join("active");
    let g = root.generation();
    let sidecar = g.directory(&base).join("sync.sqlite");
    let folder = base.join("files/.platform/attachments");
    fs::create_dir_all(&folder)?;
    let object = folder.join(digest("on hold"));
    write_new(&object, b"on hold")?;
    assert_eq!(root.maintenance(false)["candidates"], 1);
    root.inner.lock().unwrap().retention_reader = Some(read_retained);
    assert_eq!(root.maintenance(true)["complete"], false);
    assert!(!sidecar.exists());
    let epoch = id()?;
    let consumer = Consumer::open(&base, &g, &epoch, proof)?;
    consumer.store_held(0, &[json!({"sha256":digest("on hold")})])?;
    assert_eq!(root.maintenance(false)["candidates"], 0);
    drop(consumer);
    let original = sidecar.metadata()?.permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&sidecar, readonly)?;
    assert_eq!(root.maintenance(true)["complete"], false);
    fs::set_permissions(&sidecar, original)?;
    fs::write(&sidecar, b"torn")?;
    assert_eq!(root.maintenance(true)["complete"], false);
    root.inner.lock().unwrap().retention_reader = None;
    assert_eq!(root.maintenance(false)["complete"], true);
    assert_eq!(fs::read(sidecar)?, b"torn");
    assert!(object.exists());
    Ok(())
}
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
