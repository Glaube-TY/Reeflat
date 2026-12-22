use super::*;
use drafts::{Attachment, Draft, Reference};

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct Conversation {
    pub id: String,
    pub title: String,
    pub updated_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub run_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
    pub approval_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) expires_at: Option<i64>,
    pub revision: i64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pinned: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    group_id: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub message_count: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fork_source: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    fork_message: String,
    pub messages: Vec<Message>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(super) credential_digest: String,
}
fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Message {
    pub id: String,
    pub role: String,
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub run_id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Reference>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model_label: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub context: Vec<Reference>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachment_contents: Vec<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub version: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Group {
    id: String,
    name: String,
    revision: i64,
    created_at: String,
    updated_at: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateGroup {
    #[serde(default)]
    id: String,
    name: String,
    session: Option<Revision>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameGroup {
    id: String,
    revision: i64,
    name: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Edit {
    id: String,
    revision: i64,
    title: Option<String>,
    pinned: Option<bool>,
    archived: Option<bool>,
    group_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    id: String,
    #[serde(default)]
    before: usize,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fork {
    id: String,
    message_id: String,
    branch_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Version {
    session_id: String,
    message_id: String,
    version: usize,
}
fn group_name(name: &str) -> Result<String> {
    let name = name.trim();
    require(
        !name.is_empty() && name.chars().count() <= 60 && !name.contains(['\0', '\n', '\r']),
        INVALID,
    )?;
    Ok(name.into())
}
pub(super) fn timestamp() -> Result<String> {
    time::OffsetDateTime::now_utc()
        .format(time::macros::format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second]Z"
        ))
        .map_err(|_| BAD)
}
impl Conversation {
    pub(super) fn new(key: String) -> Result<Self> {
        Ok(Self {
            id: key,
            updated_at: timestamp()?,
            approval_mode: "request".into(),
            ..Default::default()
        })
    }
    fn normalize(&mut self) {
        if self.approval_mode.is_empty() {
            self.approval_mode = "request".into()
        }
    }
    pub(super) fn summary(mut self) -> Value {
        self.messages.clear();
        self.credential_digest.clear();
        let mut result = json!(self);
        result.as_object_mut().unwrap().remove("messages");
        result
    }
    fn change(&mut self, store: &Store<'_>) -> Result<()> {
        self.revision = self.revision.checked_add(1).ok_or(CONFLICT)?;
        store.save(&format!("session:{}", self.id), self)
    }
    pub(super) fn load(&mut self, s: &Store<'_>, before: usize, limit: usize) -> Result<usize> {
        let count = if self.message_count > 0 {
            self.message_count
        } else {
            self.messages.len()
        };
        require(before <= count, INVALID)?;
        let end = if before == 0 { count } else { before };
        let start = end.saturating_sub(limit);
        if self.message_count > 0 {
            let prefix = format!("message:{}:", self.id);
            self.messages = s.before(
                &prefix,
                &format!("{prefix}{end:016}"),
                (end - start).try_into().map_err(|_| BAD)?,
            )?;
            require(self.messages.len() == end - start, BAD)?;
            self.messages.reverse();
        } else {
            self.messages.truncate(end);
            self.messages.drain(..start);
        }
        Ok(start)
    }
    fn page(mut self, s: &Store<'_>, before: usize, markers: bool) -> Result<Value> {
        let start = self.load(s, before, 28)?;
        self.credential_digest.clear();
        for message in &mut self.messages {
            message.attachment_contents.clear()
        }
        let mut reply = json!(self);
        if start > 0 {
            reply["before"] = json!(start)
        }
        if before == 0 && markers {
            let mut rows: Vec<Value> = s.records(&format!("context-marker:{}:", self.id), -1)?;
            if !rows.is_empty() {
                rows.reverse();
                reply["contextMarkers"] = Value::Array(rows);
            }
        }
        Ok(reply)
    }
}

impl Store<'_> {
    pub(super) fn session(&self, key: &str) -> Result<Conversation> {
        require(is_id(key), INVALID)?;
        let mut session: Conversation = self.read(&format!("session:{key}"))?.ok_or(MISSING)?;
        session.normalize();
        require(
            session.id == key
                && matches!(
                    session.approval_mode.as_str(),
                    "request" | "assisted" | "full-access"
                ),
            BAD,
        )?;
        Ok(session)
    }
    pub(super) fn sessions(&self) -> Result<Vec<Conversation>> {
        let mut rows: Vec<Conversation> = self.records("session:", 128)?;
        for row in &mut rows {
            row.normalize()
        }
        Ok(rows)
    }
    fn search(&self, query: &str) -> Result<Value> {
        let query = query.trim().to_lowercase();
        require(
            !query.is_empty() && query.len() <= 256 && !query.contains('\0'),
            INVALID,
        )?;
        let mut stmt=self.db.prepare("SELECT DISTINCT substr(setting_key,9,36) FROM app_settings WHERE scope=? AND setting_key>='message:' AND setting_key<? AND instr(lower(json_extract(value_json,'$.value.text')),lower(?))>0")?;
        let found = stmt
            .query_map(params![self.scope, "message:\x7f", query], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<std::collections::BTreeSet<_>>>()?;
        let mut rows = Vec::new();
        for row in self.sessions()? {
            if row.external != Some(true)
                && (found.contains(&row.id)
                    || row.title.to_lowercase().contains(&query)
                    || row.message_count == 0
                        && self
                            .session(&row.id)?
                            .messages
                            .iter()
                            .any(|m| m.text.to_lowercase().contains(&query)))
            {
                rows.push(row.summary());
            }
        }
        Ok(Value::Array(rows))
    }
    fn group(&self, key: &str) -> Result<Option<Group>> {
        require(is_id(key), INVALID)?;
        self.read(&format!("group:{key}"))
    }
    fn group_revision(&self, key: &str, revision: i64) -> Result<Group> {
        require(revision >= 0, INVALID)?;
        let row = self.group(key)?.ok_or(MISSING)?;
        require(row.revision == revision, CONFLICT)?;
        Ok(row)
    }
    fn create_group(&self, request: CreateGroup) -> Result<Value> {
        let name = group_name(&request.name)?;
        let key = if request.id.is_empty() {
            id()?
        } else {
            request.id
        };
        let previous = self.group(&key)?;
        let session = if let Some(target) = request.session {
            let row = self.session(&target.id)?;
            require(row.external != Some(true), DENIED)?;
            Some((row, target.revision))
        } else {
            None
        };
        if let Some(row) = previous {
            require(
                row.name == name
                    && row.revision == 0
                    && session.as_ref().is_none_or(|(s, _)| s.group_id == key),
                CONFLICT,
            )?;
            return Ok(json!(row));
        }
        require(self.records::<Group>("group:", 128)?.len() < 128, INVALID)?;
        let created_at = timestamp()?;
        let group = Group {
            id: key.clone(),
            name,
            revision: 0,
            updated_at: created_at.clone(),
            created_at,
        };
        if let Some((mut row, rev)) = session {
            require(row.revision == rev, CONFLICT)?;
            row.group_id = key.clone();
            row.change(self)?;
        }
        self.save(&format!("group:{key}"), &group)?;
        Ok(json!(group))
    }
    fn edit_session(&self, edit: Edit) -> Result<Value> {
        require(
            edit.revision >= 0
                && (edit.title.is_some()
                    || edit.group_id.is_some()
                    || edit.pinned.is_some()
                    || edit.archived.is_some()),
            INVALID,
        )?;
        let mut row = self.session(&edit.id)?;
        require(row.external != Some(true), DENIED)?;
        require(edit.revision == row.revision, CONFLICT)?;
        if let Some(title) = edit.title {
            let title = title.trim();
            require(
                !title.is_empty() && title.len() <= 240 && !title.contains(['\0', '\r', '\n']),
                INVALID,
            )?;
            row.title = title.into();
        }
        if let Some(key) = edit.group_id {
            require(key.is_empty() || self.group(&key)?.is_some(), MISSING)?;
            row.group_id = key;
        }
        row.archived = edit.archived.unwrap_or(row.archived);
        row.pinned = edit.pinned.unwrap_or(row.pinned);
        row.change(self)?;
        Ok(row.summary())
    }
    pub(super) fn fork(&self, input: Value, active: impl FnOnce(&str) -> bool) -> Result<Value> {
        let f: Fork = parse(input)?;
        require(
            is_id(&f.id) && is_id(&f.message_id) && is_id(&f.branch_id) && f.id != f.branch_id,
            INVALID,
        )?;
        match self.session(&f.branch_id) {
            Ok(previous) => {
                require(
                    previous.fork_source == f.id && previous.fork_message == f.message_id,
                    CONFLICT,
                )?;
                return previous.page(self, 0, false);
            }
            Err(MISSING) => (),
            Err(e) => return Err(e),
        }
        let mut original = self.session(&f.id)?;
        require(original.external != Some(true), DENIED)?;
        require(!active(&original.run_id), BUSY)?;
        require(self.sessions()?.len() < 128, INVALID)?;
        original.load(self, 0, usize::MAX)?;
        let history = &mut original.messages;
        let target = history
            .iter()
            .position(|m| m.id == f.message_id)
            .ok_or(MISSING)?;
        let index = history[..=target]
            .iter()
            .rposition(|m| m.role == "user")
            .ok_or(INVALID)?;
        let prompt = history.remove(index);
        let mut branch = Conversation::new(f.branch_id)?;
        branch.title = references::title(&prompt.text, 84);
        branch.selection = original.selection;
        branch.fork_source = f.id;
        branch.fork_message = f.message_id;
        for (position, message) in history[..index].iter_mut().enumerate() {
            message.id = id()?;
            message.run_id.clear();
            message.version = 0;
            self.save(&format!("message:{}:{position:016}", branch.id), message)?;
        }
        branch.message_count = index;
        self.save(&format!("session:{}", branch.id), &branch)?;
        let draft = Draft {
            revision: 1,
            text: prompt.text,
            references: prompt.context,
            selection: branch.selection.clone(),
            attachments: prompt.attachments,
            attachment_contents: prompt.attachment_contents,
            ..Default::default()
        };
        self.save(&format!("draft:{}", branch.id), &draft)?;
        branch.page(self, 0, false)
    }

    pub(super) fn remove_prefix(&self, prefix: &str) -> Result<()> {
        self.db.execute(
            "DELETE FROM app_settings WHERE scope=? AND setting_key>=? AND setting_key<?",
            params![self.scope, prefix, format!("{prefix}\x7f")],
        )?;
        Ok(())
    }
    fn delete_session(&self, key: &str) -> Result<Value> {
        self.session(key)?;
        let mut statement=self.db.prepare("SELECT setting_key,json_extract(value_json,'$.value.status') FROM app_settings WHERE scope=? AND ((setting_key>='run:' AND setting_key<'run;') OR (setting_key>='confirmation:' AND setting_key<'confirmation;')) AND json_extract(value_json,'$.value.sessionId')=?")?;
        let linked = statement
            .query_map(params![self.scope, key], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (name, status) in linked {
            if let Some(run) = name.strip_prefix("run:") {
                require(is_id(run), BAD)?;
                for prefix in ["checkpoint", "run-resume", "resume-request"] {
                    self.remove_prefix(&format!("{prefix}:{run}:"))?
                }
            } else {
                require(
                    !matches!(status.as_deref(), Some("unknown" | "working")),
                    BUSY,
                )?;
            }
            self.remove(&name)?;
        }
        for prefix in ["session", "draft", "draft-upload", "context-state"] {
            self.remove(&format!("{prefix}:{key}"))?
        }
        for prefix in ["context-marker", "message", "reply-version"] {
            self.remove_prefix(&format!("{prefix}:{key}:"))?
        }
        Ok(Value::Bool(true))
    }
    pub(super) fn conversation(&self, op: &str, input: Value) -> Result<Value> {
        match op {
            "sessions.list" if input == json!({}) => Ok(Value::Array(
                self.sessions()?
                    .into_iter()
                    .map(Conversation::summary)
                    .collect(),
            )),
            "sessions.create" if input == json!({}) => {
                require(self.sessions()?.len() < 128, INVALID)?;
                let session = Conversation::new(id()?)?;
                self.save(&format!("session:{}", session.id), &session)?;
                Ok(json!(session))
            }
            "sessions.read" => {
                let page: Page = parse(input)?;
                let session = self.session(&page.id)?;
                require(session.external != Some(true), DENIED)?;
                session.page(self, page.before, true)
            }
            "sessions.search" if shape(&input, "query", "") => self.search(string(&input, "query")),
            "sessions.change" => self.edit_session(parse(input)?),
            "sessions.delete" if shape(&input, "id", "") => {
                self.delete_session(string(&input, "id"))
            }
            "sessions.reply-version" => {
                let v: Version = parse(input)?;
                require(
                    is_id(&v.session_id) && is_id(&v.message_id) && v.version > 0,
                    INVALID,
                )?;
                require(self.session(&v.session_id)?.external != Some(true), DENIED)?;
                let mut version: Message = self
                    .read(&format!(
                        "reply-version:{}:{}:{}",
                        v.session_id, v.message_id, v.version
                    ))?
                    .ok_or(MISSING)?;
                version.attachment_contents.clear();
                Ok(json!(version))
            }
            "groups.list" if input == json!({}) => {
                let mut groups: Vec<Group> = self.records("group:", 128)?;
                groups.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
                Ok(json!(groups))
            }
            "groups.create" => self.create_group(parse(input)?),
            "groups.update" => {
                let rename: RenameGroup = parse(input)?;
                let name = group_name(&rename.name)?;
                let mut row = self.group_revision(&rename.id, rename.revision)?;
                if row.name != name {
                    row.name = name;
                    row.updated_at = timestamp()?;
                    row.revision = row.revision.checked_add(1).ok_or(CONFLICT)?;
                    self.save(&format!("group:{}", rename.id), &row)?;
                }
                Ok(json!(row))
            }
            "groups.delete" => {
                let rev: Revision = parse(input)?;
                self.group_revision(&rev.id, rev.revision)?;
                for summary in self.sessions()? {
                    if summary.group_id == rev.id {
                        let mut row = self.session(&summary.id)?;
                        row.group_id.clear();
                        row.change(self)?;
                    }
                }
                self.remove(&format!("group:{}", rev.id))?;
                Ok(Value::Bool(true))
            }
            _ => Err(INVALID),
        }
    }
}
