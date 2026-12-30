use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

fn document(size: usize) -> String {
    let mut text = String::from("---\n\"title\": \"海岸\"\n---\n");
    text.push_str(&"x".repeat(size - text.len()));
    text
}

fn read_document(
    plugin: &Session<'_>,
    source: &str,
    file: &str,
    request: Option<&str>,
) -> Result<file_cache::Work> {
    let (method, mut query) = match request {
        Some(id) => ("files.upload.read", json!({"requestId":id})),
        None => ("files.read.chunk", json!({"fileId":file,"revision":1})),
    };
    query["encoding"] = json!("utf8");
    query["maxTextBytes"] = json!(FRAME);
    let hash = digest(source);
    let body = digest(source.split_once("\n---\n").unwrap().1);
    let no_markers = !source.contains("[[") && !source.contains("\"rf-asset:");
    let mut restored = String::new();
    file_cache::take();
    loop {
        query["offset"] = json!(restored.len());
        let part = call(plugin, method, query.clone())?;
        assert_eq!(part["contentHash"], hash);
        if request.is_none() {
            assert_eq!(part["bodyRevision"], body);
            assert_eq!(part["noReferenceMarkers"] == true, no_markers);
        }
        restored.push_str(part["text"].as_str().unwrap());
        if part["nextOffset"].is_null() {
            break;
        }
        assert_eq!(part["nextOffset"], restored.len());
    }
    assert_eq!(restored, source);
    let work = file_cache::take();
    assert_eq!(work.chunk_calls, source.len().div_ceil(FRAME));
    assert_eq!(work.object_reads, 1);
    assert_eq!(work.read_hash_bytes, source.len());
    assert_eq!(work.utf8_bytes, source.len());
    assert_eq!(work.note_parses, usize::from(request.is_none()));
    Ok(work)
}

#[test]
fn linear_document_transfer() -> Result<()> {
    let (_directory, _proof, root) = create()?;
    let plugin = session(&root)?;
    for size in [
        FRAME - 1,
        FRAME,
        FRAME + 1,
        256 << 10,
        512 << 10,
        1 << 20,
        4089446,
        4 << 20,
    ] {
        let mut source = document(size);
        if size == 256 << 10 {
            source.replace_range(FRAME - 1..FRAME + 1, "[[");
        } else if size == 512 << 10 {
            source.replace_range(size - 10.., "\"rf-asset:");
        }
        let file = id()?;
        let request = id()?;
        let command = json!({"requestId":request});
        file_cache::take();
        call(
            &plugin,
            "files.upload.begin",
            json!({"fileId":file,"requestId":request,"expectedRevision":0,"totalBytes":size,"fileExtension":"md"}),
        )?;
        let calls = size.div_ceil(FRAME);
        for (revision, frame) in source.as_bytes().chunks(FRAME).enumerate() {
            let offset = revision * FRAME;
            let result = call(
                &plugin,
                "files.upload.append",
                json!({"requestId":request,"revision":revision,"offset":offset,"text":std::str::from_utf8(frame).unwrap()}),
            )?;
            assert_eq!(result["receivedBytes"], offset + frame.len());
            assert_eq!(
                call(&plugin, "files.upload.state", command.clone())?,
                result
            );
        }
        let append = file_cache::take();
        assert_eq!(
            (
                append.append_bytes,
                append.write_hash_bytes,
                append.append_calls,
                append.prefix_reads
            ),
            (size, size, calls, 0)
        );
        let draft = read_document(&plugin, &source, &file, Some(&request))?;
        let committed = call(
            &plugin,
            "files.upload.commit",
            json!({"requestId":request,"revision":calls}),
        )?;
        let commit = file_cache::take();
        assert_eq!(commit.write_hash_bytes, size);
        assert_eq!(committed["contentHash"], digest(&source));
        assert_eq!(committed["status"], "committed");
        let published = read_document(&plugin, &source, &file, None)?;
        assert_eq!(call(&plugin, "files.pending", Value::Null)?, json!([]));
        println!(
            "LINEAR {}",
            json!({"size":size,"append":append,"commit":commit,"draft":draft,"published":published,"writeHashBytes":append.write_hash_bytes+commit.write_hash_bytes,"stateCalls":calls,"equal":true})
        );
    }
    Ok(())
}

struct Permission(AtomicBool);
impl Authority for Permission {
    fn current(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[test]
fn readers_share_verified_bytes_but_not_permissions() -> Result<()> {
    let (_directory, _proof, root) = create()?;
    let permission = Permission(AtomicBool::new(true));
    let first = root.record_session("notes", &uid(200), true, true, &permission)?;
    let second = session(&root)?;
    let file = uid(201);
    let request = uid(202);
    let source = document(1 << 20);
    call(
        &first,
        "files.upload.begin",
        json!({"fileId":file,"requestId":request,"expectedRevision":0,"fileExtension":"md","totalBytes":source.len()}),
    )?;
    for (revision, bytes) in source.as_bytes().chunks(FRAME).enumerate() {
        call(
            &first,
            "files.upload.append",
            json!({"requestId":request,"offset":revision*FRAME,"revision":revision,"contentBase64":STANDARD.encode(bytes)}),
        )?;
    }
    call(
        &first,
        "files.upload.commit",
        json!({"requestId":request,"revision":source.len()/FRAME}),
    )?;
    let query = json!({"fileId":file,"offset":FRAME,"encoding":"utf8"});
    let read = |plugin: &Session<'_>| -> Result<usize> {
        file_cache::take();
        let part = call(plugin, "files.read.chunk", query.clone())?;
        assert_eq!(part["text"], "x".repeat(2048));
        Ok(file_cache::take().object_reads)
    };
    std::thread::scope(|threads| -> Result<()> {
        let task = threads.spawn(|| read(&first));
        assert_eq!(read(&second)? + task.join().unwrap()?, 1);
        Ok(())
    })?;
    let request = uid(204);
    call(
        &first,
        "files.upload.begin",
        json!({"fileId":uid(203),"requestId":request,"expectedRevision":0,"totalBytes":2}),
    )?;
    call(
        &first,
        "files.upload.append",
        json!({"requestId":request,"revision":0,"offset":0,"text":"x"}),
    )?;
    call(&first, "files.upload.read", json!({"requestId":request}))?;
    assert_eq!(
        root.file_cache.lock().unwrap().usage(),
        (2, source.len() + 1)
    );
    permission.0.store(false, Ordering::Release);
    assert_eq!(call(&first, "files.read.chunk", query.clone()), Err(DENIED));
    assert_eq!(
        call(
            &first,
            "files.upload.append",
            json!({"requestId":request,"revision":1,"offset":1,"text":"y"})
        ),
        Err(DENIED)
    );
    assert_eq!(root.file_cache.lock().unwrap().usage(), (1, source.len()));
    assert_eq!(read(&second)?, 0);
    assert_eq!(
        call(&second, "files.upload.state", json!({"requestId":request}))?["receivedBytes"],
        1
    );
    let stores = root.inner.try_lock().unwrap();
    assert!(stores.db.iter().all(Connection::is_autocommit));
    drop(stores);
    second.file_reader.get().unwrap().close();
    assert_eq!(root.file_cache.lock().unwrap().usage(), (0, 0));
    assert_eq!(call(&second, "files.read.chunk", query), Err(DENIED));
    Ok(())
}

#[test]
fn database_payload_and_incomplete_intent_are_read_once() -> Result<()> {
    let (_directory, _proof, root) = create()?;
    let mut plugin = session(&root)?;
    let source = document(65536);
    let file = uid(240);
    let item = records::FileImport {
        file_id: file.clone(),
        request_id: uid(241),
        path: "imports/novel.md".into(),
        content: source.as_bytes().to_vec(),
    };
    plugin
        .import_file_page(&[item], &AtomicBool::new(false))?
        .pop()
        .unwrap()?;
    read_document(&plugin, &source, &file, None)?;
    let edit = json!({"requestId":uid(242),"fileId":file,"expectedRevision":1,"edits":[{"start":65530,"end":65536,"text":"end"}]});
    let ready = call(&plugin, "files.edit.prepare", edit)?;
    plugin.interrupt = Some("packed_committed");
    assert_eq!(
        call(
            &plugin,
            "files.upload.commit",
            json!({"requestId":uid(242),"revision":ready["revision"]})
        ),
        Err(UNKNOWN)
    );
    plugin.interrupt = None;
    let saved = call(&plugin, "files.upload.state", json!({"requestId":uid(242)}))?;
    assert_eq!(saved["status"], "committed");
    assert_eq!(call(&plugin, "files.pending", Value::Null)?, json!([]));
    let after = call(
        &plugin,
        "files.read.chunk",
        json!({"fileId":file,"encoding":"utf8","offset":65530}),
    )?;
    assert_eq!(after["text"], "end");
    assert_eq!(after["revision"], 2);
    let original = call(
        &plugin,
        "files.read.chunk",
        json!({"fileId":file,"revision":1,"encoding":"utf8","offset":65530}),
    )?;
    assert_eq!(original["text"], "xxxxxx");
    plugin.interrupt = Some("intent");
    let failed = call(
        &plugin,
        "files.write",
        json!({"fileId":uid(244),"requestId":uid(245),"expectedRevision":0,"text":"draft"}),
    );
    assert_eq!(failed, Err(UNKNOWN));
    file_cache::take();
    for offset in [0, 2] {
        let part = call(
            &plugin,
            "files.upload.read",
            json!({"requestId":uid(245),"offset":offset,"encoding":"utf8"}),
        )?;
        assert_eq!(part["text"], &"draft"[offset..]);
    }
    assert_eq!(file_cache::take().object_reads, 1);
    Ok(())
}

#[test]
fn backup_resumes_across_block_boundary() -> Result<()> {
    let (directory, secrets, root) = create()?;
    let plugin = session(&root)?;
    let archive = directory.path().join("prefix.reeflat-backup");
    let restored = directory.path().join("restored");
    let request = uid(301);
    let size = database::UPLOAD_BLOCK + 5;
    let prefix = "中".repeat((size - 6) / 3);
    let suffix = "跨界";
    assert_eq!(prefix.len() + suffix.len(), size);
    call(
        &plugin,
        "files.upload.begin",
        json!({"requestId":request,"fileId":uid(300),"totalBytes":size,"expectedRevision":0}),
    )?;
    for (index, frame) in prefix.as_bytes().chunks(FRAME).enumerate() {
        call(
            &plugin,
            "files.upload.append",
            json!({"requestId":request,"offset":index*FRAME,"revision":index,"contentBase64":STANDARD.encode(frame)}),
        )?;
    }
    let before = call(&plugin, "files.upload.state", json!({"requestId":request}))?;
    root.create_backup(&archive)?;
    drop(plugin);
    drop(root);
    restore_backup(&archive, &restored, secrets.as_ref())?;
    let copy = Root::open(&restored, Intent::Resume { expected: "" }, secrets)?;
    let recovered = session(&copy)?;
    let state = call(
        &recovered,
        "files.upload.state",
        json!({"requestId":request}),
    )?;
    assert_eq!(state["receivedBytes"], prefix.len());
    file_cache::take();
    let ready = call(
        &recovered,
        "files.upload.append",
        json!({"requestId":request,"offset":prefix.len(),"revision":state["revision"],"text":suffix}),
    )?;
    let work = file_cache::take();
    assert_eq!(
        (work.prefix_reads, work.write_hash_bytes, work.append_bytes),
        (1, size, suffix.len())
    );
    let ack = call(
        &recovered,
        "files.upload.commit",
        json!({"requestId":request,"revision":ready["revision"]}),
    )?;
    assert_eq!(ack["contentHash"], digest(format!("{prefix}{suffix}")));
    assert_eq!(
        copy.inner.lock().unwrap().db[3].query_row(
            "SELECT count(*) FROM plugin_file_buffers",
            [],
            |row| row.get::<_, usize>(0)
        )?,
        0
    );
    assert_eq!(before, state);
    Ok(())
}
