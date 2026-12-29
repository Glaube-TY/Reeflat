use super::*;
use reeflat_contract::dialog::{Prompt, draft_fields};
use reeflat_contract::protected_text::ProtectedText;

use super::dialog_text::TextPage;
const ROW_LIMIT: usize = 65536;
const QUOTA: Error = Error("plugin_storage_quota_exceeded");

#[derive(Clone, PartialEq)]
pub(super) struct DialogOwner {
    pub installation: String,
    pub module: String,
    pub workspace: String,
    pub panel: String,
    pub view: String,
    pub package: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct DialogBody {
    format: u8,
    prompt: Value,
    pub result_operation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_operation: Option<String>,
    pub context: Value,
    pub read_only: bool,
    pub confirmed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    values: Option<Box<RawValue>>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EditorPayload {
    format: u8,
    kind: String,
    installation_id: String,
    module_key: String,
    package_digest: String,
    revision: i64,
    text: TextPage,
}
pub(super) struct DialogEditor {
    session: String,
    revision: i64,
    text: TextPage,
    unsaved_base: Option<PathBuf>,
}
impl Drop for DialogEditor {
    fn drop(&mut self) {
        if let Some(base) = self.unsaved_base.take() {
            self.remove(&base);
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveredDialog {
    pub request_id: String,
    pub workspace_id: String,
    pub panel_id: String,
    pub view_key: String,
    pub package_digest: String,
    pub phase: String,
    pub revision: i64,
    pub read_only: bool,
    pub confirmed: Option<bool>,
    pub prompt: Value,
    pub result_operation: String,
    pub completion_operation: Option<String>,
    pub context: Value,
    pub raw_values: Option<Box<RawValue>>,
    pub text: Option<Box<RawValue>>,
}
pub(super) struct DialogDraft {
    pub id: String,
    pub owner: DialogOwner,
    pub revision: i64,
    pub phase: String,
    pub body: DialogBody,
    pub editor: Option<DialogEditor>,
    pub prompt: Prompt,
    created: i64,
    original_hash: String,
}

fn raw_fields(fields: BTreeMap<String, Box<RawValue>>) -> Result<Box<RawValue>> {
    serde_json::value::to_raw_value(&fields).map_err(|_| INVALID)
}
fn dialog_time() -> i64 {
    reeflat_contract::now_ms() as i64
}
fn decode_text(value: &RawValue, max: usize) -> Result<ProtectedText> {
    ProtectedText::decode(value.get().as_bytes(), max).map_err(|_| INVALID)
}
impl DialogEditor {
    pub fn create(
        root: &Root,
        load: impl FnOnce(&mut dyn FnMut(&str) -> Result<()>) -> Result<()>,
    ) -> Result<Self> {
        let session = id()?;
        let base = root.inner.lock().unwrap().path.clone();
        let text = TextPage::create(&base, &session, load)?;
        Ok(Self {
            session,
            revision: 1,
            text,
            unsaved_base: Some(base),
        })
    }
    pub fn retain(&mut self) {
        self.unsaved_base = None;
    }
    pub fn length(&self) -> u64 {
        self.text.length()
    }
    pub fn wire(&self, base: &Path, offset: u64) -> Result<Vec<u8>> {
        self.text.wire(base, &self.session, offset)
    }
    pub fn plain(&self, base: &Path) -> Result<impl Read + use<>> {
        self.text.plain(base, &self.session)
    }
    pub fn remove(&self, base: &Path) {
        let _ = self.text.remove(base, &self.session);
    }
    pub fn reference(&self, request: &str) -> Value {
        json!({"inputId": request, "revision": self.revision, "contentHash": self.text.proof(&self.session)})
    }
    fn payload(&self, owner: &DialogOwner) -> Result<String> {
        let payload = EditorPayload {
            format: 2,
            kind: "plugin-dialog-text".into(),
            installation_id: owner.installation.clone(),
            module_key: owner.module.clone(),
            package_digest: owner.package.clone(),
            revision: self.revision,
            text: self.text.clone(),
        };
        serde_json::to_string(&payload).map_err(Into::into)
    }
}
impl DialogDraft {
    pub fn new(
        id: String,
        owner: DialogOwner,
        prompt: Prompt,
        input: &Value,
        read_only: bool,
        editor: Option<DialogEditor>,
    ) -> Result<Self> {
        let kind = string(prompt.as_value(), "kind");
        require((kind == "editor") == editor.is_some(), INVALID)?;
        let initial = if let Some(editor) = &editor {
            let mut values = json!({"text":editor.reference(&id)});
            if let Some(title) = prompt.as_value().get("documentTitle") {
                values["title"] = title.clone();
            }
            Some(raw(&values)?)
        } else if kind == "form" {
            Some(raw(&prompt.initial())?)
        } else {
            None
        };
        let body = DialogBody {
            format: 1,
            prompt: prompt.as_value().clone(),
            result_operation: string(input, "resultOperation").into(),
            completion_operation: input
                .get("completionOperation")
                .and_then(Value::as_str)
                .filter(|key| !key.is_empty())
                .map(str::to_owned),
            context: input["context"].clone(),
            read_only,
            confirmed: None,
            values: initial,
        };
        Ok(Self {
            id,
            owner,
            revision: 1,
            phase: "waiting".into(),
            body,
            editor,
            prompt,
            created: dialog_time(),
            original_hash: String::new(),
        })
    }
    pub fn read(db: &Connection, id: &str, owner: &DialogOwner) -> Result<Self> {
        let row = db.query_row(
            "SELECT revision,phase,body,content_hash,byte_count,created_at,updated_at FROM plugin_dialog_drafts WHERE draft_id=? AND installation_id=? AND module_key=? AND workspace_id=? AND panel_id=? AND view_key=? AND package_digest=?",
            params![id,owner.installation,owner.module,owner.workspace,owner.panel,owner.view,owner.package],
            |row| Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?,row.get::<_,Vec<u8>>(2)?,row.get::<_,String>(3)?,row.get::<_,usize>(4)?,row.get::<_,i64>(5)?,row.get::<_,i64>(6)?)),
        ).optional()?.ok_or(DENIED)?;
        let (revision, phase, raw_body, hash, count, created, updated) = row;
        require(
            (1..=wire::SAFE).contains(&revision)
                && raw_body.len() == count
                && count <= ROW_LIMIT
                && digest(&raw_body) == hash
                && created >= 0
                && updated >= created,
            BAD,
        )?;
        let body: DialogBody = serde_json::from_slice(&raw_body).map_err(|_| BAD)?;
        require(
            body.format == 1
                && plugin_key(&body.result_operation)
                && body
                    .completion_operation
                    .as_ref()
                    .is_none_or(|key| plugin_key(key) && key != &body.result_operation)
                && match phase.as_str() {
                    "waiting" => body.confirmed.is_none(),
                    "submitting" | "delivered" => body.confirmed.is_some(),
                    "unknown" => true,
                    _ => false,
                },
            BAD,
        )?;
        let prompt = Prompt::parse(&encode(&body.prompt)?).ok_or(BAD)?;
        let editor = if string(prompt.as_value(), "kind") == "editor" {
            let doc = format!("plugin-dialog-input/{id}");
            let (session, payload, size, created, updated) = db.query_row(
                "SELECT session_id,payload_json,payload_bytes,created_at,updated_at FROM editor_recovery_drafts WHERE draft_id=? AND document_id=?",
                params![id,doc],
                |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,usize>(2)?,row.get::<_,i64>(3)?,row.get::<_,i64>(4)?)),
            ).optional()?.ok_or(BAD)?;
            require(
                is_id(&session)
                    && payload.len() == size
                    && size <= 2048
                    && created >= 0
                    && updated >= created,
                BAD,
            )?;
            let payload: EditorPayload = serde_json::from_str(&payload).map_err(|_| BAD)?;
            require(
                payload.format == 2
                    && payload.kind == "plugin-dialog-text"
                    && payload.installation_id == owner.installation
                    && payload.module_key == owner.module
                    && payload.package_digest == owner.package
                    && (1..wire::SAFE).contains(&payload.revision),
                BAD,
            )?;
            payload.text.validate()?;
            let editor = DialogEditor {
                session,
                revision: payload.revision,
                text: payload.text,
                unsaved_base: None,
            };
            let fields =
                draft_fields(body.values.as_ref().ok_or(BAD)?.get().as_bytes()).ok_or(BAD)?;
            let has_title = prompt.as_value().get("documentTitle").is_some();
            require(
                fields.len() == usize::from(has_title) + 1
                    && fields
                        .get("text")
                        .and_then(|value| serde_json::from_str::<Value>(value.get()).ok())
                        == Some(editor.reference(id))
                    && (!has_title
                        || fields
                            .get("title")
                            .is_some_and(|value| decode_text(value, 512).is_ok())),
                BAD,
            )?;
            Some(editor)
        } else {
            require(
                !db.prepare("SELECT 1 FROM editor_recovery_drafts WHERE draft_id=?")?
                    .exists([id])?,
                BAD,
            )?;
            if string(prompt.as_value(), "kind") == "form" {
                require(
                    body.values
                        .as_ref()
                        .is_some_and(|fields| prompt.pending_form(fields.get().as_bytes())),
                    BAD,
                )?;
            } else {
                require(body.values.is_none(), BAD)?;
            }
            None
        };
        Ok(Self {
            id: id.into(),
            owner: owner.clone(),
            revision,
            phase,
            body,
            editor,
            prompt,
            created,
            original_hash: hash,
        })
    }
    pub fn recovered(self) -> Result<RecoveredDialog> {
        let text = self
            .editor
            .as_ref()
            .map(|editor| raw(&editor.reference(&self.id)))
            .transpose()?;
        Ok(RecoveredDialog {
            request_id: self.id,
            workspace_id: self.owner.workspace,
            panel_id: self.owner.panel,
            view_key: self.owner.view,
            package_digest: self.owner.package,
            phase: self.phase,
            revision: self.revision,
            read_only: self.body.read_only,
            confirmed: self.body.confirmed,
            prompt: self.body.prompt,
            result_operation: self.body.result_operation,
            completion_operation: self.body.completion_operation,
            context: self.body.context,
            raw_values: self.body.values,
            text,
        })
    }
    pub fn values(&self) -> &[u8] {
        self.body
            .values
            .as_ref()
            .map_or(&[], |value| value.get().as_bytes())
    }
    pub fn callback(&self, confirmed: bool) -> Result<Value> {
        let fields = if confirmed && !self.values().is_empty() {
            wire::decode_value(self.values()).map_err(|_| INVALID)?
        } else {
            Value::Null
        };
        self.prompt
            .callback_input(&self.id, &self.body.context, confirmed, &fields)
            .ok_or(INVALID)
    }
    pub fn insert(&self, db: &Connection) -> Result<()> {
        let body = encode(&self.body)?;
        require(body.len() <= ROW_LIMIT, LARGE)?;
        db.execute(
            "INSERT INTO plugin_dialog_drafts VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                self.id,
                self.owner.installation,
                self.owner.module,
                self.owner.workspace,
                self.owner.panel,
                self.owner.view,
                self.owner.package,
                self.revision,
                self.phase,
                body,
                digest(&body),
                body.len(),
                self.created,
                self.created,
            ],
        )?;
        if let Some(editor) = &self.editor {
            let payload = editor.payload(&self.owner)?;
            require(payload.len() <= 2048, LARGE)?;
            let now = self.created / 1000;
            db.execute(
                "INSERT INTO editor_recovery_drafts VALUES(?,?,?,?,?,?,?)",
                params![
                    self.id,
                    format!("plugin-dialog-input/{}", self.id),
                    editor.session,
                    payload,
                    payload.len(),
                    now,
                    now
                ],
            )?;
        }
        self.budget(db)
    }
    pub fn edit_form(&mut self, raw: Box<RawValue>) -> Result<()> {
        require(self.prompt.pending_form(raw.get().as_bytes()), INVALID)?;
        self.body.values = Some(raw);
        Ok(())
    }
    pub fn edit_text(
        &mut self,
        base: &Path,
        start: u64,
        end: u64,
        insert: &RawValue,
        title: Option<Box<RawValue>>,
    ) -> Result<()> {
        let editor = self.editor.as_mut().ok_or(INVALID)?;
        let insert = decode_text(insert, 8192)?;
        let next = editor
            .text
            .splice(base, &editor.session, start, end, insert.as_units())?;
        if next.proof(&editor.session) != editor.text.proof(&editor.session) {
            editor.text = next;
            editor.revision += 1;
        }
        require(editor.revision < wire::SAFE, CONFLICT)?;
        let mut fields =
            draft_fields(self.body.values.as_ref().ok_or(BAD)?.get().as_bytes()).ok_or(BAD)?;
        fields.insert("text".into(), raw(&editor.reference(&self.id))?);
        if let Some(title) = title {
            require(fields.contains_key("title"), INVALID)?;
            decode_text(&title, 512)?;
            fields.insert("title".into(), title);
        }
        self.body.values = Some(raw_fields(fields)?);
        Ok(())
    }
    pub fn update(
        &mut self,
        db: &Connection,
        phase: &str,
        confirmed: Option<bool>,
        write_text: bool,
    ) -> Result<()> {
        require(
            matches!(
                (self.phase.as_str(), phase),
                ("waiting", "waiting" | "submitting" | "unknown")
                    | ("submitting", "delivered" | "unknown")
            ),
            CONFLICT,
        )?;
        if let Some(choice) = confirmed {
            require(
                self.body
                    .confirmed
                    .is_none_or(|previous| previous == choice),
                CONFLICT,
            )?;
            self.body.confirmed = Some(choice);
        }
        let body = encode(&self.body)?;
        require(body.len() <= ROW_LIMIT, LARGE)?;
        let now = dialog_time();
        require(now >= self.created && self.revision < wire::SAFE, CONFLICT)?;
        let hash = digest(&body);
        if phase == self.phase && hash == self.original_hash {
            return Ok(());
        }
        require(db.execute(
            "UPDATE plugin_dialog_drafts SET revision=revision+1,phase=?,body=?,content_hash=?,byte_count=?,updated_at=? WHERE draft_id=? AND revision=? AND phase=? AND content_hash=? AND updated_at<=?",
            params![phase,body,hash,body.len(),now,self.id,self.revision,self.phase,self.original_hash,now],
        )?==1,CONFLICT)?;
        if let Some(editor) = self.editor.as_ref().filter(|_| write_text) {
            let payload = editor.payload(&self.owner)?;
            require(payload.len() <= 2048, LARGE)?;
            require(db.execute("UPDATE editor_recovery_drafts SET payload_json=?,payload_bytes=?,updated_at=? WHERE draft_id=? AND session_id=?",params![payload,payload.len(),now/1000,self.id,editor.session])?==1,CONFLICT)?;
        }
        self.phase = phase.into();
        self.revision += 1;
        self.original_hash = hash;
        self.budget(db)
    }
    pub fn release(&self, db: &Connection) -> Result<()> {
        require(
            self.phase == "delivered"
                && self.body.confirmed == Some(true)
                && self.body.completion_operation.is_some(),
            DENIED,
        )?;
        if let Some(editor) = &self.editor {
            require(
                db.execute(
                    "DELETE FROM editor_recovery_drafts WHERE draft_id=? AND session_id=?",
                    params![self.id, editor.session],
                )? == 1,
                CONFLICT,
            )?;
        }
        require(db.execute("DELETE FROM plugin_dialog_drafts WHERE draft_id=? AND revision=? AND phase='delivered' AND content_hash=?",params![self.id,self.revision,self.original_hash])?==1,CONFLICT)
    }
    fn budget(&self, db: &Connection) -> Result<()> {
        let (count,size,owned): (i64,i64,i64) = db.query_row(
            "SELECT count(*),COALESCE(sum(byte_count),0)+(SELECT COALESCE(sum(payload_bytes),0) FROM editor_recovery_drafts WHERE document_id GLOB 'plugin-dialog-input/*'),COALESCE(sum(CASE WHEN installation_id=? AND module_key=? THEN 1 ELSE 0 END),0) FROM plugin_dialog_drafts",
            params![self.owner.installation,self.owner.module],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
        )?;
        require(
            (0..=4096).contains(&count)
                && (0..=40 * 1024 * 1024).contains(&size)
                && (0..=128).contains(&owned),
            QUOTA,
        )
    }
}
