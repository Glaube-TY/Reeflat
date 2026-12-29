use super::*;
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::time::Instant;

struct Seal {
    key: [u8; 32],
    revisions: Value,
}
fn seal(db: &Connection, c: &Control) -> Result<Option<Seal>> {
    let row=db.query_row("SELECT signing_key,revisions FROM document_seals WHERE object_id=? AND version_id=? AND size=? AND content_hash=?",params![c.object,c.version,c.size,c.content_hash],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,String>(1)?))).optional()?;
    Ok(row.and_then(|(secret, text)| {
        Some(Seal {
            key: secret.try_into().ok()?,
            revisions: serde_json::from_str(&text).ok()?,
        })
    }))
}
pub(in crate::workspace::records::session::files) fn extend_revisions(
    db: &Connection,
    c: &Control,
    info: &mut Value,
) -> Result<()> {
    if let Some(proof) = seal(db, c)? {
        merge(info, &proof.revisions)?
    }
    Ok(())
}
fn merge(info: &mut Value, revisions: &Value) -> Result<()> {
    for field in ["bodyRevision", "metadataRevision"] {
        if let Some(value) = revisions.get(field) {
            require(value.as_str().is_some_and(valid_digest), BAD)?;
            info[field] = value.clone();
        }
    }
    Ok(())
}
struct Revisions {
    metadata: Context,
    line: Context,
    prefix: Vec<u8>,
    line_size: u64,
    has_metadata: bool,
    body: Option<Context>,
    enabled: bool,
    starting: bool,
}
impl Revisions {
    fn new(c: &Control) -> Self {
        Self {
            metadata: Context::new(&SHA256),
            line: Context::new(&SHA256),
            prefix: Vec::new(),
            line_size: 0,
            has_metadata: false,
            body: None,
            enabled: c.module_key == "notes" && c.extension == "md",
            starting: true,
        }
    }
    fn update(&mut self, mut window: &[u8]) {
        if !self.enabled {
            return;
        }
        if self.starting {
            let Some(rest) = window
                .strip_prefix(b"\xef\xbb\xbf")
                .unwrap_or(window)
                .strip_prefix(b"---\n")
            else {
                self.enabled = false;
                return;
            };
            self.starting = false;
            window = rest;
        }
        while !window.is_empty() {
            if let Some(body) = &mut self.body {
                body.update(window);
                return;
            }
            let boundary = window.iter().position(|b| *b == b'\n');
            let bytes = &window[..boundary.unwrap_or(window.len())];
            self.line.update(bytes);
            self.line_size += bytes.len() as u64;
            for &byte in bytes {
                if self.prefix.len() >= 10 {
                    break;
                }
                if !self.prefix.is_empty() || !byte.is_ascii_whitespace() {
                    self.prefix.push(byte)
                }
            }
            let Some(index) = boundary else { return };
            window = &window[index + 1..];
            if self.line_size == 3 && self.prefix == b"---" {
                self.body = Some(Context::new(&SHA256));
                continue;
            }
            if self.prefix != b"\"updated\":" {
                self.metadata = self.line.clone();
                self.has_metadata = true;
            }
            self.line = self.metadata.clone();
            if self.has_metadata {
                self.line.update(b"\n")
            }
            self.prefix.clear();
            self.line_size = 0;
        }
    }
    fn finish(self) -> Value {
        match self.body {
            Some(body) => {
                json!({"bodyRevision":hex_digest(body),"metadataRevision":hex_digest(self.metadata)})
            }
            None => json!({}),
        }
    }
}
fn signatures(base: &Path, c: &Control) -> PathBuf {
    base.join("files/.platform/document-seals").join(&c.object)
}
fn binding(key: &[u8], c: &Control) -> hmac::Context {
    let mut context = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
    for part in [&c.object, &c.version, &c.content_hash] {
        context.update(part.as_bytes())
    }
    context.update(&c.size.to_be_bytes());
    context
}
fn signature(mut context: hmac::Context, block: u64, bytes: &[u8]) -> hmac::Tag {
    context.update(&block.to_be_bytes());
    context.update(bytes);
    context.sign()
}
impl Session<'_> {
    pub(super) fn scan_document(
        &self,
        base: &Path,
        c: &Control,
        path: &Path,
        mut destination: impl Write,
        write: bool,
    ) -> Result<Identity> {
        let mut input = open_file(path)?;
        let initial = input.metadata()?;
        let witness = identity(&input)?;
        require(initial.len() == c.size, MISMATCH)?;
        let mut key = [0; 32];
        SystemRandom::new().fill(&mut key).map_err(|_| UNKNOWN)?;
        let context = binding(&key, c);
        let stage = Staging::new(&base.join("files/.platform"))?;
        let name = stage.path.join("segments");
        let mut table = File::create_new(&name)?;
        let mut buffer = vec![0; BLOCK];
        let mut hash = Context::new(&SHA256);
        let mut revisions = Revisions::new(c);
        let mut remaining = c.size;
        for block in 0..c.size.div_ceil(BLOCK as u64) {
            self.check(write)?;
            let n = remaining.min(BLOCK as u64) as usize;
            input.read_exact(&mut buffer[..n]).map_err(|_| MISMATCH)?;
            let window = &buffer[..n];
            destination.write_all(window)?;
            hash.update(window);
            revisions.update(window);
            table.write_all(signature(context.clone(), block, window).as_ref())?;
            remaining -= n as u64;
            #[cfg(test)]
            file_cache::measure(|w| w.seal_bytes += n);
        }
        require(
            hex_digest(hash) == c.content_hash
                && file_id(path)? == witness
                && initial.modified()? == input.metadata()?.modified()?
                && input.metadata()?.len() == c.size,
            MISMATCH,
        )?;
        table.sync_all()?;
        drop(table);
        let target = signatures(base, c);
        let folder = target.parent().ok_or(UNSAFE)?;
        backup::ensure_dir(folder)?;
        let pin = Pin::new(folder)?;
        let raw = canonical(&revisions.finish())?;
        self.locked(base, write, |s| {
            pin.verify()?;
            if present(&target)? {
                open_file(&target)?;
            }
            fs::rename(name, target)?;
            pin.sync()?;
            s.db[3].execute(
                "INSERT OR REPLACE INTO document_seals VALUES(?,?,?,?,?,?)",
                params![c.object, c.version, c.size, c.content_hash, key, raw],
            )?;
            Ok(())
        })?;
        Ok(witness)
    }

    fn verified_window(
        &self,
        base: &Path,
        c: &Control,
        path: &Path,
        v: &Value,
        info: &mut Value,
        writer: bool,
    ) -> Result<()> {
        let offset = number(v, "offset") as u64;
        require(offset <= c.size, ARG)?;
        let mut input = open_file(path)?;
        let witness = identity(&input)?;
        require(input.metadata()?.len() == c.size, MISMATCH)?;
        let start = offset / (BLOCK as u64);
        let limit = c.size.min(offset.checked_add(FRAME as u64).ok_or(ARG)?);
        let end = limit.div_ceil(BLOCK as u64);
        let mut bytes = Vec::with_capacity(FRAME);
        for attempt in 0..2 {
            let seal = self.locked(base, false, |s| seal(&s.db[3], c))?;
            let table = signatures(base, c);
            let verified = if let Some(seal) = seal
                && present(&table)?
            {
                let mut tags = open_file(&table)?;
                let context = binding(&seal.key, c);
                let mut segment = vec![0; BLOCK];
                bytes.clear();
                input.seek(SeekFrom::Start(start * BLOCK as u64))?;
                tags.seek(SeekFrom::Start(start.checked_mul(32).ok_or(BAD)?))?;
                let mut valid = tags.metadata()?.len() == c.size.div_ceil(BLOCK as u64) * 32;
                for index in start..end {
                    let position = index * BLOCK as u64;
                    let n = (c.size - position).min(BLOCK as u64) as usize;
                    let mut tag = [0; 32];
                    input.read_exact(&mut segment[..n]).map_err(|_| MISMATCH)?;
                    #[cfg(test)]
                    file_cache::measure(|work| {
                        work.read_hash_bytes += n;
                        work.object_reads += 1;
                    });
                    if tags.read_exact(&mut tag).is_err()
                        || signature(context.clone(), index, &segment[..n]).as_ref() != tag
                    {
                        valid = false;
                        break;
                    }
                    let begin = offset.saturating_sub(position) as usize;
                    let count = (limit - position).min(n as u64) as usize;
                    bytes.extend_from_slice(&segment[begin..count]);
                }
                if valid {
                    merge(info, &seal.revisions)?
                }
                valid
            } else {
                false
            };
            if verified {
                break;
            }
            require(attempt == 0, MISMATCH)?;
            self.scan_document(base, c, path, std::io::sink(), writer)?;
        }
        require(
            witness == file_id(path)?
                && input.metadata()?.len() == c.size
                && bytes.len() as u64 == limit - offset,
            MISMATCH,
        )?;
        if v["encoding"] == "utf8"
            && let Err(error) = std::str::from_utf8(&bytes)
        {
            require(
                error.error_len().is_none() && limit < c.size && error.valid_up_to() > 0,
                ARG,
            )?;
            bytes.truncate(error.valid_up_to());
        }
        let mut local = v.clone();
        local["offset"] = json!(0);
        chunk(
            info,
            &bytes,
            std::str::from_utf8(&bytes).ok(),
            &local,
            true,
            false,
        )?;
        let taken = info["nextOffset"].as_u64().unwrap_or(bytes.len() as u64);
        let next = offset.checked_add(taken).ok_or(ARG)?;
        let position = |n: u64| {
            if v["offset"].is_string() {
                json!(n.to_string())
            } else {
                quantity(n)
            }
        };
        info["offset"] = position(offset);
        info["nextOffset"] = if next < c.size {
            position(next)
        } else {
            Value::Null
        };
        Ok(())
    }
    fn range_access(
        &self,
        s: &Stores,
        c: &Control,
        op: &str,
        v: &Value,
        generation: &str,
    ) -> Result<String> {
        require(s.g.generation == generation, DENY)?;
        let current = self.current_file(s, &c.file)?.ok_or(MISS)?;
        let proof = if op == "files.conflicts.read" {
            require(self.conflict_target(s, v)?.0.value() == c.value(), CONFLICT)?;
            v["fingerprint"].clone()
        } else {
            require(c.content_deleted == (v["deleted"] == true), MISS)?;
            if v.get("revision").is_none()
                || c.mime.as_deref() == Some("application/json") && c.expected_state.is_none()
            {
                require(current.version == c.version, MISS)?
            }
            require(
                self.file_version(s, &c.file, Some(c.revision()))?.value() == c.value(),
                CONFLICT,
            )?;
            if self.has_conflict(s, &c.file)? {
                self.conflict_fingerprint(s, &current)?.into()
            } else {
                Value::Null
            }
        };
        Ok(digest(canonical(&json!([
            generation,
            self.installation,
            self.module,
            c.file,
            c.object,
            c.version,
            c.content_hash,
            c.size,
            op,
            v["deleted"],
            v["base"],
            proof,
            current.version,
            current.content_deleted
        ]))?))
    }
    pub(super) fn document_range(
        &self,
        base: &Path,
        generation: &str,
        c: Control,
        remote: Option<PathBuf>,
        op: &str,
        v: &Value,
    ) -> Result<Value> {
        self.file_reader.get_or_init(|| self.root.file_reader());
        let scope = self.locked(base, false, |s| self.range_access(s, &c, op, v, generation))?;
        let ticket = if let Some(key) = v["readTicket"].as_str() {
            let mut pool = self.root.file_cache.lock().unwrap();
            pool.expire();
            require(
                pool.ranges.get(key).is_some_and(|(owner, prior, _)| {
                    owner == &self.installation && prior == &scope
                }),
                DENY,
            )?;
            key.to_owned()
        } else {
            id()?
        };
        let mut info = c.metadata();
        let path = remote.unwrap_or_else(|| base.join("files").join(c.relative_object()));
        self.verified_window(base, &c, &path, v, &mut info, false)?;
        self.locked(base, false, |s| {
            require(
                self.range_access(s, &c, op, v, generation)? == scope,
                CONFLICT,
            )?;
            let mut pool = self.root.file_cache.lock().unwrap();
            pool.expire();
            if v["readTicket"].is_string() {
                require(pool.ranges.contains_key(&ticket), DENY)?
            }
            if pool.ranges.len() >= 128
                && !pool.ranges.contains_key(&ticket)
                && let Some(key) = pool
                    .ranges
                    .iter()
                    .min_by_key(|(_, (_, _, t))| *t)
                    .map(|(key, _)| key.clone())
            {
                pool.ranges.remove(&key);
            }
            pool.ranges.insert(
                ticket.clone(),
                (self.installation.clone(), scope, Instant::now()),
            );
            Ok(())
        })?;
        info["readTicket"] = json!(ticket);
        Ok(info)
    }
    pub(super) fn draft_range(&self, base: &Path, stage: &Stage, v: &Value) -> Result<Value> {
        self.check(false)?;
        let path = stage.source(base)?;
        if open_file(&path)?.metadata()?.len() != stage.received {
            let _ = self.stage_prefix(base, stage)?;
        }
        let mut info = stage.progress();
        self.verified_window(base, &stage.control, &path, v, &mut info, true)?;
        self.locked(base, false, |s| self.parent(s, stage))?;
        Ok(info)
    }
}
