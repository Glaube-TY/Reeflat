use super::*;

struct Local;

impl records::Authority for Local {
    fn current(&self) -> bool {
        true
    }
}

fn commit(session: &records::Session<'_>, staged: &Value) -> Result<Value> {
    let request = json!({"requestId":staged["requestId"],"revision":staged["revision"]});
    let committed = session.execute("files.upload.commit", &encode(&request)?)?;
    assert_eq!(committed["status"], "committed");
    assert_eq!(committed["fileId"], staged["fileId"]);
    assert_eq!(committed["contentHash"], staged["contentHash"]);
    assert_eq!(committed["size"], staged["totalBytes"]);
    Ok(committed)
}

#[test]
fn native_markdown_import_preserves_foreign_body_and_assigns_new_identity() -> Result<()> {
    let (_directory, _secrets, root) = crate::workspace::tests::create()?;
    let session = root.record_session("notes", &id()?, true, true, &Local)?;
    let foreign = id()?;
    let prefix = format!(
        "\u{feff}---\r\nid: {foreign}\r\nparentId: {foreign}\r\npath: ../../outside.md\r\n---\r\n正文🌊\r\n"
    );
    let fill = (10_u64 << 20) + 17;
    let tail = "末行\r\n\r\n";
    let length = (prefix.len() + tail.len()) as u64 + fill;
    let source = prefix
        .as_bytes()
        .chain(std::io::repeat(b'x').take(fill))
        .chain(tail.as_bytes());
    let staged = stage(&session, "Voyage.md", Some(length), source)?;
    let file = staged["fileId"].as_str().unwrap();
    assert_ne!(file, foreign);
    assert_eq!(staged["title"], "Voyage");
    assert!(staged.get("path").is_none());
    let first = session.execute(
        "files.upload.read",
        &encode(&json!({"requestId":staged["requestId"],"revision":staged["revision"],"offset":0,"encoding":"utf8"}))?,
    )?;
    let (header, body) = first["text"]
        .as_str()
        .unwrap()
        .split_once("\n---\n")
        .unwrap();
    assert!(header.starts_with(&format!("---\n\"id\": \"{file}\"\n\"title\": \"Voyage\"\n")));
    assert!(!header.contains("parentId"));
    assert!(body.starts_with(&prefix));
    let mut checksum = Sha256::new();
    checksum.update(header);
    checksum.update("\n---\n");
    checksum.update(&prefix);
    let slab = [b'x'; 8192];
    for _ in 0..fill / slab.len() as u64 {
        checksum.update(&slab[..]);
    }
    checksum.update(&slab[..fill as usize % slab.len()]);
    checksum.update(tail);
    let committed = commit(&session, &staged)?;
    assert_eq!(committed["path"], format!("docs/{file}.md"));
    let expected = checksum
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    assert_eq!(committed["contentHash"], expected);
    let end = session.execute(
        "files.read.chunk",
        &encode(&json!({"fileId":file,"revision":1,"offset":committed["size"].as_u64().unwrap()-tail.len() as u64,"encoding":"utf8"}))?,
    )?;
    assert_eq!(end["text"], tail);
    eprintln!(
        "DOCUMENT_IMPORT {}",
        json!({"bytes":length,"sha256":committed["contentHash"],"preserved":true})
    );
    Ok(())
}

#[test]
fn native_markdown_import_validates_format_and_handles_unknown_lengths() -> Result<()> {
    let (_directory, _secrets, root) = crate::workspace::tests::create()?;
    let session = root.record_session("notes", &id()?, true, true, &Local)?;
    assert_eq!(candidate("photo.png"), Err(UNSUPPORTED));
    assert_eq!(candidate("../outside.md")?, "Document");
    assert_eq!(
        stage(&session, "Bad.txt", None, &b"ok\xff"[..]),
        Err(Error("invalid_utf8"))
    );
    for (name, source) in [("Empty.md", ""), ("Plain.TXT", "首行\n\r\n末行")] {
        let staged = stage(&session, name, None, source.as_bytes())?;
        commit(&session, &staged)?;
        let read = session.execute(
            "files.read.chunk",
            &encode(&json!({"fileId":staged["fileId"],"revision":1,"offset":0,"encoding":"utf8"}))?,
        )?;
        assert_eq!(
            read["text"]
                .as_str()
                .unwrap()
                .split_once("\n---\n")
                .unwrap()
                .1,
            source
        );
    }
    Ok(())
}

#[test]
fn native_markdown_import_builtin_round_trip() -> Result<()> {
    crate::workspace::catalog::tests::services::with_services(|host, _, _, _| {
        let binding = host.binding("notes")?;
        let invoke = |key: &str, input: Value| {
            host.operation(&Context::default(), &binding, key, Some(&raw(&input)?))
                .and_then(unpack)
        };
        let path = host.options.settings.join("Voyage.md");
        let length = (10_u64 << 20) + 1;
        std::io::copy(
            &mut std::io::repeat(b'a').take(length),
            &mut File::create_new(&path)?,
        )?;
        let staged = host.stage_selected_note(&path)?;
        let request = json!({"requestId":staged["requestId"],"revision":staged["revision"]});
        let committed = invoke("source-commit", request)?;
        assert_eq!(committed["status"], "committed");
        assert_eq!(committed["fileId"], staged["fileId"]);
        assert_eq!(committed["contentHash"], staged["contentHash"]);
        let file = json!({"fileId":staged["fileId"],"revision":1});
        assert_eq!(invoke("publish", file.clone())?["status"], "ready");
        let first = invoke("read-chunk", file)?;
        assert_eq!(first["size"], staged["totalBytes"]);
        assert!(first["readTicket"].is_string());
        let end = invoke(
            "read-chunk",
            json!({"fileId":staged["fileId"],"revision":1,"offset":(first["size"].as_u64().unwrap()-1).to_string(),"readTicket":first["readTicket"]}),
        )?;
        assert_eq!(end["contentBase64"], "YQ==");
        assert!(end["nextOffset"].is_null());
        assert_eq!(path.metadata()?.len(), length);
        eprintln!(
            "DOCUMENT_SELECTION {}",
            json!({"bytes":length,"title":staged["title"],"published":true})
        );
        Ok(())
    })
}

#[test]
fn note_window_outline_and_pinned_patch() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    crate::workspace::catalog::tests::services::with_services(|host, _, _, _| {
        let binding = host.binding("notes")?;
        let invoke = |key: &str, input: Value| {
            host.operation(&Context::default(), &binding, key, Some(&raw(&input)?))
                .and_then(unpack)
        };
        let path = host.options.settings.join("Harbor.md");
        let mut body = format!(
            "# Port\r\n{}\r\n~~~\n# code\n~~~\n## 潮汐\n尾",
            "x".repeat(100000)
        );
        std::fs::write(&path, &body)?;
        let stage = host.stage_selected_note(&path)?;
        let head = invoke(
            "source-commit",
            json!({"requestId":stage["requestId"],"revision":stage["revision"]}),
        )?;
        let file = json!({"fileId":head["fileId"],"revision":1});
        invoke("publish", file.clone())?;
        let mut input = file.clone();
        let mut scanned = 0;
        loop {
            let page = invoke("outline", input.clone())?;
            if let Some(cursor) = page["loading"]["continuation"].as_str() {
                let completed = page["loading"]["completed"].as_u64().unwrap();
                assert!(completed > scanned && page["items"] == json!([]));
                input["continuation"] = json!(cursor);
                scanned = completed;
            } else {
                assert!(scanned > 65536);
                assert_eq!(page["items"][0]["text"], "Port");
                assert_eq!(page["items"][1]["text"], "潮汐");
                assert_eq!(page["items"].as_array().unwrap().len(), 2);
                break;
            }
        }
        let first = invoke("read-chunk", file)?;
        let bytes = STANDARD
            .decode(first["contentBase64"].as_str().unwrap())
            .unwrap();
        let size = first["size"].as_u64().unwrap() as usize;
        let header = std::str::from_utf8(&bytes[..size - body.len()]).unwrap();
        let at = size - "尾".len();
        let mut patch = json!({"fileId":head["fileId"],"expectedRevision":1,"expectedVersionId":head["versionId"],"totalBytes":size+3,"requestId":id()?,"patch":{"header":header,"start":at,"end":size,"text":"末尾"}});
        let ready = invoke("source-begin", patch.clone())?;
        assert_eq!(ready["ready"], true);
        let saved = invoke(
            "source-commit",
            json!({"requestId":patch["requestId"],"revision":ready["revision"]}),
        )?;
        body.insert(body.len() - "尾".len(), '末');
        assert_eq!(saved["revision"], 2);
        assert_eq!(
            saved["contentHash"],
            crate::workspace::digest(format!("{header}{body}").as_bytes())
        );
        patch["requestId"] = json!(id()?);
        assert!(invoke("source-begin", patch).is_err());
        Ok(())
    })
}
