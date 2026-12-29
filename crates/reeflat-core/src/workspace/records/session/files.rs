use super::*;
mod attachments;
mod buffers;
mod conflicts;
mod dialog;
mod documents;
mod drafts;
mod import;
mod index;
mod open;
mod projection;
mod retire;
pub(super) const EXTERNAL: Error = Error("external_change");
const FENCES: &str = "native:file-request-fences";
pub(super) fn valid_path(name: &str) -> Result<()> {
    require(
        name.len() <= 512
            && name.split('/').all(|part| {
                part.len() <= 128
                    && leaf(part)
                    && !part.contains('\x7f')
                    && !matches!(
                        part.split('.')
                            .next()
                            .unwrap()
                            .to_ascii_uppercase()
                            .as_str(),
                        "COM0" | "LPT0"
                    )
                    && !matches!(
                        part.to_ascii_lowercase().as_str(),
                        ".local" | ".reeflat" | ".nosync"
                    )
            }),
        ARG,
    )
}
pub(super) fn frame(v: &Value) -> Result<Vec<u8>> {
    require(v["text"].is_string() != v["contentBase64"].is_string(), ARG)?;
    let bytes = if let Some(txt) = v["text"].as_str() {
        txt.as_bytes().to_vec()
    } else {
        let encoded = string(v, "contentBase64");
        let bytes = STANDARD.decode(encoded).map_err(|_| ARG)?;
        require(STANDARD.encode(&bytes) == encoded, ARG)?;
        bytes
    };
    require(bytes.len() <= FRAME, LIMIT)?;
    Ok(bytes)
}
pub(super) fn chunk(
    info: &mut Value,
    bytes: &[u8],
    source: Option<&str>,
    v: &Value,
    partial: bool,
    utf8: bool,
) -> Result<()> {
    #[cfg(test)]
    file_cache::measure(|work| work.chunk_calls += 1);
    let start = usize::try_from(number(v, "offset")).map_err(|_| ARG)?;
    let max = usize::try_from(number(v, "maxTextBytes")).map_err(|_| ARG)?;
    let text = v["encoding"] == "utf8" || utf8 && v["encoding"].is_null();
    require(
        start <= bytes.len() && max <= FRAME && (max == 0 || text),
        ARG,
    )?;
    let mut end = (start + FRAME).min(bytes.len());
    if !partial {
        require(bytes.len() <= FRAME, LIMIT)?;
        end = bytes.len()
    }
    if text {
        let s = source.ok_or(ARG)?;
        require(s.is_char_boundary(start), ARG)?;
        if partial && !utf8 {
            let mut used = 0;
            end = start;
            for ch in s[start..].chars() {
                let width = if max == 0 {
                    ch.len_utf16()
                } else {
                    match ch {
                        '\0'..='\u{1f}' | '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => 6,
                        '"' | '\\' => 2,
                        _ => ch.len_utf8(),
                    }
                };
                if max == 0 && used + width > 2048
                    || max > 0 && (end - start + ch.len_utf8() > max || used + width > 12288)
                {
                    break;
                }
                used += width;
                end += ch.len_utf8()
            }
        }
        while !s.is_char_boundary(end) {
            end -= 1
        }
        require(end > start || start == bytes.len(), ARG)?;
        info["text"] = json!(&s[start..end])
    } else {
        info["contentBase64"] = json!(STANDARD.encode(&bytes[start..end]))
    }
    if partial {
        info["offset"] = json!(start);
        info["nextOffset"] = json!((end < bytes.len()).then_some(end))
    }
    Ok(())
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
struct Control {
    #[serde(rename = "FileID")]
    file: String,
    #[serde(rename = "VersionID")]
    version: String,
    #[serde(rename = "ObjectID")]
    object: String,
    #[serde(rename = "RequestID")]
    request: String,
    #[serde(rename = "MIME")]
    mime: Option<String>,
    module_key: String,
    relative_path: String,
    extension: String,
    expected_state: Option<String>,
    expected_revision: i64,
    content_hash: String,
    size: u64,
    content_deleted: bool,
}
impl Control {
    fn value(&self) -> Value {
        let mut v = json!({"contentDeleted":self.content_deleted,"contentHash":self.content_hash,"expectedRevision":self.expected_revision,"expectedState":self.expected_state,"fileExtension":self.extension,"fileId":self.file,"mime":self.mime,"moduleKey":self.module_key,"objectId":self.object,"requestId":self.request,"size":self.size,"versionId":self.version});
        if !self.relative_path.is_empty() {
            v["path"] = json!(self.relative_path)
        }
        v
    }
    fn path(&self) -> String {
        if !self.relative_path.is_empty() {
            self.relative_path.clone()
        } else if self.extension.is_empty() {
            self.file.clone()
        } else {
            format!("{}.{}", self.file, self.extension)
        }
    }
    fn revision(&self) -> i64 {
        self.expected_revision + 1
    }
    fn metadata(&self) -> Value {
        json!({"fileId":self.file,"versionId":self.version,"requestId":self.request,"revision":self.revision(),"fileExtension":self.extension,"mime":self.mime,"contentHash":self.content_hash,"size":documents::quantity(self.size),"deleted":self.content_deleted,"path":self.path()})
    }
    fn committed(&self) -> Value {
        let mut v = self.metadata();
        v["status"] = json!("committed");
        if self.expected_state.is_some() {
            v["expectedState"] = json!(self.expected_state)
        }
        v
    }
    fn relative_object(&self) -> String {
        format!("{}/.reeflat/versions/{}", self.module_key, self.object)
    }
    fn snapshot(
        &self,
        session: &Session<'_>,
        source: file_cache::Source,
        load: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Arc<file_cache::Snapshot>> {
        session.check(false)?;
        let reader = session
            .file_reader
            .get_or_init(|| session.root.file_reader());
        let markdown = matches!(source, file_cache::Source::Published)
            && self.module_key == "notes"
            && self.extension == "md";
        let key = file_cache::Version {
            installation: session.installation.clone(),
            module: self.module_key.clone(),
            file: self.file.clone(),
            object: self.object.clone(),
            version: self.version.clone(),
            request: self.request.clone(),
            hash: self.content_hash.clone(),
            size: self.size,
            source,
        };
        reader.snapshot(key, markdown, load)
    }
    fn published(
        &self,
        session: &Session<'_>,
        stores: &Stores,
    ) -> Result<Arc<file_cache::Snapshot>> {
        self.snapshot(session, file_cache::Source::Published, || {
            self.bytes(stores)
        })
    }
    fn bytes(&self, s: &Stores) -> Result<Vec<u8>> {
        require(!self.external(), LIMIT)?;
        require(is_id(&self.object) && leaf(&self.module_key), BAD)?;
        let bytes = match database::payload(&s.db[1], &self.object)? {
            Some(bytes) => bytes,
            None => read(
                &s.path.join("files").join(self.relative_object()),
                self.size,
            )?,
        };
        self.verify_content(bytes, self.size, BAD)
    }
    fn verify_content(&self, bytes: Vec<u8>, expected: u64, error: Error) -> Result<Vec<u8>> {
        require(bytes.len() as u64 == expected, error)?;
        #[cfg(test)]
        file_cache::measure(|work| {
            work.object_reads += 1;
            work.read_hash_bytes += bytes.len();
        });
        require(digest(&bytes) == self.content_hash, error)?;
        Ok(bytes)
    }
    fn verify(&self) -> Result<()> {
        require(
            [&self.file, &self.version, &self.request, &self.object]
                .iter()
                .all(|id| is_id(id))
                && self.expected_revision >= 0
                && self.expected_revision < 9007199254740991
                && self.extension.len() <= 16
                && self
                    .extension
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                && self
                    .mime
                    .as_ref()
                    .is_none_or(|m| m.len() <= 128 && !m.contains(['\0', '\r', '\n']))
                && valid_digest(&self.content_hash),
            ARG,
        )?;
        valid_path(&self.path())?;
        require(self.size <= i64::MAX as u64, LIMIT)
    }
    fn external(&self) -> bool {
        self.size > inline_budget(&self.module_key, &self.extension)
    }
}
fn inline_budget(module: &str, extension: &str) -> u64 {
    if module == "notes" && extension == "md" {
        4 << 20
    } else {
        1 << 20
    }
}
fn location(runtime: &Connection, c: &Control) -> Result<String> {
    let name=runtime.query_row("SELECT json_extract(descriptor,'$.location') FROM plugin_file_projections WHERE module_key=? AND file_id=?",params![c.module_key,c.file],|r|r.get::<_,String>(0)).optional()?.unwrap_or_else(||c.path());
    valid_path(&name)?;
    Ok(name)
}
fn projection(
    runtime: &Connection,
    installation: &str,
    c: &Control,
    phase: &str,
    prior: Option<&Control>,
    initial: Option<(&str, &str)>,
) -> Result<()> {
    let ready = phase == "ready";
    let (name, staging) = if let Some((name, key)) = initial {
        valid_path(name)?;
        (name.to_owned(), Some(key))
    } else {
        (location(runtime, c)?, None)
    };
    let descriptor = canonical(
        &json!({"backupId":null,"baseline":if ready{Some(c.value())}else{prior.map(Control::value)},"location":name,"nextLocation":"","stagingId":staging,"target":(!ready).then(||c.value())}),
    )?;
    runtime.execute("INSERT INTO plugin_file_projections VALUES(?,?,?,1,?,?,?,?) ON CONFLICT(module_key,file_id) DO UPDATE SET installation_id=excluded.installation_id,revision=revision+1,phase=excluded.phase,descriptor=excluded.descriptor,descriptor_hash=excluded.descriptor_hash,byte_count=excluded.byte_count",params![installation,c.module_key,c.file,phase,descriptor,digest(&descriptor),descriptor.len()])?;
    Ok(())
}
impl Session<'_> {
    fn base(&self, s: &Stores) -> PathBuf {
        s.path.join("files").join(&self.module)
    }
    fn logical(&self, s: &Stores, name: &str) -> Result<String> {
        let mut name = if name.is_empty() { "data.json" } else { name }.to_string();
        if Path::new(&name).is_absolute() {
            name = Path::new(&name)
                .strip_prefix(self.base(s))
                .map_err(|_| DENY)?
                .to_str()
                .ok_or(ARG)?
                .replace('\\', "/")
        }
        valid_path(&name)?;
        Ok(name)
    }
    fn current_file(&self, s: &Stores, file: &str) -> Result<Option<Control>> {
        match self.file_version(s, file, None) {
            Ok(c) => Ok(Some(c)),
            Err(MISS) => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn file_version(&self, s: &Stores, file: &str, revision: Option<i64>) -> Result<Control> {
        require(revision.is_none_or(|n| n > 0), ARG)?;
        let mut stmt=s.db[1].prepare("SELECT v.revision,v.version_id,v.object_id,v.request_id,o.content_hash,o.size,f.file_extension,f.logical_path,o.mime,v.expected_state,v.content_deleted,v.request_digest,o.relative_path FROM managed_files f JOIN managed_file_versions v ON f.file_id=v.file_id AND COALESCE(?3,f.revision)=v.revision JOIN file_objects o USING(object_id) WHERE f.file_id=?1 AND f.module_key=?2")?;
        let mut rows = stmt.query(params![file, self.module, revision])?;
        let r = rows.next()?.ok_or(MISS)?;
        let c = Control {
            file: file.into(),
            module_key: self.module.clone(),
            expected_revision: r.get::<_, i64>(0)? - 1,
            version: r.get(1)?,
            object: r.get(2)?,
            request: r.get(3)?,
            content_hash: r.get(4)?,
            size: r.get(5)?,
            extension: r.get(6)?,
            relative_path: r.get(7)?,
            mime: r.get(8)?,
            expected_state: r.get(9)?,
            content_deleted: r.get(10)?,
        };
        c.verify()?;
        require(
            digest(canonical(&c.value())?) == r.get::<_, String>(11)?
                && c.relative_object() == r.get::<_, String>(12)?,
            BAD,
        )?;
        Ok(c)
    }
    fn committed(&self, s: &Stores, request: &str) -> Result<Option<Control>> {
        let Some((raw,fingerprint))=s.db[1].query_row("SELECT result_json,request_fingerprint FROM local_command_receipts WHERE device_id=? AND request_id=? AND owner_domain_key=?",params![s.g.device_id,request,self.module],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()? else{return Ok(None)};
        let proof = recovery::receipt(&raw)?;
        let c: Control = serde_json::from_value(proof["fileVersion"]["control"].clone())
            .map_err(|_| CONFLICT)?;
        require(
            c.request == request
                && c.module_key == self.module
                && database::fingerprint(
                    &self.installation,
                    &self.module,
                    &canonical(&c.value())?,
                )? == fingerprint,
            DENY,
        )?;
        c.verify()?;
        Ok(Some(c))
    }
    fn fence(&self, s: &Stores, request: &str) -> Result<Option<Value>> {
        let query: Option<String> = s.db[0]
            .query_row(
                "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
                params![FENCES, format!("{}:{request}", self.module)],
                |r| r.get(0),
            )
            .optional()?;
        query
            .map(|raw| serde_json::from_str(&raw).map_err(Error::from))
            .transpose()
    }
    fn outcome(&self, s: &Stores, v: &Value, reconcile: bool) -> Result<Value> {
        let request = string(v, "requestId");
        let file = string(v, "fileId");
        let rev = number(v, "expectedRevision");
        if reconcile {
            self.check(false)?
        }
        if let Some(c) = self.committed(s, request)? {
            require(
                !reconcile || c.file == file && c.expected_revision == rev,
                CONFLICT,
            )?;
            self.settle(s, &c).map_err(|_| UNKNOWN)?;
            let mut result = c.committed();
            if c.external() {
                documents::extend_revisions(&s.db[3], &c, &mut result)?;
            } else if c.module_key == "notes" && c.extension == "md" {
                note_revisions(&mut result, &c.bytes(s)?);
            }
            if self.has_conflict(s, &c.file)? {
                result["conflicted"] = json!(true)
            }
            return Ok(result);
        }
        let mut result = json!({"requestId":request,"status":"unknown"});
        if let Some(f) = self.fence(s, request)? {
            require(
                !reconcile || f["fileId"] == file && f["expectedRevision"] == rev,
                CONFLICT,
            )?;
            return Ok(
                json!({"status":"superseded","requestId":request,"fileId":f["fileId"],"expectedRevision":f["expectedRevision"],"currentRevision":f["observedRevision"]}),
            );
        }
        if let Some(d) = self.draft(s, request, false)? {
            let c = &d.control;
            require(
                !reconcile || c.file == file && c.expected_revision == rev,
                CONFLICT,
            )?;

            if reconcile
                && rev == 0
                && self.current_file(s, file)?.is_none()
                && !s.db[1]
                    .prepare_cached(
                        "SELECT 1 FROM managed_file_versions WHERE file_id=?1 OR request_id=?2",
                    )?
                    .exists(params![file, request])?
            {
                self.check(true)?;
                s.db[3].execute(
                    "DELETE FROM plugin_file_projections WHERE installation_id=? AND module_key=? AND file_id=? AND phase='preparing' AND json_extract(descriptor,'$.stagingId')='pending' AND json_extract(descriptor,'$.target.requestId')=?",
                    params![self.installation,self.module,file,request],
                )?;
            }
            result["fileId"] = json!(c.file);
            result["expectedRevision"] = json!(c.expected_revision);
            result["path"] = json!(c.path());
            result["contentSize"] = json!(c.size);
            result["fileExtension"] = json!(c.extension);
            result["mime"] = json!(c.mime);
            result["deleted"] = json!(c.content_deleted);
            if c.expected_state.is_some() {
                result["expectedState"] = json!(c.expected_state)
            }
            if self.read && d.received <= FRAME {
                result["contentBase64"] = json!(STANDARD.encode(d.verified(s)?))
            }
        } else if reconcile && let Some(d) = self.draft(s, request, true)? {
            require(
                d.control.file == file && d.control.expected_revision == rev,
                CONFLICT,
            )?
        } else if reconcile
            && let Some(c) = self.current_file(s, file)?
            && c.revision() > rev
        {
            let proof = json!({"format":1,"fileId":file,"expectedRevision":rev,"observedRevision":c.revision(),"observedVersionId":c.version});
            s.db[0].execute(
                "INSERT INTO app_settings VALUES(?,?,?,?)",
                params![
                    FENCES,
                    format!("{}:{request}", self.module),
                    body(&proof)?,
                    now()
                ],
            )?;
            result = json!({"status":"superseded","requestId":request,"fileId":file,"expectedRevision":rev,"currentRevision":c.revision()})
        }
        Ok(result)
    }
    fn install_first(
        &self,
        s: &Stores,
        c: &Control,
        bytes: &[u8],
        name: &str,
        witness: Option<&str>,
    ) -> Result<()> {
        valid_path(name)?;
        self.check(true)?;
        let base = self.base(s);
        let path = base.join(name);
        let parent = path.parent().ok_or(ARG)?;
        backup::ensure_dir(parent)?;
        let directory = Pin::new(parent)?;
        if present(&path)? {
            let key = witness.ok_or(EXTERNAL)?;
            require(
                directory.placement_key(&path)? == key
                    && recovery::hash_file(&path)? == (c.size, c.content_hash.clone())
                    && directory.placement_key(&path)? == key,
                EXTERNAL,
            )?;
            return directory.sync();
        }
        let stage = Staging::new(&base.join(".reeflat"))?;
        let source = stage.path.join(&c.object);
        write_new(&source, bytes)?;
        let key = directory.placement_key(&source)?;
        projection(
            &s.db[3],
            &self.installation,
            c,
            "published",
            None,
            Some((name, &key)),
        )?;
        self.checkpoint("published")?;
        super::scoped::move_verified(&directory, &source, &path, &c.content_hash)?;
        require(directory.placement_key(&path)? == key, EXTERNAL)?;
        directory.sync()
    }
    fn materialize(
        &self,
        s: &Stores,
        c: &Control,
        prior: Option<&Control>,
        bytes: &[u8],
    ) -> Result<()> {
        self.materialize_bytes(s, c, prior, bytes, false)?;
        projection(&s.db[3], &self.installation, c, "ready", None, None)
    }
    fn materialize_bytes(
        &self,
        s: &Stores,
        c: &Control,
        prior: Option<&Control>,
        bytes: &[u8],
        check_only: bool,
    ) -> Result<()> {
        c.verify()?;
        require(
            !s.db[3].prepare_cached("SELECT 1 FROM plugin_file_projections WHERE module_key=? AND file_id=? AND json_extract(descriptor,'$.stagingId') IS NOT NULL")?
                .exists(params![self.module, c.file])?,
            UNKNOWN,
        )?;
        let base = self.base(s);
        let path = base.join(location(&s.db[3], c)?);
        let old = prior.map(|_| path.clone());
        let matches = |path: &Path, control: &Control| -> Result<bool> {
            Ok(recovery::hash_file(path)? == (control.size, control.content_hash.clone()))
        };
        if present(&path)? {
            require((prior.is_some()||s.db[3].prepare("SELECT 1 FROM plugin_file_projections WHERE module_key=? AND file_id=?")?.exists(params![self.module,c.file])?)&&(matches(&path,c)?||old.as_ref()==Some(&path)&&matches(&path,prior.ok_or(EXTERNAL)?)?),EXTERNAL)?
        }
        if let (Some(p), Some(previous)) = (prior, &old)
            && previous != &path
            && present(previous)?
        {
            require(matches(previous, p)?, EXTERNAL)?
        }
        if check_only {
            return Ok(());
        }
        self.check(true)?;
        backup::ensure_dir(path.parent().ok_or(ARG)?)?;
        let pin = Pin::new(path.parent().ok_or(ARG)?)?;
        if c.content_deleted {
            if present(&path)? {
                let withdrawal = c.module_key == "platform"
                    && c.relative_path == format!("settings/agent-memory/{}.json", c.file);
                require(
                    matches(&path, c)? || withdrawal && matches(&path, prior.ok_or(EXTERNAL)?)?,
                    EXTERNAL,
                )?;
                fs::remove_file(&path)?
            }
        } else if !present(&path)? {
            write_new(&path, bytes)?
        } else if !matches(&path, c)? {
            replace(&path, bytes)?
        }
        if let (Some(p), Some(previous)) = (prior, old)
            && previous != path
            && present(&previous)?
        {
            require(matches(&previous, p)?, EXTERNAL)?;
            fs::remove_file(previous)?
        }
        pin.sync()
    }
    fn publish(&self, s: &Stores, c: &Control, bytes: &[u8]) -> Result<Value> {
        self.publish_at(s, c, bytes, None)
    }
    fn publish_at(
        &self,
        s: &Stores,
        c: &Control,
        bytes: &[u8],
        initial: Option<&str>,
    ) -> Result<Value> {
        c.verify()?;
        #[cfg(test)]
        file_cache::measure(|work| work.write_hash_bytes += bytes.len());
        require(
            c.size == bytes.len() as u64 && digest(bytes) == c.content_hash,
            BAD,
        )?;
        let db = &s.db[1];
        let runtime = &s.db[3];
        let prior = self.current_file(s, &c.file)?;
        require(
            prior.as_ref().map_or(0, Control::revision) == c.expected_revision
                && !self.has_conflict(s, &c.file)?,
            CONFLICT,
        )?;
        if let Some(expected) = &c.expected_state {
            require(self.file_state(s)? == *expected, CONFLICT)?
        }
        require(
            self.fence(s, &c.request)?.is_none() && self.committed(s, &c.request)?.is_none(),
            CONFLICT,
        )?;
        require(!db.prepare("SELECT 1 FROM managed_files WHERE module_key=? AND file_id<>? AND lower(CASE WHEN logical_path<>'' THEN logical_path ELSE file_id||CASE WHEN file_extension='' THEN '' ELSE '.'||file_extension END END)=lower(?)")?.exists(params![self.module,c.file,c.path()])?,CONFLICT)?;
        if c.module_key == "notes"
            && c.extension == "md"
            && let Some(current) = &prior
            && !current.content_deleted
        {
            self.reconcile_projection(s, current)?;
        }
        if c.size <= 65536
            && c.relative_path.starts_with("imports/")
            && let Some(current) = &prior
            && database::payload(db, &current.object)?.is_some()
            && !runtime
                .prepare("SELECT 1 FROM plugin_file_projections WHERE module_key=? AND file_id=?")?
                .exists(params![self.module, c.file])?
            && !present(&self.base(s).join(&c.relative_path))?
        {
            let tx = db.unchecked_transaction()?;
            self.store_packed(s, c, prior.as_ref(), bytes)?;
            tx.commit()?;
            self.checkpoint("packed_committed")?;
            self.cleanup(s, c, false).map_err(|_| UNKNOWN)?;
            let mut result = c.committed();
            if c.module_key == "notes" {
                note_revisions(&mut result, bytes);
            }
            return Ok(result);
        }
        if let Some(name) = initial {
            valid_path(name)?;
            require(
                prior.is_none()
                    && !c.content_deleted
                    && !runtime
                        .prepare_cached("SELECT 1 FROM plugin_file_projections WHERE module_key=? AND file_id=?")?
                        .exists(params![self.module, c.file])?
                    && !present(&self.base(s).join(name))?,
                CONFLICT,
            )?;
        } else {
            self.materialize_bytes(s, c, prior.as_ref(), bytes, true)?;
        }
        let control = canonical(&c.value())?;
        let fingerprint = database::fingerprint(&self.installation, &self.module, &control)?;
        require(runtime.query_row("SELECT count(*)<4096 AND coalesce(sum(byte_count),0)+?<=41943040 AND count(*) FILTER(WHERE installation_id=? AND module_key=?)<128 FROM plugin_file_write_intents",params![c.size,self.installation,self.module],|r|r.get(0))?,LIMIT)?;
        require(runtime.execute("INSERT OR IGNORE INTO plugin_file_write_intents VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",params![c.request,self.installation,self.module,c.file,c.version,c.object,c.expected_revision,c.content_hash,c.size,c.extension,c.relative_path,c.mime,c.content_deleted,c.expected_state,bytes,now()])?==1,UNKNOWN)?;
        self.checkpoint("intent")?;
        let path = s.path.join("files").join(c.relative_object());
        backup::ensure_dir(path.parent().ok_or(UNSAFE)?)?;
        write_new(&path, bytes)?;
        self.checkpoint("version")?;
        projection(
            runtime,
            &self.installation,
            c,
            "preparing",
            prior.as_ref(),
            initial.map(|name| (name, "pending")),
        )?;
        self.checkpoint("preparing")?;
        let tx = db.unchecked_transaction()?;
        local_history::begin(&tx, &s.g.device_id, &c.request, &self.module, &c.value())?;
        self.record_version(s, c, prior.as_ref(), &control, &fingerprint, None)?;
        local_history::finish(&tx)?;
        tx.commit()?;
        self.checkpoint("committed")?;
        if let Some(name) = initial {
            self.install_first(s, c, bytes, name, None)
                .map_err(|_| UNKNOWN)?;
        } else {
            projection(
                runtime,
                &self.installation,
                c,
                "published",
                prior.as_ref(),
                None,
            )?;
            self.materialize_bytes(s, c, prior.as_ref(), bytes, false)
                .map_err(|_| UNKNOWN)?;
        }
        self.checkpoint("projected")?;
        self.cleanup(s, c, true).map_err(|_| UNKNOWN)?;
        self.checkpoint("cleaned")?;
        let mut result = c.committed();
        if c.module_key == "notes" {
            note_revisions(&mut result, bytes);
        }
        Ok(result)
    }
}
impl Session<'_> {
    fn check_location(&self, s: &Stores, file: &str, name: &str) -> Result<()> {
        valid_path(name)?;
        require(
            self.module != "platform" || !name.eq_ignore_ascii_case("settings/k-mobile-home.json"),
            DENY,
        )?;
        let same = database::locations::check(&s.db[3], &self.module, file, name)?;
        let path = self.base(s).join(name);
        if !same {
            require(!present(&path)?, CONFLICT)?
        }
        for folder in path.ancestors().skip(1) {
            if present(folder)? {
                Pin::new(folder)?;
                break;
            }
        }
        Ok(())
    }
    fn relocate(&self, s: &Stores, c: &Control, name: &str) -> Result<()> {
        self.move_projection(s, c, name, true)
    }
    fn move_projection(&self, s: &Stores, c: &Control, name: &str, verify: bool) -> Result<()> {
        self.check_location(s, &c.file, name)?;
        require(!c.content_deleted, CONFLICT)?;
        let runtime = &s.db[3];
        let old = location(runtime, c)?;
        if old == name {
            return Ok(());
        }
        let source = self.base(s).join(&old);
        let target = self.base(s).join(name);
        let before = Pin::new(source.parent().ok_or(UNSAFE)?)?;
        backup::ensure_dir(target.parent().ok_or(UNSAFE)?)?;
        let after = Pin::new(target.parent().ok_or(UNSAFE)?)?;
        require(
            (!verify || recovery::hash_file(&source)? == (c.size, c.content_hash.clone()))
                && !present(&target)?,
            EXTERNAL,
        )?;
        let update = |phase: &str, location: &str, next: &str| -> Result<()> {
            let descriptor = canonical(
                &json!({"backupId":null,"baseline":c.value(),"location":location,"nextLocation":next,"stagingId":null,"target":(!next.is_empty()).then(||c.value())}),
            )?;
            require(runtime.execute("UPDATE plugin_file_projections SET revision=revision+1,phase=?,descriptor=?,descriptor_hash=?,byte_count=? WHERE file_id=? AND module_key=?",params![phase,descriptor,digest(&descriptor),descriptor.len(),c.file,c.module_key])?==1,CONFLICT)
        };
        update("preparing", &old, name)?;
        self.check(true)?;
        fs::rename(&source, &target)?;
        before.sync()?;
        after.sync()?;
        update("ready", name, "")
    }
}
