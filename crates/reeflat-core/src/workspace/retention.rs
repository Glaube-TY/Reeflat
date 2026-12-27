use super::*;

const DAY: i64 = 86_400;
const LEDGER: &str = "maintenance-age";
const INTENT: &str = "maintenance-intent";
const QUARANTINE: &str = "maintenance-quarantine";

pub(super) type Reader =
    fn(&Path, &Generation, &dyn SecretProtector) -> Result<(Connection, PathBuf)>;

#[derive(Default, Serialize, Deserialize)]
struct Ledger {
    wall: i64,
    candidates: BTreeMap<String, (String, i64)>,
}
#[derive(Serialize, Deserialize)]
struct Removal {
    relative: String,
    stamp: String,
    hash: String,
    bytes: u64,
}
struct Cut {
    base: PathBuf,
    generation: Generation,
    protection: Arc<dyn SecretProtector>,
    revisions: [u64; 4],
    readers: Vec<(Connection, PathBuf, Identity, i64)>,
    roots: BTreeSet<Vec<u8>>,
}
fn scope(g: &Generation, kind: &str) -> String {
    format!("retention:1:{}:{}:{kind}", g.state_id, g.generation)
}
fn revision(db: &Connection) -> Result<i64> {
    Ok(db.query_row("PRAGMA data_version", [], |r| r.get(0))?)
}
fn valid_name(relative: &str) -> bool {
    match relative.split('/').collect::<Vec<_>>().as_slice() {
        [
            ".platform",
            "attachments" | "transfers" | "attachment-staging",
            key,
        ] => valid_digest(key),
        [owner, ".reeflat", "versions", key] => {
            leaf(owner) && reeflat_contract::schema::plugin_key(owner) && is_id(key)
        }
        _ => false,
    }
}
pub(super) fn recover(base: &Path, g: &Generation, secrets: &dyn SecretProtector) -> Result<()> {
    let parent = g.directory(base);
    let journal = parent.join(INTENT);
    let held = parent.join(QUARANTINE);
    if !present(&journal)? {
        return require(!present(&held)?, BAD);
    }
    let pin = Pin::new(&parent)?;
    let removal: Removal =
        serde_json::from_slice(&secrets.unprotect(&scope(g, INTENT), &read(&journal, 16384)?)?)?;
    require(
        valid_name(&removal.relative) && valid_digest(&removal.hash),
        BAD,
    )?;
    let original = base.join("files").join(&removal.relative);
    if present(&held)? {
        let destination = Pin::new(original.parent().ok_or(UNSAFE)?)?;
        require(
            recovery::hash_file(&held)? == (removal.bytes, removal.hash),
            BAD,
        )?;
        require(!present(&original)?, CHANGED)?;
        move_private(&held, &original)?;
        destination.sync()?;
        pin.sync()?;
    }
    fs::remove_file(journal)?;
    pin.sync()
}
impl Cut {
    fn begin(root: &Root) -> Result<Self> {
        let stores = root.inner.lock().unwrap();
        stores.check()?;
        require(!stores.offline, DENIED)?;
        let mut cut = Self {
            base: stores.path.clone(),
            generation: stores.g.clone(),
            protection: stores.secrets.clone(),
            revisions: std::array::from_fn(|i| stores.db[i].total_changes()),
            readers: vec![],
            roots: BTreeSet::new(),
        };
        let extra = stores.retention_reader;
        drop(stores);
        let dir = cut.generation.directory(&cut.base);
        for (i, role) in ROLES.iter().enumerate() {
            let db = database::read_role(&cut.base, &cut.generation, i)?;
            database::verify_generation(&db, i, &cut.generation)?;
            cut.watch(db, dir.join(format!("{role}.sqlite")))?;
        }
        if let Some(reader) = extra {
            let (db, path) = reader(&cut.base, &cut.generation, cut.protection.as_ref())?;
            cut.watch(db, path)?;
        }
        for (db, _, _, _) in &cut.readers {
            require(
                db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? == "ok",
                BAD,
            )?;
            let mut tables = db.prepare(
                "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            )?;
            for table in tables.query_map([], |r| r.get::<_, String>(0))? {
                let name = table?;
                let name = name.replace('"', "\"\"");
                let selection = if name == "file_payloads" {
                    "object_id"
                } else {
                    "*"
                };
                let mut stmt = db.prepare(&format!("SELECT {selection} FROM \"{name}\""))?;
                let columns = stmt.column_count();
                let mut rows = stmt.query([])?;
                let mut count = 0;
                while let Some(row) = rows.next()? {
                    count += 1;
                    if count % 128 == 0 {
                        std::thread::yield_now()
                    }
                    for i in 0..columns {
                        use rusqlite::types::ValueRef;
                        if let ValueRef::Text(bytes) | ValueRef::Blob(bytes) = row.get_ref(i)? {
                            for key in bytes.split(|b| !b.is_ascii_hexdigit() && *b != b'-') {
                                if matches!(key.len(), 36 | 64) && !cut.roots.contains(key) {
                                    cut.roots.insert(key.to_vec());
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(cut)
    }
    fn watch(&mut self, db: Connection, path: PathBuf) -> Result<()> {
        let identity = file_id(&path)?;
        let before = revision(&db)?;
        self.readers.push((db, path, identity, before));
        Ok(())
    }
    fn validate(&self, stores: &Stores) -> Result<()> {
        stores.check()?;
        require(
            stores.g == self.generation
                && stores.retention_reader.is_some() == (self.readers.len() > 4)
                && self
                    .revisions
                    .iter()
                    .zip(&stores.db)
                    .all(|(&c, d)| d.total_changes() == c),
            CHANGED,
        )?;
        for (db, path, identity, before) in &self.readers {
            require(
                *identity == file_id(path)? && *before == revision(db)?,
                CHANGED,
            )?;
        }
        Ok(())
    }
    fn save(&self, key: &str, record: &impl Serialize) -> Result<()> {
        let path = self.generation.directory(&self.base).join(key);
        let bytes = self
            .protection
            .protect(&scope(&self.generation, key), &serde_json::to_vec(record)?)?;
        replace(&path, &bytes)
    }
    fn ledger(&self) -> Result<Ledger> {
        let path = self.generation.directory(&self.base).join(LEDGER);
        if !present(&path)? {
            return Ok(Ledger::default());
        }
        let sealed = read(&path, 128 << 20)?;
        Ok(serde_json::from_slice(
            &self
                .protection
                .unprotect(&scope(&self.generation, LEDGER), &sealed)?,
        )?)
    }
    fn locations(&mut self) -> Result<Vec<String>> {
        let files = self.base.join("files");
        let mut locations = vec![
            ".platform/attachments".into(),
            ".platform/attachment-staging".into(),
            ".platform/transfers".into(),
        ];
        let transfers = files.join(".platform/transfers");
        if present(&transfers)? {
            let parent = Pin::new(&transfers)?;
            for entry in fs::read_dir(&transfers)? {
                let entry = entry?;
                let name = entry.file_name();
                let key = name.to_str().ok_or(UNSAFE)?;
                require(
                    !key.starts_with("space-join") && !entry.file_type()?.is_dir(),
                    IN_USE,
                )?;
                if let Some(hash) = key.strip_suffix(".ref") {
                    let relative =
                        String::from_utf8(read(&entry.path(), 512)?).map_err(|_| UNSAFE)?;
                    let target = referenced(&self.base, hash, &relative)?;
                    require(present(&target)? || present(&transfers.join(hash))?, BAD)?;
                    self.roots.insert(hash.as_bytes().to_vec());
                    self.roots.insert(
                        relative
                            .rsplit('/')
                            .next()
                            .ok_or(UNSAFE)?
                            .as_bytes()
                            .to_vec(),
                    );
                } else if let Some((digest, _)) = key.split_once('.') {
                    self.roots.insert(digest.as_bytes().to_vec());
                }
            }
            parent.verify()?;
        }
        for entry in fs::read_dir(&files)? {
            let owner = entry?.file_name();
            let name = owner.to_str().ok_or(UNSAFE)?;
            if leaf(name) && reeflat_contract::schema::plugin_key(name) {
                locations.push(format!("{name}/.reeflat/versions"));
            }
        }
        Ok(locations)
    }

    fn isolate(&self, root: &Root, record: &Removal, pin: &Pin) -> Result<bool> {
        let source = self.base.join("files").join(&record.relative);
        let parent = self.generation.directory(&self.base);
        let journal = parent.join(INTENT);
        let quarantine = parent.join(QUARANTINE);
        let folder = Pin::new(&parent)?;
        require(!present(&journal)? && !present(&quarantine)?, IN_USE)?;
        let file = open_file(&source)?;
        let identity = identity(&file)?;
        if file.try_lock().is_err() {
            return Ok(false);
        }
        self.save(INTENT, record)?;
        {
            let _uploads = root.sparse_writer.try_lock().map_err(|_| IN_USE)?;
            let stores = root.inner.lock().unwrap();
            self.validate(&stores)?;
            folder.verify()?;
            require(
                pin.placement_key(&source)? == record.stamp && file_id(&source)? == identity,
                CHANGED,
            )?;
            let transfer = self
                .base
                .join("files/.platform/transfers")
                .join(&record.hash);
            require(
                !present(&transfer.with_extension("ref"))?
                    && !present(&transfer.with_extension("incoming"))?
                    && !present(&transfer.with_extension("verified"))?,
                CHANGED,
            )?;
            move_private(&source, &quarantine)?;
            pin.sync()?;
            folder.sync()?;
        }
        require(file_id(&quarantine)? == identity, CHANGED)?;
        fs::remove_file(quarantine)?;
        drop(file);
        folder.sync()?;
        fs::remove_file(journal)?;
        folder.sync()?;
        Ok(true)
    }
}
impl Root {
    pub(super) fn maintenance(&self, reclaim: bool) -> Value {
        self.maintain(reclaim,now(),std::time::Instant::now(),|_|Ok(false)).unwrap_or_else(|error|json!({"complete":false,"reason":if matches!(error,IN_USE|CHANGED){"busy"}else{"unverified"},"candidates":0,"reclaimableBytes":"0","removed":0,"removedBytes":"0","skipped":0,"oldestSeconds":0,"finishedAt":0}))
    }
    pub(super) fn maintain(
        &self,
        reclaim: bool,
        clock: i64,
        monotonic: std::time::Instant,
        protect: impl Fn(&str) -> Result<bool>,
    ) -> Result<Value> {
        let _lease = self.snapshot_writer.try_lock().map_err(|_| IN_USE)?;
        let mut cut = Cut::begin(self)?;
        {
            let _uploads = self.sparse_writer.try_lock().map_err(|_| IN_USE)?;
            let stores = self.inner.lock().unwrap();
            cut.validate(&stores)?;
            recover(&cut.base, &cut.generation, cut.protection.as_ref())?;
        }
        let mut ledger = cut.ledger()?;
        let wall = clock.saturating_sub(ledger.wall).max(0);
        let mut previous = self.retention_start.lock().unwrap();
        let elapsed = wall.min(monotonic.saturating_duration_since(*previous).as_secs() as i64);
        let mut next = Ledger {
            wall: clock.max(ledger.wall),
            ..Default::default()
        };
        let mut removed = 0;
        let mut skipped = 0;
        let mut removed_bytes = 0_u64;
        let mut eligible = 0_u64;
        let mut oldest = 0;
        let mut inspected = 0;
        let mut due = vec![];
        for location in cut.locations()? {
            let folder = cut.base.join("files").join(&location);
            if !present(&folder)? {
                continue;
            }
            let pin = Pin::new(&folder)?;
            for entry in fs::read_dir(&folder)? {
                inspected += 1;
                if inspected % 128 == 0 {
                    std::thread::yield_now()
                }
                let entry = entry?;
                let name = entry.file_name();
                let key = name.to_str().ok_or(UNSAFE)?;
                let relative = format!("{location}/{key}");
                if !valid_name(&relative) || cut.roots.contains(key.as_bytes()) {
                    if key.ends_with(".ref") {
                        skipped += 1;
                    }
                    continue;
                }
                let path = entry.path();
                let stamp = pin.placement_key(&path)?;
                let stage = location == ".platform/attachment-staging";
                let (bytes, hash) = recovery::hash_file(&path)?;
                require(
                    stamp == pin.placement_key(&path)?
                        && (stage || !valid_digest(key) || key == hash),
                    CHANGED,
                )?;
                if cut.roots.contains(hash.as_bytes()) || protect(key)? || protect(&hash)? {
                    skipped += 1;
                    continue;
                }
                let age = ledger
                    .candidates
                    .remove(&relative)
                    .filter(|(prior, _)| *prior == stamp)
                    .map_or(0, |(_, age)| age.saturating_add(elapsed));
                oldest = oldest.max(age);
                next.candidates
                    .insert(relative.clone(), (stamp.clone(), age));
                if age < if stage { 7 * DAY } else { 30 * DAY } {
                    skipped += 1;
                    continue;
                }
                eligible = eligible.checked_add(bytes).ok_or(BAD)?;
                if reclaim {
                    let record = Removal {
                        relative,
                        stamp,
                        hash,
                        bytes,
                    };
                    due.push(record);
                }
            }
            pin.verify()?;
        }
        cut.validate(&self.inner.lock().unwrap())?;
        let count = next.candidates.len();
        for record in due {
            let source = cut.base.join("files").join(&record.relative);
            let pin = Pin::new(source.parent().ok_or(UNSAFE)?)?;
            if cut.isolate(self, &record, &pin)? {
                removed += 1;
                removed_bytes += record.bytes;
                next.candidates.remove(&record.relative);
            } else {
                skipped += 1
            }
        }
        cut.save(LEDGER, &next)?;
        *previous = (*previous).max(monotonic);
        Ok(
            json!({"complete":true,"reason":"","candidates":count,"reclaimableBytes":eligible.to_string(),"removed":removed,"removedBytes":removed_bytes.to_string(),"skipped":skipped,"oldestSeconds":oldest,"finishedAt":clock.saturating_mul(1000)}),
        )
    }
}

#[cfg(test)]
mod tests;
