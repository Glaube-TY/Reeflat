use super::*;

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Reference {
    pub plugin_key: String,
    pub entity_id: String,
    pub title: String,
}
#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Attachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: usize,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Draft {
    pub session_id: String,
    pub revision: i64,
    pub text: String,
    pub references: Vec<Reference>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_contents: Vec<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Chunk {
    session_id: String,
    revision: i64,
    attachment: Attachment,
    offset: usize,
    content_base64: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    attachment: Attachment,
    revision: i64,
    blob: String,
    received: usize,
    carry: Vec<u8>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct InputPiece {
    session_id: String,
    revision: i64,
    upload: String,
    part: usize,
    text: String,
}
pub(super) fn attachment_text(bytes: &[u8]) -> Result<&str> {
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    require(
        bytes
            .iter()
            .all(|b| matches!(b,b'\t'|b'\r'|b'\n'|32..=126|128..)),
        INVALID,
    )?;
    Ok(text)
}
impl Attachment {
    fn valid(&self) -> bool {
        is_id(&self.id)
            && !matches!(self.name.as_str(), "" | "." | "..")
            && self.name.trim() == self.name
            && self.name.len() <= 120
            && !self.name.contains(['/', '\\', ':'])
            && !self.name.chars().any(char::is_control)
            && self.size > 0
            && matches!(
                self.mime.as_str(),
                "text/plain" | "text/markdown" | "image/png" | "image/gif" | "image/jpeg"
            )
    }
}
impl Upload {
    fn validate_text(&mut self, chunk: &[u8], last: bool) -> Result<()> {
        self.carry.extend_from_slice(chunk);
        let valid = match std::str::from_utf8(&self.carry) {
            Ok(_) => self.carry.len(),
            Err(e) if !last && e.error_len().is_none() => e.valid_up_to(),
            Err(_) => return Err(INVALID),
        };
        attachment_text(&self.carry[..valid])?;
        self.carry.drain(..valid);
        Ok(())
    }
}
pub(super) fn valid(items: &[Attachment]) -> bool {
    let mut ids = BTreeSet::new();
    items
        .iter()
        .all(|item| item.valid() && ids.insert(&item.id))
}
impl Providers {
    pub(super) fn attach_selection(
        &self,
        h: &Host,
        ctx: &Context,
        mut input: Value,
    ) -> Result<Value> {
        use crate::workspace::attachments::{Content, hex_digest};
        use std::io::{Cursor, Read};
        let ticket = input
            .as_object_mut()
            .and_then(|fields| fields.remove("ticket"))
            .ok_or(INVALID)?;
        require(input.get("contentBase64").is_none(), INVALID)?;
        input["contentBase64"] = json!("");
        let request: Chunk = parse(input)?;
        let attachment = request.attachment;
        require(
            request.offset == 0 && request.revision >= 0 && attachment.valid(),
            INVALID,
        )?;
        ctx.check_current().map_err(|_| DENIED)?;
        let upload = {
            let stores = h.root.inner.lock().unwrap();
            stores.check()?;
            require(!h.closed.load(Ordering::Acquire), DENIED)?;
            stores.incoming(ticket.as_str().ok_or(INVALID)?)?
        };
        require(upload.size == attachment.size as u64, INVALID)?;
        let mut source: Box<dyn Read + '_> = match &upload.content {
            Content::Packed(bytes) => Box::new(Cursor::new(bytes)),
            Content::Staged(stage) => Box::new(open_file(&stage.path.join("content"))?),
        };
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buffer = vec![0; attachment.size.min(49152 * 16)];
        let mut offset = 0;
        loop {
            let length = buffer.len().min(attachment.size - offset);
            let parts = &mut buffer[..length];
            source.read_exact(parts)?;
            hash.update(parts);
            let complete = offset + length == attachment.size;
            if complete {
                require(
                    source.read(&mut [0])? == 0 && hex_digest(hash.clone()) == upload.hash,
                    CONFLICT,
                )?;
            }
            let progress = self.access(h, ctx, |store| {
                let tx = store.db.unchecked_transaction()?;
                let mut reply = Value::Null;
                for bytes in parts.chunks(49152) {
                    reply = store.append_attachment(
                        request.session_id.clone(),
                        request.revision,
                        attachment.clone(),
                        offset,
                        bytes.to_vec(),
                    )?;
                    offset += bytes.len();
                    require(reply["nextOffset"] == offset, CONFLICT)?;
                }
                ctx.check_current().map_err(|_| DENIED)?;
                tx.commit().map_err(|_| UNKNOWN)?;
                Ok(reply)
            })?;
            if complete {
                return Ok(progress);
            }
        }
    }
}
impl Draft {
    fn public(mut self) -> Value {
        self.attachment_contents.clear();
        if self.text.len() <= 64 << 10 {
            return json!(self);
        }
        let bytes = self.text.len();
        self.text.clear();
        let mut result = json!(self);
        result["inputBytes"] = json!(bytes);
        result
    }
    fn commit(self, store: &Store<'_>) -> Result<Value> {
        store.save_draft(&self)?;
        store.clear_upload(&self.session_id)?;
        store.remove_prefix(&format!("input-part:{}:", self.session_id))?;
        Ok(self.public())
    }
}
impl Store<'_> {
    pub(super) fn save_draft(&self, draft: &Draft) -> Result<()> {
        let key = format!("draft:{}", draft.session_id);
        let prefix = format!("draft-body:{}:", draft.session_id);
        self.remove_prefix(&prefix)?;
        if draft.text.len() <= 64 << 10 {
            return self.save(&key, draft);
        }
        let mut record = json!(draft);
        record["text"] = json!("");
        self.save(&key, &record)?;
        let mut remaining = draft.text.as_str();
        let mut offset = 0;
        while !remaining.is_empty() {
            let piece = clip(remaining, stream::PART);
            self.save(&format!("{prefix}{offset:016}"), &piece)?;
            offset += piece.len();
            remaining = &remaining[piece.len()..];
        }
        Ok(())
    }
    pub(super) fn clear_upload(&self, sid: &str) -> Result<()> {
        let key = format!("draft-upload:{sid}");
        if let Some(upload) = self.read::<Upload>(&key)? {
            require(is_id(&upload.blob), BAD)?;
            self.remove_prefix(&format!("agent-part:{}:", upload.blob))?;
            self.remove(&key)?;
        }
        Ok(())
    }
    pub(super) fn file_piece(&self, reference: &str, offset: usize) -> Result<Vec<u8>> {
        let Some(blob) = reference.strip_prefix('@') else {
            require(offset == 0, BAD)?;
            return B64.decode(reference).map_err(|_| BAD);
        };
        require(is_id(blob), BAD)?;
        let encoded = self
            .read::<String>(&format!("agent-part:{blob}:{offset:020}"))?
            .ok_or(BAD)?;
        let bytes = B64.decode(encoded).map_err(|_| BAD)?;
        require(!bytes.is_empty(), BAD)?;
        Ok(bytes)
    }
    pub(super) fn file_bytes(&self, reference: &str, limit: usize) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        while bytes.len() < limit {
            let section = self.file_piece(reference, bytes.len())?;
            require(!section.is_empty(), BAD)?;
            bytes.extend_from_slice(&section[..section.len().min(limit - bytes.len())]);
        }
        Ok(bytes)
    }
    fn check_image(&self, reference: &str, file: &Attachment) -> Result<()> {
        use std::io::{BufReader, Seek, Write};
        let mut source = tempfile::tempfile_in(self.path.join("files/.platform"))?;
        let mut offset = 0;
        while offset < file.size {
            let section = self.file_piece(reference, offset)?;
            offset += section.len();
            source.write_all(&section)?;
        }
        require(offset == file.size, INVALID)?;
        source.rewind()?;
        let mut reader = image::ImageReader::new(BufReader::new(source))
            .with_guessed_format()
            .map_err(|_| INVALID)?;
        require(
            reader
                .format()
                .is_some_and(|format| format.to_mime_type() == file.mime),
            INVALID,
        )?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(128 << 20);
        reader.limits(limits);
        reader.decode().map_err(|_| INVALID)?;
        Ok(())
    }
    fn draft_header(&self, key: &str) -> Result<Draft> {
        if !key.is_empty() {
            require(self.session(key)?.external != Some(true), DENIED)?;
        }
        let mut draft: Draft = self.read(&format!("draft:{key}"))?.unwrap_or_default();
        require(
            valid(&draft.attachments) && draft.attachments.len() == draft.attachment_contents.len(),
            BAD,
        )?;
        draft.session_id = key.into();
        Ok(draft)
    }
    pub(super) fn read_draft(&self, key: &str) -> Result<Draft> {
        let mut draft = self.draft_header(key)?;
        if draft.text.is_empty() {
            let prefix = format!("draft-body:{key}:");
            let mut statement=self.db.prepare("SELECT value_json FROM app_settings WHERE scope=? AND setting_key>=? AND setting_key<? ORDER BY setting_key")?;
            for row in statement.query_map(
                params![self.scope, prefix, format!("{prefix}\x7f")],
                |row| row.get(0),
            )? {
                draft.text.push_str(&decode::<String>(row?)?);
            }
        }
        Ok(draft)
    }
    pub(super) fn draft(&self, op: &str, input: Value) -> Result<Value> {
        match op {
            "draft.read" if shape(&input, "id revision offset", "") => {
                let key = input["id"].as_str().ok_or(INVALID)?;
                if !key.is_empty() {
                    require(self.session(key)?.external != Some(true), DENIED)?
                }
                let draft: Draft = self.read(&format!("draft:{key}"))?.ok_or(CONFLICT)?;
                require(input["revision"] == draft.revision, CONFLICT)?;
                let offset = input["offset"].as_u64().ok_or(INVALID)?;
                let text: String = self
                    .read(&format!("draft-body:{key}:{offset:016}"))?
                    .ok_or(MISSING)?;
                Ok(json!({"next":offset+text.len() as u64,"text":text}))
            }
            "draft.read" if shape(&input, "id", "") => Ok(self
                .read_draft(input["id"].as_str().ok_or(INVALID)?)?
                .public()),
            "draft.save" if input.get("upload").is_some() => {
                let piece: InputPiece = parse(input)?;
                let sid = &piece.session_id;
                require(
                    (sid.is_empty() || self.session(sid)?.external != Some(true))
                        && is_id(&piece.upload)
                        && !piece.text.is_empty()
                        && !piece.text.contains('\0'),
                    INVALID,
                )?;
                let draft: Draft = self.read(&format!("draft:{sid}"))?.unwrap_or_default();
                require(draft.revision == piece.revision, CONFLICT)?;
                let prefix = format!("input-part:{sid}:");
                if piece.part == 0 {
                    self.remove_prefix(&prefix)?
                } else {
                    let previous = format!("{prefix}{}:{:016}", piece.upload, piece.part - 1);
                    require(self.read::<String>(&previous)?.is_some(), CONFLICT)?;
                }
                self.save(
                    &format!("{prefix}{}:{:016}", piece.upload, piece.part),
                    &piece.text,
                )?;
                Ok(json!(true))
            }
            "draft.save" if input.get("attachmentContents").is_none() => {
                let mut input = input;
                let upload = input.as_object_mut().ok_or(INVALID)?.remove("inputUpload");
                let mut next: Draft = parse(input)?;
                if let Some(upload) = upload {
                    let token = string(&upload, "id");
                    let count = upload["parts"].as_u64().ok_or(INVALID)?;
                    require(
                        is_id(token)
                            && count > 0
                            && next.text.is_empty()
                            && (next.session_id.is_empty() || is_id(&next.session_id)),
                        INVALID,
                    )?;
                    for part in 0..count {
                        next.text.push_str(
                            &self
                                .read::<String>(&format!(
                                    "input-part:{}:{token}:{part:016}",
                                    next.session_id
                                ))?
                                .ok_or(CONFLICT)?,
                        );
                    }
                }
                require(
                    next.revision >= 0
                        && !next.text.contains('\0')
                        && valid(&next.attachments)
                        && next.references.len() <= 5
                        && next.references.iter().all(|r| {
                            plugin_key(&r.plugin_key) && is_id(&r.entity_id) && r.title.len() <= 256
                        })
                        && next.selection.as_ref().is_none_or(|s| {
                            is_id(&s.provider_id)
                                && valid_id(&s.model_id)
                                && s.reasoning_effort.len() <= 32
                        }),
                    INVALID,
                )?;
                let current = self.read_draft(&next.session_id)?;
                if current.text == next.text
                    && current.references == next.references
                    && current.selection == next.selection
                    && current.attachments == next.attachments
                {
                    return Ok(current.public());
                }
                require(current.revision == next.revision, CONFLICT)?;
                next.revision = next.revision.checked_add(1).ok_or(CONFLICT)?;
                for file in &next.attachments {
                    let at = current
                        .attachments
                        .iter()
                        .position(|a| a == file)
                        .ok_or(CONFLICT)?;
                    next.attachment_contents
                        .push(current.attachment_contents[at].clone());
                }
                let removed = current.attachments.len() > next.attachments.len();
                let result = next.commit(self)?;
                if removed {
                    self.remove_unused_parts()?;
                }
                Ok(result)
            }
            "draft.attach" => self.attach(parse(input)?),
            _ => Err(INVALID),
        }
    }
    fn attach(&self, request: Chunk) -> Result<Value> {
        let Chunk {
            session_id,
            revision,
            attachment,
            offset,
            content_base64,
        } = request;
        require(
            revision >= 0
                && attachment.valid()
                && offset < attachment.size
                && content_base64.len() <= 65536,
            INVALID,
        )?;
        let chunk = STANDARD.decode(content_base64).map_err(|_| INVALID)?;
        self.append_attachment(session_id, revision, attachment, offset, chunk)
    }
    fn append_attachment(
        &self,
        session_id: String,
        revision: i64,
        attachment: Attachment,
        offset: usize,
        chunk: Vec<u8>,
    ) -> Result<Value> {
        let end = offset.checked_add(chunk.len()).ok_or(INVALID)?;
        require(
            (1..=49152).contains(&chunk.len()) && end <= attachment.size,
            INVALID,
        )?;
        let mut draft = self.draft_header(&session_id)?;
        if let Some(i) = draft.attachments.iter().position(|a| a.id == attachment.id) {
            require(
                draft.attachments[i] == attachment
                    && self
                        .file_piece(&draft.attachment_contents[i], offset)
                        .ok()
                        .as_ref()
                        == Some(&chunk),
                CONFLICT,
            )?;
            return Ok(
                json!({"nextOffset":attachment.size,"draft":self.read_draft(&session_id)?.public()}),
            );
        }
        require(draft.revision == revision, CONFLICT)?;
        draft.attachments.push(attachment);
        require(valid(&draft.attachments), INVALID)?;
        let file = draft.attachments.last().ok_or(BAD)?;
        let key = format!("draft-upload:{session_id}");
        let mut upload = match self.read::<Upload>(&key)? {
            Some(previous) if previous.revision == revision && previous.attachment == *file => {
                previous
            }
            _ => {
                require(offset == 0, CONFLICT)?;
                self.clear_upload(&session_id)?;
                Upload {
                    attachment: file.clone(),
                    revision,
                    blob: id()?,
                    received: 0,
                    carry: vec![],
                }
            }
        };
        require(is_id(&upload.blob), BAD)?;
        if offset < upload.received {
            require(
                self.file_piece(&format!("@{}", upload.blob), offset)
                    .ok()
                    .as_ref()
                    == Some(&chunk),
                CONFLICT,
            )?;
            return Ok(json!({"nextOffset":upload.received}));
        }
        require(offset == upload.received, CONFLICT)?;
        if file.mime.starts_with("text/") {
            upload.validate_text(&chunk, end == file.size)?;
        }
        self.save(
            &format!("agent-part:{}:{offset:020}", upload.blob),
            &B64.encode(chunk),
        )?;
        upload.received = end;
        let mut result = json!({"nextOffset":end});
        if end < file.size {
            self.save(&key, &upload)?
        } else {
            let reference = format!("@{}", upload.blob);
            if file.mime.starts_with("image/") {
                self.check_image(&reference, file)?
            }
            draft.attachment_contents.push(reference);
            draft.revision = revision.checked_add(1).ok_or(CONFLICT)?;
            self.remove(&key)?;
            self.save(&format!("draft:{session_id}"), &draft)?;
            self.remove_prefix(&format!("input-part:{session_id}:"))?;
            result["draft"] = self.read_draft(&session_id)?.public();
        }
        Ok(result)
    }
}
