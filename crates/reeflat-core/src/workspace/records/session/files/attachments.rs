use super::*;
use crate::workspace::attachments::Content;
fn asset_type(module: &str) -> Option<&'static str> {
    match module {
        "notes" => Some("note"),
        "capsules" => Some("capsule"),
        "journal" => Some("journal"),
        "tasks" => Some("task"),
        _ => None,
    }
}
impl Control {
    fn attachment_status(&self, stores: &Stores, mut result: Value) -> Value {
        if stores.publication_configured && self.size > sync::MAX_OBJECT as u64 {
            result["localOnly"] = json!(true);
        }
        result
    }
    pub(super) fn is_attachment(&self) -> bool {
        if asset_type(&self.module_key).is_none() || !valid_digest(&self.content_hash) {
            return false;
        }
        let mime = match self.extension.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            _ => "application/octet-stream",
        };
        let directory = if mime.starts_with("image/") {
            "images"
        } else {
            "attachments"
        };
        self.mime.as_deref() == Some(mime)
            && self.relative_path
                == format!(
                    "{directory}/{}/{}.{}",
                    &self.content_hash[..2],
                    self.file,
                    self.extension
                )
    }
}
impl Session<'_> {
    pub(super) fn record_version(
        &self,
        s: &Stores,
        c: &Control,
        prior: Option<&Control>,
        control: &str,
        fingerprint: &str,
        packed: Option<&[u8]>,
    ) -> Result<()> {
        let tx = &s.db[1];
        let time = now();
        let deleted = c.content_deleted.then_some(time);
        for (uuid, kind) in [
            (&c.file, "managed-file"),
            (&c.version, "managed-file-version"),
            (&c.object, "file-object"),
        ] {
            if uuid == &c.file && prior.is_some() {
                continue;
            }
            require(tx.execute("INSERT OR IGNORE INTO entity_ownerships VALUES(?,'platform','platform',?,NULL,NULL)",params![uuid,kind])?==1,CONFLICT)?
        }
        tx.execute(
            "INSERT INTO file_objects VALUES(?,?,?,?,?,?,?,NULL)",
            params![
                c.object,
                c.content_hash,
                c.relative_object(),
                c.size,
                c.mime,
                time,
                time
            ],
        )?;
        require(tx.execute("INSERT INTO managed_files VALUES(1,?,?,NULL,?,?,?,?) ON CONFLICT(file_id) DO UPDATE SET revision=revision+1,updated_at=excluded.updated_at,deleted_at=?,logical_path=excluded.logical_path WHERE module_key=excluded.module_key AND revision=? AND file_extension=excluded.file_extension",params![time,time,c.file,self.module,c.extension,c.relative_path,deleted,c.expected_revision])?==1,CONFLICT)?;
        let previous = prior.map(|p| &p.version);
        tx.execute(
            "INSERT INTO managed_file_versions VALUES(?,?,?,NULL,?,?,?,?,?,?,?,?)",
            params![
                c.revision(),
                time,
                time,
                c.version,
                c.file,
                c.object,
                previous,
                c.request,
                digest(control),
                c.expected_state,
                c.content_deleted
            ],
        )?;
        let proof = json!({"outcome":"confirmed","workspace":null,"preferences":null,"revisions":null,"error":null,"fileVersion":{"control":c,"created":time,"previous":previous}});
        tx.execute(
            "INSERT INTO local_command_receipts VALUES(?,?,?,?,?,?)",
            params![
                s.g.device_id,
                c.request,
                self.module,
                fingerprint,
                canonical(&proof)?,
                time
            ],
        )?;
        self.check(true)?;

        if let Some(payload) = packed {
            tx.execute(
                "INSERT INTO file_payloads VALUES(?,?)",
                params![c.object, payload],
            )?;
        }
        Ok(())
    }
    pub(super) fn attachment_info(&self, s: &Stores, c: &Control, action: &str) -> Result<Value> {
        require(!c.content_deleted && c.is_attachment(), DENY)?;
        let mut result = c.metadata();
        result["size"] = json!(c.size.to_string());
        match action {
            "export" => {
                result["ticket"] = json!(s.grant_download(
                    &c.object,
                    &c.relative_object(),
                    c.size,
                    c.content_hash.clone(),
                    c.extension.clone()
                )?)
            }
            "head" => {}
            _ => return Err(ARG),
        }
        Ok(c.attachment_status(s, result))
    }
    pub(super) fn publish_attachment(&self, s: &Stores, v: &Value) -> Result<Value> {
        let kind = asset_type(&self.module).ok_or(DENY)?;
        self.check(true)?;
        let source = &v["attachment"];
        let name = string(source, "name");
        require(
            !name.trim().is_empty()
                && name.len() <= 512
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control),
            ARG,
        )?;
        let hash = string(source, "hash");
        require(
            valid_digest(hash)
                && number(v, "expectedRevision") == 0
                && v["expectedState"].is_null(),
            ARG,
        )?;
        let mut c = self.new_control(s, v)?;
        c.content_hash = hash.to_owned();
        c.size = string(v, "totalBytes").parse().map_err(|_| ARG)?;
        c.verify()?;
        require(
            c.is_attachment()
                && c.size > 0
                && self.fence(s, &c.request)?.is_none()
                && self.draft(s, &c.request, true)?.is_none()
                && self.draft(s, &c.request, false)?.is_none(),
            DENY,
        )?;
        let metadata = string(source, "metadataId");
        let path = format!("metadata/assets/{}/{}.json", &hash[..2], hash);
        let value = json!({"name":name,"metadataId":metadata,"assetId":c.file,"hash":hash,"size":c.size.to_string(),"extension":c.extension,"mime":c.mime,"importRequest":c.request,"width":0,"height":0});
        let bytes = encode(&value)?;
        let mut description=self.new_control(s,&json!({"fileId":metadata,"requestId":source["metadataRequestId"],"expectedRevision":0,"path":path,"fileExtension":"json","mime":format!("application/vnd.reeflat.{kind}-resource+json"),"totalBytes":bytes.len()}))?;
        description.content_hash = digest(&bytes);
        description.verify()?;
        let incoming = s.incoming(string(source, "ticket"))?;
        require(incoming.hash == hash && incoming.size == c.size, CONFLICT)?;
        if let Some(mime) = c.mime.as_deref().filter(|mime| mime.starts_with("image/")) {
            require(
                incoming
                    .format
                    .is_some_and(|format| format.to_mime_type() == mime),
                ARG,
            )?;
        }
        let db = &s.db[1];
        let tx = db.unchecked_transaction()?;
        for entry in [&description, &c] {
            require(!tx.prepare_cached("SELECT 1 FROM managed_files WHERE module_key=? AND lower(CASE WHEN logical_path<>'' THEN logical_path ELSE file_id||CASE WHEN file_extension='' THEN '' ELSE '.'||file_extension END END)=lower(?)")?.exists(params![self.module,entry.relative_path])?,CONFLICT)?;
        }
        let object = s.path.join("files").join(c.relative_object());
        let packed = match &incoming.content {
            Content::Packed(contents) => Some(contents.as_slice()),
            Content::Staged(stage) => {
                let dir = object.parent().ok_or(UNSAFE)?;
                backup::ensure_dir(dir)?;
                let pin = Pin::new(dir)?;
                let source = stage.path.join("content");
                require(open_file(&source)?.metadata()?.len() == c.size, CHANGED)?;
                #[cfg(any(target_os = "linux", target_os = "android"))]
                rename_noreplace(&source, &object)?;
                #[cfg(not(any(target_os = "linux", target_os = "android")))]
                {
                    fs::hard_link(&source, &object)?;
                    fs::remove_file(&source)?;
                }
                pin.sync()?;
                None
            }
        };
        for (entry, contents) in [(&description, Some(bytes.as_slice())), (&c, packed)] {
            let control = canonical(&entry.value())?;
            let fingerprint = database::fingerprint(&self.installation, &self.module, &control)?;
            self.record_version(s, entry, None, &control, &fingerprint, contents)?;
        }
        if c.size <= sync::MAX_OBJECT as u64 {
            s.queue_file(&description.request)?;
            s.queue_file(&c.request)?;
        }
        self.check(true)?;
        tx.commit()?;
        Ok(c.attachment_status(s, c.committed()))
    }
}
