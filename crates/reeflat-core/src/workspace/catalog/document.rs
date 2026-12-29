use super::*;

fn candidate(name: &str) -> Result<&str> {
    let (title, extension) = name.rsplit_once('.').ok_or(UNSUPPORTED)?;
    require(
        matches!(
            extension.to_ascii_lowercase().as_str(),
            "md" | "markdown" | "txt" | "text"
        ),
        UNSUPPORTED,
    )?;
    let title = title.trim();
    Ok(
        if leaf(title)
            && title.len() <= 110
            && !title.starts_with('.')
            && !title.chars().any(char::is_control)
        {
            title
        } else {
            "Document"
        },
    )
}

fn stage(
    session: &records::Session<'_>,
    name: &str,
    length: Option<u64>,
    source: impl Read,
) -> Result<Value> {
    let title = candidate(name)?;
    let file = id()?;
    let request = id()?;
    let state = session.execute("files.list", br#"{"limit":1,"fileExtension":"md"}"#)?;
    let title = match session.execute(
        "files.materialize",
        &encode(
            &json!({"fileId":file,"path":format!("docs/{title}.md"),"revision":0,"checkOnly":true}),
        )?,
    ) {
        Ok(_) => title.to_owned(),
        Err(CONFLICT) => format!("{title} {}", &file[28..]),
        Err(error) => return Err(error),
    };
    let created = time::OffsetDateTime::now_utc()
        .format(time::macros::format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second]Z"
        ))
        .map_err(|_| BAD)?;
    let header = format!(
        "---\n\"id\": \"{file}\"\n\"title\": {}\n\"tags\": []\n\"created\": \"{created}\"\n\"updated\": \"{created}\"\n---\n",
        serde_json::to_string(&title)?
    );
    let mut input = json!({
        "fileId":file,"requestId":request,"expectedRevision":0,"expectedState":state["state"],
        "path":format!("docs/{file}.md"),"fileExtension":"md","mime":"text/markdown"
    });
    if let Some(bytes) = length {
        let total = bytes.checked_add(header.len() as u64).ok_or(INVALID)?;
        require(total <= i64::MAX as u64, INVALID)?;
        input["totalBytes"] = json!(total.to_string());
    }
    let receipt = session.stage_document(&input, header.as_bytes().chain(source))?;
    require(
        receipt["ready"] == true && receipt["fileId"] == file && receipt["requestId"] == request,
        UNKNOWN,
    )?;
    Ok(
        json!({"requestId":request,"fileId":file,"revision":receipt["revision"],
        "title":title,"contentHash":receipt["contentHash"],"totalBytes":receipt["totalBytes"]}),
    )
}

impl Host {
    pub fn stage_note(&self, name: &str, length: Option<u64>, source: impl Read) -> Result<Value> {
        let binding = self.binding("notes")?;
        require(binding.builtin, DENIED)?;
        let session = self.root.record_session(
            binding.key(),
            &binding.installation,
            true,
            true,
            binding.as_ref(),
        )?;
        let staged = stage(&session, name, length, source)?;
        require(binding.current(), DENIED)?;
        Ok(staged)
    }

    pub fn stage_selected_note(&self, path: &Path) -> Result<Value> {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(INVALID)?;
        let file = open_file(path)?;
        file.try_lock_shared().map_err(|_| IN_USE)?;
        let original = file.metadata()?;
        let staged = self.stage_note(name, Some(original.len()), &file)?;
        let current = file.metadata()?;
        require(
            identity(&file)? == file_id(path)?
                && current.len() == original.len()
                && current.modified()? == original.modified()?,
            CHANGED,
        )?;
        Ok(staged)
    }
}

#[cfg(test)]
mod tests;
