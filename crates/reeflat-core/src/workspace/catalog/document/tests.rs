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
