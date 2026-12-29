use super::*;
pub const OBJECT_BLOCK: usize = 512 << 10;
pub const FRAME: usize = 8192;
pub fn decode_frame(raw: &str) -> Result<Vec<u8>> {
    require(raw.len() <= FRAME.div_ceil(3) * 4, INVALID_FACT)?;
    let bytes = STANDARD.decode(raw).map_err(|_| INVALID_FACT)?;
    require(!bytes.is_empty() && bytes.len() <= FRAME, INVALID_FACT)?;
    Ok(bytes)
}
type StreamHash = ring::digest::Context;
fn sum(prefix: &StreamHash) -> String {
    attachments::hex_digest(prefix.clone())
}
mod reservations;
#[cfg(test)]
mod tests;

struct StagedPrefix<'a> {
    file: &'a File,
    durable: u64,
    writing: bool,
}

impl Drop for StagedPrefix<'_> {
    fn drop(&mut self) {
        if self.writing {
            let _ = self.file.set_len(self.durable);
        }
    }
}

#[derive(Default)]
pub(in crate::workspace) struct SparseCache {
    verified: BTreeSet<(String, String, u64)>,
    prefixes: BTreeMap<(String, String), StreamHash>,
}

pub(super) struct VerifiedObject {
    input: File,
    path: PathBuf,
    parent: Pin,
    placement: String,
    size: u64,
}

impl VerifiedObject {
    pub(super) fn check(&self) -> Result<()> {
        require(
            self.input.metadata()?.len() == self.size
                && identity(&self.input)? == file_id(&self.path)?
                && self.parent.placement_key(&self.path)? == self.placement,
            BAD,
        )
    }

    pub(super) fn frame(&mut self, offset: u64) -> Result<Vec<u8>> {
        std::io::Seek::seek(&mut self.input, std::io::SeekFrom::Start(offset))?;
        let mut chunk = vec![0; (self.size - offset).min(FRAME as u64) as usize];
        self.input.read_exact(&mut chunk)?;
        self.check()?;
        Ok(chunk)
    }
}

impl Root {
    pub(super) fn sparse_object(
        &self,
        path: PathBuf,
        hash: &str,
        size: u64,
    ) -> Result<VerifiedObject> {
        let parent = Pin::new(path.parent().ok_or(UNSAFE)?)?;
        let placement = parent.placement_key(&path)?;
        let input = open_file(&path)?;
        input.try_lock_shared().map_err(|_| IN_USE)?;
        let key = (hash.to_owned(), placement.clone(), size);
        let mut object = VerifiedObject {
            input,
            path,
            parent,
            placement,
            size,
        };
        object.check()?;
        if !self.sparse_cache.lock().unwrap().verified.contains(&key) {
            let (length, digest) = recovery::hash_input(&mut object.input)?;
            require(length == size && digest == hash, BAD)?;
            object.check()?;
            let mut cache = self.sparse_cache.lock().unwrap();
            if cache.verified.len() >= 128 {
                cache.verified.pop_first();
            }
            cache.verified.insert(key);
        }
        Ok(object)
    }
}
impl Replica<'_> {
    pub(super) fn verified_stores(
        &self,
        entries: &[Envelope],
        binding: &str,
    ) -> Result<std::sync::MutexGuard<'_, Stores>> {
        let check_binding = |stores: &Stores| -> Result<()> {
            stores.check()?;
            require(
                (self.authorize)(&self.hello)
                    && stores.db[1]
                        .prepare_cached("SELECT 1 FROM sparse_replica WHERE binding=?")?
                        .exists([binding])?,
                ACCESS,
            )
        };
        let stores = self.root.inner.lock().unwrap();
        check_binding(&stores)?;
        let generation = stores.g.clone();
        let base = stores.path.join("files/.platform/attachments");
        drop(stores);
        let mut verified = BTreeMap::<String, (String, u64)>::new();
        for envelope in entries {
            self.verify(envelope)?;
            for manifest in envelope
                .transaction
                .operations
                .iter()
                .filter_map(|op| op.manifest.as_ref())
            {
                let hash = &manifest.sha256;
                require(valid_digest(hash) && manifest.bytes > 0, INVALID_FACT)?;
                let size = manifest.bytes as u64;
                if let Some((_, length)) = verified.get(hash) {
                    require(*length == size, BAD)?;
                } else {
                    let object = self.root.sparse_object(base.join(hash), hash, size)?;
                    verified.insert(hash.clone(), (object.placement, size));
                }
            }
        }
        let stores = self.root.inner.lock().unwrap();
        check_binding(&stores)?;
        require(stores.g == generation, CHANGED)?;
        if !verified.is_empty() {
            let parent = Pin::new(&base)?;
            for (hash, (placement, size)) in verified {
                let path = base.join(hash);
                require(
                    parent.placement_key(&path)? == placement
                        && open_file(&path)?.metadata()?.len() == size,
                    CHANGED,
                )?;
            }
        }
        Ok(stores)
    }

    pub fn upload(
        &self,
        e: &Envelope,
        index: usize,
        offset: i64,
        source: impl Read,
    ) -> Result<i64> {
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let key = self.verify(e)?;
        require(
            (self.authorize)(&self.hello)
                && stores.db[1]
                    .prepare("SELECT 1 FROM sparse_replica WHERE binding=?")?
                    .exists([&self.binding])?,
            ACCESS,
        )?;
        let t = &e.transaction;
        let m = t
            .operations
            .get(index)
            .and_then(|o| o.manifest.as_ref())
            .ok_or(INVALID_FACT)?;
        let base = stores.path.clone();
        let generation = stores.g.clone();
        drop(stores);
        Upload {
            base: &base,
            root: self.root,
            generation: &generation,
            t,
            m,
            key: &key,
            frame: OBJECT_BLOCK,
        }
        .append(offset, source, || (self.authorize)(&self.hello))
    }
}
pub(super) struct Upload<'a> {
    pub base: &'a Path,
    pub root: &'a Root,
    pub generation: &'a Generation,
    pub t: &'a Transaction,
    pub m: &'a Manifest,
    pub key: &'a str,
    pub frame: usize,
}
fn ensure_capacity(runtime: &Connection, request: &str, outstanding: i64, free: u64) -> Result<()> {
    let mut remaining = free
        .checked_sub(64 << 20)
        .ok_or(Error("insufficient_storage"))?;
    let mut documents = runtime.prepare_cached("SELECT reserved FROM document_stages")?;
    for reserved in documents.query_map([], |row| row.get::<_, u64>(0))? {
        remaining = remaining
            .checked_sub(reserved?)
            .ok_or(Error("insufficient_storage"))?;
    }
    let mut reserved = runtime.prepare_cached(
        "SELECT bytes-received FROM sparse_uploads WHERE request<>? AND received<bytes LIMIT 16",
    )?;
    for (index, item) in reserved
        .query_map([request], |row| row.get::<_, i64>(0))?
        .enumerate()
    {
        require(index < 15, Error("busy"))?;
        remaining = remaining
            .checked_sub(u64::try_from(item?).map_err(|_| BAD)?)
            .ok_or(Error("insufficient_storage"))?;
    }
    require(
        u64::try_from(outstanding).map_err(|_| INVALID_FACT)? <= remaining,
        Error("insufficient_storage"),
    )
}

pub(super) fn finish(runtime: &Connection, request: &str, manifest: &Manifest) -> Result<()> {
    runtime.execute("DELETE FROM sparse_uploads WHERE request=? AND object_id=? AND sha256=? AND bytes=? AND received=bytes",params![format!("{request}/{}",manifest.object_id),manifest.object_id,manifest.sha256,manifest.bytes])?;
    Ok(())
}

impl Upload<'_> {
    pub(super) fn stage(&self) -> String {
        format!(
            "files/.platform/attachment-staging/{}",
            digest(format!("{}{}", self.key, self.m.object_id))
        )
    }

    pub(super) fn progress(&self, runtime: &Connection) -> Result<Option<i64>> {
        let row = runtime
            .query_row(
                "SELECT received,stage,subject,dataset FROM sparse_uploads WHERE request=?",
                [format!("{}/{}", self.t.request, self.m.object_id)],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;
        if let Some((received, stage, subject, dataset)) = row {
            require(
                stage == self.stage() && subject == self.t.author && dataset == self.t.dataset,
                REUSE,
            )?;
            return Ok(Some(received));
        }
        Ok(None)
    }

    fn acknowledge(&self, previous: i64, count: i64, hash: &str) -> Result<()> {
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        require(stores.g == *self.generation, CHANGED)?;
        require(stores.db[3].execute(
            "UPDATE sparse_uploads SET received=?,prefix_hash=?,lease=? WHERE request=? AND stage=? AND received=?",
            params![count, hash, now() + 86400, format!("{}/{}",self.t.request,self.m.object_id),self.stage(),previous],
        )?==1, CHANGED)
    }

    pub fn append(
        &self,
        offset: i64,
        mut source: impl Read,
        authorize: impl Fn() -> bool,
    ) -> Result<i64> {
        let Self {
            base,
            t,
            m,
            root,
            generation,
            frame,
            ..
        } = *self;
        m.validate().map_err(Error)?;
        require(m.bytes > 0 && (0..=m.bytes).contains(&offset), INVALID_FACT)?;
        let _stream = root.sparse_writer.lock().unwrap();
        let target = base.join("files/.platform/attachments").join(&m.sha256);
        let stage = self.stage();
        let path = base.join(&stage);
        for p in [&path, &target] {
            backup::ensure_dir(p.parent().ok_or(UNSAFE)?)?
        }
        let request = format!("{}/{}", t.request, m.object_id);
        let stores = root.inner.lock().unwrap();
        stores.check()?;
        require(stores.g == *generation && authorize(), ACCESS)?;
        let exists = present(&target)?;
        let reserve = stores.db[3].unchecked_transaction()?;
        if !exists {
            ensure_capacity(
                &reserve,
                &request,
                m.bytes - offset,
                snapshots::available(base)?.1,
            )?;
        }
        reserve.execute(
            "INSERT OR IGNORE INTO sparse_uploads VALUES(?,?,?,?,?,?,?,?,0,?,?,?)",
            params![
                request,
                t.author,
                t.dataset,
                m.attachment_id,
                m.version_id,
                m.object_id,
                m.sha256,
                m.bytes,
                digest([]),
                stage,
                now() + 86400
            ],
        )?;
        let (mut count, expected): (i64, String) = reserve
            .query_row(
                "SELECT received,prefix_hash FROM sparse_uploads WHERE request=? AND stage=? AND subject=? AND dataset=? AND sha256=? AND bytes=?",
                params![request, stage,t.author,t.dataset,m.sha256,m.bytes],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(REUSE)?;
        require(exists || count == offset, Error(f::BASIS))?;
        reserve.commit()?;
        drop(stores);
        if exists {
            let ready = root.sparse_object(target, &m.sha256, m.bytes as u64)?;
            require(authorize(), ACCESS)?;
            ready.check()?;
            self.acknowledge(count, m.bytes, &m.sha256)?;
            return Ok(m.bytes);
        }
        let parent = Pin::new(path.parent().ok_or(UNSAFE)?)?;
        let destination = Pin::new(target.parent().ok_or(UNSAFE)?)?;
        if count == 0 && !present(&path)? {
            write_new(&path, &[])?
        }
        let mut input = open_file(&path)?;
        let original = identity(&input)?;
        let placement = parent.placement_key(&path)?;
        let cached = root
            .sparse_cache
            .lock()
            .unwrap()
            .prefixes
            .remove(&(request.clone(), placement.clone()))
            .filter(|prefix| sum(prefix) == expected);
        let resume = cached.is_some();
        let mut prefix = cached.unwrap_or_else(|| StreamHash::new(&ring::digest::SHA256));
        let mut buffer = vec![
            0;
            if count > 0 && !resume {
                OBJECT_BLOCK
            } else {
                frame
            }
        ];
        let mut left = if resume { 0 } else { count as u64 };
        require(input.metadata()?.len() >= count as u64, BAD)?;
        while left > 0 {
            let n = left.min(buffer.len() as u64) as usize;
            input.read_exact(&mut buffer[..n])?;
            prefix.update(&buffer[..n]);
            left -= n as u64
        }
        require(sum(&prefix) == expected, BAD)?;
        require(parent.placement_key(&path)? == placement, BAD)?;
        let mut file = File::options().write(true).open(&path)?;
        require(original == identity(&file)?, UNSAFE)?;
        if file.metadata()?.len() != count as u64 {
            file.set_len(count as u64)?;
        }
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(count as u64))?;
        let mut saved = count;
        let mut tail = StagedPrefix {
            file: &file,
            durable: count as u64,
            writing: false,
        };
        loop {
            let limit = ((m.bytes - count) as u64 + 1).min(buffer.len() as u64) as usize;
            let n = source.read(&mut buffer[..limit])?;
            require(n as i64 <= m.bytes - count, LARGE)?;
            if n != 0 {
                tail.writing = true;
                (&file).write_all(&buffer[..n])?;
                prefix.update(&buffer[..n]);
                count += n as i64
            }
            if n == 0 || count - saved >= 16 << 20 && count < m.bytes {
                file.sync_all()?;
                parent.verify()?;
                require(authorize(), ACCESS)?;
                let hash = sum(&prefix);
                if count == m.bytes {
                    require(
                        hash == m.sha256
                            && file_id(&path)? == original
                            && (!resume
                                || recovery::hash_file(&path)? == (count as u64, hash.clone())),
                        BAD,
                    )?;
                    destination.verify()?;
                    ancestry(&target)?;
                    require(!present(&target)?, UNSAFE)?;
                    move_private(&path, &target)?;
                    tail.writing = false;
                    destination.sync()?;
                }
                self.acknowledge(saved, count, &hash)?;
                tail.durable = count as u64;
                tail.writing = false;
                if n == 0 || count == m.bytes {
                    if count < m.bytes {
                        drop(tail);
                        drop(file);
                        require(file_id(&path)? == original, BAD)?;
                        let placement = parent.placement_key(&path)?;
                        let mut cache = root.sparse_cache.lock().unwrap();
                        if cache.prefixes.len() >= 16 {
                            cache.prefixes.pop_first();
                        }
                        cache.prefixes.insert((request, placement), prefix);
                    }
                    return Ok(count);
                }
                saved = count;
            }
        }
    }
}
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct Retention {
    pub offline: bool,
    pub snapshot: bool,
    pub pending: bool,
}
impl Root {
    pub fn collect_sparse_objects(
        &self,
        check: impl Fn(&str) -> Result<Retention>,
    ) -> Result<usize> {
        let result = self.maintain(true, now(), std::time::Instant::now(), |key| {
            Ok(!valid_digest(key) || check(key)? != Retention::default())
        })?;
        Ok(result["removed"].as_u64().ok_or(BAD)? as usize)
    }
}
