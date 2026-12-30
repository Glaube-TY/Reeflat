use super::*;

pub(super) const PART: usize = 16 << 10;

impl Message {
    pub(super) fn hide_contents(&mut self) {
        self.attachment_contents.clear();
        self.text_key.clear();
    }
    pub(super) fn split_text(&mut self, s: &Store<'_>) -> Result<()> {
        let mut remaining = self.text.as_str();
        if remaining.len() <= PART {
            return Ok(());
        }
        self.text_key = id()?;
        while remaining.len() > PART {
            let piece = clip(remaining, PART);
            s.save(
                &format!("agent-part:{}:{:016}", self.text_key, self.text_parts),
                &piece,
            )?;
            remaining = &remaining[piece.len()..];
            self.text_parts += 1;
        }
        self.text = remaining.to_owned();
        Ok(())
    }
}

impl Store<'_> {
    fn piece(&self, message: &Message, index: usize) -> Result<String> {
        require(
            is_id(&message.text_key) && index < message.text_parts,
            INVALID,
        )?;
        self.read(&format!("agent-part:{}:{index:016}", message.text_key))?
            .ok_or(BAD)
    }
    pub(super) fn restore_text(&self, message: &mut Message) -> Result<()> {
        if message.text_parts == 0 {
            return Ok(());
        }
        let mut restored = String::new();
        for index in 0..message.text_parts {
            restored.push_str(&self.piece(message, index)?)
        }
        restored.push_str(&message.text);
        message.text = restored;
        message.text_key.clear();
        message.text_parts = 0;
        Ok(())
    }
    pub(super) fn remove_unused_parts(&self) -> Result<()> {
        self.db.execute(
            "WITH roots AS MATERIALIZED (
             SELECT value_json AS payload FROM app_settings WHERE scope=?1 AND
             (setting_key GLOB 'message:*' OR setting_key GLOB 'reply-version:*' OR setting_key GLOB 'run:*' OR setting_key GLOB 'draft:*' OR setting_key GLOB 'draft-upload:*')),
             retained(pointer) AS MATERIALIZED (
             SELECT json_extract(payload,'$.value.textKey') FROM roots
             UNION SELECT json_extract(payload,'$.value.blob') FROM roots
             UNION SELECT substr(j.value,2) FROM roots,json_each(payload,'$.value.attachmentContents') j WHERE substr(j.value,1,1)='@')
             DELETE FROM app_settings WHERE scope=?1 AND substr(setting_key,1,11)='agent-part:'
             AND substr(setting_key,12,36) NOT IN (SELECT pointer FROM retained WHERE pointer IS NOT NULL)",
            params![self.scope]
        )?;
        Ok(())
    }
    pub(super) fn message_part(&self, input: &Value) -> Result<Value> {
        require(
            shape(input, "id position messageId part", "version"),
            INVALID,
        )?;
        let sid = string(input, "id");
        let session = self.session(sid)?;
        require(session.external != Some(true), DENIED)?;
        let position = input["position"].as_u64().ok_or(INVALID)?;
        let mut message: Message = self
            .read(&format!("message:{sid}:{position:016}"))?
            .ok_or(MISSING)?;
        require(message.id == string(input, "messageId"), CONFLICT)?;
        if let Some(version) = input["version"].as_u64() {
            require(
                version > 0 && version <= message.version.max(1) as u64,
                INVALID,
            )?;
            if version < message.version as u64 {
                message = self
                    .read(&format!("reply-version:{sid}:{}:{version}", message.id))?
                    .ok_or(MISSING)?;
            }
        }
        let part = input["part"].as_u64().ok_or(INVALID)?;
        Ok(json!({"text":self.piece(&message,part as usize)?}))
    }
}

impl Providers {
    pub(super) fn export_session(&self, h: &Host, ctx: &Context, input: &Value) -> Result<Value> {
        require(shape(input, "id zh", ""), INVALID)?;
        let key = string(input, "id");
        let zh = input["zh"].as_bool().ok_or(INVALID)?;
        let session = self.access(h, ctx, |s| s.session(key))?;
        require(session.external != Some(true), DENIED)?;
        let count = session.message_count.max(session.messages.len());
        let checked = |s: &Store<'_>| -> Result<Conversation> {
            let current = s.session(key)?;
            require(
                current.external != Some(true)
                    && current.revision == session.revision
                    && current.run_id == session.run_id
                    && current.message_count == session.message_count,
                CONFLICT,
            )?;
            Ok(current)
        };
        let mut output = h.attachment_writer(None)?;
        let title = if session.title.is_empty() {
            if zh { "新对话" } else { "New conversation" }
        } else {
            &session.title
        };
        output.append(format!("# {title}\n").as_bytes())?;
        for start in (0..count).step_by(28) {
            let mut page = self.access(h, ctx, |s| {
                let mut page = checked(s)?;
                let end = (start + 28).min(count);
                page.load(s, end, end - start)?;
                Ok(page.messages)
            })?;
            for message in page.drain(..) {
                ctx.check_current().map_err(|_| DENIED)?;
                let role = match (message.role.as_str(), zh) {
                    ("user", true) => "我",
                    ("user", false) => "You",
                    (_, true) => "AI 助理",
                    _ => "AI Assistant",
                };
                output.append(format!("\n## {role}\n\n").as_bytes())?;
                for step in message
                    .steps
                    .iter()
                    .filter(|step| !string(step, "id").is_empty())
                {
                    let action = if string(step, "kind") == "reasoning" {
                        if zh {
                            "推理摘要"
                        } else {
                            "Reasoning summary"
                        }
                    } else {
                        string(step, "tool")
                    };
                    output.append(
                        format!(
                            "> {action} · {} · {} ms\n",
                            string(step, "state"),
                            number(step, "durationMs")
                        )
                        .as_bytes(),
                    )?;
                    for label in ["operation", "result", "errorCode", "text"] {
                        for line in string(step, label).lines() {
                            output.append(format!("> {line}\n").as_bytes())?
                        }
                    }
                    for reference in array(step, "references") {
                        output.append(format!("> - {}\n", string(reference, "title")).as_bytes())?
                    }
                    output.append(b"\n")?;
                }
                for index in 0..message.text_parts {
                    let piece = self.access(h, ctx, |s| s.piece(&message, index))?;
                    output.append(piece.as_bytes())?;
                }
                output.append(message.text.as_bytes())?;
                output.append(b"\n")?;
            }
        }
        self.access(h, ctx, checked)?;
        output.markdown_ticket()
    }
}
