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
    fn difference_source(&self, key: &str) -> Result<File> {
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
            let mut block = [0; 8192];
            while offset < size {
                require(
                    !self.closed.load(Ordering::Acquire) && progress(offset, size),
                    DENIED,
                )?;
                let n = (size - offset).min(8192) as usize;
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
        let mut source = open_file(path)?;
        let b = self.setting(BINDING)?.ok_or(DENIED)?;
        require(self.may_manage(&b), DENIED)?;
        let generation = self.root.generation();
        let size = source.metadata()?.len();
        require((1..=256 << 20).contains(&size), INVALID)?;
        let mut offset = 0;
        let mut key = String::new();
        let mut block = [0; 8192];
        while offset < size {
            require(
                !self.closed.load(Ordering::Acquire) && progress(offset, size),
                DENIED,
            )?;
            let n = (size - offset).min(8192) as usize;
            source.read_exact(&mut block[..n])?;
            let s = self.root.inner.lock().unwrap();
            require(s.g == generation, CHANGED)?;
            let reply = s.upload_difference(string(&b, "epoch"), &key, offset, &block[..n])?;
            if key.is_empty() {
                key = string(&reply, "id").to_owned();
            }
            offset += n as u64;
            require(reply["id"] == key && reply["offset"] == offset, CONFLICT)?;
        }
        require(
            progress(size, size)
                && file_id(path)? == identity(&source)?
                && source.metadata()?.len() == size
                && self.may_manage(&b),
            CONFLICT,
        )?;
        Ok(json!({"id":key,"size":size}))
    }
    pub(super) fn maintenance(&self, kind: &str, v: &Value) -> Result<Value> {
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
            return s.read_difference(key, offset);
        }
        if kind == "change" {
            require(!s.offline && !self.closed.load(Ordering::Acquire), DENIED)?;
            let epoch = string(&b, "epoch");
            if op == "export" {
                let reply = s.export_difference(epoch)?;
                let key = string(&reply, "id");
                let file = s.difference_file(key)?;
                *self.difference_export.lock().unwrap() =
                    Some(DifferenceExport::capture(&s, key, epoch, &file)?);
                return Ok(reply);
            }
            require(admin, DENIED)?;
            match op {
                "upload" => {
                    return s.upload_difference(
                        epoch,
                        key,
                        offset,
                        &STANDARD.decode(string(v, "chunk")).map_err(|_| INVALID)?,
                    );
                }
                "import" => s.import_difference(epoch, string(v, "decisionId"), key)?,
                _ => {
                    s.change_maintenance(epoch, v)?;
                }
            }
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
            let list = self.root.file_conflicts(&Value::Null)?;
            let file = array(&list, "items")
                .iter()
                .find(|i| i["fingerprint"] == v["fingerprint"])
                .ok_or(CONFLICT)?;
            let choice = json!({"fileId":file["fileId"],"conflictFingerprint":v["fingerprint"],"transactionId":v["transactionId"]});
            let blob = self.root.file_choice(&choice)?;
            let offset = u64::try_from(number(v, "offset")).map_err(|_| INVALID)?;
            require(offset <= blob.bytes.0 as u64, INVALID)?;
            let mut stream = self.root.sync_object(&blob)?;
            stream.seek(SeekFrom::Start(offset))?;
            let mut piece = vec![];
            stream.take(65536).read_to_end(&mut piece)?;
            let end = offset + piece.len() as u64;
            return Ok(
                json!({"contentBase64":STANDARD.encode(piece),"offset":offset,"size":blob.bytes.0,"fileId":file["fileId"],"nextOffset":(end<blob.bytes.0 as u64).then_some(end)}),
            );
        }
        let request = string(v, "requestId");
        require(
            is_id(request) && is_id(string(v, "fileId")) && is_id(string(v, "transactionId")),
            CONFLICT,
        )?;
        let mut selected = json!({"fileId":v["fileId"],"transactionId":v["transactionId"],"conflictFingerprint":v["conflictFingerprint"]});
        let replacement = if let Some(raw) = v["sourceBase64"].as_str() {
            require(raw.len() <= ((4usize << 20).div_ceil(3)) * 4, LARGE)?;
            let bytes = STANDARD.decode(raw).map_err(|_| INVALID)?;
            require(
                (1..=4 << 20).contains(&bytes.len())
                    && !bytes.contains(&0)
                    && std::str::from_utf8(&bytes).is_ok(),
                INVALID,
            )?;
            let blob = sync::Blob {
                sha256: digest(&bytes),
                bytes: Sequence(bytes.len() as i64),
            };
            selected["blob"] = json!(blob);
            Some((blob, bytes))
        } else {
            None
        };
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
        if let Some((blob, bytes)) = replacement {
            self.root.store_sync_object(&blob, &bytes[..])?
        }
        self.root
            .queue_choice(epoch, &generation, request, selected.clone())?;
        if let Some(thread) = self.replication.lock().unwrap().as_ref() {
            thread.thread().unpark();
        }
        Ok(result("unknown", selected))
    }
}
