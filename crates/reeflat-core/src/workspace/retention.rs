use super::*;

const DAY: i64 = 86_400;
const LEDGER: &str = "maintenance-age";
const INTENT: &str = "maintenance-intent";
const QUARANTINE: &str = "maintenance-quarantine";

pub(super) type Reader =
    fn(&Path, &Generation, &dyn SecretProtector) -> Result<(Connection, PathBuf)>;

mod pages;
mod survey;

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
    survey: Connection,
    stage: Staging,
    basis: String,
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
fn guard(stores: &Stores) -> Result<()> {
    stores.check()?;
    require(!stores.offline, DENIED)?;
    if let Some(eligible) = stores.maintenance_guard {
        require(
            eligible(stores)? && stores.retention_reader.is_some(),
            IN_USE,
        )?;
    }
    let blocked = stores.db[0]
        .prepare_cached(
            "SELECT 1 FROM app_settings WHERE scope=? AND value_json<>'null' AND
             (setting_key IN ('bucket-crossing','sync-mode-switch')
              OR (? AND setting_key IN ('sync-v1-binding','bucket-binding')))",
        )?
        .exists(params![
            format!("device:{}", stores.g.device_id),
            stores.maintenance_guard.is_none()
        ])?;
    require(!blocked, IN_USE)
}
impl Cut {
    fn begin(root: &Root) -> Result<Self> {
        let stores = root.inner.lock().unwrap();
        guard(&stores)?;
        let base = stores.path.clone();
        let generation = stores.g.clone();
        let protection = stores.secrets.clone();
        let revisions = std::array::from_fn(|i| stores.db[i].total_changes());
        let extra = stores.retention_reader;
        drop(stores);
        let dir = generation.directory(&base);
        require(
            !present(&dir.join(INTENT))? && !present(&dir.join(QUARANTINE))?,
            IN_USE,
        )?;
        let stage = Staging::new(&dir)?;
        let mut cut = Self {
            base,
            generation,
            protection,
            revisions,
            readers: vec![],
            survey: survey::open(&stage.path)?,
            stage,
            basis: String::new(),
        };
        for (i, role) in ROLES.iter().enumerate() {
            let db = database::read_role(&cut.base, &cut.generation, i)?;
            database::verify_generation(&db, i, &cut.generation)?;
            cut.watch(db, dir.join(format!("{role}.sqlite")))?;
        }
        if let Some(reader) = extra {
            let (db, path) = reader(&cut.base, &cut.generation, cut.protection.as_ref())?;
            cut.watch(db, path)?;
        }
        cut.basis = cut.basis()?;
        cut.collect_roots()?;
        Ok(cut)
    }
    fn watch(&mut self, db: Connection, path: PathBuf) -> Result<()> {
        let identity = file_id(&path)?;
        let before = revision(&db)?;
        self.readers.push((db, path, identity, before));
        Ok(())
    }
    fn validate(&self, stores: &Stores) -> Result<()> {
        guard(stores)?;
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
    fn isolate(
        &self,
        root: &Root,
        record: &Removal,
        pin: &Pin,
        prior: &pages::Prior,
    ) -> Result<bool> {
        let source = self.base.join("files").join(&record.relative);
        let parent = self.generation.directory(&self.base);
        let journal = parent.join(INTENT);
        let quarantine = parent.join(QUARANTINE);
        let folder = Pin::new(&parent)?;
        require(!present(&journal)? && !present(&quarantine)?, IN_USE)?;
        let mut file = open_file(&source)?;
        let identity = identity(&file)?;
        if file.try_lock().is_err() {
            return Ok(false);
        }
        let (bytes, hash) = recovery::hash_input(&mut file)?;
        require(bytes == record.bytes && hash == record.hash, CHANGED)?;
        prior.verify(&parent)?;
        self.save(INTENT, record)?;
        {
            let _uploads = root.sparse_writer.try_lock().map_err(|_| IN_USE)?;
            let stores = root.inner.lock().unwrap();
            self.validate(&stores)?;
            prior.verify(&parent)?;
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
            self.validate(&stores)?;
            prior.verify(&parent)?;
            require(
                file_id(&quarantine)? == identity && file.metadata()?.len() == record.bytes,
                CHANGED,
            )?;
            fs::remove_file(&quarantine)?;
        }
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
        let previous_seal = pages::claim(self)?;
        let cut = Cut::begin(self)?;
        let mut skipped = cut.candidates(protect)?;
        let mut previous = self.retention_start.lock().unwrap();
        let prior = cut.resume(&previous_seal)?;
        let wall = clock.max(prior.wall);
        let elapsed = wall
            .saturating_sub(prior.wall)
            .min(monotonic.saturating_duration_since(*previous).as_secs() as i64);
        let mut next = pages::Writer::new(&cut.stage.path)?;
        let mut removed = 0_u64;
        let mut removed_bytes = 0_u64;
        let mut eligible = 0_u64;
        let mut oldest = 0;
        let mut count = 0_u64;
        cut.validate(&self.inner.lock().unwrap())?;
        let mut scan = cut.survey.prepare(
            "SELECT c.fingerprint,c.relative,c.stamp,c.hash,c.bytes,p.age
             FROM candidates c LEFT JOIN prior p USING(fingerprint) ORDER BY c.fingerprint",
        )?;
        let mut rows = scan.query([])?;
        while let Some(row) = rows.next()? {
            let fingerprint = row.get::<_, [u8; 32]>(0)?;
            let record = Removal {
                relative: row.get(1)?,
                stamp: row.get(2)?,
                hash: row.get(3)?,
                bytes: row.get(4)?,
            };
            let age = row
                .get::<_, Option<i64>>(5)?
                .map_or(0, |age| age.saturating_add(elapsed));
            count += 1;
            oldest = oldest.max(age);
            let stage = record.relative.starts_with(".platform/attachment-staging/");
            if age >= if stage { 7 * DAY } else { 30 * DAY } {
                eligible = eligible.checked_add(record.bytes).ok_or(BAD)?;
                if reclaim {
                    let source = cut.base.join("files").join(&record.relative);
                    let pin = Pin::new(source.parent().ok_or(UNSAFE)?)?;
                    if cut.isolate(self, &record, &pin, &prior)? {
                        removed += 1;
                        removed_bytes += record.bytes;
                        continue;
                    }
                    skipped += 1;
                }
            } else {
                skipped += 1;
            }
            next.append(&fingerprint, age)?;
        }
        cut.validate(&self.inner.lock().unwrap())?;
        drop(prior);
        next.publish(&cut, wall)?;
        *previous = (*previous).max(monotonic);
        Ok(
            json!({"complete":true,"reason":"","candidates":count,"reclaimableBytes":eligible.to_string(),"removed":removed,"removedBytes":removed_bytes.to_string(),"skipped":skipped,"oldestSeconds":oldest,"finishedAt":clock.saturating_mul(1000)}),
        )
    }
}

#[cfg(test)]
mod tests;
