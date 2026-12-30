use super::*;
pub(super) struct Draft {
    pub control: Control,
    pub revision: i64,
    pub received: usize,
    pub upload: bool,
}
pub(super) fn progress(c: &Control, revision: i64, received: usize) -> Value {
    let mut v = json!({"status":"uploading","requestId":c.request,"fileId":c.file,"path":c.path(),"expectedRevision":c.expected_revision,"totalBytes":c.size,"receivedBytes":received,"revision":revision,"ready":received as u64==c.size});
    if c.expected_state.is_some() {
        v["expectedState"] = json!(c.expected_state)
    }
    v
}
fn edit(original: &[u8], v: &Value) -> Result<Vec<u8>> {
    let source = std::str::from_utf8(original).map_err(|_| ARG)?;
    let edits = v["edits"].as_array().ok_or(ARG)?;
    require((1..=8).contains(&edits.len()), ARG)?;
    let mut bytes = vec![];
    let mut position = 0;
    for edit in edits {
        let start = usize::try_from(attachment_length(&edit["start"])?).map_err(|_| ARG)?;
        let end = usize::try_from(attachment_length(&edit["end"])?).map_err(|_| ARG)?;
        let text = edit["text"].as_str().ok_or(ARG)?;
        require(
            edit.as_object().is_some_and(|m| m.len() == 3)
                && text.encode_utf16().count() <= 8192
                && start >= position
                && end >= start
                && source.is_char_boundary(start)
                && source.is_char_boundary(end),
            ARG,
        )?;
        bytes.extend_from_slice(&original[position..start]);
        bytes.extend_from_slice(text.as_bytes());
        position = end;
    }
    bytes.extend_from_slice(&original[position..]);
    Ok(bytes)
}
impl Session<'_> {
    pub(super) fn draft(&self, s: &Stores, request: &str, upload: bool) -> Result<Option<Draft>> {
        let sql = if upload {
            "SELECT file_id,version_id,object_id,expected_revision,total_bytes,revision,content_hash,file_extension,logical_path,mime,expected_state,received_bytes,0 FROM plugin_file_uploads WHERE request_id=? AND installation_id=? AND module_key=?"
        } else {
            "SELECT file_id,version_id,object_id,expected_revision,byte_count,0,content_hash,file_extension,logical_path,mime,expected_state,byte_count,content_deleted FROM plugin_file_write_intents WHERE request_id=? AND installation_id=? AND module_key=?"
        };
        let draft = s.db[3]
            .query_row(sql, params![request, self.installation, self.module], |r| {
                Ok(Draft {
                    upload,
                    revision: r.get(5)?,
                    received: r.get(11)?,
                    control: Control {
                        file: r.get(0)?,
                        version: r.get(1)?,
                        object: r.get(2)?,
                        request: request.into(),
                        module_key: self.module.clone(),
                        expected_revision: r.get(3)?,
                        size: r.get(4)?,
                        content_hash: r.get(6)?,
                        extension: r.get(7)?,
                        relative_path: r.get(8)?,
                        mime: r.get(9)?,
                        expected_state: r.get(10)?,
                        content_deleted: r.get(12)?,
                    },
                })
            })
            .optional()?;
        if let Some(d) = &draft {
            d.control.verify()?;
            require(d.received as u64 <= d.control.size, BAD)?
        }
        Ok(draft)
    }
    pub(super) fn new_control(&self, s: &Stores, v: &Value) -> Result<Control> {
        let file = string(v, "fileId");
        let prior = self.current_file(s, file)?;
        let revision = number(v, "expectedRevision");
        require(
            prior.as_ref().map_or(0, Control::revision) == revision,
            CONFLICT,
        )?;
        let relative_path = if let Some(name) = v["path"].as_str() {
            self.logical(s, name)?
        } else {
            prior
                .as_ref()
                .map_or_else(String::new, |p| p.relative_path.clone())
        };
        let extension = v["fileExtension"].as_str().unwrap_or("txt").to_string();
        require(
            prior
                .as_ref()
                .is_none_or(|p| p.extension == extension && p.relative_path == relative_path),
            CONFLICT,
        )?;
        Ok(Control {
            file: file.into(),
            version: id()?,
            object: id()?,
            request: string(v, "requestId").into(),
            mime: v["mime"].as_str().map(str::to_owned),
            module_key: self.module.clone(),
            relative_path,
            extension,
            expected_state: v["expectedState"].as_str().map(str::to_owned),
            expected_revision: revision,
            content_hash: digest([]),
            size: number(v, "totalBytes") as u64,
            content_deleted: false,
        })
    }
    fn prepare_upload(&self, s: &Stores, op: &str, v: &Value) -> Result<Value> {
        let request = string(v, "requestId");
        let file = string(v, "fileId");
        require(
            self.fence(s, request)?.is_none()
                && self.committed(s, request)?.is_none()
                && self.draft(s, request, false)?.is_none(),
            CONFLICT,
        )?;
        let (c, bytes) = if op == "files.upload.begin" {
            (self.new_control(s, v)?, vec![])
        } else {
            self.check(false)?;
            let mut prior = self.current_file(s, file)?.ok_or(MISS)?;
            let original = prior.bytes(s)?;
            let bytes = if op == "files.candidate.capture" {
                require(s.db[3].prepare("SELECT 1 FROM plugin_file_projections WHERE module_key=? AND file_id=? AND phase='ready'")?.exists(params![self.module,file])?,CONFLICT)?;
                read(
                    &self.base(s).join(location(&s.db[3], &prior)?),
                    inline_budget(&self.module, &prior.extension),
                )?
            } else {
                require(
                    number(v, "expectedRevision") == prior.revision()
                        && v["expectedVersionId"]
                            .as_str()
                            .is_none_or(|h| h == prior.version),
                    CONFLICT,
                )?;
                edit(&original, v)?
            };
            prior.request = request.into();
            prior.content_deleted = false;
            prior.version = id()?;
            prior.object = id()?;
            prior.size = bytes.len() as u64;
            prior.content_hash = digest(&bytes);
            prior.expected_revision += 1;
            prior.expected_state = v["expectedState"].as_str().map(str::to_owned);
            (prior, bytes)
        };
        require(!c.external(), ARG)?;
        c.verify()?;
        if let Some(d) = self.draft(s, request, true)? {
            let old = d.control;
            require(
                old.file == file
                    && old.size == c.size
                    && old.expected_revision == c.expected_revision
                    && old.expected_state == c.expected_state
                    && old.extension == c.extension
                    && old.mime == c.mime
                    && old.path() == c.path()
                    && (op == "files.upload.begin" || old.content_hash == c.content_hash),
                CONFLICT,
            )?;
            return Ok(progress(&old, d.revision, d.received));
        }
        let db = s.db[3].unchecked_transaction()?;
        self.insert_upload(&db, &c, 0, &bytes)?;
        self.check(true)?;
        db.commit().map_err(|_| UNKNOWN)?;
        let mut result = progress(&c, 0, bytes.len());
        if op != "files.upload.begin" {
            result["contentHash"] = json!(c.content_hash)
        }
        Ok(result)
    }
    fn upload_operation(&self, s: &Stores, op: &str, v: &Value) -> Result<Value> {
        let request = string(v, "requestId");
        if op == "files.upload.begin" {
            if v["attachment"].is_object() {
                return self.publish_attachment(s, v);
            }
            return self.prepare_upload(s, op, v);
        }
        if matches!(op, "files.upload.state" | "files.upload.commit")
            && let Some(c) = self.committed(s, request)?
        {
            self.settle(s, &c).map_err(|_| UNKNOWN)?;
            return Ok(c.committed());
        }
        let d = match self.draft(s, request, true)? {
            Some(d) => d,
            None if op == "files.upload.read" => self.draft(s, request, false)?.ok_or(MISS)?,
            None if op == "files.upload.state" => {
                let mut report = self.outcome(s, v, false)?;
                report.as_object_mut().ok_or(BAD)?.remove("contentBase64");
                return Ok(report);
            }
            None => return Err(MISS),
        };
        let c = &d.control;
        require(
            v["revision"].as_i64().is_none_or(|rev| d.revision == rev),
            CONFLICT,
        )?;
        match op {
            "files.upload.append" => d.append(self, s, v),
            "files.upload.state" => Ok(progress(c, d.revision, d.received)),
            "files.upload.read" => {
                let source = if d.upload {
                    file_cache::Source::Upload(d.revision)
                } else {
                    file_cache::Source::Intent
                };
                let snapshot = c.snapshot(self, source, || d.verified(s))?;
                let mut result = json!({"requestId":request,"fileId":c.file,"revision":d.upload.then_some(d.revision),"totalBytes":c.size,"receivedBytes":d.received,"contentHash":c.content_hash});
                chunk(
                    &mut result,
                    snapshot.bytes(),
                    snapshot.text(),
                    v,
                    true,
                    false,
                )?;
                Ok(result)
            }
            "files.upload.commit" => {
                require(
                    d.received as u64 == c.size
                        && (v.get("totalBytes").is_none()
                            || number(v, "totalBytes") as u64 == c.size),
                    CONFLICT,
                )?;
                self.publish(s, c, &d.bytes(s)?)
            }
            "files.upload.discard" => {
                require(
                    v["fileId"] == c.file && self.draft(s, request, false)?.is_none(),
                    CONFLICT,
                )?;
                s.db[3].execute(
                    "DELETE FROM plugin_file_uploads WHERE request_id=?",
                    [request],
                )?;
                self.root.file_cache.lock().unwrap().forget_upload(request);
                Ok(Value::Null)
            }
            _ => Err(ARG),
        }
    }
    fn direct(&self, s: &Stores, op: &str, v: &Value) -> Result<Value> {
        let file = string(v, "fileId");
        let request = string(v, "requestId");
        let expected = number(v, "expectedRevision");
        if let Some(name) = v["presentationPath"].as_str() {
            require(op == "files.write" && expected == 0, ARG)?;
            valid_path(name)?;
        }
        if let Some(c) = self.committed(s, request)? {
            require(
                c.file == file
                    && c.expected_revision == expected
                    && c.content_deleted == (op == "files.delete")
                    && c.expected_state.as_deref() == v["expectedState"].as_str(),
                CONFLICT,
            )?;
            if op == "files.write" {
                require(
                    c.content_hash == digest(frame(v)?)
                        && c.extension == v["fileExtension"].as_str().unwrap_or("txt")
                        && c.mime.as_deref() == v["mime"].as_str()
                        && v["path"]
                            .as_str()
                            .is_none_or(|name| name == c.relative_path),
                    CONFLICT,
                )?
            }
            self.settle(s, &c).map_err(|_| UNKNOWN)?;
            return Ok(c.committed());
        }
        require(self.draft(s, request, true)?.is_none(), CONFLICT)?;
        if self.draft(s, request, false)?.is_some() {
            return Err(UNKNOWN);
        }
        if op == "files.write" {
            if let Some(name) = v["presentationPath"].as_str() {
                self.check_location(s, file, name)?
            }
            let bytes = frame(v)?;
            let mut c = self.new_control(s, v)?;
            c.content_hash = digest(&bytes);
            c.size = bytes.len() as u64;
            if let Some(name) = v["presentationPath"].as_str()
                && self.module != "platform"
                && c.expected_state.is_none()
                && name.split('/').count() <= 2
                && name.rsplit_once('/').map(|p| p.0)
                    == c.relative_path.rsplit_once('/').map(|p| p.0)
            {
                return self.publish_at(s, &c, &bytes, Some(name));
            }
            let ack = self.publish(s, &c, &bytes)?;
            if let Some(name) = v["presentationPath"].as_str() {
                self.relocate(s, &c, name)?
            }
            return Ok(ack);
        }
        require(expected > 0, ARG)?;
        let mut c = self.current_file(s, file)?.ok_or(MISS)?;
        require(
            expected == c.revision() && c.content_deleted == (op == "files.restore"),
            CONFLICT,
        )?;
        let bytes = c.bytes(s)?;
        c.request = request.into();
        c.version = id()?;
        c.object = id()?;
        c.expected_revision = expected;
        c.content_deleted = op == "files.delete";
        c.expected_state = v["expectedState"].as_str().map(str::to_owned);
        self.publish(s, &c, &bytes)
    }
    pub(in crate::workspace::records::session) fn files(
        &self,
        s: &Stores,
        op: &str,
        v: &Value,
    ) -> Result<Value> {
        let file = string(v, "fileId");
        match op {
            "files.write" | "files.delete" | "files.restore" => self.direct(s, op, v),
            "files.outcome" | "files.reconcile" => self.outcome(s, v, op == "files.reconcile"),
            "files.pending" => Ok(json!(ids(
                &s.db[3],
                "SELECT request_id FROM (SELECT request_id,created_at FROM plugin_file_write_intents WHERE installation_id=?1 AND module_key=?2 UNION ALL SELECT request_id,created_at FROM plugin_file_uploads WHERE installation_id=?1 AND module_key=?2 UNION ALL SELECT request_id,created_at FROM document_stages WHERE installation_id=?1 AND module_key=?2) GROUP BY request_id ORDER BY min(created_at),request_id LIMIT 129",
                params![self.installation, self.module]
            )?)),
            "files.candidate.capture" | "files.edit.prepare" => self.prepare_upload(s, op, v),
            "files.read" | "files.read.chunk" | "files.materialize" => {
                if op == "files.materialize" && v["checkOnly"] == true {
                    let name = string(v, "path");
                    require(!name.is_empty(), ARG)?;
                    require(
                        number(v, "revision")
                            == self
                                .current_file(s, file)?
                                .as_ref()
                                .map_or(0, Control::revision),
                        CONFLICT,
                    )?;
                    self.check_location(s, file, name)?;
                    return Ok(
                        json!({"status":"available","fileId":file,"revision":v["revision"]}),
                    );
                }
                let c = if op.starts_with("files.read") {
                    self.file_version(s, file, v["revision"].as_i64())?
                } else {
                    self.current_file(s, file)?.ok_or(MISS)?
                };
                require(
                    v["revision"].as_i64().is_none_or(|n| n == c.revision()),
                    CONFLICT,
                )?;
                if op == "files.read.chunk"
                    && !v["attachment"].is_string()
                    && c.mime.as_deref() == Some("application/json")
                    && c.expected_state.is_none()
                    && v["revision"].is_number()
                {
                    require(
                        self.current_file(s, file)?
                            .is_some_and(|head| head.revision() == c.revision()),
                        MISS,
                    )?;
                }
                if op == "files.read.chunk" && v["attachment"].is_string() {
                    let info = self.attachment_info(s, &c, string(v, "attachment"))?;
                    if let Some(ticket) = v["reuseTicket"].as_str() {
                        require(v["attachment"] == "head", ARG)?;
                        s.release_duplicate(ticket, &c.content_hash, c.size)?;
                    }
                    return Ok(info);
                }
                if op == "files.read.chunk" {
                    require(c.content_deleted == (v["deleted"] == true), MISS)?;
                    let snapshot = c.published(self, s)?;
                    let mut info = c.metadata();
                    info.as_object_mut()
                        .ok_or(BAD)?
                        .extend(snapshot.revisions.as_object().ok_or(BAD)?.clone());
                    chunk(&mut info, snapshot.bytes(), snapshot.text(), v, true, false)?;
                    return Ok(info);
                }
                let bytes = c.bytes(s)?;
                if op == "files.materialize" {
                    if let Some(name) = v["path"].as_str() {
                        self.check_location(s, file, name)?
                    }

                    if c.module_key == "notes" && c.extension == "md" {
                        self.reconcile_projection(s, &c)?;
                    }
                    self.materialize(s, &c, Some(&c), &bytes)?;
                    if let Some(name) = v["path"].as_str() {
                        self.relocate(s, &c, name)?
                    }
                    let result = json!({"status":"ready","fileId":file,"revision":c.revision(),"versionId":c.version});
                    return Ok(result);
                }
                require(c.content_deleted == (v["deleted"] == true), MISS)?;
                let mut info = c.metadata();
                if c.module_key == "notes" {
                    note_revisions(&mut info, &bytes);
                }
                chunk(
                    &mut info,
                    &bytes,
                    std::str::from_utf8(&bytes).ok(),
                    v,
                    false,
                    false,
                )?;
                Ok(info)
            }
            _ if op.starts_with("files.upload.") => self.upload_operation(s, op, v),
            _ if op.starts_with("files.conflicts.") => self.conflicts(s, op, v),
            _ => self.file_index(s, op, v),
        }
    }
}
impl Session<'_> {
    pub(in crate::workspace) fn extension_file(
        &self,
        name: &str,
        change: Option<(&[u8], i64)>,
    ) -> Result<Option<(String, i64, Vec<u8>)>> {
        require(
            self.module == "platform" && name.starts_with("extensions/"),
            DENY,
        )?;
        let mut s = self.root.inner.lock().unwrap();
        s.check()?;
        let logical = self.logical(&s, name)?;
        let existing:Option<String>=s.db[1].query_row("SELECT file_id FROM managed_files WHERE module_key='platform' AND logical_path=? AND deleted_at IS NULL",[&logical],|r|r.get(0)).optional()?;
        let prior = existing
            .as_ref()
            .map(|key| self.file_version(&s, key, None))
            .transpose()?;
        let Some((bytes, expected)) = change else {
            let Some(control) = prior else {
                return Ok(None);
            };
            require(
                control.size <= 1 << 20
                    && is_id(&control.object)
                    && control.module_key == "platform",
                BAD,
            )?;
            let packed = database::payload(&s.db[1], &control.object)?;
            let path = s.path.join("files").join(control.relative_object());
            let generation = s.g.generation.clone();
            drop(s);
            let content = match packed {
                Some(bytes) => bytes,
                None => read(&path, control.size)?,
            };
            let content = control.verify_content(content, control.size, BAD)?;
            require(self.root.generation().generation == generation, CONFLICT)?;
            return Ok(Some((control.file.clone(), control.revision(), content)));
        };
        require(!bytes.is_empty() && bytes.len() <= 1 << 20, LIMIT)?;
        require(
            prior.as_ref().map_or(0, Control::revision) == expected,
            CONFLICT,
        )?;
        if let Some(c) = prior
            && c.size == bytes.len() as u64
            && c.content_hash == digest(bytes)
        {
            drop(s);
            return self.extension_file(name, None);
        }
        let file = existing.unwrap_or(id()?);
        let mut c=self.new_control(&s,&json!({"requestId":id()?,"fileId":file,"expectedRevision":expected,"fileExtension":name.rsplit('.').next(),"path":logical,"totalBytes":bytes.len()}))?;
        c.content_hash = digest(bytes);
        self.publish(&s, &c, bytes)?;
        s.changed();
        Ok(Some((file, c.revision(), bytes.to_vec())))
    }
}
impl Session<'_> {
    pub(super) fn reconcile_projection(&self, s: &Stores, current: &Control) -> Result<()> {
        let Some((descriptor,hash))=s.db[3].query_row("SELECT descriptor,descriptor_hash FROM plugin_file_projections WHERE module_key=? AND file_id=? AND phase='ready'",params![self.module,current.file],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()? else{return Ok(())};
        require(digest(&descriptor) == hash, BAD)?;
        let saved: Value = serde_json::from_str(&descriptor)?;
        let baseline = &saved["baseline"];
        if self.module == "platform" {
            require(saved["location"] == current.relative_path, BAD)?;
        }
        if baseline["versionId"] == current.version {
            return Ok(());
        }
        let revision = baseline["expectedRevision"]
            .as_i64()
            .and_then(|n| n.checked_add(1))
            .ok_or(BAD)?;
        require(revision < current.revision(), CONFLICT)?;
        let previous = self.file_version(s, &current.file, Some(revision))?;
        require(previous.value() == *baseline, BAD)?;
        self.materialize(s, current, Some(&previous), &current.bytes(s)?)
    }
    pub(in crate::workspace) fn memory_ids(&self) -> Result<Vec<String>> {
        require(self.module == "platform", DENY)?;
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        let mut request =
            json!({"pathPrefix":"settings/agent-memory","fileExtension":"json","limit":20});
        let mut result = Vec::new();
        loop {
            let page = self.file_index(&s, "files.list", &request)?;
            for item in page["items"].as_array().ok_or(BAD)? {
                let key = string(item, "fileId");
                require(
                    is_id(key) && item["path"] == format!("settings/agent-memory/{key}.json"),
                    BAD,
                )?;
                result.push(key.to_owned());
            }
            if page["nextCursor"].is_null() {
                return Ok(result);
            }
            require(request["cursor"] != page["nextCursor"], BAD)?;
            request["cursor"] = page["nextCursor"].clone();
        }
    }
    pub(in crate::workspace) fn memory_setting(
        &self,
        key: &str,
        value: &Value,
        state: Option<&str>,
    ) -> Result<Value> {
        require(self.module == "platform" && is_id(key), DENY)?;
        require(canonical(value)?.len() <= 4096, ARG)?;
        let request = state.map(|_| id()).transpose()?;
        self.setting_at(key, value, request.as_deref().zip(state), true)
    }
    pub(in crate::workspace) fn shared_setting(
        &self,
        key: &str,
        value: &Value,
        change: Option<(&str, &str)>,
    ) -> Result<Value> {
        require(
            self.module == "platform"
                && key.len() <= 64
                && reeflat_contract::schema::plugin_key(key)
                && !key.starts_with("agent-memory-")
                && canonical(value)?.len() <= 4096,
            ARG,
        )?;
        self.setting_at(key, value, change, false)
    }
    fn setting_at(
        &self,
        key: &str,
        value: &Value,
        change: Option<(&str, &str)>,
        memory: bool,
    ) -> Result<Value> {
        let mut s = self.root.inner.lock().unwrap();
        s.check()?;
        let name = if memory {
            format!("settings/agent-memory/{key}.json")
        } else {
            format!("settings/k-{key}.json")
        };
        let state = |version: &str| digest(format!("{}\0{name}\0{version}", s.g.space_id));
        let snapshot = |c: &Control| -> Result<Value> {
            if memory && c.content_deleted {
                return Ok(json!({"value":null,"state":state(&c.version)}));
            }
            require(
                !c.content_deleted && c.extension == "json" && c.size <= 8192,
                BAD,
            )?;
            let v = wire::decode_value(&c.bytes(&s)?).map_err(|_| BAD)?;
            require(
                v.get("value").is_some() && valid_digest(string(&v, "priorState")),
                BAD,
            )?;
            let basis = if key == "mobile-home" {
                s.mobile_basis(&c.file, &c.version)?
            } else {
                None
            };
            Ok(json!({"value":v["value"],"state":basis.unwrap_or_else(||state(&c.version))}))
        };
        let file:Option<String>=s.db[1].query_row("SELECT file_id FROM managed_files WHERE module_key='platform' AND logical_path=? AND (deleted_at IS NULL OR ?)",params![name,memory],|r|r.get(0)).optional()?;
        if memory {
            require(file.as_deref().is_none_or(|file| file == key), BAD)?;
            require(!self.has_conflict(&s, key)?, CONFLICT)?;
        }
        let prior = file
            .as_ref()
            .map(|key| self.file_version(&s, key, None))
            .transpose()?;
        let current = prior.as_ref().map(snapshot).transpose()?;
        let Some((request, expected)) = change else {
            return Ok(current.unwrap_or_else(|| json!({"value":value,"state":state("")})));
        };
        require(is_id(request) && valid_digest(expected), ARG)?;
        let bytes = encode(&json!({"value":value,"priorState":expected}))?;
        if let Some(c) = self.committed(&s, request)? {
            require(c.relative_path == name && c.bytes(&s)? == bytes, CONFLICT)?;
            return snapshot(&c);
        }
        require(
            expected
                == current.as_ref().map_or_else(
                    || state(""),
                    |snapshot| snapshot["state"].as_str().unwrap_or_default().to_owned(),
                ),
            CONFLICT,
        )?;
        if let Some(previous) = current
            && previous["value"] == *value
        {
            return Ok(previous);
        }
        if (memory || key == "mobile-home")
            && let Some(current) = &prior
        {
            self.reconcile_projection(&s, current)?;
        }
        if memory && value.is_null() && prior.is_none() {
            return Ok(json!({"value":null,"state":expected}));
        }
        let file = match file {
            Some(file) => file,
            None if memory => key.to_string(),
            None => id()?,
        };
        let mut c=self.new_control(&s,&json!({"requestId":request,"fileId":file,"expectedRevision":prior.as_ref().map_or(0,Control::revision),"fileExtension":"json","path":name,"totalBytes":bytes.len()}))?;
        c.content_deleted = memory && value.is_null();
        c.content_hash = digest(&bytes);
        self.publish(&s, &c, &bytes)?;
        let result = json!({"value":value,"state":state(&c.version)});
        s.changed();
        Ok(result)
    }
}
