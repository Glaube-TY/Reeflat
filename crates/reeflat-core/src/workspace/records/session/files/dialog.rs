use super::*;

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
fn offset(source: &Value) -> Result<u64> {
    source
        .get("offset")
        .map_or(Ok(0), |v| attachment_length(v).map(|n| n as u64))
}
impl Session<'_> {
    fn dialog_control(&self, stores: &Stores, source: &Value) -> Result<Control> {
        self.check(false)?;
        stores.check()?;
        let file = string(source, "fileId");
        let control = self.file_version(stores, file, None)?;
        require(
            !control.content_deleted
                && number(source, "revision") == control.revision()
                && !self.has_conflict(stores, file)?,
            CONFLICT,
        )?;
        require(offset(source)? <= control.size, ARG)?;
        Ok(control)
    }
    fn visit_dialog_range(
        &self,
        control: &Control,
        mut start: u64,
        end: u64,
        mut visit: impl FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        require(start <= end && end <= control.size, ARG)?;
        let mut query = json!({"fileId":control.file,"revision":control.revision(),"encoding":"utf8","maxTextBytes":8192});
        while start < end {
            query["offset"] = if start <= wire::SAFE as u64 {
                json!(start)
            } else {
                json!(start.to_string())
            };
            let reply = self.execute("files.read.chunk", &encode(&query)?)?;
            require(
                reply["versionId"] == control.version
                    && reply["contentHash"] == control.content_hash,
                CONFLICT,
            )?;
            if let Some(ticket) = reply.get("readTicket") {
                query["readTicket"] = ticket.clone();
            }
            let text = reply["text"].as_str().ok_or(BAD)?;
            require(!text.is_empty(), BAD)?;
            let count = (end - start).min(text.len() as u64) as usize;
            visit(text.get(..count).ok_or(ARG)?)?;
            start += count as u64;
        }
        Ok(())
    }
    pub(in crate::workspace) fn visit_dialog(
        &self,
        source: &Value,
        visit: impl FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        let control = self.dialog_control(&self.root.inner.lock().unwrap(), source)?;
        self.visit_dialog_range(&control, offset(source)?, control.size, visit)?;
        let current = self.dialog_control(&self.root.inner.lock().unwrap(), source)?;
        require(current.version == control.version, CONFLICT)
    }
    #[cfg(test)]
    pub(in crate::workspace) fn dialog_source(&self, source: &Value) -> Result<String> {
        let mut result = String::new();
        self.visit_dialog(source, |text| {
            result.push_str(text);
            Ok(())
        })?;
        Ok(result)
    }
    pub(in crate::workspace) fn prepare_dialog_upload(
        &self,
        input: &Value,
        source: &Value,
        text: impl Read,
        verify: impl Fn(&Connection) -> Result<()>,
    ) -> Result<Value> {
        self.check(true)?;
        require(
            input["fileId"] == source["fileId"] && input["expectedRevision"] == source["revision"],
            CONFLICT,
        )?;
        require(
            is_id(string(input, "requestId"))
                && input.get("expectedState").is_none_or(|state| {
                    state
                        .as_str()
                        .is_some_and(|token| dialog_file_state(token, &self.module))
                })
                && input.get("fileExtension").is_none_or(Value::is_string)
                && input.get("mime").is_none_or(Value::is_string),
            ARG,
        )?;
        let (folder, control) = {
            let stores = self.root.inner.lock().unwrap();
            let control = self.dialog_control(&stores, source)?;
            verify(&stores.db[3])?;
            (stores.path.join("files/.platform"), control)
        };
        let prefix = Staging::new(&folder)?;
        let path = prefix.path.join("prefix");
        let mut file = File::create_new(&path)?;
        let stop = offset(source)?;
        let mut position = 0;
        if let Some(edits) = input.get("prefixEdits") {
            let edits = edits.as_array().ok_or(ARG)?;
            require(edits.len() <= 8, ARG)?;
            for edit in edits {
                let start = attachment_length(&edit["start"])? as u64;
                let end = attachment_length(&edit["end"])? as u64;
                let insert = edit["text"].as_str().ok_or(ARG)?;
                require(
                    edit.as_object().is_some_and(|m| m.len() == 3)
                        && insert.encode_utf16().count() <= 8192
                        && position <= start
                        && start <= end
                        && end <= stop,
                    ARG,
                )?;
                self.visit_dialog_range(&control, position, start, |chunk| {
                    Ok(file.write_all(chunk.as_bytes())?)
                })?;
                self.visit_dialog_range(&control, start, end, |_| Ok(()))?;
                file.write_all(insert.as_bytes())?;
                position = end;
            }
        }
        self.visit_dialog_range(&control, position, stop, |chunk| {
            Ok(file.write_all(chunk.as_bytes())?)
        })?;
        drop(file);
        let mut command = input.clone();
        if command.get("fileExtension").is_none() {
            command["fileExtension"] = json!(control.extension);
        }
        if command.get("mime").is_none() && control.mime.is_some() {
            command["mime"] = json!(control.mime);
        }
        let recheck = || -> Result<()> {
            self.check(true)?;
            let stores = self.root.inner.lock().unwrap();
            require(
                self.dialog_control(&stores, source)?.version == control.version,
                CONFLICT,
            )?;
            verify(&stores.db[3])
        };
        recheck()?;
        let reply = self.stage_document(&command, open_file(&path)?.chain(text))?;
        recheck().map_err(|_| UNKNOWN)?;
        Ok(reply)
    }
}
