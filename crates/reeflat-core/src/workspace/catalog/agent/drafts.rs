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
    contents: String,
}
pub(super) fn attachment_text(bytes: &[u8]) -> Result<&str> {
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    require(
        bytes
            .iter()
            .all(|b| matches!(b,b'\t'|b'\r'|b'\n'|32..=126|128..)),
        INVALID,
    )?;
    Ok(&text[..text.floor_char_boundary(8000)])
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
            && self.size
                <= match self.mime.as_str() {
                    "text/plain" | "text/markdown" => 32768,
                    "image/png" | "image/gif" | "image/jpeg" => 131072,
                    _ => 0,
                }
    }
    fn check_contents(&self, bytes: &[u8]) -> Result<()> {
        require(bytes.len() == self.size, INVALID)?;
        if self.mime.starts_with("text/") {
            return attachment_text(bytes).map(|_| ());
        }
        let format = image::guess_format(bytes).map_err(|_| INVALID)?;
        require(format.to_mime_type() == self.mime, INVALID)?;
        let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
        let (width, height) = reader.into_dimensions().map_err(|_| INVALID)?;
        require(
            (1..=4096).contains(&width) && (1..=4096).contains(&height),
            INVALID,
        )?;
        image::load_from_memory_with_format(bytes, format).map_err(|_| INVALID)?;
        Ok(())
    }
}
pub(super) fn valid(items: &[Attachment]) -> bool {
    items.len() <= 3
        && items
            .iter()
            .enumerate()
            .all(|(i, item)| item.valid() && !items[..i].iter().any(|prev| prev.id == item.id))
        && items.iter().map(|a| a.size).sum::<usize>() <= 131072
}
impl Draft {
    fn public(mut self) -> Value {
        self.attachment_contents.clear();
        json!(self)
    }
    fn commit(self, store: &Store<'_>) -> Result<Value> {
        store.save(&format!("draft:{}", self.session_id), &self)?;
        store.remove(&format!("draft-upload:{}", self.session_id))?;
        Ok(self.public())
    }
}
impl Store<'_> {
    pub(super) fn read_draft(&self, key: &str) -> Result<Draft> {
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
    pub(super) fn draft(&self, op: &str, input: Value) -> Result<Value> {
        match op {
            "draft.read" if shape(&input, "id", "") => Ok(self
                .read_draft(input["id"].as_str().ok_or(INVALID)?)?
                .public()),
            "draft.save" if input.get("attachmentContents").is_none() => {
                let mut next: Draft = parse(input)?;
                require(
                    next.revision >= 0
                        && next.text.len() <= 10000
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
                next.commit(self)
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
                && content_base64.len() <= 10924,
            INVALID,
        )?;
        let chunk = STANDARD.decode(content_base64).map_err(|_| INVALID)?;
        let end = offset + chunk.len();
        require(
            (1..=8192).contains(&chunk.len()) && end <= attachment.size,
            INVALID,
        )?;
        let mut draft = self.read_draft(&session_id)?;
        if let Some(i) = draft.attachments.iter().position(|a| a.id == attachment.id) {
            let bytes = STANDARD
                .decode(&draft.attachment_contents[i])
                .map_err(|_| BAD)?;
            require(
                draft.attachments[i] == attachment
                    && bytes.len() == attachment.size
                    && bytes[offset..end] == chunk,
                CONFLICT,
            )?;
            return Ok(json!({"nextOffset":attachment.size,"draft":draft.public()}));
        }
        require(draft.revision == revision, CONFLICT)?;
        draft.attachments.push(attachment);
        require(valid(&draft.attachments), INVALID)?;
        let file = draft.attachments.last().ok_or(BAD)?;
        let key = format!("draft-upload:{session_id}");
        let mut bytes = match self.read::<Upload>(&key)? {
            Some(previous) if previous.revision == revision && previous.attachment == *file => {
                STANDARD.decode(previous.contents).map_err(|_| BAD)?
            }
            _ => Vec::new(),
        };
        if bytes.get(offset..end) == Some(&chunk) {
            return Ok(json!({"nextOffset":bytes.len()}));
        }
        require(bytes.len() == offset, CONFLICT)?;
        bytes.extend(chunk);
        let mut result = json!({"nextOffset":end});
        if end < file.size {
            self.save(
                &key,
                &json!({"attachment":file,"revision":revision,"contents":STANDARD.encode(bytes)}),
            )?;
        } else {
            file.check_contents(&bytes)?;
            draft.attachment_contents.push(STANDARD.encode(bytes));
            draft.revision = revision.checked_add(1).ok_or(CONFLICT)?;
            result["draft"] = draft.commit(self)?;
        }
        Ok(result)
    }
}
