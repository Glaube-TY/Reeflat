use super::*;
use crate::workspace::tests::create;

struct Writer;

impl Authority for Writer {
    fn current(&self) -> bool {
        true
    }
}

fn call(session: &Session<'_>, name: &str, v: Value) -> Result<Value> {
    session.execute(&format!("files.{name}"), &encode(&v)?)
}

#[test]
fn scoped_linear_frames_resume_and_readback() -> Result<()> {
    let (directory, secrets, root) = create()?;
    let installation = id()?;
    let request = id()?;
    let path = "exports/proof.md";
    let initial = json!({"scope":"device","path":path,"requestId":request,"totalBytes":"1048582"});
    let pattern = vec![0x41; FRAME];
    let mut expected = Vec::with_capacity(1048582);
    let mut progress;
    {
        let writer = root.record_session("notes", &installation, true, true, &Writer)?;
        progress = call(&writer, "scoped.begin", initial.clone())?;
        for _ in 0..128 {
            progress = call(
                &writer,
                "scoped.append",
                json!({
                    "requestId":request,"offset":expected.len().to_string(),"revision":progress["revision"],
                    "contentBase64":STANDARD.encode(&pattern)
                }),
            )?;
            expected.extend(&pattern);
        }
        let stores = root.inner.lock().unwrap();
        let metadata: i64 = stores.db[3].query_row(
            "SELECT length(body) FROM plugin_scoped_file_requests WHERE request_id=?",
            [&request],
            |r| r.get(0),
        )?;
        assert!(metadata < 1024);
    }
    drop(root);
    let base = directory.path().join("active");
    let root = Root::open(&base, Intent::Resume { expected: "" }, secrets)?;
    let writer = root.record_session("notes", &installation, true, true, &Writer)?;
    assert_eq!(call(&writer, "scoped.begin", initial)?, progress);
    let tail = "潮汐";
    let end = call(
        &writer,
        "scoped.append",
        json!({
            "requestId":request,"offset":expected.len(),"revision":progress["revision"],"text":tail
        }),
    )?;
    expected.extend_from_slice(tail.as_bytes());
    let hash = digest(&expected);
    assert_eq!(end["contentHash"], hash);
    let done = call(
        &writer,
        "scoped.commit",
        json!({"requestId":request,"revision":end["revision"]}),
    )?;
    assert_eq!(done["contentHash"], hash);
    assert_eq!(
        fs::read(base.join("files/notes/.local").join(path))?,
        expected
    );
    let mut input =
        json!({"scope":"device","path":path,"offset":"0","expectedHash":hash,"encoding":"base64"});
    let mut actual = Vec::new();
    let mut frames = 0;
    loop {
        let page = call(&writer, "scoped.read", input.clone())?;
        assert_eq!(page["offset"], actual.len().to_string());
        assert_eq!(page["contentHash"], hash);
        assert!(encode(&page)?.len() <= 15360);
        actual.extend(
            STANDARD
                .decode(string(&page, "contentBase64"))
                .map_err(|_| BAD)?,
        );
        input["readProof"] = page["readProof"].clone();
        frames += 1;
        if page["nextOffset"].is_null() {
            break;
        }
        input["offset"] = page["nextOffset"].clone();
    }
    assert_eq!(actual, expected);
    let file = base.join("files/notes/.local").join(path);
    fs::rename(&file, file.with_extension("saved"))?;
    fs::write(&file, &expected)?;
    assert_eq!(call(&writer, "scoped.read", input), Err(EXTERNAL));
    assert_eq!(
        fs::read_dir(base.join("files/.platform/scoped-staging"))?.count(),
        0
    );
    println!(
        "SCOPED_RANGE {}",
        json!({"written":expected.len(),"read":actual.len(),"frames":frames,"resume":true,"replaced":"denied","sha256":hash})
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn scoped_external_large_text_and_precommit_change() -> Result<()> {
    let (directory, _secrets, root) = create()?;
    let session = root.record_session("notes", &id()?, true, true, &Writer)?;
    let source = directory.path().join("export");
    fs::create_dir(&source)?;
    let path = source.join("book.txt");
    let grant = session.grant_directory(&source, true)?;
    let request = id()?;
    let part = "山海潮🌊".repeat(630);
    let original = part.repeat(129);
    assert!(original.len() > 1 << 20);
    let mut state = call(
        &session,
        "scoped.begin",
        json!({
            "scope":"external","path":path,"requestId":request,"totalBytes":original.len()
        }),
    )?;
    for _ in 0..129 {
        state = call(
            &session,
            "scoped.append",
            json!({
                "requestId":request,"offset":state["receivedBytes"],"revision":state["revision"],"text":part
            }),
        )?;
    }
    let receipt = call(
        &session,
        "scoped.commit",
        json!({"requestId":request,"revision":state["revision"]}),
    )?;
    assert_eq!(receipt["contentHash"], digest(original.as_bytes()));
    let mut input = json!({"scope":"external","path":path,"encoding":"utf8","offset":0,"expectedHash":receipt["contentHash"]});
    let mut restored = String::new();
    let mut reads = 0;
    loop {
        let fragment = call(&session, "scoped.read", input.clone())?;
        assert_eq!(fragment["offset"], restored.len());
        restored.push_str(string(&fragment, "text"));
        reads += 1;
        input["readProof"] = fragment["readProof"].clone();
        if fragment["nextOffset"].is_null() {
            break;
        }
        input["offset"] = fragment["nextOffset"].clone();
    }
    assert_eq!(restored, original);
    let update = id()?;
    call(
        &session,
        "scoped.begin",
        json!({
            "scope":"external","path":path,"requestId":update,"totalBytes":1,
            "expectedHash":receipt["contentHash"]
        }),
    )?;
    call(
        &session,
        "scoped.append",
        json!({"requestId":update,"offset":0,"revision":0,"text":"x"}),
    )?;
    fs::write(&path, b"newer")?;
    assert_eq!(
        call(
            &session,
            "scoped.commit",
            json!({"requestId":update,"revision":1})
        ),
        Err(EXTERNAL)
    );
    input["offset"] = json!(0);
    assert_eq!(call(&session, "scoped.read", input.clone()), Err(EXTERNAL));
    assert_eq!(fs::read(&path)?, b"newer");
    call(&session, "scoped.cancel", json!({"requestId":update}))?;
    session.revoke_directory(string(&grant, "id"))?;
    assert_eq!(call(&session, "scoped.read", input), Err(DENY));
    println!(
        "SCOPED_EXTERNAL {}",
        json!({"bytes":restored.len(),"reads":reads,"writes":129,"utf8":"exact","precommit":"denied","revoked":"denied"})
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn scoped_grants_paged_root_and_revocation() -> Result<()> {
    let (directory, _secrets, root) = create()?;
    let session = root.record_session("notes", &id()?, true, true, &Writer)?;
    let mut granted = BTreeSet::new();
    let mut oldest = String::new();
    for key in 0..20 {
        let folder = directory.path().join(format!("source{key}"));
        fs::create_dir(&folder)?;
        let grant = session.grant_directory(&folder, true)?;
        if key == 0 {
            oldest = string(&grant, "id").to_owned();
        }
        granted.insert(string(&grant, "id").to_owned());
    }
    assert_eq!(session.grants.lock().unwrap().len(), 16);
    let mut request = json!({"limit":6});
    let mut pages = 0;
    let mut first = Value::Null;
    while !granted.is_empty() {
        let page = call(&session, "grants.list", request.clone())?;
        let items = page["items"].as_array().ok_or(BAD)?;
        assert!(!items.is_empty() && items.len() <= 6);
        for grant in items {
            assert!(granted.remove(string(grant, "id")));
        }
        pages += 1;
        request["cursor"] = page["nextCursor"].clone();
        if pages == 1 {
            first = request.clone();
        }
        if pages == 2 {
            let back = call(
                &session,
                "grants.list",
                json!({"limit":6,"cursor":page["previousCursor"]}),
            )?;
            assert_eq!(back["previousCursor"], Value::Null);
            assert_eq!(back["nextCursor"], first["cursor"]);
        }
        assert_eq!(request["cursor"].is_null(), granted.is_empty());
    }
    assert_eq!(pages, 4);
    let path = directory.path().join("source0").join("doc.txt");
    let request = id()?;
    let frame = json!({"requestId":request,"revision":0,"offset":0,"text":"a"});
    call(
        &session,
        "scoped.begin",
        json!({"requestId":request,"scope":"external","path":path,"totalBytes":2}),
    )?;
    call(&session, "scoped.append", frame)?;
    session.revoke_directory(&oldest)?;
    assert_eq!(
        fs::read_dir(
            directory
                .path()
                .join("active/files/.platform/scoped-staging")
        )?
        .count(),
        0
    );
    assert_eq!(call(&session, "grants.list", first), Err(CONFLICT));
    let next = json!({"requestId":request,"revision":1,"offset":1,"text":"b"});
    assert_eq!(call(&session, "scoped.append", next.clone()), Err(DENY));
    session.grant_directory(path.parent().ok_or(BAD)?, true)?;
    assert_eq!(call(&session, "scoped.append", next), Err(DENY));
    call(&session, "scoped.cancel", json!({"requestId":request}))?;
    assert!(!path.exists());
    println!("SCOPED_GRANTS grants=20 handles=16 pages=4 revoked=denied replacement=denied");
    Ok(())
}
