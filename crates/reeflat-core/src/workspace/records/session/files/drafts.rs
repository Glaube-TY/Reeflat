use super::*;
pub(super) struct Draft {
    pub control: Control,
    pub revision: i64,
    pub bytes: Vec<u8>,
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
        let start = edit["start"].as_u64().ok_or(ARG)? as usize;
        let end = edit["end"].as_u64().ok_or(ARG)? as usize;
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
fn dialog_file_state(token: &str, module: &str) -> bool {
    #[derive(Serialize)]
    struct State<'a> {
        module: &'a str,
        fingerprint: &'a str,
    }
    if token.len() > 1024 {
        return false;
    }
    let Ok(value) = wire::decode_value(token.as_bytes()) else {
        return false;
    };
    let fingerprint = string(&value, "fingerprint");
    value["module"] == module
        && valid_digest(fingerprint)
        && serde_json::to_string(&State {
            module,
            fingerprint,
        })
        .is_ok_and(|expected| token == expected)
}
impl Session<'_> {
    pub(in crate::workspace) fn dialog_source(&self, source: &Value) -> Result<String> {
        self.check(false)?;
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let control = self.file_version(
            &stores,
            string(source, "fileId"),
            Some(number(source, "revision")),
        )?;
        require(control.size <= 1 << 20 && !control.content_deleted, LIMIT)?;
        let bytes = control.bytes(&stores)?;
        let start = source["offset"].as_u64().unwrap_or_default() as usize;
        let slice = bytes.get(start..).ok_or(ARG)?;
        let result = std::str::from_utf8(slice).map_err(|_| ARG)?.to_owned();
        self.check(false)?;
        Ok(result)
    }
    pub(in crate::workspace) fn prepare_dialog_upload(
        &self,
        input: &Value,
        source: &Value,
        verify: impl FnOnce(&Connection) -> Result<String>,
        current: impl Fn() -> bool,
    ) -> Result<Value> {
        self.check(false)?;
        self.check(true)?;
        require(current(), DENY)?;
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let tx = stores.db[3].unchecked_transaction()?;
        let text = verify(&tx)?;
        let file = string(input, "fileId");
        let request = string(input, "requestId");
        let expected = number(input, "expectedRevision");
        require(
            file == string(source, "fileId") && expected == number(source, "revision"),
            CONFLICT,
        )?;
        require(
            is_id(request)
                && input.get("expectedState").is_none_or(|state| {
                    state
                        .as_str()
                        .is_some_and(|token| dialog_file_state(token, &self.module))
                })
                && input.get("fileExtension").is_none_or(Value::is_string)
                && input.get("mime").is_none_or(Value::is_string),
            ARG,
        )?;
        require(
            self.fence(&stores, request)?.is_none()
                && self.committed(&stores, request)?.is_none()
                && self.draft(&stores, request, false)?.is_none()
                && self.draft(&stores, request, true)?.is_none(),
            CONFLICT,
        )?;
        let mut control = self.file_version(&stores, file, Some(expected))?;
        require(control.size <= 1 << 20 && !control.content_deleted, LIMIT)?;
        let original = control.bytes(&stores)?;
        let offset = source["offset"].as_u64().unwrap_or_default() as usize;
        let prefix = original.get(..offset).ok_or(CONFLICT)?;
        let mut bytes = if let Some(edits) = input.get("prefixEdits") {
            if edits.as_array().is_some_and(Vec::is_empty) {
                prefix.to_vec()
            } else {
                edit(prefix, &json!({"edits":edits}))?
            }
        } else {
            prefix.to_vec()
        };
        bytes.extend_from_slice(text.as_bytes());
        require(bytes.len() <= 1 << 20, LIMIT)?;
        control.request = request.into();
        control.version = id()?;
        control.object = id()?;
        control.expected_revision = expected;
        control.expected_state = input["expectedState"].as_str().map(str::to_owned);
        control.mime = input["mime"].as_str().map(str::to_owned);
        control.extension = input["fileExtension"].as_str().unwrap_or("txt").into();
        control.size = bytes.len() as u64;
        control.content_hash = digest(&bytes);
        control.verify()?;
        let revision = i64::from(!bytes.is_empty());
        require(tx.query_row("SELECT count(*)<4096 AND coalesce(sum(total_bytes),0)+?<=41943040 AND count(*) FILTER(WHERE installation_id=? AND module_key=?)<128 FROM plugin_file_uploads",
            params![control.size,self.installation,self.module],|row| row.get(0))?,LIMIT)?;
        require(
            tx.execute(
                "INSERT INTO plugin_file_uploads VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    request,
                    self.installation,
                    self.module,
                    file,
                    control.version,
                    control.object,
                    expected,
                    control.size,
                    revision,
                    control.size,
                    control.content_hash,
                    control.extension,
                    control.relative_path,
                    control.mime,
                    control.expected_state,
                    bytes,
                    now()
                ],
            )? == 1,
            CONFLICT,
        )?;
        self.check(true)?;
        require(current(), DENY)?;
        tx.commit().map_err(|_| UNKNOWN)?;
        require(current(), UNKNOWN)?;
        let mut result = progress(&control, revision, control.size as usize);
        result["contentHash"] = json!(control.content_hash);
        Ok(result)
    }
    pub(super) fn draft(&self, s: &Stores, request: &str, upload: bool) -> Result<Option<Draft>> {
        let sql = if upload {
            "SELECT file_id,version_id,object_id,expected_revision,total_bytes,revision,content_hash,file_extension,logical_path,mime,expected_state,body,0 FROM plugin_file_uploads WHERE request_id=? AND installation_id=? AND module_key=?"
        } else {
            "SELECT file_id,version_id,object_id,expected_revision,byte_count,0,content_hash,file_extension,logical_path,mime,expected_state,body,content_deleted FROM plugin_file_write_intents WHERE request_id=? AND installation_id=? AND module_key=?"
        };
        let draft = s.db[3]
            .query_row(sql, params![request, self.installation, self.module], |r| {
                Ok(Draft {
                    upload,
                    revision: r.get(5)?,
                    bytes: r.get(11)?,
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
            require(d.control.content_hash == digest(&d.bytes), BAD)?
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
                read(&self.base(s).join(location(&s.db[3], &prior)?), 4 << 20)?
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
        require(!c.is_attachment() || c.size <= 1 << 20, LIMIT)?;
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
            return Ok(progress(&old, d.revision, d.bytes.len()));
        }
        require(s.db[3].execute("INSERT OR IGNORE INTO plugin_file_uploads VALUES(?,?,?,?,?,?,?,?,0,?,?,?,?,?,?,?,?)",params![request,self.installation,self.module,file,c.version,c.object,c.expected_revision,c.size,bytes.len(),c.content_hash,c.extension,c.relative_path,c.mime,c.expected_state,bytes,now()])?==1,CONFLICT)?;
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
            return Ok(c.committed());
        }
        let mut d = match self.draft(s, request, true)? {
            Some(d) => d,
            None if op == "files.upload.read" => self.draft(s, request, false)?.ok_or(MISS)?,
            None if op == "files.upload.state" => {
                let mut report = self.outcome(s, v, false)?;
                report.as_object_mut().ok_or(BAD)?.remove("contentBase64");
                return Ok(report);
            }
            None => return Err(MISS),
        };
        let c = &mut d.control;
        require(
            v["revision"].as_i64().is_none_or(|rev| d.revision == rev),
            CONFLICT,
        )?;
        match op {
            "files.upload.append" => {
                let frame = frame(v)?;
                require(
                    number(v, "offset") as usize == d.bytes.len()
                        && (d.bytes.len() + frame.len()) as u64 <= c.size,
                    CONFLICT,
                )?;
                d.bytes.extend(frame);
                c.content_hash = digest(&d.bytes);
                d.revision += 1;
                s.db[3].execute("UPDATE plugin_file_uploads SET body=?,received_bytes=?,content_hash=?,revision=? WHERE request_id=?",params![d.bytes,d.bytes.len(),c.content_hash,d.revision,request])?;
                Ok(progress(c, d.revision, d.bytes.len()))
            }
            "files.upload.state" => Ok(progress(c, d.revision, d.bytes.len())),
            "files.upload.read" => {
                self.check(false)?;
                let mut result = json!({"requestId":request,"fileId":c.file,"revision":d.upload.then_some(d.revision),"totalBytes":c.size,"receivedBytes":d.bytes.len(),"contentHash":c.content_hash});
                chunk(&mut result, &d.bytes, v, true, false)?;
                Ok(result)
            }
            "files.upload.commit" => {
                require(d.bytes.len() as u64 == c.size, CONFLICT)?;
                self.publish(s, c, &d.bytes)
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
                "SELECT request_id FROM (SELECT request_id,created_at FROM plugin_file_write_intents WHERE installation_id=?1 AND module_key=?2 UNION ALL SELECT request_id,created_at FROM plugin_file_uploads WHERE installation_id=?1 AND module_key=?2) ORDER BY created_at,request_id LIMIT 129",
                params![self.installation, self.module]
            )?)),
            "files.candidate.capture" | "files.edit.prepare" => self.prepare_upload(s, op, v),
            "files.read" | "files.read.chunk" | "system.files.open" | "files.materialize" => {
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
                if op == "system.files.open" {
                    self.check(false)?;
                    let mut name = string(v, "name").to_string();
                    require(leaf(&name), ARG)?;
                    if !name.contains('.') {
                        name.push('.');
                        name.push_str(&c.extension)
                    }
                    require(
                        leaf(&name)
                            && c.size <= 1 << 20
                            && name
                                .rsplit_once('.')
                                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case(&c.extension))
                            && matches!(
                                c.extension.as_str(),
                                "txt"
                                    | "md"
                                    | "markdown"
                                    | "log"
                                    | "csv"
                                    | "tsv"
                                    | "json"
                                    | "xml"
                                    | "yaml"
                                    | "yml"
                                    | "toml"
                                    | "ini"
                                    | "pdf"
                                    | "rtf"
                                    | "doc"
                                    | "docx"
                                    | "odt"
                                    | "xls"
                                    | "xlsx"
                                    | "ods"
                                    | "ppt"
                                    | "pptx"
                                    | "odp"
                                    | "epub"
                                    | "mobi"
                                    | "png"
                                    | "jpg"
                                    | "jpeg"
                                    | "gif"
                                    | "webp"
                                    | "bmp"
                                    | "tif"
                                    | "tiff"
                                    | "avif"
                                    | "heic"
                                    | "mp3"
                                    | "wav"
                                    | "flac"
                                    | "ogg"
                                    | "m4a"
                                    | "mp4"
                                    | "mkv"
                                    | "mov"
                                    | "avi"
                                    | "webm"
                                    | "zip"
                                    | "7z"
                                    | "rar"
                                    | "tar"
                                    | "gz"
                            ),
                        DENY,
                    )?;
                    let folder = s
                        .path
                        .join("files/.platform/open")
                        .join(&c.content_hash[..2])
                        .join(&c.content_hash);
                    backup::ensure_dir(&folder)?;
                    let pin = Pin::new(&folder)?;
                    let path = folder.join(&name);
                    if !present(&path)? {
                        write_new(&path, &bytes)?;
                        let mut permissions = path.metadata()?.permissions();
                        permissions.set_readonly(true);
                        fs::set_permissions(&path, permissions)?;
                    }
                    require(
                        recovery::hash_file(&path)? == (c.size, c.content_hash.clone()),
                        BAD,
                    )?;
                    self.check(true)?;
                    pin.verify()?;
                    self.authority
                        .open(&path, &c.content_hash, c.size as usize)?;
                    return Ok(Value::Null);
                }
                let mut info = c.metadata();
                if c.module_key == "notes" {
                    note_revisions(&mut info, &bytes);
                }
                chunk(&mut info, &bytes, v, op == "files.read.chunk", false)?;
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
            return prior
                .map(|c| Ok((c.file.clone(), c.revision(), c.bytes(&s)?)))
                .transpose();
        };
        require(
            prior.as_ref().map_or(0, Control::revision) == expected,
            CONFLICT,
        )?;
        if let Some(c) = prior
            && c.bytes(&s)? == bytes
        {
            return Ok(Some((c.file.clone(), c.revision(), bytes.to_vec())));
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
        for _ in 0..7 {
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
            request["cursor"] = page["nextCursor"].clone();
        }
        Err(LIMIT)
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
