use super::*;
impl DifferenceExport {
    fn capture(s: &Stores, key: &str, epoch: &str, file: &File) -> Result<Self> {
        Ok(Self {
            key: key.into(),
            epoch: epoch.into(),
            generation: s.g.generation.clone(),
            identity: identity(file)?,
            size: file.metadata()?.len(),
        })
    }
}
impl Host {
    fn may_manage(&self, b: &Value) -> bool {
        b["role"] == "hub"
            && (string(b, "issuer").is_empty()
                || self.authority().is_ok_and(|authority| {
                    authority.is_some_and(|server| server.server_key() == b["serverKey"])
                }))
    }
    pub fn difference_source(&self, key: &str) -> Result<File> {
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        let b = s.sync_binding()?;
        let file = s.difference_file(key)?;
        let token = DifferenceExport::capture(&s, key, string(&b, "epoch"), &file)?;
        require(
            !self.closed.load(Ordering::Acquire)
                && !s.offline
                && b["role"] == "client"
                && self.difference_export.lock().unwrap().as_ref() == Some(&token),
            DENIED,
        )?;
        Ok(file)
    }
    pub fn save_difference(
        &self,
        key: &str,
        target: &Path,
        mut progress: impl FnMut(u64, u64) -> bool,
    ) -> Result<()> {
        use std::io::Write;
        let mut source = self.difference_source(key)?;
        let size = source.metadata()?.len();
        let folder = target.parent().ok_or(INVALID)?;
        let pin = Pin::new(folder)?;
        backup::check_space(folder, size)?;
        let previous = if present(target)? {
            Some(file_id(target)?)
        } else {
            None
        };
        require(previous != Some(identity(&source)?), CONFLICT)?;
        let staged = folder.join(format!(".{}.part", id()?));
        let mut output = File::create_new(&staged)?;
        let token = identity(&output)?;
        let result = (|| -> Result<()> {
            let mut offset = 0;
            let mut block = vec![0; 256 << 10];
            while offset < size {
                require(
                    !self.closed.load(Ordering::Acquire) && progress(offset, size),
                    DENIED,
                )?;
                let n = (size - offset).min(block.len() as u64) as usize;
                source.read_exact(&mut block[..n])?;
                output.write_all(&block[..n])?;
                offset += n as u64;
            }
            output.sync_all()?;
            drop(output);
            self.difference_source(key)?;
            pin.verify()?;
            require(
                file_id(&staged)? == token
                    && previous
                        == if present(target)? {
                            Some(file_id(target)?)
                        } else {
                            None
                        }
                    && progress(size, size),
                CHANGED,
            )?;
            fs::rename(&staged, target)?;
            Ok(())
        })();
        if result.is_err() && file_id(&staged).is_ok_and(|p| p == token) {
            let _ = fs::remove_file(staged);
        }
        result
    }
    pub fn upload_difference(
        &self,
        path: &Path,
        mut progress: impl FnMut(u64, u64) -> bool,
    ) -> Result<Value> {
        let source = open_file(path)?;
        let token = identity(&source)?;
        let size = source.metadata()?.len();
        self.receive_difference(&source, size, |offset, total| {
            progress(offset, total)
                && (offset < total
                    || file_id(path).is_ok_and(|current| current == token)
                        && source.metadata().is_ok_and(|meta| meta.len() == size))
        })
    }
    pub fn receive_difference(
        &self,
        source: impl Read,
        size: u64,
        mut progress: impl FnMut(u64, u64) -> bool,
    ) -> Result<Value> {
        let binding = self.setting(BINDING)?.ok_or(DENIED)?;
        let authorize = || {
            require(
                !self.closed.load(Ordering::Acquire)
                    && self.may_manage(&binding)
                    && self.setting(CROSSING)?.is_none()
                    && self.setting(BUCKET)?.is_none()
                    && !legacy_relay(&self.root.inner.lock().unwrap())?,
                DENIED,
            )
        };
        authorize()?;
        self.root.receive_difference(
            &binding,
            source,
            size,
            |offset, total| !self.closed.load(Ordering::Acquire) && progress(offset, total),
            authorize,
        )
    }
    pub(super) fn maintenance(&self, ctx: &Context, kind: &str, v: &Value) -> Result<Value> {
        let op = string(v, "action");
        require(
            shape(v, "context", "action decisionId deviceId id offset chunk")
                && matches!(
                    (kind, op),
                    ("read", "")
                        | (
                            "change",
                            "export" | "upload" | "import" | "seal" | "activate" | "retire"
                        )
                ),
            INVALID,
        )?;
        let key = string(v, "id");
        let offset = match v.get("offset") {
            Some(n) => n.as_u64().ok_or(INVALID)?,
            None => 0,
        };
        let b = self.setting(BINDING)?.unwrap_or_default();
        let admin = self.may_manage(&b);
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        require(s.sync_binding()? == b, CONFLICT)?;
        if kind == "read" && !key.is_empty() {
            if b["role"] == "client" {
                let token = DifferenceExport::capture(
                    &s,
                    key,
                    string(&b, "epoch"),
                    &s.difference_file(key)?,
                )?;
                require(
                    self.difference_export.lock().unwrap().as_ref() == Some(&token),
                    DENIED,
                )?;
            } else {
                require(
                    admin
                        && array(&s.maintenance_review(&b, admin)?, "imports")
                            .iter()
                            .any(|entry| entry["id"] == key),
                    DENIED,
                )?;
            }
            return s.read_difference(key, offset);
        }
        if kind == "change" {
            require(!s.offline && !self.closed.load(Ordering::Acquire), DENIED)?;
            let epoch = string(&b, "epoch");
            if matches!(op, "export" | "import") {
                drop(s);
                let authorize = || {
                    ctx.check_current().map_err(|_| DENIED)?;
                    require(
                        !self.closed.load(Ordering::Acquire)
                            && self.setting(BINDING)?.as_ref() == Some(&b)
                            && self.setting(CROSSING)?.is_none()
                            && self.setting(BUCKET)?.is_none()
                            && (op != "import" || self.may_manage(&b)),
                        DENIED,
                    )
                };
                if op == "export" {
                    let reply = self.root.export_difference(epoch, authorize)?;
                    let key = string(&reply, "id");
                    let s = self.root.inner.lock().unwrap();
                    require(s.sync_binding()? == b, CONFLICT)?;
                    let file = s.difference_file(key)?;
                    *self.difference_export.lock().unwrap() =
                        Some(DifferenceExport::capture(&s, key, epoch, &file)?);
                    return Ok(reply);
                }
                require(admin, DENIED)?;
                self.root
                    .import_difference(epoch, string(v, "decisionId"), key, authorize)?;
                return self
                    .root
                    .inner
                    .lock()
                    .unwrap()
                    .maintenance_review(&b, admin);
            }
            require(admin, DENIED)?;
            if op == "upload" {
                return s.upload_difference(
                    epoch,
                    key,
                    offset,
                    &STANDARD.decode(string(v, "chunk")).map_err(|_| INVALID)?,
                );
            }
            s.change_maintenance(epoch, v)?;
        }
        s.maintenance_review(&b, admin)
    }
    pub(super) fn conflicts(&self, kind: &str, v: &Value) -> Result<Value> {
        require(v["surfaceId"].is_null(), DENIED)?;
        if kind == "list" {
            return self.root.file_conflicts(&v["target"]);
        }
        if kind == "version" {
            use std::io::{Seek, SeekFrom};
            let choice = json!({"fileId":v["fileId"],"conflictFingerprint":v["fingerprint"],"transactionId":v["transactionId"]});
            let blob = self.root.file_choice(&choice)?;
            let offset = u64::try_from(number(v, "offset")).map_err(|_| INVALID)?;
            require(offset <= blob.bytes.0 as u64, INVALID)?;
            let mut stream = self.root.sync_object(&blob)?;
            stream.seek(SeekFrom::Start(offset))?;
            let mut piece = vec![];
            stream.take(65536).read_to_end(&mut piece)?;
            let end = offset + piece.len() as u64;
            return Ok(
                json!({"contentBase64":STANDARD.encode(piece),"offset":offset,"size":blob.bytes.0,"fileId":v["fileId"],"nextOffset":(end<blob.bytes.0 as u64).then_some(end)}),
            );
        }
        let request = string(v, "requestId");
        require(
            is_id(request) && is_id(string(v, "fileId")) && is_id(string(v, "transactionId")),
            CONFLICT,
        )?;
        let mut selected = json!({"fileId":v["fileId"],"transactionId":v["transactionId"],"conflictFingerprint":v["conflictFingerprint"]});
        let staged = kind == "resolve" && v["action"] == "stage";
        if staged {
            require(
                shape(
                    v,
                    "context requestId fileId conflictFingerprint transactionId action baseVersionId offset chunk finish",
                    "upload",
                ),
                INVALID,
            )?;
            let part = self.root.stage_merge(&self.context, v)?;
            return Ok(
                json!({"status":"staged","requestId":request,"selection":part,"published":false}),
            );
        }
        require(
            shape(
                v,
                "context requestId fileId conflictFingerprint transactionId",
                if kind == "resolve" { "candidate" } else { "" },
            ),
            INVALID,
        )?;
        if let Some(receipt) = v.get("candidate") {
            require(
                receipt["format"] == "managed-merge-candidate-v1"
                    && receipt["heads"] == selected["conflictFingerprint"],
                INVALID,
            )?;
            selected["blob"] = json!({"sha256":receipt["sha256"],"bytes":receipt["bytes"]});
        }
        let result = |status: &str, selection: Value| json!({"status":status,"requestId":request,"selection":selection,"published":status=="confirmed"});
        let Some(binding) = self.setting(BINDING)? else {
            return Ok(result("unknown", Value::Null));
        };
        let epoch = string(&binding, "epoch");
        {
            let s = self.root.inner.lock().unwrap();
            s.check()?;
            let db = &s.db[1];
            let existing = db
                .query_row(
                    "SELECT body,server_seq FROM sync_outbox WHERE request_id=? AND epoch=?",
                    params![request, epoch],
                    |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<i64>>(1)?)),
                )
                .optional()?;
            if let Some((raw, seq)) = existing {
                let batch: sync::Batch = serde_json::from_slice(&raw)?;
                let choice = batch
                    .units
                    .first()
                    .and_then(|u| u.file_resolution.clone())
                    .ok_or(CONFLICT)?;
                require(
                    ["fileId", "transactionId", "conflictFingerprint"]
                        .iter()
                        .all(|k| choice[k] == selected[k])
                        && (kind == "outcome" || selected == choice),
                    CONFLICT,
                )?;
                let published=seq.is_some_and(|n|db.query_row("SELECT EXISTS(SELECT 1 FROM hub_sync_log WHERE server_seq=? AND request_id=? AND published=1)",params![n,request],|r|r.get::<_,bool>(0)).unwrap_or(false));
                return Ok(result(
                    if published { "confirmed" } else { "unknown" },
                    choice,
                ));
            }
        }
        if kind == "outcome" {
            return Ok(result("not-found", Value::Null));
        }
        let generation = self
            .root
            .member_generation(epoch)?
            .or_else(|| binding["memberGeneration"].as_str().map(str::to_owned))
            .ok_or(DENIED)?;
        require(
            binding["paused"] != true && binding["revoked"] != true,
            DENIED,
        )?;
        if v.get("candidate").is_some() {
            let blob = self.root.accept_merge(&self.context, v)?;
            require(
                json!(blob) == selected["blob"]
                    && self.setting(BINDING)?.as_ref() == Some(&binding),
                CONFLICT,
            )?;
        }
        self.root.queue_choice_checked(
            epoch,
            &generation,
            request,
            selected.clone(),
            v["candidate"]["baseFingerprint"].as_str(),
        )?;
        if let Some(thread) = self.replication.lock().unwrap().as_ref() {
            thread.thread().unpark();
        }
        Ok(result("unknown", selected))
    }
}
