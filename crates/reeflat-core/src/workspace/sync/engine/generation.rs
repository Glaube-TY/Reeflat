use super::*;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
fn fence(db: &[Connection; 4]) -> Result<Vec<(u64, i64)>> {
    db.iter()
        .map(|c| {
            Ok((
                c.total_changes(),
                c.query_row("PRAGMA data_version", [], |r| r.get(0))?,
            ))
        })
        .collect()
}
fn state_hash(db: &Connection, mut dst: impl Write) -> Result<String> {
    let mut h = Sha256::new();
    let mut stmt=db.prepare("SELECT json_array(domain,type,entity_id,revision,deleted,CAST(tombstone_stamp AS TEXT),CAST(fields AS TEXT),CAST(opaque AS TEXT),CASE WHEN domain='platform' AND type='managed-file' AND json_type(CAST(fields AS TEXT),'$.body') IS NOT NULL THEN json_extract(CAST(fields AS TEXT),'$.body.value') ELSE NULLIF(NULLIF(CAST(blobs AS TEXT),'[]'),'null') END,NULLIF(NULLIF(CAST(conflicts AS TEXT),'[]'),'null')) FROM sync_entity_clock ORDER BY domain,type,entity_id")?;
    for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
        let row = row?;
        h.update(row.as_bytes());
        frame(&mut dst, row.as_bytes())?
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
        let _order = self.writer.lock().unwrap();
        let grant = self.grant(token, ms)?;
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        s.check_sync_write(&self.epoch)?;
        let db = &s.db[1];
        let stage = Staging::new(&s.path.join("files/.platform/transfers"))?;
        let file = stage.path.join("pack");
        let mut pack = GzEncoder::new(File::create_new(&file)?, Compression::fast());
        let (latest, floor, _) = cursor(db, &s.g.space_id, &self.epoch)?;
        require(
            latest > floor
                && floor <= 1
                && db.query_row(
                    "SELECT count(*) FROM hub_sync_log WHERE published=0",
                    [],
                    |r| r.get::<_, i64>(0),
                )? == 0,
            MISSING,
        )?;
        let state = state_hash(db, &mut pack)?;
        if floor > 0 {
            let mut stmt=db.prepare("SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=? ORDER BY domain,type,entity_id")?;
            for row in stmt.query_map([floor], |r| r.get::<_, Vec<u8>>(0))? {
                let raw = row?;
                frame(&mut pack, &raw)?;
                let entity = parse(&raw)?;
                for b in serde_json::from_value::<Vec<Blob>>(entity["blobs"].clone())? {
                    verify_object(&s.path, &b)?;
                    std::io::copy(&mut open_file(&object(&s.path, &b.sha256)?)?, &mut pack)?;
                }
            }
        }
        frame(&mut pack, &[])?;
        let mut history = vec![];
        let mut after = floor;
        let mut stmt=db.prepare("SELECT body FROM hub_sync_log WHERE published=1 AND server_seq>? AND server_seq<=? ORDER BY server_seq")?;
        for row in stmt.query_map([floor, latest], |r| r.get::<_, Vec<u8>>(0))? {
            let body = row?;
            let e: Entry = serde_json::from_slice(&body)?;
            after += 1;
            require(e.seq.0 == after, MISSING)?;
            let key = &e.units.first().ok_or(BAD)?.original.transaction.public_key;
            let proof = format!(r#"{{"Writer":"{}","Key":"{}"}}"#, e.writer_id, key).into_bytes();
            history = history_hash(&history, &proof, &body)?;
            frame(&mut pack, &proof)?;
            frame(&mut pack, &body)?;
            for b in objects(&e) {
                {
                    verify_object(&s.path, b)?;
                    std::io::copy(&mut open_file(&object(&s.path, &b.sha256)?)?, &mut pack)?;
                }
            }
        }
        require(after == latest, MISSING)?;
        drop(stmt);
        pack.finish()?;
        let cut = ColdCut {
            epoch: self.epoch.clone(),
            latest_seq: Sequence(latest),
            floor_seq: Sequence(floor),
            space: s.g.space_id.clone(),
            receiver: text(&grant, "deviceId").into(),
            generation: text(&grant, "generation").into(),
            hub: s.g.device_id.clone(),
            state,
            history: hex(&history),
            key: STANDARD.encode(self.signing.verifying_key().as_bytes()),
        };
        drop(s);
        let key = self.signing.clone();
        let proof = cut.clone();
        Ok((
            cut,
            Box::new(move |dst| {
                let _pin = stage;
                write_segments(&proof, &key, open_file(&file)?, dst)?;
                Ok(())
            }),
        ))
    }
}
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
            GzDecoder::new(open_file(&file)?).take(capacity.checked_sub(bytes).ok_or(LIMIT)?);
        let mut h = Sha256::new();
        loop {
            let row = read_frame(&mut pack, MAX_PULL)?;
            if row.is_empty() {
                break;
            }
            h.update(row)
        }
        require(hex(&h.finalize()) == cut.state, INTEGRITY)?;
        fs::create_dir_all(scratch.path.join("files/.platform/transfers"))?;
        let mut db = database::connections(&stage.path, false)?;
        for (i, c) in db.iter().enumerate() {
            c.execute(
                "UPDATE store_generation SET generation=?,store_group_id=?",
                [&g.generation, &g.store_group_id],
            )?;
            database::verify(c, i, &g)?
        }
        let tx = db[1].transaction()?;
        let mut history = vec![];
        let mut included = BTreeMap::new();
        let mut authors = BTreeMap::new();
        let mut events = vec![];
        let mut baseline_size = 0usize;
        loop {
            let raw = read_frame(&mut pack, MAX_PULL)?;
            if raw.is_empty() {
                break;
            }
            baseline_size = baseline_size.checked_add(raw.len()).ok_or(LIMIT)?;
            require(baseline_size <= 16 << 20 && cut.floor_seq.0 == 1, INTEGRITY)?;
            let entity = parse(&raw)?;
            for b in serde_json::from_value::<Vec<Blob>>(entity["blobs"].clone())? {
                import_object(&scratch.path, &b, &mut pack)?;
                included.insert(b.sha256.clone(), b);
            }
            store_entity(&tx, &entity)?;
            tx.execute("INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(1,?,?,?,?)",params![text(&entity,"domain"),text(&entity,"type"),text(&entity,"entityId"),raw])?;
        }
        for seq in cut.floor_seq.0 + 1..=cut.latest_seq.0 {
            let proof = read_frame(&mut pack, 4096)?;
            let body = read_frame(&mut pack, MAX_PULL)?;
            history = history_hash(&history, &proof, &body)?;
            let author = parse(&proof)?;
            let e: Entry = serde_json::from_slice(&body)?;
            let key = decode(text(&author, "Key"))?;
            require(
                author["Writer"] == e.writer_id
                    && e.seq.0 == seq
                    && authors.entry(e.writer_id.clone()).or_insert(key.clone()) == &key,
                INTEGRITY,
            )?;
            for blob in objects(&e) {
                import_object(&scratch.path, blob, &mut pack)?;
                included.insert(blob.sha256.clone(), blob.clone());
            }
            events.extend(replay(
                &tx,
                &scratch.path,
                &g.space_id,
                &cut.epoch,
                &e,
                &key,
            )?);
        }
        require(
            pack.read(&mut [0])? == 0
                && pack.limit() > 0
                && hex(&history) == cut.history
                && state_hash(&tx, std::io::sink())? == cut.state,
            INTEGRITY,
        )?;
        tx.execute("INSERT OR REPLACE INTO sync_cursor(space_id,epoch,last_applied_seq,latest_seq,visible_seq,floor_seq,last_confirmed_at) VALUES(?,?,?,?,?,?,?)",params![g.space_id,cut.epoch,cut.latest_seq.0,cut.latest_seq.0,cut.latest_seq.0,cut.floor_seq.0,now()])?;
        tx.commit()?;
        for c in &db {
            c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?
        }
        drop(db);
        let mut s = self.inner.lock().unwrap();
        s.check()?;
        require(s.g == original && initial == fence(&s.db)?, CONFLICT)?;
        for b in included.values() {
            let dest = object(&path, &b.sha256)?;
            if present(&dest)? {
                verify_object(&path, b)?
            } else {
                fs::rename(object(&scratch.path, &b.sha256)?, dest)?
            }
        }
        let candidate = database::connect(&stage.path, 1, false)?;
        for row in candidate
            .prepare("SELECT relative_path,0 FROM file_objects UNION ALL SELECT sha256,1 FROM sparse_objects")?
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
        require(initial == fence(&s.db)?, CONFLICT)?;
        replace(&path.join("reeflat.json"), &g.sealed(s.secrets.as_ref())?)?;
        stage.keep = true;
        s.db = db;
        s.folder = folder;
        s.g = g;
        s.identities = identities;
        s.changed();
        s.check()?;
        Ok(events)
    }
}
