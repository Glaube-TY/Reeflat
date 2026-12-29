use super::*;

pub(in crate::workspace::sync) fn note_changes(
    db: &Connection,
    base: &Path,
    request: &str,
    epoch: &str,
) -> Result<Vec<Change>> {
    let mut note = VersionMaterial::read(db, request, false)?;
    note.stage(base)?;
    note.changes(db, Some(epoch))
}

struct Writer;
impl records::Authority for Writer {
    fn current(&self) -> bool {
        true
    }
}
pub(in crate::workspace::sync) fn write_note(
    root: &Root,
    bytes: u64,
    prefix: &str,
) -> Result<(String, String, Blob)> {
    let session = root.record_session("notes", &id()?, true, true, &Writer)?;
    let file = id()?;
    let request = id()?;
    let source = prefix
        .as_bytes()
        .chain(std::io::repeat(b'x').take(bytes.checked_sub(prefix.len() as u64).ok_or(INVALID)?));
    let stage = session.stage_document(
        &json!({"fileId":file,"requestId":request,"fileExtension":"md","path":format!("docs/{file}.md"),"mime":"text/markdown","expectedRevision":0,"totalBytes":bytes.to_string()}),
        source,
    )?;
    let committed = session.execute(
        "files.upload.commit",
        &encode(&json!({"requestId":request,"revision":stage["revision"]}))?,
    )?;
    assert_eq!(committed["status"], "committed");
    assert_eq!(committed["size"], bytes);
    let blob = Blob {
        sha256: text(&committed, "contentHash").into(),
        bytes: Sequence(bytes as i64),
    };
    Ok((file, request, blob))
}
