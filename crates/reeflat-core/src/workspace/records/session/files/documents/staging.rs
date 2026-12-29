use super::*;

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Stage {
    pub(super) control: Control,
    pub(super) parent_version: Option<String>,
    pub(super) total: Option<u64>,
    pub(super) revision: i64,
    pub(super) received: u64,
    pub(super) intent: bool,
    pub(super) validated: bool,
    pub(super) operation: Option<String>,
    pub(super) generation: String,
}
impl Stage {
    pub(super) fn path(&self, base: &Path) -> PathBuf {
        base.join("files/.platform/document-staging")
            .join(&self.control.object)
    }
    pub(super) fn source(&self, base: &Path) -> Result<PathBuf> {
        let path = self.path(base);
        if self.intent && !present(&path)? {
            Ok(base.join("files").join(self.control.relative_object()))
        } else {
            Ok(path)
        }
    }
    pub(super) fn progress(&self) -> Value {
        let c = &self.control;
        let mut v = json!({"status":"uploading","fileId":c.file,"requestId":c.request,"path":c.path(),"expectedRevision":c.expected_revision,"totalBytes":self.total.map(quantity),"receivedBytes":quantity(self.received),"revision":self.revision,"contentHash":c.content_hash,"ready":self.validated && self.total==Some(self.received)});
        if let Some(expected) = &c.expected_state {
            v["expectedState"] = json!(expected)
        }
        v
    }
    pub(super) fn matches_begin(&self, v: &Value) -> bool {
        let c = &self.control;
        self.operation.is_none()
            && v["fileId"] == c.file
            && v["expectedRevision"] == c.expected_revision
            && self.total == v.get("totalBytes").map(|_| number(v, "totalBytes") as u64)
            && c.expected_state.as_deref() == v["expectedState"].as_str()
            && c.mime.as_deref() == v["mime"].as_str()
            && c.extension == v["fileExtension"].as_str().unwrap_or("txt")
            && v["path"].as_str().is_none_or(|p| p == c.relative_path)
    }
    fn reserved(&self, through: u64) -> Result<u64> {
        let total = self.total.unwrap_or(through);
        require(total >= through && total <= i64::MAX as u64, CONFLICT)?;
        let amount = total
            .checked_sub(self.received)
            .and_then(|n| n.checked_add(total))
            .and_then(|n| n.checked_add(total.div_ceil(BLOCK as u64) * 32))
            .and_then(|n| n.checked_add(1 << 20))
            .ok_or(SPACE)?;
        require(amount <= i64::MAX as u64, SPACE)?;
        Ok(amount)
    }
    pub(super) fn ensure_space(&self, s: &Stores, free: u64, through: u64) -> Result<u64> {
        let reserved = self.reserved(through)?;
        let mut left = free
            .checked_sub(64 << 20)
            .and_then(|n| n.checked_sub(reserved))
            .ok_or(SPACE)?;
        let mut statement=s.db[3].prepare_cached("SELECT reserved FROM document_stages WHERE request_id<>? UNION ALL SELECT bytes-received FROM sparse_uploads UNION ALL SELECT total_bytes*2 FROM plugin_file_uploads")?;
        for outstanding in
            statement.query_map([&self.control.request], |row| row.get::<_, u64>(0))?
        {
            left = left.checked_sub(outstanding?).ok_or(SPACE)?;
        }
        Ok(reserved)
    }
    pub(super) fn save(&self, s: &Stores, installation: &str) -> Result<()> {
        let raw = serde_json::to_string(self)?;
        require(s.db[3].execute("UPDATE document_stages SET state=?,state_hash=?,reserved=? WHERE request_id=? AND installation_id=? AND object_id=?",params![raw,digest(&raw),self.reserved(self.received)?,self.control.request,installation,self.control.object])?==1,CONFLICT)
    }
}

impl Session<'_> {
    pub(super) fn parent(&self, s: &Stores, stage: &Stage) -> Result<Option<Control>> {
        let c = &stage.control;
        self.check(true)?;
        require(s.g.generation == stage.generation, DENY)?;
        let head = self.current_file(s, &c.file)?;
        require(
            head.as_ref().map_or(0, Control::revision) == c.expected_revision
                && head.as_ref().map(|p| &p.version) == stage.parent_version.as_ref()
                && !self.has_conflict(s, &c.file)?
                && self.fence(s, &c.request)?.is_none(),
            CONFLICT,
        )?;
        if let Some(expected) = &c.expected_state {
            require(self.file_state(s)? == *expected, CONFLICT)?
        }
        Ok(head)
    }
    pub(super) fn load_stage(&self, s: &Stores, request: &str) -> Result<Option<Stage>> {
        let Some((raw,checksum,file,object))=s.db[3].query_row("SELECT state,state_hash,file_id,object_id FROM document_stages WHERE request_id=? AND module_key=? AND installation_id=?",params![request,self.module,self.installation],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))).optional()?else{return Ok(None)};
        require(digest(&raw) == checksum, BAD)?;
        let stage: Stage = serde_json::from_str(&raw)?;
        let c = &stage.control;
        c.verify()?;
        require(
            c.module_key == self.module
                && c.request == request
                && c.file == file
                && c.object == object
                && c.size == stage.received
                && stage.revision >= 0
                && stage
                    .total
                    .is_none_or(|n| stage.received <= n && n <= i64::MAX as u64),
            BAD,
        )?;
        Ok(Some(stage))
    }
    pub(super) fn begin_document(
        &self,
        base: &Path,
        input: &Value,
        operation: Option<String>,
        restore: bool,
    ) -> Result<Stage> {
        let request = string(input, "requestId");
        let free = snapshots::available(base)?.1;
        let stage = self.locked(base, true, |s| {
            self.check(true)?;
            let prior = self.current_file(s, string(input, "fileId"))?;
            require(
                prior.as_ref().is_some_and(|c| c.content_deleted) == restore,
                CONFLICT,
            )?;
            let mut c = self.new_control(s, input)?;
            c.size = 0;
            c.verify()?;
            Ok(Stage {
                control: c,
                parent_version: prior.map(|p| p.version),
                total: input
                    .get("totalBytes")
                    .map(attachment_length)
                    .transpose()?
                    .map(|n| n as u64),
                revision: 0,
                received: 0,
                intent: false,
                validated: operation.is_none(),
                operation,
                generation: s.g.generation.clone(),
            })
        })?;
        let path = stage.path(base);
        backup::ensure_dir(path.parent().ok_or(UNSAFE)?)?;
        write_new(&path, &[])?;
        let result=self.locked(base,true,|s|{
            self.parent(s,&stage)?;
            require(self.committed(s,request)?.is_none()&&self.draft(s,request,true)?.is_none()&&self.draft(s,request,false)?.is_none(),CONFLICT)?;
            require(s.db[3].query_row("SELECT count(*)<4096 AND count(*) FILTER(WHERE installation_id=?1 AND module_key=?2)<128 FROM (SELECT installation_id,module_key FROM document_stages UNION ALL SELECT installation_id,module_key FROM plugin_file_uploads)",params![self.installation,self.module],|r|r.get(0))?,LIMIT)?;
            let reserved=stage.ensure_space(s,free,0)?;
            let raw=serde_json::to_string(&stage)?;
            require(s.db[3].execute("INSERT OR IGNORE INTO document_stages VALUES(?,?,?,?,?,?,?,?,?)",params![request,self.installation,self.module,stage.control.file,stage.control.object,reserved,raw,digest(&raw),now()])?==1,CONFLICT)
        });
        if let Err(error) = result {
            let _ = fs::remove_file(path);
            return Err(error);
        }
        Ok(stage)
    }
    pub(super) fn remove_stage(&self, base: &Path, stage: &Stage) -> Result<()> {
        let c = &stage.control;
        self.locked(base,true,|s|{
            require(s.db[3].execute("DELETE FROM document_stages WHERE request_id=? AND installation_id=? AND object_id=?",params![c.request,self.installation,c.object])?==1,CONFLICT)?;
            s.db[3].execute("DELETE FROM document_seals WHERE object_id=?",[&c.object])?;
            Ok(())
        })?;
        self.root
            .file_cache
            .lock()
            .unwrap()
            .forget_upload(&c.request);
        let path = stage.path(base);
        if present(&path)? {
            open_file(&path)?;
            fs::remove_file(path)?;
        }
        Ok(())
    }
    pub(super) fn stage_prefix(&self, base: &Path, stage: &Stage) -> Result<(File, Context)> {
        let c = &stage.control;
        let path = stage.source(base)?;
        let sealed = path != stage.path(base);
        let input = open_file(&path)?;
        let mut file = if sealed {
            input
        } else {
            let output = File::options().read(true).write(true).open(&path)?;
            require(identity(&output)? == identity(&input)?, UNSAFE)?;
            output
        };
        let length = file.metadata()?.len();
        require(
            length >= stage.received && (!sealed || length == stage.received),
            MISMATCH,
        )?;
        if length > stage.received {
            file.set_len(stage.received)?;
            file.sync_data()?;
        }
        let cached = self
            .root
            .file_cache
            .lock()
            .unwrap()
            .prefixes
            .get(&c.request)
            .filter(|(owner, hash)| {
                owner == &self.installation && hex_digest(hash.clone()) == c.content_hash
            })
            .cloned();
        let hash = if let Some((_, hash)) = cached {
            hash
        } else {
            let mut hash = Context::new(&SHA256);
            let mut bytes = vec![0; BLOCK];
            let mut left = stage.received;
            while left > 0 {
                self.check(true)?;
                let count = left.min(BLOCK as u64) as usize;
                file.read_exact(&mut bytes[..count])?;
                hash.update(&bytes[..count]);
                left -= count as u64;
            }
            require(hex_digest(hash.clone()) == c.content_hash, MISMATCH)?;
            #[cfg(test)]
            if stage.received > 0 {
                file_cache::measure(|work| work.prefix_reads += 1)
            }
            self.cache_prefix(c, hash.clone());
            hash
        };
        file.seek(SeekFrom::Start(stage.received))?;
        require(file_id(&path)? == identity(&file)?, UNSAFE)?;
        Ok((file, hash))
    }
    fn cache_prefix(&self, c: &Control, hash: Context) {
        let mut pool = self.root.file_cache.lock().unwrap();
        pool.forget_upload(&c.request);
        pool.prefixes
            .insert(c.request.clone(), (self.installation.clone(), hash));
    }
    fn advance_stage(
        &self,
        base: &Path,
        stage: &mut Stage,
        file: &mut File,
        hash: &mut Context,
        bytes: &[u8],
    ) -> Result<()> {
        let end = stage
            .received
            .checked_add(bytes.len() as u64)
            .ok_or(SPACE)?;
        require(
            end <= i64::MAX as u64 && stage.revision < 9007199254740991 && !stage.intent,
            CONFLICT,
        )?;
        let free = snapshots::available(base)?.1;
        self.locked(base, true, |s| {
            self.parent(s, stage)?;
            let reserved = stage.ensure_space(s, free, end)?;
            if stage.total.is_none() {
                require(
                    s.db[3].execute(
                        "UPDATE document_stages SET reserved=? WHERE request_id=? AND object_id=?",
                        params![reserved, stage.control.request, stage.control.object],
                    )? == 1,
                    CONFLICT,
                )?;
            }
            Ok(())
        })?;
        file.write_all(bytes)?;
        #[cfg(test)]
        file_cache::measure(|work| work.stage_bytes += bytes.len() as u64);
        hash.update(bytes);
        file.sync_data()?;
        require(file_id(&stage.path(base))? == identity(file)?, UNSAFE)?;
        self.checkpoint("append_persisted")?;
        stage.revision += 1;
        stage.received = end;
        stage.control.size = end;
        stage.control.content_hash = hex_digest(hash.clone());
        self.locked(base, true, |s| {
            self.parent(s, stage)?;
            stage.save(s, &self.installation)
        })?;
        self.cache_prefix(&stage.control, hash.clone());
        self.checkpoint("append_committed")
    }
    pub(super) fn append_document(
        &self,
        base: &Path,
        stage: &mut Stage,
        v: &Value,
    ) -> Result<Value> {
        require(!stage.intent && stage.operation.is_none(), CONFLICT)?;
        let bytes = frame(v)?;
        require(!bytes.is_empty(), ARG)?;
        let start = number(v, "offset") as u64;
        let (mut file, mut hash) = self.stage_prefix(base, stage)?;
        if start < stage.received {
            require(
                start
                    .checked_add(bytes.len() as u64)
                    .is_some_and(|end| end <= stage.received)
                    && number(v, "revision") < stage.revision,
                CONFLICT,
            )?;
            file.seek(SeekFrom::Start(start))?;
            let mut old = vec![0; bytes.len()];
            file.read_exact(&mut old)?;
            require(old == bytes, CONFLICT)?;
        } else {
            require(
                start == stage.received && number(v, "revision") == stage.revision,
                CONFLICT,
            )?;
            self.advance_stage(base, stage, &mut file, &mut hash, &bytes)?;
        }
        Ok(stage.progress())
    }
    pub(in crate::workspace) fn stage_document(
        &self,
        input: &Value,
        mut source: impl Read,
    ) -> Result<Value> {
        let _access = self.guard_request(string(input, "requestId"))?;
        let base = self.root.inner.lock().unwrap().path.clone();
        let mut stage = self.begin_document(
            &base,
            input,
            Some(digest(canonical(&json!(["native", input]))?)),
            false,
        )?;
        let result = self
            .ingest(&base, &mut stage, &mut source, true)
            .and_then(|_| self.confirm_input(&base, &mut stage));
        if let Err(error) = result {
            if error != SPACE && error != UNKNOWN {
                let _ = self.remove_stage(&base, &stage);
            }
            return Err(error);
        }
        Ok(stage.progress())
    }
    pub(super) fn ingest(
        &self,
        base: &Path,
        stage: &mut Stage,
        mut source: impl Read,
        validate: bool,
    ) -> Result<()> {
        let (mut file, mut hash) = self.stage_prefix(base, stage)?;
        let mut buffer = vec![0; 1 << 20];
        if stage.received != 0 {
            let mut prefix = Context::new(&SHA256);
            let mut remaining = stage.received;
            while remaining > 0 {
                self.check(true)?;
                let count = remaining.min(buffer.len() as u64) as usize;
                source
                    .read_exact(&mut buffer[..count])
                    .map_err(|_| MISMATCH)?;
                prefix.update(&buffer[..count]);
                remaining -= count as u64;
            }
            require(hex_digest(prefix) == stage.control.content_hash, MISMATCH)?;
        }
        let mut carried = 0;
        loop {
            let mut used = carried;
            while used < buffer.len() {
                let n = source.read(&mut buffer[used..])?;
                if n == 0 {
                    break;
                }
                used += n;
            }
            let eof = used < buffer.len();
            let accepted = if validate {
                match std::str::from_utf8(&buffer[..used]) {
                    Ok(_) => used,
                    Err(error) if !eof && error.error_len().is_none() => error.valid_up_to(),
                    Err(_) => return Err(UTF8),
                }
            } else {
                used
            };
            if accepted > 0 {
                self.advance_stage(base, stage, &mut file, &mut hash, &buffer[..accepted])?
            }
            if eof {
                break;
            }
            buffer.copy_within(accepted..used, 0);
            carried = used - accepted;
        }
        require(stage.total.is_none_or(|n| n == stage.received), MISMATCH)?;
        Ok(())
    }
    pub(super) fn confirm_input(&self, base: &Path, stage: &mut Stage) -> Result<()> {
        stage.validated = true;
        stage.total = Some(stage.received);
        self.locked(base, true, |s| {
            self.parent(s, stage)?;
            stage.save(s, &self.installation)
        })
    }
}
