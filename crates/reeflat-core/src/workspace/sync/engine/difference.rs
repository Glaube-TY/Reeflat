use super::*;
use std::io::{BufRead, BufReader, BufWriter, Seek, SeekFrom};
use zip::{ZipWriter, write::SimpleFileOptions};

const STAGED: &str = "database/sync-differences";
const ACCEPTED: &str = "files/.platform/sync-differences";
const FORMAT: &str = "offline-difference-stream-v2";
const ENTRIES: [&str; 3] = [
    "difference_payload.bin",
    "difference_requests.ndjson",
    "difference_seal.json",
];
const CHUNK: usize = 8192;
const LINE: usize = MAX_BATCH * 2;

#[derive(Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Counts {
    request_bytes: u64,
    requests: u64,
    drafts: u64,
    objects: u64,
    object_bytes: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Header {
    format: String,
    space_id: String,
    epoch: String,
    device_id: String,
    decision_id: String,
    after: Sequence,
    index_sha256: String,
    index_bytes: u64,
    counts: Counts,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Seal {
    header: Header,
    signature: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Record {
    Request {
        id: String,
        status: String,
        sequence: Option<Sequence>,
        original: String,
    },
    Draft {
        fields: Value,
        content: Option<Blob>,
    },
}

fn message(header: &Header) -> Result<Vec<u8>> {
    Ok(format!(
        "reeflat-workspace-sync:2:{FORMAT}\n{}",
        digest(serde_json::to_vec(&serde_json::to_value(header)?)?)
    )
    .into_bytes())
}

fn array(v: &Value) -> Result<&[Value]> {
    if v.is_null() {
        Ok(&[])
    } else {
        v.as_array().map(Vec::as_slice).ok_or(BAD)
    }
}
struct Contents {
    index: Connection,
    counts: Counts,
    stage: Staging,
}
impl Contents {
    fn new(parent: &Path) -> Result<Self> {
        backup::ensure_dir(parent)?;
        let stage = Staging::new(parent)?;
        let index = Connection::open(stage.path.join("references.sqlite"))?;
        index.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA cache_size=-2048;
            CREATE TABLE requests(id TEXT PRIMARY KEY, body_hash TEXT NOT NULL) WITHOUT ROWID;
            CREATE TABLE objects(hash TEXT PRIMARY KEY, bytes INTEGER NOT NULL, draft TEXT NOT NULL) WITHOUT ROWID; BEGIN")?;
        Ok(Self {
            index,
            counts: Counts::default(),
            stage,
        })
    }
    fn record(&mut self, blob: &Blob, draft: &str) -> Result<()> {
        require(hash_valid(&blob.sha256) && blob.bytes.0 >= 0, BAD)?;
        let updated = self
            .index
            .prepare_cached("INSERT INTO objects VALUES(?,?,?) ON CONFLICT(hash) DO NOTHING")?
            .execute(params![blob.sha256, blob.bytes.0, draft])?;
        if updated == 0 {
            require(
                self.index
                    .prepare_cached("SELECT 1 FROM objects WHERE hash=? AND bytes=?")?
                    .exists(params![blob.sha256, blob.bytes.0])?,
                BAD,
            )?;
        } else {
            self.counts.objects += 1;
            self.counts.object_bytes = self
                .counts
                .object_bytes
                .checked_add(blob.bytes.0 as u64)
                .ok_or(BAD)?;
        }
        Ok(())
    }
    fn request(&mut self, epoch: &str, key: &str, raw: &[u8], hash: &str) -> Result<()> {
        require(
            is_id(key) && raw.len() <= MAX_BATCH && self.counts.drafts == 0,
            BAD,
        )?;
        let batch: Value = serde_json::from_slice(raw)?;
        let units = array(&batch["units"])?;
        require(
            batch["requestId"] == key && batch["epoch"] == epoch && !units.is_empty(),
            BAD,
        )?;
        require(
            self.index
                .prepare_cached("INSERT OR IGNORE INTO requests VALUES(?,?)")?
                .execute([key, hash])?
                == 1,
            CONFLICT,
        )?;
        for unit in units {
            if let Some(blob) = unit["fileResolution"].get("blob") {
                self.record(&serde_json::from_value(blob.clone())?, "")?;
            }
            for change in array(&unit["changes"])? {
                for blob in array(&change["blobs"])? {
                    self.record(&serde_json::from_value(blob.clone())?, "")?;
                }
            }
        }
        self.counts.request_bytes = self
            .counts
            .request_bytes
            .checked_add(raw.len() as u64)
            .ok_or(BAD)?;
        self.counts.requests += 1;
        Ok(())
    }
    fn draft(&mut self, fields: &Value, content: Option<&Blob>) -> Result<()> {
        require(fields.is_object(), BAD)?;
        let external = fields
            .get("payload_json")
            .and_then(Value::as_str)
            .map(serde_json::from_str::<Value>)
            .transpose()?
            .is_some_and(|v| v["kind"] == "plugin-dialog-text" && v["format"] == 2);
        require(external == content.is_some(), BAD)?;
        if let Some(blob) = content {
            let session = text(fields, "session_id");
            require(is_id(session), BAD)?;
            self.record(blob, session)?;
        }
        self.counts.drafts += 1;
        Ok(())
    }
    fn visit(&self, mut copy: impl FnMut(&str, u64, &str) -> Result<()>) -> Result<()> {
        let mut stmt = self
            .index
            .prepare("SELECT hash,bytes,draft FROM objects ORDER BY hash")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let (hash, size, draft): (String, u64, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            copy(&hash, size, &draft)?;
        }
        Ok(())
    }
    fn verify_index(&mut self, mut input: impl Read, header: &Header) -> Result<()> {
        let mut reader = BufReader::new(&mut input);
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        let mut total = 0u64;
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = reader
                .by_ref()
                .take((LINE + 1) as u64)
                .read_until(b'\n', &mut line)?;
            if n == 0 {
                break;
            }
            require(n <= LINE && line.last() == Some(&b'\n'), BAD)?;
            hash.update(&line);
            total = total.checked_add(n as u64).ok_or(BAD)?;
            match serde_json::from_slice::<Record>(&line)? {
                Record::Request { id, original, .. } => {
                    let raw = decode(&original)?;
                    self.request(&header.epoch, &id, &raw, &digest(&raw))?;
                }
                Record::Draft { fields, content } => self.draft(&fields, content.as_ref())?,
            }
        }
        require(
            total == header.index_bytes
                && attachments::hex_digest(hash) == header.index_sha256
                && self.counts == header.counts,
            INTEGRITY,
        )
    }
    fn reconcile(&self, db: &Connection, epoch: &str, device: &str) -> Result<u64> {
        let mut count = self.counts.drafts;
        let mut stmt = self.index.prepare("SELECT id,body_hash FROM requests")?;
        let mut rows = stmt.query([])?;
        let mut lookup=db.prepare("SELECT body_sha256 FROM hub_sync_receipts WHERE writer_id=? AND request_id=? UNION ALL SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?")?;
        let mut save = db.prepare("INSERT INTO plugin_metadata VALUES('platform',?,?)")?;
        while let Some(row) = rows.next()? {
            let request: String = row.get(0)?;
            let hash: String = row.get(1)?;
            let name = format!("sync-return:{epoch}:{device}:{request}");
            let mut previous = lookup.query([device, &request, &name])?;
            let mut seen = false;
            while let Some(old) = previous.next()? {
                require(old.get::<_, String>(0)? == hash, CONFLICT)?;
                seen = true;
            }
            if !seen {
                save.execute([name, hash])?;
                count += 1;
            }
        }
        Ok(count)
    }
}
fn write_record(out: &mut impl Write, row: Record) -> Result<()> {
    let raw = serde_json::to_vec(&row)?;
    require(raw.len() < LINE, BAD)?;
    out.write_all(&raw)?;
    out.write_all(b"\n")?;
    Ok(())
}
fn draft_file(path: &Path, session: &str) -> Result<File> {
    require(is_id(session), BAD)?;
    open_file(&path.join("files/.platform/dialog-drafts").join(session))
}
fn drafts(
    db: &Connection,
    path: &Path,
    contents: &mut Contents,
    out: &mut impl Write,
) -> Result<()> {
    use rusqlite::types::ValueRef;
    for query in [
        "SELECT * FROM editor_recovery_drafts ORDER BY draft_id",
        "SELECT * FROM plugin_dialog_drafts WHERE phase!='delivered' ORDER BY draft_id",
    ] {
        let mut stmt = db.prepare(query)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let mut fields = json!({});
            for (i, name) in row.as_ref().column_names().into_iter().enumerate() {
                fields[name] = match row.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Text(t) => json!(std::str::from_utf8(t).map_err(|_| BAD)?),
                    ValueRef::Blob(b) => json!(STANDARD.encode(b)),
                    ValueRef::Integer(n) => json!(n),
                    ValueRef::Real(n) => json!(n),
                }
            }
            let mut content = None;
            if let Some(payload) = fields["payload_json"].as_str() {
                let descriptor: Value = serde_json::from_str(payload)?;
                if descriptor["kind"] == "plugin-dialog-text" && descriptor["format"] == 2 {
                    let file = draft_file(path, text(&fields, "session_id"))?;
                    let len = file.metadata()?.len();
                    let (size, sha256) = backup::transfer(file, std::io::sink(), len)?;
                    require(size == len, CHANGED)?;
                    content = Some(Blob {
                        bytes: Sequence(i64::try_from(size).map_err(|_| BAD)?),
                        sha256,
                    });
                }
            }
            contents.draft(&fields, content.as_ref())?;
            write_record(out, Record::Draft { fields, content })?;
        }
    }
    Ok(())
}
impl Stores {
    fn difference_path(&self, key: &str, dir: &str) -> Result<PathBuf> {
        require(is_id(key), INVALID)?;
        let path = self.path.join(dir).join(format!("{key}.zip"));
        ancestry(&path)?;
        Ok(path)
    }
    pub(in crate::workspace) fn difference_file(&self, key: &str) -> Result<File> {
        let staged = self.difference_path(key, STAGED)?;
        let file = if present(&staged)? {
            open_file(&staged)?
        } else {
            open_file(&self.difference_path(key, ACCEPTED)?)?
        };
        Ok(file)
    }
    pub(in crate::workspace) fn read_difference(&self, key: &str, offset: u64) -> Result<Value> {
        let mut file = self.difference_file(key)?;
        let size = file.metadata()?.len();
        require(offset < size, INVALID)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut block = vec![0; (size - offset).min(CHUNK as u64) as usize];
        file.read_exact(&mut block)?;
        Ok(json!({"chunk":STANDARD.encode(block),"size":size}))
    }
    pub(in crate::workspace) fn upload_difference(
        &self,
        epoch: &str,
        key: &str,
        offset: u64,
        piece: &[u8],
    ) -> Result<Value> {
        self.check()?;
        let binding = self.sync_binding()?;
        require(
            !self.offline && binding["role"] == "hub" && binding["epoch"] == epoch,
            DENIED,
        )?;
        require(
            !piece.is_empty()
                && piece.len() <= CHUNK
                && offset <= i64::MAX as u64 - piece.len() as u64,
            INVALID,
        )?;
        let new = key.is_empty();
        let key = if new {
            require(offset == 0, INVALID)?;
            self.administrator(epoch)?;
            backup::ensure_dir(&self.path.join(STAGED))?;
            id()?
        } else {
            key.to_owned()
        };
        let path = self.difference_path(&key, STAGED)?;
        if new || (offset >> 24) != ((offset + piece.len() as u64) >> 24) {
            backup::check_space(path.parent().ok_or(BAD)?, piece.len() as u64)?;
        }
        let prior = if new { None } else { Some(file_id(&path)?) };
        let mut file = File::options().append(true).create_new(new).open(&path)?;
        let token = identity(&file)?;
        require(
            prior.is_none_or(|p| p == token)
                && file_id(&path)? == token
                && file.metadata()?.len() == offset,
            CONFLICT,
        )?;
        file.write_all(piece)?;
        Ok(json!({"id":key,"offset":offset+piece.len() as u64}))
    }

    fn difference_scope(&self, epoch: &str, role: &str) -> Result<Value> {
        self.check()?;
        let binding = self.sync_binding()?;
        require(
            !self.offline
                && binding["role"] == role
                && binding["epoch"] == epoch
                && binding["revoked"] != true,
            DENIED,
        )?;
        if role == "hub" {
            self.administrator(epoch)?;
        }
        decision(&self.db[1], epoch, role)
    }

    fn begin_import(&self, epoch: &str, decision_id: &str, key: &str) -> Result<IncomingArchive> {
        let d = self.difference_scope(epoch, "hub")?;
        require(
            d["stage"] == "active" && d["decisionId"] == decision_id,
            DENIED,
        )?;
        let file = self.difference_file(key)?;
        let mut zip = backup::stream_container(file, ENTRIES)?;
        let mut meta = zip.by_index(2)?;
        require(meta.size() <= 8192, BAD)?;
        let mut encoded = Vec::new();
        meta.read_to_end(&mut encoded)?;
        drop(meta);
        let seal: Seal = serde_json::from_slice(&encoded)?;
        let header = &seal.header;
        require(
            header.format == FORMAT
                && header.epoch == epoch
                && header.space_id == self.g.space_id
                && header.after.0 >= 0
                && (header.decision_id.is_empty() || header.decision_id == decision_id)
                && is_id(&header.device_id)
                && zip.by_index(0)?.size() == header.counts.object_bytes
                && zip.by_index(1)?.size() == header.index_bytes,
            BAD,
        )?;
        seal.authorize(self, &d)?;
        let file = zip.into_inner();
        let staged = self.difference_path(key, STAGED)?;
        backup::ensure_dir(&self.path.join(ACCEPTED))?;
        let accepted = self.difference_path(key, ACCEPTED)?;
        let origin = if present(&staged)? {
            require(!present(&accepted)?, CONFLICT)?;
            Some(staged)
        } else {
            None
        };
        let stat = file.metadata()?;
        Ok(IncomingArchive {
            space: self.g.clone(),
            decision: decision_id.into(),
            key: key.into(),
            origin,
            accepted,
            seal,
            file,
            length: stat.len(),
            modified: stat.modified()?,
        })
    }

    #[cfg(test)]
    pub(in crate::workspace) fn import_difference(
        &self,
        epoch: &str,
        decision_id: &str,
        key: &str,
    ) -> Result<()> {
        let incoming = self.begin_import(epoch, decision_id, key)?;
        let checked = incoming.verify()?;
        incoming.apply(self, &checked)
    }
}

impl Seal {
    fn authorize(&self, s: &Stores, d: &Value) -> Result<()> {
        let device = &self.header.device_id;
        let member = hub::member(&s.db[0], &self.header.epoch, device)?.ok_or(DENIED)?;
        require(
            !member.revoked
                && array(&d["members"])?.iter().any(|m| {
                    m["state"] == "retired"
                        && m["deviceId"] == *device
                        && m["generation"] == member.generation
                }),
            DENIED,
        )?;
        verify_signature(
            &B64.decode(member.public_key).map_err(|_| DENIED)?,
            &message(&self.header)?,
            &decode(&self.signature)?,
        )
    }
}
struct IncomingArchive {
    space: Generation,
    decision: String,
    key: String,
    origin: Option<PathBuf>,
    accepted: PathBuf,
    seal: Seal,
    file: File,
    length: u64,
    modified: std::time::SystemTime,
}
impl IncomingArchive {
    fn verify(&self) -> Result<Contents> {
        let folder = self.accepted.parent().ok_or(BAD)?;
        let mut verified = Contents::new(folder)?;
        let file = if self.origin.is_some() {
            backup::check_space(folder, self.length)?;
            let target = verified.stage.path.join("archive.zip");
            let mut source = &self.file;
            source.rewind()?;
            let mut output = File::create_new(&target)?;
            let (size, _) = backup::transfer(source, &mut output, self.length)?;
            require(size == self.length, CHANGED)?;
            output.sync_all()?;
            drop(output);
            open_file(&target)?
        } else {
            self.file.try_clone()?
        };
        let mut zip = backup::stream_container(file, ENTRIES)?;
        let raw = serde_json::to_vec(&serde_json::to_value(&self.seal)?)?;
        let mut duplicate = Vec::new();
        zip.by_index(2)?.take(8193).read_to_end(&mut duplicate)?;
        require(raw == duplicate, CHANGED)?;
        verified.verify_index(zip.by_index(1)?, &self.seal.header)?;
        let mut payload = zip.by_index(0)?;
        verified.visit(|hash, size, _| {
            let (copied, sha256) =
                backup::transfer(payload.by_ref().take(size), std::io::sink(), size)?;
            require(copied == size && sha256 == hash, INTEGRITY)
        })?;
        require(payload.read(&mut [0])? == 0, BAD)?;
        Ok(verified)
    }
    fn apply(&self, s: &Stores, verified: &Contents) -> Result<()> {
        require(s.g == self.space, CHANGED)?;
        let epoch = &self.seal.header.epoch;
        s.difference_scope(epoch, "hub")?;
        let fingerprint = digest(message(&self.seal.header)?);
        let source = self.origin.as_ref().unwrap_or(&self.accepted);
        let token = identity(&self.file)?;
        let stat = self.file.metadata()?;
        require(
            file_id(source)? == token
                && self.modified == stat.modified()?
                && self.length == stat.len(),
            CHANGED,
        )?;
        s.mutate_decision(epoch, "hub", |d, _| {
            require(
                d["stage"] == "active" && d["decisionId"] == self.decision,
                DENIED,
            )?;
            self.seal.authorize(s, d)?;
            let imports = d["imports"].as_array_mut().ok_or(BAD)?;
            if imports.iter().any(|item| item["hash"] == fingerprint) {
                return Ok(());
            }
            let device = &self.seal.header.device_id;
            let count = verified.reconcile(&s.db[1], epoch, device)?;
            if self.origin.is_some() {
                let pin = Pin::new(self.accepted.parent().ok_or(BAD)?)?;
                let staged = verified.stage.path.join("archive.zip");
                let copy = file_id(&staged)?;
                move_private(&staged, &self.accepted)?;
                require(file_id(&self.accepted)? == copy, CHANGED)?;
                pin.sync()?;
                require(file_id(source)? == token, CHANGED)?;
                fs::remove_file(source)?;
            }
            imports.push(json!({"id":self.key,"deviceId":device,"count":count,"hash":fingerprint}));
            Ok(())
        })?;
        if let Some(source) = &self.origin
            && file_id(source) == Ok(token)
        {
            let _ = fs::remove_file(source);
        }
        Ok(())
    }
}
impl Root {
    pub(in crate::workspace) fn receive_difference(
        &self,
        binding: &Value,
        mut source: impl Read,
        size: u64,
        mut progress: impl FnMut(u64, u64) -> bool,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<Value> {
        require((1..=i64::MAX as u64).contains(&size), INVALID)?;
        let epoch = text(binding, "epoch");
        let (folder, generation, decision) = {
            let s = self.inner.lock().unwrap();
            require(s.sync_binding()? == *binding, CHANGED)?;
            (
                s.path.join(STAGED),
                s.g.clone(),
                s.difference_scope(epoch, "hub")?,
            )
        };
        require(decision["stage"] == "active", DENIED)?;
        backup::ensure_dir(&folder)?;
        backup::check_space(&folder, size)?;
        let pin = Pin::new(&folder)?;
        let stage = Staging::new(&folder)?;
        let pending = stage.path.join("pending.zip");
        let mut output = File::create_new(&pending)?;
        let token = identity(&output)?;
        let mut block = vec![0; 256 << 10];
        let mut offset = 0;
        while offset < size {
            require(progress(offset, size), DENIED)?;
            let count = (size - offset).min(block.len() as u64) as usize;
            source.read_exact(&mut block[..count])?;
            output.write_all(&block[..count])?;
            offset += count as u64;
        }
        require(
            source.read(&mut [0])? == 0 && output.metadata()?.len() == size,
            CHANGED,
        )?;
        output.sync_all()?;
        drop(output);
        require(progress(size, size), DENIED)?;
        authorize()?;
        let s = self.inner.lock().unwrap();
        require(
            s.g == generation
                && s.sync_binding()? == *binding
                && s.difference_scope(epoch, "hub")? == decision,
            CHANGED,
        )?;
        let key = id()?;
        let target = s.difference_path(&key, STAGED)?;
        require(file_id(&pending)? == token, CHANGED)?;
        move_private(&pending, &target)?;
        require(file_id(&target)? == token, CHANGED)?;
        pin.sync()?;
        Ok(json!({"id":key,"size":size}))
    }
    pub(in crate::workspace) fn import_difference(
        &self,
        epoch: &str,
        decision_id: &str,
        key: &str,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let incoming = self
            .inner
            .lock()
            .unwrap()
            .begin_import(epoch, decision_id, key)?;
        let verified = incoming.verify()?;
        authorize()?;
        incoming.apply(&self.inner.lock().unwrap(), &verified)
    }
    pub(in crate::workspace) fn export_difference(
        &self,
        epoch: &str,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<Value> {
        let (base, origin, d) = {
            let s = self.inner.lock().unwrap();
            (
                s.path.clone(),
                s.g.clone(),
                s.difference_scope(epoch, "client")?,
            )
        };
        let staging = base.join(STAGED);
        let mut contents = Contents::new(&staging)?;
        let index = contents.stage.path.join("index");
        let mut out = BufWriter::new(File::create_new(&index)?);
        let after = {
            let state = database::read_state(&base, &origin)?;
            let runtime = database::read_role(&base, &origin, 3)?;
            let (read, draft_read) = (
                state.unchecked_transaction()?,
                runtime.unchecked_transaction()?,
            );
            database::verify_generation(&read, 1, &origin)?;
            database::verify_generation(&draft_read, 3, &origin)?;
            require(decision(&read, epoch, "client")? == d, CHANGED)?;
            let after = cursor(&read, &origin.space_id, epoch)?.2;
            let cut = if d["stage"] == "pending" {
                after
            } else {
                after.min(serde_json::from_value::<Sequence>(d["sealSeq"].clone())?.0)
            };
            let mut stmt=read.prepare("SELECT request_id,status,server_seq,body,body_sha256 FROM sync_outbox WHERE epoch=? AND (status<>'terminal' OR server_seq IS NULL OR server_seq>?) ORDER BY local_order")?;
            let mut rows = stmt.query(params![epoch, cut])?;
            while let Some(row) = rows.next()? {
                let key: String = row.get(0)?;
                let raw = row.get_ref(3)?.as_blob().map_err(|_| BAD)?;
                let hash = digest(raw);
                require(hash == row.get::<_, String>(4)?, INTEGRITY)?;
                contents.request(epoch, &key, raw, &hash)?;
                write_record(
                    &mut out,
                    Record::Request {
                        id: key,
                        status: row.get(1)?,
                        sequence: row.get::<_, Option<i64>>(2)?.map(Sequence),
                        original: STANDARD.encode(raw),
                    },
                )?;
            }
            drafts(&draft_read, &base, &mut contents, &mut out)?;
            Sequence(after)
        };
        out.flush()?;
        drop(out);
        let estimate = contents
            .counts
            .object_bytes
            .checked_add(open_file(&index)?.metadata()?.len())
            .ok_or(BAD)?;
        backup::check_space(&staging, estimate)?;
        let archive = contents.stage.path.join("difference.zip");
        let mut zip = ZipWriter::new(BufWriter::with_capacity(
            256 << 10,
            File::create_new(&archive)?,
        ));
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .large_file(true);
        zip.start_file(ENTRIES[0], options)?;
        contents.visit(|hash, size, draft| {
            let src = if draft.is_empty() {
                open_file(&object(&base, hash)?)?
            } else {
                draft_file(&base, draft)?
            };
            let (bytes, sha256) = backup::transfer(src, &mut zip, size)?;
            require(bytes == size && sha256 == hash, INTEGRITY)
        })?;
        zip.start_file(ENTRIES[1], options)?;
        let (index_bytes, index_sha256) = backup::transfer(open_file(&index)?, &mut zip, u64::MAX)?;
        let header = Header {
            format: FORMAT.into(),
            space_id: origin.space_id.clone(),
            device_id: origin.device_id.clone(),
            epoch: epoch.into(),
            decision_id: text(&d, "decisionId").into(),
            after,
            index_bytes,
            index_sha256,
            counts: contents.counts,
        };
        let signature =
            STANDARD.encode(self.signing_identity()?.sign(&message(&header)?).to_bytes());
        zip.start_file(ENTRIES[2], options)?;
        zip.write_all(&serde_json::to_vec(&serde_json::to_value(Seal {
            header,
            signature,
        })?)?)?;
        let mut finished = zip.finish()?;
        finished.flush()?;
        finished.get_ref().sync_all()?;
        let size = finished.get_ref().metadata()?.len();
        let token = identity(finished.get_ref())?;
        drop(finished);
        let key = id()?;
        authorize()?;
        let s = self.inner.lock().unwrap();
        require(
            s.g == origin && s.difference_scope(epoch, "client")? == d,
            CHANGED,
        )?;
        let pin = Pin::new(&staging)?;
        let target = s.difference_path(&key, STAGED)?;
        require(file_id(&archive)? == token, CHANGED)?;
        move_private(&archive, &target)?;
        require(file_id(&target)? == token, CHANGED)?;
        pin.sync()?;
        Ok(json!({"id":key,"size":size,"path":format!("{STAGED}/{key}.zip")}))
    }
}
