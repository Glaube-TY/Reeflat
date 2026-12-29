use super::*;
use std::io::Cursor;

struct Splice<'a> {
    input: File,
    spans: std::collections::VecDeque<(u64, u64, Cursor<&'a [u8]>)>,
    consumed: u64,
    hash: Context,
}
impl Splice<'_> {
    fn transfer(&mut self, destination: &mut [u8]) -> std::io::Result<usize> {
        let n = self.input.read(destination)?;
        self.consumed += n as u64;
        self.hash.update(&destination[..n]);
        Ok(n)
    }
}
impl Read for Splice<'_> {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        while let Some(&(start, end, _)) = self.spans.front() {
            if self.consumed < start {
                let n = (start - self.consumed).min(output.len() as u64) as usize;
                return self.transfer(&mut output[..n]);
            }
            while self.consumed < end {
                let n = (end - self.consumed).min(output.len() as u64) as usize;
                if self.transfer(&mut output[..n])? == 0 {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
            }
            let copied = self.spans.front_mut().unwrap().2.read(output)?;
            if copied > 0 {
                return Ok(copied);
            }
            self.spans.pop_front();
        }
        self.transfer(output)
    }
}
fn edits<'a>(mut input: File, size: u64, v: &'a Value) -> Result<(Splice<'a>, u64)> {
    let mut spans = std::collections::VecDeque::new();
    let mut count = size;
    let mut previous = 0;
    let items = v["edits"].as_array().ok_or(ARG)?;
    require((1..=8).contains(&items.len()), ARG)?;
    for change in items {
        let start = attachment_length(&change["start"])? as u64;
        let end = attachment_length(&change["end"])? as u64;
        let text = change["text"].as_str().ok_or(ARG)?;
        require(
            change.as_object().is_some_and(|m| m.len() == 3)
                && start >= previous
                && end >= start
                && end <= size
                && text.encode_utf16().count() <= 8192,
            ARG,
        )?;
        for offset in [start, end] {
            if offset < size {
                input.seek(SeekFrom::Start(offset))?;
                let mut byte = [0];
                input.read_exact(&mut byte)?;
                require(byte[0] & 0xc0 != 0x80, ARG)?;
            }
        }
        count = count
            .checked_sub(end - start)
            .and_then(|n| n.checked_add(text.len() as u64))
            .ok_or(SPACE)?;
        spans.push_back((start, end, Cursor::new(text.as_bytes())));
        previous = end;
    }
    input.rewind()?;
    Ok((
        Splice {
            input,
            spans,
            consumed: 0,
            hash: Context::new(&SHA256),
        },
        count,
    ))
}
impl Session<'_> {
    pub(super) fn rewrite_document(
        &self,
        base: &Path,
        c: Control,
        op: &str,
        v: &Value,
        resume: Option<Stage>,
    ) -> Result<Value> {
        let edit = op == "files.edit.prepare";
        let candidate = op == "files.candidate.capture";
        if edit || candidate {
            self.check(false)?;
        }
        require(
            c.content_deleted == (op == "files.restore")
                && (candidate || v["expectedRevision"] == c.revision())
                && v.get("expectedVersionId")
                    .is_none_or(|version| version == &c.version),
            CONFLICT,
        )?;
        let path = if candidate {
            self.locked(base,false,|s|{
                require(s.db[3].prepare("SELECT 1 FROM plugin_file_projections WHERE module_key=? AND file_id=? AND phase='ready'")?.exists(params![self.module,c.file])?,CONFLICT)?;
                Ok(self.base(s).join(location(&s.db[3],&c)?))
            })?
        } else {
            base.join("files").join(c.relative_object())
        };
        let mut splice = None;
        let mut direct = None;
        let mut source = None;
        let length = if edit {
            let (input, size) = edits(open_file(&path)?, c.size, v)?;
            splice = Some(input);
            size
        } else if op == "files.write" {
            require(
                v.get("presentationPath").is_none()
                    && v.get("path").is_none_or(|name| name == &c.relative_path)
                    && v["fileExtension"].as_str().unwrap_or("txt") == c.extension,
                CONFLICT,
            )?;
            let bytes = frame(v)?;
            let size = bytes.len() as u64;
            direct = Some(Cursor::new(bytes));
            size
        } else {
            let input = open_file(&path)?;
            let size = input.metadata()?.len();
            source = Some(input);
            size
        };
        let mut input = json!({"fileId":c.file,"fileExtension":c.extension,"mime":c.mime,"requestId":v["requestId"],"expectedRevision":c.revision(),"totalBytes":length.to_string(),"expectedState":v["expectedState"]});
        if op == "files.write" {
            input["mime"] = v["mime"].clone()
        }
        let mut stage = match resume {
            Some(stage) => stage,
            None => self.begin_document(
                base,
                &input,
                Some(digest(canonical(&json!([op, v]))?)),
                op == "files.restore",
            )?,
        };
        stage.control.content_deleted = op == "files.delete";
        let result = (|| -> Result<()> {
            if let Some(mut edited) = splice {
                self.ingest(base, &mut stage, &mut edited, true)?;
                require(
                    edited.consumed == c.size
                        && hex_digest(edited.hash) == c.content_hash
                        && identity(&edited.input)? == file_id(&path)?,
                    MISMATCH,
                )?;
            } else if let Some(bytes) = direct {
                self.ingest(base, &mut stage, bytes, false)?;
            } else {
                let mut original = source.ok_or(BAD)?;
                self.ingest(base, &mut stage, &mut original, false)?;
                require(
                    identity(&original)? == file_id(&path)?
                        && (candidate || stage.control.content_hash == c.content_hash),
                    MISMATCH,
                )?;
            }
            self.confirm_input(base, &mut stage)
        })();
        if let Err(error) = result {
            if error != SPACE && error != UNKNOWN {
                let _ = self.remove_stage(base, &stage);
            }
            return Err(error);
        }
        if edit || candidate {
            Ok(stage.progress())
        } else {
            self.finish_document(base, &stage, false)
        }
    }
}
