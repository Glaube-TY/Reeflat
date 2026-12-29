use super::*;
mod checkpoint;
pub(in crate::workspace) use checkpoint::checkpoint;
use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
pub(crate) fn fence(db: &[Connection; 4]) -> Result<Vec<(u64, i64)>> {
    db.iter()
        .map(|c| {
            Ok((
                c.total_changes(),
                c.query_row("PRAGMA data_version", [], |r| r.get(0))?,
            ))
        })
        .collect()
}
pub(super) fn history_base(db: &Connection, epoch: &str) -> Result<i64> {
    let bootstrap=db.prepare("SELECT 1 FROM hub_sync_checkpoint WHERE checkpoint_seq=1 LIMIT 1")?.exists([])?
        && !db.prepare("SELECT 1 FROM hub_sync_log WHERE server_seq=1")?.exists([])?
        && !db.prepare("SELECT 1 FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type='cold-log' AND entity_id='00000000000000000001'")?.exists([epoch])?;
    Ok(i64::from(bootstrap))
}
pub(super) fn visit_history(
    db: &Connection,
    epoch: &str,
    mut after: i64,
    latest: i64,
    mut visit: impl FnMut(&Entry, &[u8]) -> Result<()>,
) -> Result<()> {
    for sql in [
        "SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=?1 AND type='cold-log' AND entity_id>printf('%020d',?2) AND entity_id<=printf('%020d',?3) ORDER BY entity_id",
        "SELECT body FROM hub_sync_log WHERE published=1 AND server_seq>?2 AND server_seq<=?3 ORDER BY server_seq",
    ] {
        let mut stmt = db.prepare(sql)?;
        for row in stmt.query_map(params![epoch, after, latest], |r| r.get::<_, Vec<u8>>(0))? {
            let body = row?;
            let entry: Entry = serde_json::from_slice(&body)?;
            after = after.checked_add(1).ok_or(MISSING)?;
            require(entry.seq.0 == after, MISSING)?;
            visit(&entry, &body)?;
        }
    }
    require(after == latest, MISSING)
}
fn state_hash(db: &Connection, mut dst: impl Write) -> Result<String> {
    let mut h = Sha256::new();
    let mut stmt=db.prepare("SELECT json_array(domain,type,entity_id,revision,deleted,CAST(tombstone_stamp AS TEXT),CAST(fields AS TEXT),CAST(opaque AS TEXT),CASE WHEN domain='platform' AND type='managed-file' AND json_type(CAST(fields AS TEXT),'$.body') IS NOT NULL THEN json_extract(CAST(fields AS TEXT),'$.body.value') ELSE NULLIF(NULLIF(CAST(blobs AS TEXT),'[]'),'null') END,NULLIF(NULLIF(CAST(conflicts AS TEXT),'[]'),'null')) FROM sync_entity_clock ORDER BY domain,type,entity_id")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        for block in row
            .get_ref(0)?
            .as_str()
            .map_err(|_| INTEGRITY)?
            .as_bytes()
            .chunks(BLOCK_BYTES)
        {
            h.update(block);
            frame(&mut dst, block)?;
        }
    }
    frame(&mut dst, &[])?;
    Ok(hex(&h.finalize()))
}
fn history_hash(prior: &[u8], proof: &[u8], body: &[u8]) -> Result<Vec<u8>> {
    let mut h = Sha256::new();
    h.update(prior);
    for chunk in [proof, body] {
        h.update((chunk.len() as u32).to_be_bytes());
        h.update(chunk)
    }
    Ok(h.finalize().to_vec())
}
pub(super) fn objects(e: &Entry) -> impl Iterator<Item = &Blob> {
    e.units
        .iter()
        .flat_map(|u| &u.original.changes)
        .flat_map(|c| &c.blobs)
}
impl SyncHub {
    pub fn cold_pack(&self, token: &str, ms: i64, mut dst: impl Write) -> Result<ColdCut> {
        let (cut, send) = self.prepare_pack(token, ms)?;
        send(&mut dst)?;
        Ok(cut)
    }
    pub(super) fn prepare_pack(
        &self,
        token: &str,
        ms: i64,
    ) -> Result<(ColdCut, super::hub::StreamPack)> {
        self.prepare_stream(token, ms, false)
    }
    fn prepare_stream(
        &self,
        token: &str,
        ms: i64,
        external: bool,
    ) -> Result<(ColdCut, super::hub::StreamPack)> {
        let grant = self.grant(token, ms)?;
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        s.check_sync_write(&self.epoch)?;
        let path = s.path.clone();
        let generation = s.g.clone();
        drop(s);
        let reader = database::read_state(&path, &generation)?;
        let snapshot = reader.unchecked_transaction()?;
        let db = &*snapshot;
        database::verify_generation(db, 1, &generation)?;
        let stage = Staging::new(&path.join("files/.platform/transfers"))?;
        let index = Connection::open(stage.path.join("objects.sqlite"))?;
        index.execute_batch("PRAGMA synchronous=OFF; PRAGMA cache_size=-512; CREATE TABLE objects(hash TEXT PRIMARY KEY, size INTEGER NOT NULL) WITHOUT ROWID; BEGIN")?;
        let append = |pack: &mut GzEncoder<File>, blob: &Blob| -> Result<()> {
            if index.execute(
                "INSERT OR IGNORE INTO objects VALUES(?,?)",
                params![blob.sha256, blob.bytes.0],
            )? == 0
            {
                require(
                    index
                        .prepare("SELECT 1 FROM objects WHERE hash=? AND size=?")?
                        .exists(params![blob.sha256, blob.bytes.0])?,
                    INTEGRITY,
                )?;
                return Ok(());
            }
            if !external || blob.bytes.0 <= 65536 {
                std::io::copy(&mut verified_object(&path, blob)?, pack)?;
            }
            Ok(())
        };
        let file = stage.path.join("pack");
        let mut pack = GzEncoder::new(File::create_new(&file)?, Compression::fast());
        let (latest, _, _) = cursor(db, &generation.space_id, &self.epoch)?;
        let floor = history_base(db, &self.epoch)?;
        require(
            latest >= floor
                && latest > 0
                && (0..=1).contains(&floor)
                && db.query_row(
                    "SELECT count(*) FROM hub_sync_log WHERE published=0",
                    [],
                    |r| r.get::<_, i64>(0),
                )? == 0,
            MISSING,
        )?;
        let state = if external {
            state_hash(db, std::io::sink())?
        } else {
            state_hash(db, &mut pack)?
        };
        if floor > 0 {
            checkpoint::send_checkpoint(db, &mut pack, append)?;
        }
        frame(&mut pack, &[])?;
        let mut history = vec![];
        visit_history(db, &self.epoch, floor, latest, |e, body| {
            let key = &e.units.first().ok_or(BAD)?.original.transaction.public_key;
            let proof = format!(r#"{{"Writer":"{}","Key":"{}"}}"#, e.writer_id, key).into_bytes();
            history = history_hash(&history, &proof, body)?;
            frame(&mut pack, &proof)?;
            frame(&mut pack, body)?;
            for b in objects(e) {
                append(&mut pack, b)?;
            }
            Ok(())
        })?;
        pack.finish()?;
        let cut = ColdCut {
            epoch: self.epoch.clone(),
            latest_seq: Sequence(latest),
            floor_seq: Sequence(floor),
            space: generation.space_id.clone(),
            receiver: text(&grant, "deviceId").into(),
            generation: text(&grant, "generation").into(),
            hub: generation.device_id.clone(),
            state,
            history: history_seal(&history),
            key: STANDARD.encode(self.signing.verifying_key().as_bytes()),
        };
        drop(snapshot);
        require(self.root.generation() == generation, CONFLICT)?;
        let inventory = stage.path.join("inventory");
        if external {
            let mut prefix = GzEncoder::new(File::create_new(&inventory)?, Compression::fast());
            let mut objects =
                index.prepare("SELECT hash,size FROM objects WHERE size>65536 ORDER BY hash")?;
            let mut rows = objects.query([])?;
            while let Some(row) = rows.next()? {
                frame(
                    &mut prefix,
                    &encode(&Blob {
                        sha256: row.get(0)?,
                        bytes: Sequence(row.get(1)?),
                    })?,
                )?;
            }
            frame(&mut prefix, &[])?;
            prefix.finish()?;
        }
        let key = self.signing.clone();
        let proof = cut.clone();
        Ok((
            cut,
            Box::new(move |dst| {
                let _pin = stage;
                let contents = open_file(&file)?;
                if external {
                    write_segments(&proof, &key, open_file(&inventory)?.chain(contents), dst)?;
                } else {
                    write_segments(&proof, &key, contents, dst)?;
                }
                Ok(())
            }),
        ))
    }
}
pub(super) struct Export {
    binding: Value,
    cut: ColdCut,
    blob: Blob,
    stage: Staging,
    created: Instant,
}
impl SyncHub {
    pub(super) fn export_window(
        &self,
        token: &str,
        ms: i64,
        grant: &Value,
        query: &BTreeMap<String, String>,
    ) -> Result<Response> {
        let peer = text(grant, "deviceId");
        let builder = self.preparing_export.try_lock();
        let header = |item: &Export| -> Result<Response> {
            Ok(Response {
                status: 200,
                stream: None,
                media: "application/json",
                body: encode(&json!({"cut":item.cut,"blob":item.blob}))?,
            })
        };
        {
            let mut cache = self.exports.lock().unwrap();
            cache.retain(|_, v| v.created.elapsed() < Duration::from_secs(600));
            if let Some(item) = cache.get_mut(peer)
                && item.cut.generation == text(grant, "generation")
                && item.binding == grant["hubBinding"]
            {
                item.created = Instant::now();
                if query.is_empty() {
                    return header(item);
                }
                require(
                    query.get("cut") == Some(&item.cut.id()?),
                    Error("cold_changed"),
                )?;
                let position: Sequence = serde_json::from_value(json!(query.get("offset")))?;
                let mut file = open_file(&item.stage.path.join("signed"))?;
                let total = item.blob.bytes.0 as u64;
                drop(cache);
                return Ok(Response {
                    status: 200,
                    stream: None,
                    media: COLD_MEDIA,
                    body: read_part(&mut file, total, position.0 as u64)?,
                });
            }
        }
        require(query.is_empty(), Error("cold_changed"))?;
        let _single = match builder {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => {
                return Ok(Response {
                    status: 200,
                    stream: None,
                    media: "application/json",
                    body: encode(&json!({"preparing":true}))?,
                });
            }
            Err(_) => return Err(BAD),
        };
        let (cut, send) = self.prepare_stream(token, ms, true)?;
        let base = self.root.inner.lock().unwrap().path.clone();
        let stage = Staging::new(&base.join("files/.platform/transfers"))?;
        let path = stage.path.join("signed");
        let mut output = File::create_new(&path)?;
        send(&mut output)?;
        output.sync_all()?;
        drop(output);
        let (size, sha256) = recovery::hash_file(&path)?;
        let blob = Blob {
            sha256,
            bytes: Sequence(i64::try_from(size).map_err(|_| LIMIT)?),
        };
        let item = Export {
            binding: grant["hubBinding"].clone(),
            cut,
            blob,
            stage,
            created: Instant::now(),
        };
        let result = header(&item)?;
        let mut cache = self.exports.lock().unwrap();
        if cache.len() >= 4 {
            cache.pop_first();
        }
        cache.insert(peer.to_owned(), item);
        Ok(result)
    }
}
#[derive(Default)]
struct CheckpointBudget {
    bytes: u64,
    records: u64,
}
impl CheckpointBudget {
    fn batch(&mut self, bytes: u64, path: &Path) -> Result<bool> {
        self.bytes = self.bytes.checked_add(bytes).ok_or(LIMIT)?;
        self.records += 1;
        if self.bytes < 4 << 20 && self.records < 512 {
            return Ok(false);
        }
        require(
            snapshots::available(path)?.1 > 64 << 20,
            Error("storage_full"),
        )?;
        *self = Self::default();
        Ok(true)
    }
}
fn history_seal(history: &[u8]) -> String {
    if history.is_empty() {
        digest([])
    } else {
        hex(history)
    }
}
type FetchObject<'a> = dyn Fn(&Blob) -> Result<()> + 'a;
pub struct Anchor<'a> {
    pub epoch: &'a str,
    pub hub: &'a str,
    pub generation: &'a str,
    pub key: &'a [u8],
}
impl Root {
    pub fn install_cold(
        &self,
        cut: &ColdCut,
        anchor: Anchor<'_>,
        src: impl Read,
        capacity: u64,
    ) -> Result<Vec<Value>> {
        self.install_stream(cut, anchor, src, capacity, None, None)
    }
    pub(in crate::workspace::sync) fn install_stream(
        &self,
        cut: &ColdCut,
        anchor: Anchor<'_>,
        src: impl Read,
        capacity: u64,
        fetch: Option<&FetchObject<'_>>,
        approval: Option<WriteApproval<'_>>,
    ) -> Result<Vec<Value>> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        require(!s.offline, DENY)?;
        s.check_sync_write(anchor.epoch)?;
        cut.check(
            &s.g.space_id,
            &s.g.device_id,
            anchor.epoch,
            anchor.hub,
            anchor.generation,
            anchor.key,
        )?;
        let initial = fence(&s.db)?;
        let original = s.g.clone();
        let path = s.path.clone();
        require(s.db[1].query_row("SELECT (SELECT count(*) FROM sync_outbox)+(SELECT count(*) FROM sync_entity_clock)+(SELECT count(*) FROM hub_sync_log)",[],|r|r.get::<_,i64>(0))?==0,CONFLICT)?;
        let mut g = original.clone();
        g.generation = id()?;
        g.store_group_id = id()?;
        let mut stage = Staging::new(&path.join(GENERATIONS))?;
        for (i, role) in ROLES.iter().enumerate() {
            s.db[i].backup("main", stage.path.join(format!("{role}.sqlite")), None)?
        }
        drop(s);
        let scratch = Staging::new(&path.join("files/.platform/transfers"))?;
        let file = scratch.path.join("pack");
        let bytes = receive_segments(cut, src, File::create_new(&file)?, capacity)?;
        let mut pack =
            MultiGzDecoder::new(open_file(&file)?).take(capacity.checked_sub(bytes).ok_or(LIMIT)?);
        if let Some(fetch) = fetch {
            let mut last = String::new();
            loop {
                let row = read_frame(&mut pack, 512)?;
                if row.is_empty() {
                    break;
                }
                let blob: Blob = serde_json::from_slice(&row)?;
                require(
                    hash_valid(&blob.sha256) && blob.sha256 > last && blob.bytes.0 > 65536,
                    INTEGRITY,
                )?;
                fetch(&blob)?;
                last = blob.sha256;
            }
        } else {
            let mut h = Sha256::new();
            loop {
                let row = read_frame(&mut pack, MAX_PULL)?;
                if row.is_empty() {
                    break;
                }
                h.update(row)
            }
            require(hex(&h.finalize()) == cut.state, INTEGRITY)?;
        }
        fs::create_dir_all(scratch.path.join("files/.platform/transfers"))?;
        let mut db = database::connections(&stage.path, false)?;
        for (i, c) in db.iter().enumerate() {
            c.execute(
                "UPDATE store_generation SET generation=?,store_group_id=?",
                [&g.generation, &g.store_group_id],
            )?;
            database::verify(c, i, &g)?
        }
        let state = &db[1];
        state.set_prepared_statement_cache_capacity(80);
        let mode: String = state.query_row("PRAGMA main.journal_mode=DELETE", [], |r| r.get(0))?;
        require(
            mode == "delete"
                && state.query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0))? >= 2,
            Error("candidate_durability_required"),
        )?;
        let mut tx = db[1].transaction()?;
        let mut history = vec![];
        tx.execute_batch("CREATE TEMP TABLE included (hash TEXT PRIMARY KEY,size INTEGER NOT NULL) WITHOUT ROWID")?;
        let include = |tx: &Connection, blob: &Blob, source: &mut dyn Read| -> Result<()> {
            if tx.execute(
                "INSERT OR IGNORE INTO included VALUES(?,?)",
                params![blob.sha256, blob.bytes.0],
            )? == 0
            {
                return require(
                    tx.prepare("SELECT 1 FROM included WHERE hash=? AND size=?")?
                        .exists(params![blob.sha256, blob.bytes.0])?,
                    INTEGRITY,
                );
            }
            if fetch.is_some() && blob.bytes.0 > 65536 {
                return verify_object(&path, blob);
            }
            import_object(
                if fetch.is_some() {
                    &path
                } else {
                    &scratch.path
                },
                blob,
                source,
            )
        };
        tx.execute_batch("CREATE TEMP TABLE authors (writer TEXT PRIMARY KEY,public_key BLOB NOT NULL) WITHOUT ROWID")?;
        let mut budget = CheckpointBudget::default();
        loop {
            let header = read_frame(&mut pack, 16384)?;
            if header.is_empty() {
                break;
            }
            require(cut.floor_seq.0 == 1, INTEGRITY)?;
            let bytes = checkpoint::receive_checkpoint(&tx, &mut pack, &header, |blob, source| {
                include(&tx, blob, source)
            })?;
            if budget.batch(bytes, &path)? {
                tx.commit()?;
                tx = db[1].transaction()?;
            }
        }
        require(history_base(&tx, &cut.epoch)? == cut.floor_seq.0, INTEGRITY)?;
        let object_root = if fetch.is_some() {
            &path
        } else {
            &scratch.path
        };
        if cut.floor_seq.0 == 1 {
            managed::check_baseline(&tx, object_root)?;
        }
        for seq in cut.floor_seq.0 + 1..=cut.latest_seq.0 {
            let proof = read_frame(&mut pack, 4096)?;
            let body = read_frame(&mut pack, MAX_PULL)?;
            history = history_hash(&history, &proof, &body)?;
            let author = parse(&proof)?;
            let e: Entry = serde_json::from_slice(&body)?;
            let key = decode(text(&author, "Key"))?;
            require(author["Writer"] == e.writer_id && e.seq.0 == seq, INTEGRITY)?;
            if tx
                .prepare_cached("INSERT OR IGNORE INTO authors VALUES(?,?)")?
                .execute(params![e.writer_id, key])?
                == 0
            {
                require(
                    tx.prepare_cached("SELECT 1 FROM authors WHERE writer=? AND public_key=?")?
                        .exists(params![e.writer_id, key])?,
                    INTEGRITY,
                )?;
            }
            for blob in objects(&e) {
                include(&tx, blob, &mut pack)?;
            }
            replay(&tx, object_root, &g.space_id, &cut.epoch, &e, &key, false)?;
            if budget.batch(body.len() as u64, &path)? {
                tx.commit()?;
                tx = db[1].transaction()?;
            }
        }
        require(
            pack.read(&mut [0])? == 0
                && pack.limit() > 0
                && history_seal(&history) == cut.history
                && state_hash(&tx, std::io::sink())? == cut.state,
            INTEGRITY,
        )?;
        tx.execute("INSERT OR REPLACE INTO sync_cursor(space_id,epoch,last_applied_seq,latest_seq,visible_seq,floor_seq,last_confirmed_at) VALUES(?,?,?,?,?,?,?)",params![g.space_id,cut.epoch,cut.latest_seq.0,cut.latest_seq.0,cut.latest_seq.0,cut.floor_seq.0,now()])?;
        tx.commit()?;
        for c in [&db[0], &db[2], &db[3]] {
            c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?
        }
        if fetch.is_none() {
            let mut objects = db[1].prepare("SELECT hash,size FROM included")?;
            let mut rows = objects.query([])?;
            while let Some(row) = rows.next()? {
                let b = Blob {
                    sha256: row.get(0)?,
                    bytes: Sequence(row.get(1)?),
                };
                let dest = transfer_path(&path, &b.sha256)?;
                let source = transfer_path(&scratch.path, &b.sha256)?;
                if present(&object(&path, &b.sha256)?)? {
                    verify_object(&path, &b)?;
                } else if present(&source)? {
                    fs::rename(source, dest)?;
                } else {
                    let reference = source.with_extension("ref");
                    replace(&dest.with_extension("ref"), &read(&reference, 512)?)?;
                }
            }
        }
        drop(db);
        let candidate = database::connect(&stage.path, 1, false)?;
        let mode: String = candidate.query_row("PRAGMA main.journal_mode", [], |r| r.get(0))?;
        require(mode == "wal", Error("candidate_wal_required"))?;
        for row in candidate
            .prepare("SELECT relative_path,0 FROM file_objects WHERE NOT EXISTS (SELECT 1 FROM file_payloads p WHERE p.object_id=file_objects.object_id) UNION ALL SELECT sha256,1 FROM sparse_objects")?
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?
        {
            let (name, attachment) = row?;
            let relative = if attachment {
                require(hash_valid(&name), UNSAFE)?;
                format!(".platform/attachments/{name}")
            } else {
                let parts = name.split('/').collect::<Vec<_>>();
                require(
                    parts.len() == 4
                        && leaf(parts[0])
                        && parts[1..3] == [".reeflat", "versions"]
                        && is_id(parts[3]),
                    UNSAFE,
                )?;
                name
            };
            let dest = path.join("files").join(&relative);
            let src = scratch.path.join("files").join(&relative);
            if present(&src)? && !present(&dest)? {
                backup::ensure_dir(dest.parent().ok_or(UNSAFE)?)?;
                fs::rename(&src, &dest)?
            }
        }
        recovery::closure(&path, &candidate, &g)?;
        drop(candidate);
        let dir = g.directory(&path);
        fs::rename(&stage.path, &dir)?;
        stage.path = dir.clone();
        let folder = Pin::new(&dir)?;
        let identities = ROLES
            .map(|role| file_id(&dir.join(format!("{role}.sqlite"))))
            .into_iter()
            .collect::<Result<_>>()?;
        let db = database::connections(&dir, false)?;
        for (i, c) in db.iter().enumerate() {
            database::verify(c, i, &g)?
        }
        folder.sync()?;
        let approved = approval.map(|gate| (gate.remote)()).transpose()?;
        let mut s = self.inner.lock().unwrap();
        s.check()?;
        require(!s.offline && s.g == original, CONFLICT)?;
        s.check_sync_write(anchor.epoch)?;
        require(initial == fence(&s.db)?, CONFLICT)?;
        if let Some(gate) = approval {
            (gate.current)()?;
            require(
                approved.is_some_and(|at| at.elapsed() < Duration::from_millis(100)),
                PENDING,
            )?;
        }
        replace(&path.join("reeflat.json"), &g.sealed(s.secrets.as_ref())?)?;
        stage.keep = true;
        s.db = db;
        s.folder = folder;
        s.g = g;
        s.identities = identities;
        s.changed();
        s.check()?;
        drop(s);
        self.generation_replaced();
        Ok(vec![
            json!({"domain":"platform","type":"generation","serverSeq":cut.latest_seq.0}),
        ])
    }
}
