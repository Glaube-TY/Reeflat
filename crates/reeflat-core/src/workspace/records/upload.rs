use super::*;
pub const OBJECT_BLOCK: usize = 512 << 10;
pub const FRAME: usize = 8192;
pub fn decode_frame(raw: &str) -> Result<Vec<u8>> {
    require(raw.len() <= FRAME.div_ceil(3) * 4, INVALID_FACT)?;
    let bytes = STANDARD.decode(raw).map_err(|_| INVALID_FACT)?;
    require(!bytes.is_empty() && bytes.len() <= FRAME, INVALID_FACT)?;
    Ok(bytes)
}
pub(super) fn sum(prefix: &Sha256) -> String {
    prefix
        .clone()
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
impl Replica<'_> {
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
        Upload {
            base: &stores.path,
            runtime: &stores.db[3],
            t,
            m,
            key: &key,
            prefixes: None,
        }
        .append(offset, source, || (self.authorize)(&self.hello))
    }
}
pub(super) struct Upload<'a> {
    pub base: &'a Path,
    pub runtime: &'a Connection,
    pub t: &'a Transaction,
    pub m: &'a Manifest,
    pub key: &'a str,
    pub prefixes: Option<&'a Mutex<Map<Sha256>>>,
}
impl Upload<'_> {
    pub fn append(
        &self,
        offset: i64,
        mut source: impl Read,
        authorize: impl Fn() -> bool,
    ) -> Result<i64> {
        let Self {
            base,
            runtime,
            t,
            m,
            key,
            prefixes,
        } = *self;
        m.validate().map_err(Error)?;
        require(m.bytes > 0, INVALID_FACT)?;
        let target = base.join("files/.platform/attachments").join(&m.sha256);
        let stage = format!(
            "files/.platform/attachment-staging/{}",
            digest(format!("{key}{}", m.object_id))
        );
        let path = base.join(&stage);
        for p in [&path, &target] {
            backup::ensure_dir(p.parent().ok_or(UNSAFE)?)?
        }
        if present(&target)? {
            require(
                recovery::hash_file(&target)? == (m.bytes as u64, m.sha256.clone()),
                BAD,
            )?;
            return Ok(m.bytes);
        }
        let request = format!("{}/{}", t.request, m.object_id);
        let reserved:i64=runtime.query_row("SELECT CASE WHEN count(*)>=16 THEN 268435456 ELSE coalesce(sum(bytes),0) END FROM sparse_uploads WHERE request<>? AND received<bytes",[&request],|r|r.get(0))?;
        require(reserved + m.bytes <= 256 << 20, LARGE)?;
        let mut used = reserved + m.bytes;
        for p in entries(target.parent().ok_or(UNSAFE)?)? {
            used += open_file(&p)?.metadata()?.len() as i64;
            require(used <= 8 << 30, LARGE)?
        }
        runtime.execute(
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
        let (mut count, expected): (i64, String) = runtime
            .query_row(
                "SELECT received,prefix_hash FROM sparse_uploads WHERE request=? AND stage=?",
                params![request, stage],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(REUSE)?;
        require(count == offset, Error(f::BASIS))?;
        let parent = Pin::new(path.parent().ok_or(UNSAFE)?)?;
        let destination = Pin::new(target.parent().ok_or(UNSAFE)?)?;
        if count == 0 && !present(&path)? {
            write_new(&path, &[])?
        }
        let mut input = open_file(&path)?;
        let original = identity(&input)?;
        let cached = prefixes
            .and_then(|cache| cache.lock().unwrap().remove(&request))
            .filter(|p| sum(p) == expected);
        let resume = cached.is_some();
        let mut prefix = cached.unwrap_or_default();
        let mut buffer = vec![
            0;
            if prefixes.is_some() {
                FRAME
            } else {
                OBJECT_BLOCK
            }
        ];
        let mut left = if resume { 0 } else { count as usize };
        while left > 0 {
            let n = left.min(buffer.len());
            input.read_exact(&mut buffer[..n])?;
            prefix.update(&buffer[..n]);
            left -= n
        }
        require(sum(&prefix) == expected, BAD)?;
        let mut file = File::options().write(true).open(&path)?;
        require(original == identity(&file)?, UNSAFE)?;
        file.set_len(count as u64)?;
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(count as u64))?;
        let mut saved = count;
        loop {
            let limit = buffer.len().min((m.bytes - count + 1) as usize);
            let n = source.read(&mut buffer[..limit])?;
            require(count + n as i64 <= m.bytes, LARGE)?;
            if n != 0 {
                file.write_all(&buffer[..n])?;
                prefix.update(&buffer[..n]);
                count += n as i64
            }
            if n == 0 || count - saved >= OBJECT_BLOCK as i64 && count < m.bytes {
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
                    fs::rename(&path, &target)?;
                    destination.sync()?;
                }
                runtime.execute(
                    "UPDATE sparse_uploads SET received=?,prefix_hash=?,lease=? WHERE request=?",
                    params![count, hash, now() + 86400, request],
                )?;
                if n == 0 || count == m.bytes {
                    if count < m.bytes
                        && let Some(cache) = prefixes
                    {
                        let mut cache = cache.lock().unwrap();
                        if cache.len() >= 16 {
                            cache.clear()
                        }
                        cache.insert(request, prefix);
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
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        let db = &stores.db[1];
        let runtime = &stores.db[3];
        let mut referenced = Map::new();
        let mut stmt = db.prepare("SELECT sha256,bytes FROM sparse_objects")?;
        for pair in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (key, size) = pair?;
            require(valid_digest(&key) && (0..=64 << 20).contains(&size), BAD)?;
            referenced.insert(key, size);
        }
        let mut stmt=db.prepare("SELECT envelope FROM sparse_journal UNION ALL SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key GLOB 'sparse-review:*'")?;
        for raw in stmt.query_map([], |r| r.get::<_, String>(0))? {
            let e = Envelope::decode(raw?.as_bytes())?;
            for manifest in e
                .transaction
                .operations
                .into_iter()
                .filter_map(|o| o.manifest)
            {
                manifest.validate().map_err(Error)?;
                require(
                    referenced
                        .insert(manifest.sha256, manifest.bytes)
                        .is_none_or(|n| n == manifest.bytes),
                    BAD,
                )?
            }
        }
        let mut stmt = runtime.prepare("SELECT request,sha256,stage,lease FROM sparse_uploads")?;
        let mut rows = stmt.query([])?;
        let mut stale = Map::new();
        while let Some(r) = rows.next()? {
            let key: String = r.get(1)?;
            let path: String = r.get(2)?;
            require(
                valid_digest(&key)
                    && path
                        .strip_prefix("files/.platform/attachment-staging/")
                        .is_some_and(valid_digest),
                BAD,
            )?;
            if r.get::<_, i64>(3)? >= now() || check(&key)? != Retention::default() {
                referenced.insert(key, 0);
            } else {
                stale.insert(r.get::<_, String>(0)?, path);
            }
        }
        drop(rows);
        drop(stmt);
        for (request, stage) in stale {
            let path = stores.path.join(stage);
            if present(&path)? {
                open_file(&path)?;
                fs::remove_file(&path)?
            }
            runtime.execute("DELETE FROM sparse_uploads WHERE request=?", [request])?;
        }
        let base = stores.path.join("files/.platform/attachments");
        if !present(&base)? {
            return Ok(0);
        }
        let pin = Pin::new(&base)?;
        let mut removed = 0;
        for path in entries(&base)? {
            let key = path.file_name().and_then(|v| v.to_str()).ok_or(UNSAFE)?;
            if !valid_digest(key)
                || referenced.contains_key(key)
                || check(key)? != Retention::default()
            {
                continue;
            }
            require(recovery::hash_file(&path)?.1 == key, BAD)?;
            pin.verify()?;
            fs::remove_file(path)?;
            removed += 1
        }
        pin.sync()?;
        Ok(removed)
    }
}
