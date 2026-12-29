use super::super::records::{Authority, FRAME, OBJECT_BLOCK, Session};
use super::replay::uid;
mod documents;
mod faults;
mod linear;
mod pages;
use super::*;
#[test]
fn record_writers_enter_in_arrival_order() -> Result<()> {
    use std::sync::atomic::Ordering;
    let (_directory, _proof, root) = create()?;
    let held = root.inner.lock().unwrap();
    let order = Mutex::new(Vec::new());
    std::thread::scope(|threads| {
        let first = root.writes.next.load(Ordering::Relaxed);
        for index in 0..8 {
            let root = &root;
            let order = &order;
            threads.spawn(move || {
                let _stores = root.record_writer();
                order.lock().unwrap().push(index);
            });
            while root.writes.next.load(Ordering::Relaxed) == first + index {
                std::thread::yield_now();
            }
        }
        assert!(root.records_waiting());
        drop(held);
    });
    assert_eq!(*order.lock().unwrap(), (0..8).collect::<Vec<_>>());
    assert!(!root.records_waiting());
    Ok(())
}
struct Plugin;
impl Authority for Plugin {
    fn current(&self) -> bool {
        true
    }
    fn open(&self, path: &Path, hash: &str, size: u64) -> Result<()> {
        assert_eq!(path.file_name().unwrap(), "example.txt");
        let content = read(path, size)?;
        assert_eq!(digest(&content), hash);
        assert_eq!(content, b"hello");
        Ok(())
    }
    fn field(&self, _key: &str, k: &str, _write: bool) -> bool {
        k != "hidden"
    }
}
fn session(root: &Root) -> Result<Session<'_>> {
    root.record_session("notes", &uid(200), true, true, &Plugin)
}
fn call(session: &Session<'_>, operation: &str, v: Value) -> Result<Value> {
    let result = session.execute(operation, &encode(&v)?);
    if let Err(e) = &result {
        eprintln!("{operation} {}", e.0)
    }
    result
}
fn fixture(name: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(format!(
        "{}/tests/records/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    ))?)?)
}
fn write() -> Value {
    json!({"fileId":uid(201),"requestId":uid(202),"expectedRevision":0,"text":"hello"})
}
fn asset(byte: u8, rev: i32) -> Value {
    json!({"requestId":uid(208+rev),"expectedRevision":rev,"manifest":{"attachmentId":uid(210),"versionId":uid(211+rev*2),"objectId":uid(212+rev*2),"sha256":digest([byte]),"layout":"whole","bytes":1},"offset":0,"name":"example.txt","mime":"text/plain","contentBase64":STANDARD.encode([byte])})
}
#[test]
fn acknowledgments_and_heads() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let plugin = session(&root)?;
    let ack = call(&plugin, "files.write", write())?;
    assert_eq!(call(&plugin, "files.write", write())?, ack);
    for (k, mut actual) in [
        ("write", ack.clone()),
        (
            "read",
            call(&plugin, "files.read", json!({"fileId":uid(201)}))?,
        ),
    ] {
        assert!(is_id(actual["versionId"].as_str().unwrap()));
        let expected = fixture(k)?;
        actual["versionId"] = expected["versionId"].clone();
        assert_eq!(actual, expected)
    }
    for (i, op) in ["create", "update", "delete", "restore"]
        .into_iter()
        .enumerate()
    {
        let mut req =
            json!({"entityId":uid(203),"requestId":uid(204+i as i32),"typeKey":"entries"});
        if i > 0 {
            req["expectedRevision"] = json!(i)
        }
        if i < 2 {
            req["values"] = json!({"title":op})
        }
        for _ in 0..2 {
            assert_eq!(
                call(&plugin, &format!("data.{op}"), req.clone())?,
                fixture(op)?
            )
        }
    }
    let get = json!({"typeKey":"entries","entityId":uid(203),"withHeads":true});
    let mut row = call(&plugin, "data.get", get.clone())?;
    let expected = fixture("get")?;
    for k in ["createdAt", "updatedAt"] {
        assert_eq!(row["record"][k].as_str().unwrap().len(), 24);
        row["record"][k] = expected["record"][k].clone()
    }
    assert_eq!(row, expected);
    assert_eq!(
        call(&plugin, "data.attachment.write", asset(65, 0))?,
        fixture("asset")?
    );
    let mut next = asset(66, 1);
    next["predecessor"] = json!(uid(211));
    call(&plugin, "data.attachment.write", next)?;
    let mut stale = asset(67, 2);
    stale["predecessor"] = json!(uid(211));
    assert!(call(&plugin, "data.attachment.write", stale).is_err());
    let state_id = root.generation().generation;
    drop(plugin);
    drop(root);
    let root = Root::open(
        &parent.path().join("active"),
        Intent::Resume { expected: "" },
        secrets,
    )?;
    assert_eq!(root.generation().generation, state_id);
    let plugin = session(&root)?;
    assert_eq!(
        call(&plugin, "files.outcome", json!({"requestId":uid(202)}))?,
        ack
    );
    assert_eq!(
        call(&plugin, "data.get", get)?["readHeads"],
        expected["readHeads"]
    );
    for n in 0..2 {
        let response = call(
            &plugin,
            "data.attachment.read",
            json!({"attachmentId":uid(210),"versionId":uid(211+2*n),"offset":0}),
        )?;
        assert_eq!(response["contentBase64"], STANDARD.encode([65 + n as u8]))
    }
    let mut out = vec![];
    root.export_sparse(&mut out, None)?;
    assert!(String::from_utf8(out).unwrap().contains("example.txt"));
    Ok(())
}
fn import_sample(index: i32) -> records::FileImport {
    let folder = match index % 10 {
        0 => "deep/a/b/c/d/e/f/g/h".to_string(),
        1..=5 => "hot".to_string(),
        _ => format!("other/{:03}", index % 769),
    };
    records::FileImport {
        request_id: uid(1_000_000 + index),
        file_id: uid(2_000_000 + index),
        path: format!("imports/{folder}/{index:07}.txt"),
        content: if index % 5 == 0 {
            b"hello".to_vec()
        } else {
            format!(
                "sample {index} {}",
                "a".repeat(32 + (index as usize * 31) % 480)
            )
            .into_bytes()
        },
    }
}
#[test]
fn packed_import_is_cancellable_and_idempotent() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (parent, proof, root) = create()?;
    let rows = session(&root)?;
    let cancel = AtomicBool::new(true);
    let mut page = vec![
        import_sample(0),
        import_sample(1),
        import_sample(2),
        import_sample(3),
    ];
    page[3].path = "imports/.private/document.txt".into();
    page[1].path = page[0].path.clone();
    assert_eq!(
        rows.import_file_page(&page, &cancel),
        Err(Error("cancelled"))
    );
    cancel.store(false, Ordering::Release);
    let first = rows.import_file_page(&page, &cancel)?;
    assert!(first[0].is_ok() && first[1].is_err() && first[2].is_ok() && first[3].is_err());
    assert_eq!(first, rows.import_file_page(&page, &cancel)?);
    page[0].content.push(0);
    assert!(rows.import_file_page(&page, &cancel)?[0].is_err());
    call(
        &rows,
        "system.files.open",
        json!({"fileId":page[0].file_id,"revision":1,"name":"example.txt"}),
    )?;
    assert_eq!(call(&rows, "files.index.rebuild", json!({}))?["indexed"], 2);
    let search = call(&rows, "files.search", json!({"query":"hello"}))?;
    assert_eq!(search["items"][0]["fileId"], page[0].file_id);
    let archive = parent.path().join("packed.zip");
    let restored = parent.path().join("restored");
    root.create_backup(&archive)?;
    root.prepare_restore(&archive, &restored)?;
    let expected = root.generation().space_id;
    drop(rows);
    drop(root);
    let recovered = Root::open(
        &restored,
        Intent::Resume {
            expected: &expected,
        },
        proof,
    )?;
    let files = session(&recovered)?;
    let read = json!({"fileId":page[0].file_id,"encoding":"utf8"});
    assert_eq!(
        call(&files, "files.read.chunk", read.clone())?["text"],
        "hello"
    );
    for (operation, revision) in [("files.delete", 1), ("files.restore", 2)] {
        call(
            &files,
            operation,
            json!({"fileId":page[0].file_id,"requestId":id()?,"expectedRevision":revision}),
        )?;
    }
    assert_eq!(call(&files, "files.read.chunk", read)?["text"], "hello");
    let stores = recovered.inner.lock().unwrap();
    assert_eq!(
        stores.db[1].query_row("SELECT count(*) FROM file_payloads", [], |r| r
            .get::<_, i64>(0))?,
        4
    );
    recovery::closure(&stores.path, &stores.db[1], &stores.g)
}

#[test]
fn packed_search_pages_follow_the_index_generation() -> Result<()> {
    let (_parent, _proof, root) = create()?;
    let files = session(&root)?;
    let batch = (1..=32).map(import_sample).collect::<Vec<_>>();
    let outcomes = files.import_file_page(&batch, &std::sync::atomic::AtomicBool::new(false))?;
    assert!(outcomes.iter().all(Result::is_ok));
    call(&files, "files.index.rebuild", json!({}))?;
    let mut request = json!({"query":"sample","limit":20});
    let first = call(&files, "files.search", request.clone())?;
    assert_eq!(first["items"].as_array().unwrap().len(), 20);
    assert!(first["nextCursor"].is_string());
    request["cursor"] = first["nextCursor"].clone();
    let last = call(&files, "files.search", request.clone())?;
    assert_eq!(last["items"].as_array().unwrap().len(), 6);
    assert!(last["nextCursor"].is_null());
    request["query"] = json!("hello");
    assert!(call(&files, "files.search", request).is_err());
    Ok(())
}

#[test]
#[ignore]
fn packed_import_growth() -> Result<()> {
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;
    let mut elapsed = Vec::new();
    for count in [100_000, 300_000] {
        let started = Instant::now();
        let (_parent, _proof, root) = create()?;
        let rows = session(&root)?;
        let cancelled = AtomicBool::new(false);
        let startup = started.elapsed();
        let importing = Instant::now();
        let mut bytes = 0usize;
        let mut pages = 0;
        for first in (0..count).step_by(64) {
            let page = (first..(first + 64).min(count))
                .map(import_sample)
                .collect::<Vec<_>>();
            bytes += page.iter().map(|item| item.content.len()).sum::<usize>();
            let result = rows.import_file_page(&page, &cancelled)?;
            assert!(result.iter().all(Result::is_ok));
            pages += 1;
            if first % 1024 == 0 {
                call(
                    &rows,
                    "data.create",
                    json!({"typeKey":"entries","requestId":uid(3_000_000+first),"entityId":uid(4_000_000+first),"values":{"title":format!("entry {first}")}}),
                )?;
                call(
                    &rows,
                    "data.forget",
                    json!({"requestId":uid(3_000_000+first)}),
                )?;
            }
            if pages == 1 || pages % 128 == 0 || first + 64 >= count {
                let stores = root.inner.lock().unwrap();
                let db = &stores.db[1];
                let db_bytes: i64 = db.query_row(
                    "SELECT page_count*page_size FROM pragma_page_count(), pragma_page_size()",
                    [],
                    |row| row.get(0),
                )?;
                let mut lookup=db.prepare("SELECT file_id FROM managed_files WHERE module_key=? AND lower(CASE WHEN logical_path<>'' THEN logical_path ELSE file_id||CASE WHEN file_extension='' THEN '' ELSE '.'||file_extension END END)=lower(?)")?;
                let lookup_at = Instant::now();
                assert_eq!(
                    lookup.query_row(params!["notes", page[0].path], |r| r.get::<_, String>(0))?,
                    page[0].file_id
                );
                let scan = lookup.get_status(rusqlite::StatementStatus::FullscanStep);
                assert_eq!(scan, 0);
                println!(
                    "{}",
                    json!({"count":count,"startupUs":startup.as_micros(),"imported":first as usize+page.len(),"pages":pages,"bytes":bytes,"dbBytes":db_bytes,"changes":db.total_changes(),"lookupUs":lookup_at.elapsed().as_micros(),"scan":scan,"lookupSteps":lookup.get_status(rusqlite::StatementStatus::VmStep),"importUs":importing.elapsed().as_micros()})
                );
            }
        }
        let import = importing.elapsed();
        let single = Instant::now();
        call(
            &rows,
            "files.write",
            json!({"fileId":uid(2_000_000),"requestId":uid(5_000_000),"expectedRevision":1,"text":"single change"}),
        )?;
        let single = single.elapsed();
        let delta = Instant::now();
        for first in (count..count + count / 100).step_by(64) {
            let page = (first..(first + 64).min(count + count / 100))
                .map(import_sample)
                .collect::<Vec<_>>();
            assert!(
                rows.import_file_page(&page, &cancelled)?
                    .iter()
                    .all(Result::is_ok)
            );
        }
        let delta = delta.elapsed();
        let remove = Instant::now();
        for index in 1..=count / 100 {
            call(
                &rows,
                "files.delete",
                json!({"fileId":uid(2_000_000+index),"expectedRevision":1,"requestId":uid(6_000_000+index)}),
            )?;
        }
        let remove = remove.elapsed();
        let relocate = Instant::now();
        call(
            &rows,
            "files.materialize",
            json!({"fileId":uid(2_000_000+count-1),"revision":1,"path":"renamed/last.txt"}),
        )?;
        let relocate = relocate.elapsed();
        let stores = root.inner.lock().unwrap();
        assert_eq!(
            stores.db[1].query_row("SELECT count(*) FROM file_payloads", [], |row| row
                .get::<_, i32>(0))?,
            count + count / 50 + 1
        );
        let verify = Instant::now();
        recovery::closure(&stores.path, &stores.db[1], &stores.g)?;
        let verify = verify.elapsed();
        let total = import + single + delta + remove + relocate + verify;
        elapsed.push(total);
        println!(
            "{}",
            json!({"count":count,"importUs":import.as_micros(),"singleUs":single.as_micros(),"addUs":delta.as_micros(),"removeUs":remove.as_micros(),"renameProjectionUs":relocate.as_micros(),"verifyUs":verify.as_micros(),"totalUs":total.as_micros()})
        );
    }
    assert!(elapsed[1] <= 4 * elapsed[0]);
    Ok(())
}
fn initial_projection_request() -> Value {
    let mut request = write();
    request["path"] = json!("docs/source.txt");
    request["presentationPath"] = json!("docs/新建.txt");
    request
}
fn initial_projection_reconcile(plugin: &Session<'_>) -> Result<Value> {
    call(
        plugin,
        "files.reconcile",
        json!({"fileId":uid(201),"requestId":uid(202),"expectedRevision":0}),
    )
}
#[test]
fn initial_projection_reopens_each_boundary() -> Result<()> {
    for stop in [
        "intent",
        "version",
        "preparing",
        "committed",
        "published",
        "projected",
        "ready",
        "cleaned",
    ] {
        let (parent, secrets, root) = create()?;
        let mut plugin = session(&root)?;
        plugin.interrupt = Some(stop);
        let request = initial_projection_request();
        assert_eq!(call(&plugin, "files.write", request.clone()), Err(UNKNOWN));
        drop(root);
        let path = parent.path().join("active");
        let root = Root::open(&path, Intent::Resume { expected: "" }, secrets)?;
        let plugin = session(&root)?;
        let directory = path.join("files/notes/docs");
        let display = directory.join("新建.txt");
        assert!(!directory.join("source.txt").exists());
        let committed = !matches!(stop, "intent" | "version" | "preparing");
        {
            let stores = root.inner.lock().unwrap();
            let count = |db: &rusqlite::Connection, sql: &str| {
                db.query_row(sql, [uid(202)], |row| row.get::<_, i64>(0))
            };
            assert_eq!(
                count(
                    &stores.db[1],
                    "SELECT count(*) FROM managed_file_versions WHERE request_id=?"
                )?,
                i64::from(committed)
            );
            assert_eq!(
                count(
                    &stores.db[3],
                    "SELECT count(*) FROM plugin_file_write_intents WHERE request_id=?"
                )?,
                i64::from(stop != "cleaned")
            );
        }
        let receipt = initial_projection_reconcile(&plugin)?;
        if !committed {
            assert_eq!(receipt["status"], "unknown");
            assert!(!display.exists());
            assert_eq!(call(&plugin, "files.write", request), Err(UNKNOWN));
            if stop == "preparing" {
                let mut other = initial_projection_request();
                other["requestId"] = json!(uid(203));
                other["fileId"] = json!(uid(204));
                other["path"] = json!("docs/other.txt");
                assert_eq!(call(&plugin, "files.write", other)?["status"], "committed");
                assert_eq!(initial_projection_reconcile(&plugin)?["status"], "unknown");
            }
            continue;
        }
        assert_eq!(receipt["status"], "committed");
        assert_eq!(initial_projection_reconcile(&plugin)?, receipt);
        assert_eq!(fs::read(&display)?.as_slice(), b"hello");
        assert!(!directory.join("source.txt").exists());
        assert_eq!(
            call(&plugin, "files.write", request.clone())?["versionId"],
            receipt["versionId"]
        );
        let mut changed = request;
        changed["text"] = json!("different");
        assert_eq!(
            call(&plugin, "files.write", changed),
            Err(Error("conflict"))
        );
        let stores = root.inner.lock().unwrap();
        assert!(stores.db[3].prepare("SELECT 1 FROM plugin_file_projections WHERE file_id=? AND phase='ready' AND json_extract(descriptor,'$.location')='docs/新建.txt' AND json_extract(descriptor,'$.stagingId') IS NULL")?.exists([uid(201)])?);
        assert!(
            !stores.db[3]
                .prepare("SELECT 1 FROM plugin_file_write_intents WHERE request_id=?")?
                .exists([uid(202)])?
        );
    }
    Ok(())
}
#[test]
fn initial_projection_refuses_foreign_files_and_restores() -> Result<()> {
    let (parent, _secrets, root) = create()?;
    let mut plugin = session(&root)?;
    let directory = parent.path().join("active/files/notes/docs");
    fs::create_dir_all(&directory)?;
    let display = directory.join("新建.txt");
    let request = initial_projection_request();
    for name in ["../outside.txt", "docs/.reeflat/hidden.txt", "docs//x"] {
        let mut invalid = request.clone();
        invalid["presentationPath"] = json!(name);
        assert!(call(&plugin, "files.write", invalid).is_err());
    }
    fs::write(&display, b"hello")?;
    assert_eq!(
        call(&plugin, "files.write", request.clone()),
        Err(Error("conflict"))
    );
    fs::remove_file(&display)?;
    plugin.interrupt = Some("committed");
    assert_eq!(call(&plugin, "files.write", request.clone()), Err(UNKNOWN));
    plugin.interrupt = None;
    for text in ["hello", "external"] {
        fs::write(&display, text)?;
        assert_eq!(initial_projection_reconcile(&plugin), Err(UNKNOWN));
        assert_eq!(call(&plugin, "files.write", request.clone()), Err(UNKNOWN));
        assert_eq!(fs::read_to_string(&display)?, text);
    }
    fs::remove_file(&display)?;
    assert_eq!(
        initial_projection_reconcile(&plugin)?["status"],
        "committed"
    );
    for (operation, revision) in [("files.delete", 1), ("files.restore", 2)] {
        call(
            &plugin,
            operation,
            json!({"fileId":uid(201),"requestId":id()?,"expectedRevision":revision}),
        )?;
        assert_eq!(display.exists(), revision == 2);
    }
    assert_eq!(fs::read(&display)?.as_slice(), b"hello");
    Ok(())
}
#[test]
fn initial_projection_revoked_after_install_fences_the_receipt() -> Result<()> {
    struct UntilInstalled(std::path::PathBuf);
    impl Authority for UntilInstalled {
        fn current(&self) -> bool {
            !self.0.exists()
        }
    }
    let (parent, _secrets, root) = create()?;
    let access = UntilInstalled(parent.path().join("active/files/notes/docs/新建.txt"));
    let plugin = root.record_session("notes", &uid(200), true, true, &access)?;
    assert_eq!(
        call(&plugin, "files.write", initial_projection_request()),
        Err(UNKNOWN)
    );
    assert_eq!(fs::read(&access.0)?, b"hello");
    assert!(initial_projection_reconcile(&plugin).is_err());
    let resumed = session(&root)?;
    assert_eq!(
        initial_projection_reconcile(&resumed)?["status"],
        "committed"
    );
    assert_eq!(initial_projection_reconcile(&resumed)?["revision"], 1);
    Ok(())
}
#[test]
fn initial_projection_preserves_intent_on_denial_and_full() -> Result<()> {
    struct UntilPublished(std::sync::atomic::AtomicBool);
    impl Authority for UntilPublished {
        fn current(&self) -> bool {
            self.0.load(std::sync::atomic::Ordering::Acquire)
        }
    }
    let (_parent, _secrets, root) = create()?;
    let access = UntilPublished(std::sync::atomic::AtomicBool::new(true));
    let mut plugin = root.record_session("notes", &uid(200), true, true, &access)?;
    plugin.interrupt = Some("projected");
    assert_eq!(
        call(&plugin, "files.write", initial_projection_request()),
        Err(UNKNOWN)
    );
    plugin.interrupt = None;
    access.0.store(false, std::sync::atomic::Ordering::Release);
    assert!(initial_projection_reconcile(&plugin).is_err());
    access.0.store(true, std::sync::atomic::Ordering::Release);
    {
        let stores = root.inner.lock().unwrap();
        let runtime = &stores.db[3];
        runtime.execute_batch("CREATE TABLE ready_pressure(bytes BLOB); CREATE TRIGGER ready_pressure_fill AFTER DELETE ON plugin_file_write_intents BEGIN INSERT INTO ready_pressure VALUES(zeroblob(4194304)); END;")?;
        let pages = runtime.query_row("PRAGMA page_count", [], |r| r.get::<_, i64>(0))?;
        runtime.pragma_update(None, "max_page_count", pages)?;
    }
    assert_eq!(initial_projection_reconcile(&plugin), Err(UNKNOWN));
    {
        let stores = root.inner.lock().unwrap();
        let runtime = &stores.db[3];
        assert!(
            runtime
                .prepare(
                    "SELECT 1 FROM plugin_file_projections WHERE file_id=? AND phase='published'"
                )?
                .exists([uid(201)])?
        );
        assert!(
            runtime
                .prepare("SELECT 1 FROM plugin_file_write_intents WHERE request_id=?")?
                .exists([uid(202)])?
        );
        runtime.pragma_update(None, "max_page_count", 4096)?;
        runtime.execute_batch("DROP TRIGGER ready_pressure_fill; DROP TABLE ready_pressure;")?;
    }
    assert_eq!(
        initial_projection_reconcile(&plugin)?["status"],
        "committed"
    );
    Ok(())
}
#[test]
fn original_request_at_three_boundaries() -> Result<()> {
    for stop in ["intent", "committed", "projected"] {
        let (parent, secrets, root) = create()?;
        let mut plugin = session(&root)?;
        plugin.interrupt = Some(stop);
        let create = json!({"typeKey":"entries","requestId":uid(302),"entityId":uid(301),"values":{"title":"x"}});
        assert_eq!(call(&plugin, "data.create", create.clone()), Err(UNKNOWN));
        assert_eq!(call(&plugin, "files.write", write()), Err(UNKNOWN));
        let generation = root.generation().generation;
        drop(plugin);
        drop(root);
        let root = Root::open(
            &parent.path().join("active"),
            Intent::Resume { expected: "" },
            secrets,
        )?;
        assert_eq!(root.generation().generation, generation);
        let plugin = session(&root)?;
        let req = json!({"requestId":uid(302)});
        let before = stop == "intent";
        let report = call(&plugin, "data.outcome", req.clone())?;
        assert_eq!(
            report["outcome"],
            if before { "unknown" } else { "confirmed" }
        );
        assert_eq!(
            call(&plugin, "data.pending", Value::Null)?,
            json!([uid(302)])
        );
        assert_eq!(call(&plugin, "data.forget", req.clone()).is_err(), before);
        assert_eq!(call(&plugin, "data.create", create).is_err(), before);
        let other = root.record_session("notes", &uid(303), true, true, &Plugin)?;
        assert!(call(&other, "data.outcome", req)?.is_null());
        let result = call(
            &plugin,
            "files.reconcile",
            json!({"fileId":uid(201),"requestId":uid(202),"expectedRevision":0}),
        )?;
        assert_eq!(
            result["status"],
            if before { "unknown" } else { "committed" }
        );
        assert_eq!(call(&plugin, "files.write", write()).is_err(), before);
        let mut independent = write();
        independent["fileId"] = json!(uid(305));
        independent["requestId"] = json!(uid(306));
        call(&plugin, "files.write", independent)?;
    }
    Ok(())
}
#[test]
fn arguments_are_closed() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let session = session(&root)?;
    let operations = [
        "data.attachment.read",
        "data.attachment.write",
        "data.get",
        "data.list",
        "data.commit",
        "data.pending",
        "data.create",
        "data.update",
        "data.patch",
        "data.delete",
        "data.restore",
        "data.outcome",
        "data.forget",
        "files.conflicts.list",
        "files.conflicts.versions",
        "files.conflicts.read",
        "files.conflicts.resolve",
        "files.conflicts.outcome",
        "files.lookup",
        "files.index.rebuild",
        "files.search",
        "files.candidate.capture",
        "files.materialize",
        "files.edit.prepare",
        "files.upload.begin",
        "files.upload.append",
        "files.upload.state",
        "files.upload.read",
        "files.upload.commit",
        "files.upload.discard",
        "files.list",
        "files.recent",
        "files.index.filtered",
        "files.index.branch",
        "files.index.references",
        "files.index.summaries",
        "files.index.displays",
        "files.read",
        "files.read.chunk",
        "files.write",
        "files.delete",
        "files.restore",
        "files.pending",
        "files.reconcile",
        "files.outcome",
        "files.grants.list",
        "files.scoped.read",
        "files.scoped.begin",
        "files.scoped.append",
        "files.scoped.pending",
        "files.scoped.commit",
        "files.scoped.outcome",
        "files.scoped.forget",
        "files.scoped.cancel",
        "files.scoped.reconcile",
        "system.files.open",
    ];
    assert_eq!(operations.len(), 56);
    for operation in operations {
        assert_eq!(
            call(&session, operation, json!({"extra":1})),
            Err(Error("invalid_argument")),
            "{operation}"
        );
    }
    Ok(())
}
#[test]
fn block_and_sdk_boundaries() -> Result<()> {
    assert_eq!(FRAME, 8192);
    assert_eq!(OBJECT_BLOCK, 524288);
    let (_parent, _secrets, root) = create()?;
    let plugin = session(&root)?;
    for size in [0, 1, 8192, 8193, 67108865] {
        let mut req = asset(65, 0);
        let bytes = vec![65; size.min(8193)];
        req["manifest"]["bytes"] = json!(size);
        req["manifest"]["sha256"] = json!(digest(&bytes));
        req["manifest"]["attachmentId"] = json!(uid(1000 + size as i32));
        req["requestId"] = json!(uid(2000 + size as i32));
        req["manifest"]["versionId"] = json!(uid(3000 + size as i32));
        req["manifest"]["objectId"] = json!(uid(4000 + size as i32));
        req["contentBase64"] = json!(STANDARD.encode(&bytes));
        assert_eq!(
            call(&plugin, "data.attachment.write", req).is_ok(),
            matches!(size, 1 | 8192)
        )
    }
    Ok(())
}
#[test]
fn batch_patch_filter_permissions() -> Result<()> {
    let (_parent, _key, root) = create()?;
    let plugin = session(&root)?;
    let commands = |n: i32| json!({"operation":"create","typeKey":"entries","entityId":uid(n),"values":{"a":n,"b":"first"},"expectedRevision":0});
    let req = json!({"requestId":uid(301),"mutations":[commands(320),commands(321)]});
    assert_eq!(
        call(&plugin, "data.commit", req.clone())?
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let mut bad = req;
    bad["requestId"] = json!(uid(302));
    bad["mutations"][0] = commands(322);
    assert!(call(&plugin, "data.commit", bad).is_err());
    let get = json!({"typeKey":"entries","entityId":uid(320),"withHeads":true});
    let row = call(&plugin, "data.get", get)?;
    let mut patch = json!({"requestId":uid(303),"typeKey":"entries","entityId":uid(320),"values":{"a":0},"readHeads":{"b":row["readHeads"]["b"]}});
    assert!(call(&plugin, "data.patch", patch.clone()).is_err());
    patch["readHeads"] = row["readHeads"].clone();
    assert_eq!(call(&plugin, "data.patch", patch.clone())?["revision"], 2);
    patch["requestId"] = json!(uid(304));
    assert!(call(&plugin, "data.patch", patch).is_err());
    let mut query = json!({"typeKey":"entries","orderBy":"a","limit":1});
    let first = call(&plugin, "data.list", query.clone())?;
    assert_eq!(first["totalCount"], 2);
    assert_eq!(first["items"][0]["a"], 0);
    query["cursor"] = first["nextCursor"].clone();
    assert_eq!(call(&plugin, "data.list", query)?["items"][0]["a"], 321);
    assert_eq!(
        call(
            &plugin,
            "data.list",
            json!({"typeKey":"entries","filters":[{"field":"hidden","op":"eq","value":null}]})
        ),
        Err(Error("forbidden"))
    );
    assert_eq!(
        call(
            &plugin,
            "data.list",
            json!({"typeKey":"entries","orderBy":"hidden"})
        ),
        Err(Error("forbidden"))
    );
    assert_eq!(
        call(
            &plugin,
            "data.patch",
            json!({"requestId":uid(305),"typeKey":"reeflat-attachments","entityId":uid(310),"values":{"name":"y"},"readHeads":{"name":""}})
        ),
        Err(Error("forbidden"))
    );
    Ok(())
}
#[test]
fn cold_index_windows() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let plugin = session(&root)?;
    let write_note = |n: i32, mime: &str| {
        call(
            &plugin,
            "files.write",
            json!({"fileId":uid(n),"requestId":uid(1000+n),"expectedRevision":0,"path":format!("docs/{n}.md"),"fileExtension":"md","mime":mime,"text":if n==1{"target"}else{"other"}}),
        )
    };
    let mut projections = vec![];
    for n in 1..=11 {
        let ack = write_note(n, "text/markdown")?;
        projections.push(json!({"fileId":uid(n),"versionId":ack["versionId"],"contentHash":ack["contentHash"],"title":match n{1=>"z",2=>"Alpha",3=>"alpha",_=>"Same"},"icon":null,"tags":["t"],"branch":{"parentId":if n==11{uid(1)}else{String::new()},"updated":"2026-01-01T00:00:00.000Z"}}));
    }
    write_note(12, "text/plain")?;
    let branch =
        json!({"parentId":"","fileExtension":"md","mime":"text/markdown","limit":2,"offset":1});
    let tree = |input| call(&plugin, "files.index.branch", input);
    let cache = |items| call(&plugin, "files.index.displays", json!({"items":items}));
    let filtered = |input| call(&plugin, "files.index.filtered", input);
    let cold = tree(branch.clone())?;
    assert_eq!(cold["missing"].as_array().unwrap().len(), 5);
    assert_eq!(cold["items"], json!([]));
    assert_eq!(cold["totalCount"], 0);
    assert_eq!(
        cache(json!(projections[..6])),
        Err(Error("invalid_argument"))
    );
    for n in [12, 11] {
        root.inner.lock().unwrap().db[1].execute("INSERT INTO sync_entity_clock VALUES('platform','managed-file',?,1,0,NULL,x'7b7d',x'7b7d',x'5b5d',?)",params![uid(n),encode(&json!([{"id":uid(901)}]))?])?;
        let result = tree(branch.clone())?;
        assert_eq!(result["conflicted"], n == 11);
        assert_eq!(
            result["missing"].as_array().unwrap().len(),
            if n == 11 { 0 } else { 5 }
        );
    }
    {
        let db = &root.inner.lock().unwrap().db[1];
        db.execute(
            "DELETE FROM sync_entity_clock WHERE entity_id IN (?,?)",
            params![uid(11), uid(12)],
        )?;
    }
    let mut req = json!({"pathPrefix":"docs","fileExtension":"md","limit":3,"filter":{"mime":"text/markdown","tag":""}});
    let without = filtered(req.clone())?;
    assert_eq!(without["missing"], json!([]));
    assert_eq!(without["items"][0]["fileId"], uid(11));
    req["filter"]["tag"] = json!("t");
    req["offset"] = json!(2);
    let gap = filtered(req.clone())?;
    assert_eq!(gap["items"], json!([]));
    assert_eq!(gap["missing"].as_array().unwrap().len(), 3);
    req["filter"]["scanAfter"] = json!({});
    assert_eq!(filtered(req.clone()), Err(Error("invalid_argument")));
    req["offset"] = json!(0);
    for (sort, key) in [("created", "createdAt"), ("updated", "updatedAt")] {
        req["sortBy"] = json!(sort);
        req["filter"]["scanAfter"] = json!({});
        let mut seen = vec![];
        for _ in 0..4 {
            let page = filtered(req.clone())?;
            assert_eq!(page["items"], page["missing"]);
            let items = page["items"].as_array().unwrap();
            for row in items {
                seen.push(row["fileId"].clone());
            }
            let last = items.last().unwrap();
            req["filter"]["scanAfter"] = json!({"at":last[key],"fileId":last["fileId"]});
        }
        assert_eq!(
            seen,
            (1..=11).rev().map(|n| json!(uid(n))).collect::<Vec<_>>()
        );
    }
    req["filter"]["scanAfter"]["at"] = json!("2026-01-01T00:00:00.000Z");
    assert_eq!(filtered(req.clone()), Err(Error("invalid_argument")));
    let mut no_tags = projections[10].clone();
    no_tags.as_object_mut().unwrap().remove("tags");
    no_tags.as_object_mut().unwrap().remove("branch");
    cache(json!([no_tags]))?;
    req["filter"]["scanAfter"] = json!({});
    assert_eq!(filtered(req.clone())?["missing"][0]["fileId"], uid(11));
    for group in projections.chunks(5) {
        cache(json!(group))?;
    }
    let warm = tree(branch.clone())?;
    assert_eq!(warm["totalCount"], 10);
    assert_eq!(warm["items"][0]["fileId"], uid(3));
    assert_eq!(warm["items"][1]["fileId"], uid(4));
    let mut around = branch.clone();
    around["offset"] = json!(0);
    around["around"] = json!(uid(7));
    let center = tree(around.clone())?;
    assert_eq!(center["items"][0]["fileId"], uid(6));
    assert_eq!(center["items"][1]["fileId"], uid(7));
    around.as_object_mut().unwrap().remove("around");
    around["cursor"] = center["nextCursor"].clone();
    let forward = tree(around.clone())?;
    assert_eq!(forward["items"][0]["fileId"], uid(8));
    around["cursor"] = forward["previousCursor"].clone();
    assert_eq!(tree(around.clone())?["items"], center["items"]);
    around["descending"] = json!(true);
    assert_eq!(tree(around.clone()), Err(Error("conflict")));
    around["descending"] = json!(false);
    around["parentId"] = json!(uid(1));
    assert_eq!(tree(around.clone()), Err(Error("conflict")));
    around["parentId"] = json!("");
    let token = around.as_object_mut().unwrap().remove("cursor").unwrap();
    around["filter"] = json!({"kind":"tags","mime":"text/markdown"});
    around["around"] = json!("t");
    assert_eq!(
        tree(around.clone())?["items"],
        json!([{"name":"t","count":11}])
    );
    around.as_object_mut().unwrap().remove("around");
    around["filter"] = json!({"kind":"tag","tag":"t","mime":"text/markdown"});
    assert_eq!(tree(around.clone())?["totalCount"], 11);
    around["cursor"] = token;
    assert_eq!(tree(around), Err(Error("conflict")));
    req["filter"]["scanAfter"] = Value::Null;
    req["ascendingWindow"] = json!(5);
    req["offset"] = json!(1);
    assert_eq!(filtered(req)?["items"][0]["fileId"], uid(8));
    let mut wrong_parent = branch.clone();
    wrong_parent["parentId"] = json!(uid(1));
    wrong_parent["state"] = warm["state"].clone();
    assert_eq!(tree(wrong_parent), Err(Error("conflict")));
    for (key, value) in [("limit", 0), ("limit", 6), ("offset", -1)] {
        let mut invalid = branch.clone();
        invalid[key] = json!(value);
        assert_eq!(tree(invalid), Err(Error("invalid_argument")));
    }
    let protected = uid(7);
    let conflict = json!([{"id":uid(902),"requestId":uid(903),"kind":"concurrent","incoming":{"body":{"value":{"baseSha256":projections[6]["contentHash"],"sha256":projections[6]["contentHash"],"bytes":"5"}}}}]);
    root.inner.lock().unwrap().db[1].execute("INSERT INTO sync_entity_clock VALUES('platform','managed-file',?,1,0,NULL,x'7b7d',x'7b7d',x'5b5d',?)",params![protected,encode(&conflict)?])?;
    let visible = json!({"fileExtension":"md","mime":"text/markdown","parentId":"","limit":1,"around":protected,"filter":{"mime":"text/markdown","withConflicts":true}});
    let choice = tree(visible.clone())?["missing"][0]["selection"].clone();
    assert_eq!(choice["base"], true);
    let mut display = projections[6].clone();
    display["selection"] = choice;
    let mut forged = display.clone();
    forged["selection"]["fingerprint"] = json!("invalid");
    assert_eq!(cache(json!([forged])), Err(Error("conflict")));
    cache(json!([display]))?;
    let guarded = tree(visible.clone())?;
    assert_eq!(guarded["totalCount"], 10);
    assert_eq!(guarded["items"][0]["fileId"], protected);
    assert_eq!(guarded["items"][0]["conflicted"], true);
    root.inner.lock().unwrap().db[1].execute(
        "DELETE FROM sync_entity_clock WHERE entity_id=?",
        [&protected],
    )?;
    assert!(tree(visible.clone())?["items"][0]["conflicted"].is_null());
    call(
        &plugin,
        "files.delete",
        json!({"fileId":protected,"requestId":id()?,"expectedRevision":1}),
    )?;
    assert_eq!(tree(branch.clone())?["totalCount"], 9);
    assert_eq!(tree(visible.clone()), Err(Error("conflict")));
    call(
        &plugin,
        "files.restore",
        json!({"fileId":protected,"requestId":id()?,"expectedRevision":2}),
    )?;
    let restored = tree(visible.clone())?;
    let mut display = projections[6].clone();
    display["versionId"] = restored["missing"][0]["versionId"].clone();
    cache(json!([display]))?;
    assert_eq!(tree(visible)?["totalCount"], 10);
    println!("branch-conflict displayed=10 forged=denied deleted=9 restored=10");
    let mut stale = branch;
    stale["state"] = warm["state"].clone();
    write_note(13, "text/markdown")?;
    assert_eq!(tree(stale), Err(Error("conflict")));
    Ok(())
}
#[test]
fn cold_index_probe_continuation() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let plugin = session(&root)?;
    for n in 1..=41 {
        call(
            &plugin,
            "files.write",
            json!({"fileId":uid(n),"requestId":uid(1000+n),"expectedRevision":0,"path":format!("docs/{n}.md"),"fileExtension":"md","mime":"text/markdown","text":if n==1{"target"}else{"other"}}),
        )?;
    }
    let mut req = json!({"pathPrefix":"","fileExtension":"md","limit":5,"filter":{"mime":"text/markdown","title":"target","scanAfter":{}}});
    let page = call(&plugin, "files.index.filtered", req.clone())?;
    assert_eq!(page["items"], json!([]));
    assert_eq!(page["nextAfter"]["fileId"], uid(2));
    req["filter"]["scanAfter"] = page["nextAfter"].clone();
    let last = call(&plugin, "files.index.filtered", req)?;
    assert_eq!(last["items"][0]["fileId"], uid(1));
    assert_eq!(last["items"], last["missing"]);
    assert!(last.get("nextAfter").is_none());
    Ok(())
}
fn publish_table(root: &Arc<Root>, rows: &Session<'_>, contents: &str) -> Result<(String, String)> {
    let grant = root
        .attachment_writer(Some(contents.len() as u64))?
        .import(contents.as_bytes())?;
    commit_table(rows, grant)
}
fn commit_table(rows: &Session<'_>, grant: Value) -> Result<(String, String)> {
    let file = id()?;
    let hash = grant["hash"].as_str().ok_or(BAD)?;
    let path = format!("attachments/{}/{file}.csv", &hash[..2]);
    let status = call(
        rows,
        "files.upload.begin",
        json!({"fileId":file,"requestId":id()?,"expectedRevision":0,"totalBytes":grant["size"],"fileExtension":"csv","path":path,"mime":"application/octet-stream","attachment":{"name":"table.csv","ticket":grant["ticket"],"hash":hash,"metadataId":id()?,"metadataRequestId":id()?}}),
    )?;
    assert_eq!(status["status"], "committed");
    Ok((file, path))
}
#[test]
fn native_stream_capacity_boundaries() -> Result<()> {
    for size in [(64 << 20) - 1, (64 << 20) + 37] {
        native_stream(size)?;
    }
    Ok(())
}
#[test]
#[ignore]
fn large_native_object_over_four_gib() -> Result<()> {
    native_stream((4u64 << 30) + 37)
}
fn native_stream(size: u64) -> Result<()> {
    let (parent, secrets, root) = capacity_space(size)?;
    let root = Arc::new(root);
    let rows = session(&root)?;
    let started = std::time::Instant::now();
    let grant = root
        .attachment_writer(Some(size))?
        .import(std::io::repeat(65).take(size))?;
    assert_eq!(grant["size"], size.to_string());
    let expected = repeated_hash(size);
    assert_eq!(grant["hash"], expected);
    let (key, _) = commit_table(&rows, grant)?;
    let relative:String=root.inner.lock().unwrap().db[1].query_row("SELECT relative_path FROM managed_file_versions JOIN file_objects USING(object_id) WHERE file_id=?",[key],|row|row.get(0))?;
    let relative = Path::new("files").join(relative);
    assert_eq!(
        recovery::hash_file(&parent.path().join("active").join(&relative))?,
        (size, expected.clone())
    );
    println!(
        "managed bytes={size} sha256={expected} elapsed={:?}",
        started.elapsed()
    );
    let archive = parent.path().join("backup.zip");
    root.create_backup(&archive)?;
    drop(rows);
    drop(root);
    let restored = parent.path().join("empty");
    restore_backup(&archive, &restored, secrets.as_ref())?;
    assert_eq!(
        recovery::hash_file(&restored.join(relative))?,
        (size, expected.clone())
    );
    println!(
        "restored bytes={size} sha256={expected} elapsed={:?}",
        started.elapsed()
    );
    Ok(())
}
#[test]
fn independent_attachment_writers() -> Result<()> {
    let (_parent, _proof, root) = create()?;
    let root = Arc::new(root);
    root.inner.lock().unwrap().refresh_publication()?;
    std::thread::scope(|scope| -> Result<()> {
        let writers: Vec<_> = (0..2)
            .map(|writer| {
                let root = &root;
                scope.spawn(move || -> Result<()> {
                    let rows = session(root)?;
                    for item in 0..16 {
                        publish_table(root, &rows, &format!("table,{writer},{item}"))?;
                    }
                    Ok(())
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap()?;
        }
        Ok(())
    })?;
    let rows = session(&root)?;
    let mut query = json!({"fileExtension":"csv","limit":5});
    let mut found = std::collections::BTreeSet::new();
    loop {
        let page = call(&rows, "files.list", query.clone())?;
        assert_eq!(page["totalCount"], 32);
        for item in page["items"].as_array().ok_or(BAD)? {
            assert!(found.insert(item["fileId"].as_str().ok_or(BAD)?.to_owned()));
        }
        if page["nextCursor"].is_null() {
            break;
        }
        query["cursor"] = page["nextCursor"].clone();
    }
    assert_eq!(found.len(), 32);
    Ok(())
}
#[test]
#[ignore]
fn packed_file_growth() -> Result<()> {
    let (_parent, _proof, root) = create()?;
    let root = Arc::new(root);
    root.inner.lock().unwrap().publication_configured = false;
    let rows = session(&root)?;
    let now = std::time::Instant::now();
    let mut last = 0;
    for i in 1..=10000 {
        let contents = format!("index,{i}");
        let (file, path) = publish_table(&root, &rows, &contents)?;
        if i % 1000 == 0 {
            let current = now.elapsed().as_millis();
            let query = std::time::Instant::now();
            assert_eq!(
                call(
                    &rows,
                    "files.lookup",
                    json!({"path":path,"logicalOnly":true})
                )?["fileId"],
                file
            );
            let elapsed = query.elapsed().as_micros();
            let s = root.inner.lock().unwrap();
            let mut stmt=s.db[1].prepare("SELECT file_id FROM managed_files WHERE module_key=? AND lower(CASE WHEN logical_path<>'' THEN logical_path ELSE file_id||CASE WHEN file_extension='' THEN '' ELSE '.'||file_extension END END)=lower(?)")?;
            assert_eq!(
                stmt.query_row(params!["notes", path], |r| r.get::<_, String>(0))?,
                file
            );
            use rusqlite::StatementStatus;
            let scan = stmt.get_status(StatementStatus::FullscanStep);
            assert_eq!(scan, 0);
            println!(
                "files={i} elapsed_ms={current} batch_ms={} lookup_us={elapsed} scan={scan} steps={}",
                current - last,
                stmt.get_status(StatementStatus::VmStep)
            );
            last = current;
        }
    }
    let first = call(
        &rows,
        "files.list",
        json!({"pathPrefix":"metadata/assets","limit":5}),
    )?;
    let next = call(
        &rows,
        "files.list",
        json!({"pathPrefix":"metadata/assets","limit":5,"cursor":first["nextCursor"]}),
    )?;
    assert_ne!(first["items"][0]["fileId"], next["items"][0]["fileId"]);
    let stores = root.inner.lock().unwrap();
    assert_eq!(
        stores.db[1].query_row("SELECT count(*) FROM file_payloads", [], |r| r
            .get::<_, i64>(0))?,
        20000
    );
    Ok(())
}
#[test]
fn external_open_streams_readonly_copy_and_cleans_on_release() -> Result<()> {
    struct Viewer<'a> {
        root: &'a Root,
        opened: Mutex<Vec<PathBuf>>,
    }
    impl Authority for Viewer<'_> {
        fn current(&self) -> bool {
            true
        }
        fn open(&self, path: &Path, hash: &str, size: u64) -> Result<()> {
            assert!(self.root.inner.try_lock().is_ok());
            assert!(path.metadata()?.permissions().readonly());
            assert!(size > 4 << 20);
            assert_eq!(recovery::hash_file(path)?, (size, hash.to_string()));
            self.opened.lock().unwrap().push(path.to_owned());
            Ok(())
        }
    }
    let (_parent, _proof, root) = create()?;
    let root = Arc::new(root);
    let viewer = Viewer {
        root: &root,
        opened: Mutex::default(),
    };
    let installation = id()?;
    let service = root.record_session("notes", &installation, true, true, &viewer)?;
    let size = (4u64 << 20) + 9;
    let mut pdf = String::from("%PDF-1.4\n");
    let mut xref = String::from("xref\n0 5\n0000000000 65535 f \n");
    for (index, body) in [
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Kids [3 0 R]/Count 1>>",
        "<</Type/Page/Parent 2 0 R/MediaBox [0 0 100 100]/Resources <<>>/Contents 4 0 R>>",
        &format!("<</Length {size}>>\nstream"),
    ]
    .into_iter()
    .enumerate()
    {
        xref.push_str(&format!("{:010} 00000 n \n", pdf.len()));
        pdf.push_str(&format!("{} 0 obj\n{body}\n", index + 1));
        if index != 3 {
            pdf.push_str("endobj\n");
        }
    }
    let end = "\nendstream\nendobj\n";
    let tail = format!(
        "{end}{xref}trailer\n<</Size 5/Root 1 0 R>>\nstartxref\n{}\n%%EOF\n",
        pdf.len() as u64 + size + end.len() as u64
    );
    for (ext, mime, start, finish) in [
        ("pdf", "application/pdf", pdf.as_str(), tail.as_str()),
        ("md", "text/markdown", "# Large document\n\n", "\n"),
    ] {
        let file = id()?;
        let request = id()?;
        let source = start
            .as_bytes()
            .chain(std::io::repeat(b' ').take(size))
            .chain(finish.as_bytes());
        let total = size + start.len() as u64 + finish.len() as u64;
        let staged=service.stage_document(&json!({"fileId":file,"requestId":request,"expectedRevision":0,"fileExtension":ext,"mime":mime,"totalBytes":total.to_string()}), source)?;
        call(
            &service,
            "files.upload.commit",
            json!({"requestId":request,"revision":staged["revision"]}),
        )?;
        let open = |name: &str, revision: i64| {
            service.execute(
                "system.files.open",
                &encode(&json!({"fileId":file,"name":name,"revision":revision}))?,
            )
        };
        let name = format!("document.{ext}");
        let opened = viewer.opened.lock().unwrap().len();
        assert!(open("private.exe", 1).is_err());
        assert!(open(&format!("../{name}"), 1).is_err());
        assert!(open(&name, 2).is_err());
        assert_eq!(viewer.opened.lock().unwrap().len(), opened);
        open(&name, 1)?;
        eprintln!("external_open ext={ext} bytes={total} readonly=true unlocked=true rejected=3");
    }
    let mut pixels = vec![0u8; 1536 * 1024 * 3];
    getrandom::fill(&mut pixels).unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_raw(1536, 1024, pixels)
        .unwrap()
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let bytes = png.into_inner();
    let receipt = root
        .attachment_writer(Some(bytes.len() as u64))?
        .import(bytes.as_slice())?;
    let file = id()?;
    let hash = digest(&bytes);
    call(
        &service,
        "files.upload.begin",
        json!({
            "fileId":file,"requestId":id()?,"expectedRevision":0,"fileExtension":"png","mime":"image/png","totalBytes":receipt["size"],
            "path":format!("images/{}/{}.png",&hash[..2],file),
            "attachment":{"ticket":receipt["ticket"],"hash":hash,"name":"picture.png","metadataId":id()?,"metadataRequestId":id()?}
        }),
    )?;
    call(
        &service,
        "system.files.open",
        json!({"fileId":file,"revision":1,"name":"picture.png"}),
    )?;
    drop(service);
    let paths = viewer.opened.into_inner().unwrap();
    assert_eq!(paths.len(), 3);
    assert!(paths.iter().all(|p| p.exists()));
    drop(root);
    assert!(paths.iter().all(|p| !p.exists()));
    eprintln!(
        "external_open ext=png bytes={} readonly=true unlocked=true cleanup=3/3",
        bytes.len()
    );
    Ok(())
}
#[test]
fn files_upload_edit_index_and_fence() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let plugin = session(&root)?;
    let mut first = write();
    first["path"] = json!("folder/test.txt");
    first["mime"] = json!("text/plain");
    let ack = call(&plugin, "files.write", first)?;
    let get = json!({"fileId":uid(201),"encoding":"utf8"});
    assert_eq!(
        call(&plugin, "files.read.chunk", get.clone())?["text"],
        "hello"
    );
    call(
        &plugin,
        "system.files.open",
        json!({"fileId":uid(201),"revision":1,"name":"example.txt"}),
    )?;
    assert_eq!(
        call(&plugin, "files.lookup", json!({"path":"folder/test.txt"}))?["fileId"],
        uid(201)
    );
    call(
        &plugin,
        "files.materialize",
        json!({"fileId":uid(201),"revision":1,"path":"folder/test.txt","checkOnly":true}),
    )?;
    assert_eq!(call(&plugin, "files.list", json!({}))?["totalCount"], 1);
    assert_eq!(
        call(&plugin, "files.index.rebuild", json!({}))?["indexed"],
        1
    );
    assert_eq!(
        call(&plugin, "files.search", json!({"query":"HELLO"}))?["items"][0]["fileId"],
        uid(201)
    );
    let recent = json!({"pathPrefix":"folder","fileExtension":"txt","limit":3});
    assert_eq!(
        call(&plugin, "files.recent", recent.clone())?[0]["fileId"],
        uid(201)
    );
    call(
        &plugin,
        "files.index.displays",
        json!({"items":[{"fileId":uid(201),"versionId":ack["versionId"],"contentHash":ack["contentHash"],"title":"Example","icon":null,"tags":["tag"],"branch":{"parentId":"","updated":"2026-01-01T00:00:00.000Z"}}]}),
    )?;
    let mut filtered = recent;
    filtered["filter"] = json!({"tag":"tag","mime":"text/plain"});
    assert_eq!(
        call(&plugin, "files.index.filtered", filtered)?["items"][0]["fileId"],
        uid(201)
    );
    assert_eq!(
        call(
            &plugin,
            "files.index.branch",
            json!({"parentId":"","fileExtension":"txt","mime":"text/plain","limit":3})
        )?["totalCount"],
        1
    );
    assert_eq!(
        call(
            &plugin,
            "files.index.summaries",
            json!({"fileIds":[uid(201)]})
        )?[0]["display"]["title"],
        "Example"
    );
    call(
        &plugin,
        "files.index.references",
        json!({"pathPrefix":"folder","referenceMime":"application/json","fileExtension":"txt","fileMime":"text/plain","sortBy":"updated","sortOrder":"desc"}),
    )?;
    let edit = json!({"fileId":uid(201),"requestId":uid(303),"expectedRevision":1,"edits":[{"start":1,"end":5,"text":"i"}]});
    let prepared = call(&plugin, "files.edit.prepare", edit)?;
    assert_eq!(
        call(
            &plugin,
            "files.upload.commit",
            json!({"requestId":uid(303),"revision":prepared["revision"]})
        )?["revision"],
        2
    );
    assert_eq!(call(&plugin, "files.read", get.clone())?["text"], "hi");
    call(
        &plugin,
        "files.materialize",
        json!({"fileId":uid(201),"revision":2,"path":"folder/moved.txt"}),
    )?;
    assert_eq!(
        call(&plugin, "files.lookup", json!({"path":"folder/moved.txt"}))?["fileId"],
        uid(201)
    );
    let path = parent.path().join("active/files/notes/folder/moved.txt");
    fs::write(&path, b"candidate")?;
    let candidate = call(
        &plugin,
        "files.candidate.capture",
        json!({"fileId":uid(201),"requestId":uid(304)}),
    )?;
    assert_eq!(candidate["contentHash"], digest("candidate"));
    call(
        &plugin,
        "files.upload.commit",
        json!({"requestId":uid(304),"revision":candidate["revision"]}),
    )?;
    for (op, n) in [("files.delete", 3), ("files.restore", 4)] {
        call(
            &plugin,
            op,
            json!({"fileId":uid(201),"requestId":uid(400+n),"expectedRevision":n}),
        )?;
        assert_eq!(path.exists(), n == 4)
    }
    let stale = json!({"fileId":uid(201),"requestId":uid(405),"expectedRevision":1});
    assert_eq!(
        call(&plugin, "files.reconcile", stale.clone())?["status"],
        "superseded"
    );
    let mut retry = stale;
    retry["text"] = json!("refused");
    retry["expectedRevision"] = json!(5);
    assert!(call(&plugin, "files.write", retry).is_err());
    let begin = json!({"fileId":uid(310),"requestId":uid(311),"expectedRevision":0,"totalBytes":3});
    call(&plugin, "files.upload.begin", begin)?;
    let req = json!({"requestId":uid(311)});
    assert_eq!(
        call(&plugin, "files.pending", Value::Null)?,
        json!([uid(311)])
    );
    call(
        &plugin,
        "files.upload.append",
        json!({"requestId":uid(311),"revision":0,"offset":0,"text":"abc"}),
    )?;
    assert_eq!(
        call(&plugin, "files.upload.state", req.clone())?["ready"],
        true
    );
    assert_eq!(
        call(&plugin, "files.upload.read", req)?["contentBase64"],
        "YWJj"
    );
    call(
        &plugin,
        "files.upload.discard",
        json!({"requestId":uid(311),"fileId":uid(310),"revision":1}),
    )?;
    drop(plugin);
    drop(root);
    let root = Root::open(
        &parent.path().join("active"),
        Intent::Resume { expected: "" },
        secrets,
    )?;
    assert_eq!(
        call(&session(&root)?, "files.read", get)?["text"],
        "candidate"
    );
    Ok(())
}
#[test]
fn scoped_directory_identity_and_resume() -> Result<()> {
    let (parent, key, root) = create()?;
    let mut plugin = session(&root)?;
    let mut begin = json!({"scope":"device","requestId":uid(401),"totalBytes":3,"path":"a/b.txt"});
    let request = json!({"requestId":uid(401)});
    for path in [
        "../escape",
        "a/.reeflat/z",
        "a/.local/q",
        "a/CON.txt",
        "a/file:stream",
    ] {
        let mut invalid = begin.clone();
        invalid["path"] = json!(path);
        assert!(call(&plugin, "files.scoped.begin", invalid).is_err())
    }
    call(&plugin, "files.scoped.begin", begin.clone())?;
    call(
        &plugin,
        "files.scoped.append",
        json!({"requestId":uid(401),"revision":0,"offset":0,"text":"abc"}),
    )?;
    assert_eq!(
        call(&plugin, "files.scoped.pending", json!({}))?[0]["receivedBytes"],
        3
    );
    plugin.interrupt = Some("published");
    assert_eq!(
        call(
            &plugin,
            "files.scoped.commit",
            json!({"requestId":uid(401),"revision":1})
        ),
        Err(UNKNOWN)
    );
    drop(plugin);
    drop(root);
    let root = Root::open(
        &parent.path().join("active"),
        Intent::Resume { expected: "" },
        key,
    )?;
    let plugin = session(&root)?;
    assert_eq!(
        call(&plugin, "files.scoped.outcome", request.clone())?["status"],
        "unknown"
    );
    assert_eq!(
        call(&plugin, "files.scoped.reconcile", request.clone())?["status"],
        "committed"
    );
    assert_eq!(
        call(
            &plugin,
            "files.scoped.read",
            json!({"scope":"device","path":"a/b.txt"})
        )?["text"],
        "abc"
    );
    call(&plugin, "files.scoped.forget", request)?;
    begin["requestId"] = json!(uid(402));
    call(&plugin, "files.scoped.begin", begin)?;
    call(
        &plugin,
        "files.scoped.cancel",
        json!({"requestId":uid(402)}),
    )?;
    let file = parent.path().join("active/files/notes/.local/a/b.txt");
    fs::hard_link(&file, parent.path().join("alias"))?;
    assert!(
        call(
            &plugin,
            "files.scoped.read",
            json!({"scope":"device","path":"a/b.txt"})
        )
        .is_err()
    );
    #[cfg(windows)]
    {
        let external = parent.path().join("external");
        fs::create_dir(&external)?;
        let original = external.join("doc.txt");
        fs::write(&original, "keep")?;
        let grant = plugin.grant_directory(&external, true)?;
        assert_eq!(
            call(&plugin, "files.grants.list", json!({}))?[0]["id"],
            grant["id"]
        );
        let read = json!({"scope":"external","path":original});
        assert_eq!(
            call(&plugin, "files.scoped.read", read.clone())?["text"],
            "keep"
        );
        plugin.revoke_directory(grant["id"].as_str().unwrap())?;
        assert!(call(&plugin, "files.scoped.read", read.clone()).is_err());
        assert_eq!(fs::read(&original)?, b"keep");
        plugin.grant_directory(&external, true)?;
        assert!(fs::rename(&external, parent.path().join("blocked")).is_err());
        drop(plugin);
        let moved = parent.path().join("moved");
        fs::rename(&external, &moved)?;
        fs::create_dir(&external)?;
        fs::write(&original, "replacement")?;
        let plugin = session(&root)?;
        assert!(call(&plugin, "files.scoped.read", read).is_err());
        assert_eq!(fs::read(moved.join("doc.txt"))?, b"keep");
    }
    Ok(())
}
#[test]
fn conflict_graph_and_client_choice() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let plugin = session(&root)?;
    let mut first = import_sample(0);
    first.file_id = uid(201);
    let ack = plugin
        .import_file_page(&[first], &std::sync::atomic::AtomicBool::new(false))?
        .pop()
        .unwrap()?;
    let request = uid(391);
    let reference =
        json!({"baseSha256":ack["contentHash"],"sha256":ack["contentHash"],"bytes":"5"});
    let branch = json!({"id":uid(389),"requestId":uid(390),"kind":"field","baseRevision":"1","current":{},"incoming":{"body":{"value":reference,"base":null,"clock":{}}},"blobs":[]});
    let epoch = uid(392);
    {
        let s = root.inner.lock().unwrap();
        s.db[1].execute("INSERT INTO sync_entity_clock VALUES('platform','managed-file',?,1,0,NULL,x'7b7d',x'7b7d',x'5b5d',?)",params![uid(201),encode(&[branch])?])?;
    }
    let list = call(&plugin, "files.conflicts.list", json!({}))?;
    assert_eq!(list["totalCount"], 1);
    let mut req = json!({"fileId":uid(201),"fingerprint":list["items"][0]["fingerprint"]});
    assert_eq!(
        call(&plugin, "files.conflicts.versions", req.clone())?["totalCount"],
        2
    );
    req["transactionId"] = json!(uid(390));
    req["encoding"] = json!("utf8");
    assert_eq!(
        call(&plugin, "files.conflicts.read", req.clone())?["text"],
        "hello"
    );
    let resolve = json!({"fileId":uid(201),"requestId":request,"transactionId":uid(390),"conflictFingerprint":req["fingerprint"]});
    assert_eq!(
        call(&plugin, "files.conflicts.resolve", resolve.clone()),
        Err(Error("forbidden"))
    );
    {
        let s = root.inner.lock().unwrap();
        let binding = json!({"role":"client","epoch":epoch,"serverKey":digest("server"),"address":"https://example.invalid","accountId":uid(411)});
        s.db[0].execute(
            "INSERT INTO app_settings VALUES(?,'sync-v1-binding',?,?)",
            params![
                format!("device:{}", s.g.device_id),
                canonical(&binding)?,
                now()
            ],
        )?;
    }
    root.inner.lock().unwrap().db[1].execute("INSERT INTO plugin_metadata VALUES('platform',?,?)",params![format!("sync-maintenance:{epoch}"),canonical(&json!({"protocol":2,"role":"client","epoch":epoch,"stage":"active","decisionId":id()?,"memberGeneration":id()?,"sealSeq":"0","sealHash":digest("seal"),"imports":[],"members":[]}))?])?;
    let choice = call(&plugin, "files.conflicts.resolve", resolve.clone())?;
    assert_eq!(choice["published"], false);
    assert_eq!(
        call(&plugin, "files.conflicts.outcome", resolve.clone())?,
        choice
    );
    assert_eq!(call(&plugin, "files.conflicts.resolve", resolve)?, choice);
    assert_eq!(
        root.inner.lock().unwrap().db[1].query_row(
            "SELECT count(*) FROM sync_outbox",
            [],
            |r| r.get::<_, usize>(0)
        )?,
        1
    );
    Ok(())
}
#[test]
fn conflict_candidate_authorization_and_complete_heads() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let plugin = session(&root)?;
    let file = uid(201);
    let epoch = uid(392);
    let original = call(&plugin, "files.write", write())?;
    let branch = |remote| json!({"id":uid(remote+100),"requestId":uid(remote),"kind":"concurrent","baseRevision":"1","current":{},"incoming":{"body":{"value":{"sha256":original["contentHash"],"bytes":"5"},"base":null,"clock":{}}},"blobs":[]});
    let heads = vec![branch(390)];
    {
        let s = root.inner.lock().unwrap();
        let binding = json!({"role":"client","epoch":epoch,"serverKey":digest("server"),"address":"https://example.invalid","accountId":uid(411)});
        s.db[0].execute(
            "INSERT INTO app_settings VALUES(?,'sync-v1-binding',?,?)",
            params![
                format!("device:{}", s.g.device_id),
                canonical(&binding)?,
                now()
            ],
        )?;
        s.db[1].execute("INSERT INTO plugin_metadata VALUES('platform',?,?)",params![format!("sync-maintenance:{epoch}"),canonical(&json!({"protocol":2,"role":"client","epoch":epoch,"stage":"active","decisionId":id()?,"memberGeneration":id()?,"sealSeq":"0","sealHash":digest("seal"),"imports":[],"members":[]}))?])?;
        s.db[1].execute("INSERT INTO sync_entity_clock VALUES('platform','managed-file',?,1,0,NULL,x'7b7d',x'7b7d',x'5b5d',?)",params![file,encode(&heads)?])?;
    }
    let list = call(&plugin, "files.conflicts.list", json!({}))?;
    let resolve = |request| json!({"fileId":file,"requestId":uid(request),"transactionId":uid(390),"conflictFingerprint":list["items"][0]["fingerprint"]});
    let stage = |request: i32, body: &[u8]| -> Result<Value> {
        let mut offset = 0;
        let mut frame = resolve(request);
        frame["action"] = json!("stage");
        frame["baseVersionId"] = original["versionId"].clone();
        loop {
            let end = body.len().min(offset + 8192);
            frame["offset"] = json!(offset.to_string());
            frame["finish"] = json!(end == body.len());
            frame["chunk"] = json!(STANDARD.encode(&body[offset..end]));
            let next = call(&plugin, "files.conflicts.resolve", frame.clone())?;
            assert_eq!(next["offset"], end.to_string());
            if end == body.len() {
                let mut final_request = resolve(request);
                final_request["candidate"] = next["candidate"].clone();
                assert_eq!(next["candidate"]["sha256"], digest(body));
                assert_eq!(next["candidate"]["bytes"], end.to_string());
                return Ok(final_request);
            }
            frame["upload"] = next["upload"].clone();
            offset = end;
        }
    };
    let mut wrong_base = resolve(400);
    wrong_base["action"] = json!("stage");
    wrong_base["baseVersionId"] = json!(uid(701));
    wrong_base["offset"] = json!("0");
    wrong_base["finish"] = json!(true);
    wrong_base["chunk"] = json!("");
    assert!(call(&plugin, "files.conflicts.resolve", wrong_base).is_err());
    let large = vec![b'a'; (4 << 20) + 1];
    for (request, body) in [(401, large.as_slice()), (402, b"".as_slice())] {
        let submission = stage(request, body)?;
        assert!(root.accept_merge("other", &submission).is_err());
        let mut forged = submission.clone();
        forged["candidate"]["baseFingerprint"] = json!(digest("other"));
        assert!(call(&plugin, "files.conflicts.resolve", forged).is_err());
        let result = call(&plugin, "files.conflicts.resolve", submission.clone())?;
        assert_eq!(result["published"], false);
        assert_eq!(
            result["selection"]["blob"],
            json!({"bytes":body.len().to_string(),"sha256":digest(body)})
        );
        assert_eq!(
            call(&plugin, "files.conflicts.outcome", resolve(request))?,
            result
        );
        assert_eq!(
            call(&plugin, "files.conflicts.resolve", submission)?,
            result
        );
        let blob: sync::Blob = serde_json::from_value(result["selection"]["blob"].clone())?;
        assert_eq!(
            root.sync_object(&blob)?.metadata()?.len(),
            body.len() as u64
        );
    }
    let stale = stage(403, b"stale")?;
    root.inner.lock().unwrap().db[1].execute(
        "UPDATE sync_entity_clock SET conflicts=? WHERE entity_id=?",
        params![encode(&[branch(390), branch(391)])?, file],
    )?;
    assert!(call(&plugin, "files.conflicts.resolve", stale).is_err());
    assert_eq!(
        call(&plugin, "files.conflicts.outcome", resolve(403))?["status"],
        "not-found"
    );
    let s = root.inner.lock().unwrap();
    assert_eq!(
        s.db[1].query_row("SELECT count(*) FROM sync_outbox", [], |r| r
            .get::<_, usize>(0))?,
        2
    );
    eprintln!(
        "managed-merge-candidate-v1 mergedBytes={} empty=true staleRejected=true otherPrincipalRejected=true outbox=2",
        large.len()
    );
    Ok(())
}
#[test]
fn typed_constraints_and_original_cells() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    root.declare_records(
        "notes",
        include_bytes!("../../../tests/records/schema.json"),
    )?;
    let plugin = session(&root)?;
    let mut input = json!({"requestId":uid(402),"entityId":uid(401),"typeKey":"entry","values":{"title":"Alpha","flag":true,"amount":7,"at":"2026-01-01T00:00:00.000Z","parent":null}});
    assert_eq!(
        call(&plugin, "data.create", input.clone())?,
        fixture("typed-create")?
    );
    let mut row = call(
        &plugin,
        "data.get",
        json!({"entityId":uid(401),"typeKey":"entry","withHeads":true}),
    )?;
    let expected = fixture("typed-get")?;
    for key in ["createdAt", "updatedAt"] {
        row["record"][key] = expected["record"][key].clone()
    }
    assert_eq!(row, expected);
    let payload: String = root.inner.lock().unwrap().db[1].query_row(
        "SELECT payload FROM sparse_records WHERE entity_id=?",
        [uid(401)],
        |r| r.get(0),
    )?;
    assert_eq!(
        payload,
        include_str!("../../../tests/records/typed-cells.json")
    );
    input["requestId"] = json!(uid(404));
    input["entityId"] = json!(uid(403));
    assert_eq!(
        call(&plugin, "data.create", input.clone()),
        Err(Error("conflict"))
    );
    input["requestId"] = json!(uid(405));
    input["values"]["title"] = json!("Beta");
    input["values"]["parent"] = json!(uid(404));
    assert_eq!(
        call(&plugin, "data.create", input.clone()),
        Err(Error("conflict"))
    );
    input["requestId"] = json!(uid(406));
    input["values"]["parent"] = json!(uid(401));
    assert_eq!(call(&plugin, "data.create", input)?["entryId"], uid(403));
    let (_peer_dir, _peer_secrets, peer) = create()?;
    let stores = peer.inner.lock().unwrap();
    let tx = stores.db[1].unchecked_transaction()?;
    let source = root.inner.lock().unwrap();
    let mut installed = None;
    for entity in [uid(401), uid(403)] {
        let image = Stores::migration_record(
            &source.db[1],
            "notes",
            &json!({"entityId":entity,"typeKey":"entry"}),
        )?;
        let mut state = json!({"deleted":false,"fields":{}});
        for (name, value) in image.as_object().unwrap() {
            state["fields"][name] = json!({"value":value});
        }
        records::apply_replica(&tx, &mut installed, "notes", "entry", &entity, &state)?;
        assert!(installed.is_some());
        state["fields"]["reeflatCollectionSchema"]["value"] = json!("{}");
        assert!(
            records::apply_replica(&tx, &mut installed, "notes", "entry", &entity, &state).is_err()
        );
    }
    tx.commit()?;
    Ok(())
}
#[test]
fn device_read_distinguishes_missing_and_unsafe_parents() -> Result<()> {
    let (parent, _key, root) = create()?;
    let plugin = session(&root)?;
    let read = |path: &str| {
        call(
            &plugin,
            "files.scoped.read",
            json!({"scope":"device","path":path}),
        )
    };
    let path = parent.path().join("active/files/notes/.local");
    let missing = "reference-locations/folder/2.json";
    assert_eq!(read(missing)?, Value::Null);
    assert!(!path.exists());
    assert!(read("missing/../2.json").is_err());
    backup::ensure_dir(&path)?;
    assert_eq!(read(missing)?, Value::Null);
    assert!(!path.join("reference-locations").exists());
    fs::write(path.join("reference-locations"), "file")?;
    assert_eq!(read(missing), Err(UNSAFE));
    let outside = parent.path().join("outside");
    fs::create_dir(&outside)?;
    let alias = path.join("link");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&outside, &alias)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &alias)?;
    assert_eq!(read("link/missing/2.json"), Err(UNSAFE));
    Ok(())
}
#[test]
fn object_lease_and_path_substitution() -> Result<()> {
    let (parent, _key, root) = create()?;
    let plugin = session(&root)?;
    let path = parent.path().join("active/files/notes/.local");
    backup::ensure_dir(&path)?;
    let outside = parent.path().join("private");
    fs::create_dir(&outside)?;
    fs::write(outside.join("source"), "keep")?;
    let alias = path.join("link");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&outside, &alias)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &alias)?;
    assert!(
        call(
            &plugin,
            "files.scoped.read",
            json!({"path":"link/source","scope":"device"})
        )
        .is_err()
    );
    assert!(
        call(
            &plugin,
            "files.scoped.begin",
            json!({"path":"link/source","scope":"device","requestId":uid(661),"totalBytes":4})
        )
        .is_err()
    );
    assert_eq!(fs::read(outside.join("source"))?, b"keep");
    let mut req = asset(65, 0);
    req["manifest"]["bytes"] = json!(2);
    req["manifest"]["sha256"] = json!(digest("AB"));
    assert_eq!(
        call(&plugin, "data.attachment.write", req.clone())?["received"],
        1
    );
    let stage = parent
        .path()
        .join("active/files/.platform/attachment-staging");
    assert_eq!(entries(&stage)?.len(), 1);
    root.collect_sparse_objects(|_| Ok(records::Retention::default()))?;
    assert_eq!(entries(&stage)?.len(), 1);
    req["offset"] = json!(1);
    req["contentBase64"] = json!("Qg==");
    assert_eq!(
        call(&plugin, "data.attachment.write", req)?["complete"],
        true
    );
    let dir = parent.path().join("active/files/.platform/attachments");
    let orphan = dir.join(digest("orphan"));
    fs::write(&orphan, "orphan")?;
    assert_eq!(
        root.collect_sparse_objects(|_| Ok(records::Retention {
            offline: true,
            ..Default::default()
        }))?,
        0
    );
    assert_eq!(
        root.collect_sparse_objects(|_| Ok(records::Retention::default()))?,
        0
    );
    assert_eq!(
        root.maintain(
            true,
            now() + 30 * 86400,
            std::time::Instant::now() + Duration::from_secs(30 * 86400 + 1),
            |_| Ok(false)
        )?["removed"],
        1
    );
    assert!(!orphan.exists());
    assert_eq!(fs::read(dir.join(digest("AB")))?, b"AB");
    Ok(())
}
#[test]
fn scoped_prepared_move_and_retained_delete() -> Result<()> {
    for phase in ["prepared", "backed-up", "published"] {
        let (parent, proof, root) = create()?;
        let mut plugin = session(&root)?;
        let folder = parent.path().join("active/files/notes/.local");
        fs::create_dir_all(&folder)?;
        let path = folder.join("doc.txt");
        fs::write(&path, b"before")?;
        let request = uid(549);
        let input = json!({"requestId":request,"revision":1});
        call(
            &plugin,
            "files.scoped.begin",
            json!({"path":"doc.txt","scope":"device","totalBytes":5,"expectedHash":digest(b"before"),"requestId":request}),
        )?;
        assert_eq!(
            call(
                &plugin,
                "files.scoped.append",
                json!({"requestId":request,"offset":0,"revision":0,"text":""})
            ),
            Err(Error("invalid_argument"))
        );
        call(
            &plugin,
            "files.scoped.append",
            json!({"requestId":request,"offset":0,"revision":0,"text":"after"}),
        )?;
        plugin.interrupt = Some(phase);
        assert_eq!(
            call(&plugin, "files.scoped.commit", input.clone()),
            Err(UNKNOWN)
        );
        drop(plugin);
        drop(root);
        let root = Root::open(
            &parent.path().join("active"),
            Intent::Resume { expected: "" },
            proof,
        )?;
        let plugin = session(&root)?;
        if phase == "prepared" {
            let stage = folder.join(format!(".reeflat-write-{request}"));
            fs::write(&stage, b"other")?;
            assert!(call(&plugin, "files.scoped.reconcile", input.clone()).is_err());
            assert_eq!(fs::read(&path)?, b"before");
            fs::write(stage, b"after")?;
        }
        assert_eq!(
            call(&plugin, "files.scoped.reconcile", input.clone())?["status"],
            "committed"
        );
        assert_eq!(fs::read(&path)?, b"after");
        assert!(!folder.join(format!(".reeflat-backup-{request}")).exists());
        let deletion = uid(550);
        call(
            &plugin,
            "files.scoped.begin",
            json!({"path":"doc.txt","scope":"device","delete":true,"totalBytes":0,"expectedHash":digest(b"after"),"requestId":deletion}),
        )?;
        call(
            &plugin,
            "files.scoped.commit",
            json!({"requestId":deletion}),
        )?;
        assert!(!path.exists());
        assert_eq!(
            fs::read(folder.join(format!(".reeflat-backup-{deletion}")))?,
            b"after"
        );
    }
    Ok(())
}
#[cfg(windows)]
#[test]
fn panel_removal_and_uninstall_detach_without_deleting_files() -> Result<()> {
    let (parent, key, root) = create()?;
    let plugin = session(&root)?;
    let folder = parent.path().join("external");
    fs::create_dir(&folder)?;
    let source = folder.join("paper.txt");
    fs::write(&source, b"original")?;
    let old = plugin.grant_directory(&folder, true)?;
    let id = old["id"].as_str().unwrap();
    assert!(plugin.set_directory(&folder, false, Some(id)).is_err());
    let new = plugin.set_directory(&folder, true, Some(id))?;
    assert_ne!(old["id"], new["id"]);
    plugin.revoke_directory(id)?;
    plugin.revoke_directory(id)?;
    let read = json!({"scope":"external","path":source});
    let marker = folder.join("reeflat.json");
    fs::write(&marker, b"{}")?;
    assert!(call(&plugin, "files.scoped.read", read.clone()).is_err());
    fs::remove_file(marker)?;
    let ack = call(&plugin, "files.write", write())?;
    let binding = format!("plugin-resource:{}:main", uid(200));
    {
        let stores = root.inner.lock().unwrap();
        let panel = uid(551);
        let device = &stores.g.device_id;
        stores.db[0].execute("INSERT INTO devices VALUES(?,?,?,'isolated','{}',?,?,NULL,NULL) ON CONFLICT(device_id) DO NOTHING",params![device,format!("pending:{device}"),device,now(),now()])?;
        stores.db[1].execute("INSERT INTO entity_ownerships VALUES(?,'platform','platform','workspace-panel',NULL,NULL)",[&panel])?;
        stores.db[1].execute("INSERT INTO workspace_panels SELECT ?,workspace_id,'notes','main',1,1,NULL FROM workspaces LIMIT 1",[&panel])?;
        stores.db[0].execute(
            "INSERT INTO device_panel_bindings VALUES(?,?,?,'directory','{}',1)",
            params![stores.g.device_id, panel, binding],
        )?;
        assert_eq!(stores.db[1].execute("UPDATE workspace_panels SET updated_at=2,deleted_at=2 WHERE panel_id=? AND deleted_at IS NULL",[panel])?,1);
    }
    assert_eq!(
        call(&plugin, "files.scoped.read", read.clone())?["text"],
        "original"
    );
    root.detach_file_bindings("notes", &uid(200))?;
    assert!(call(&plugin, "files.scoped.read", read).is_err());
    assert!(
        !root.inner.lock().unwrap().db[0]
            .prepare("SELECT 1 FROM device_panel_bindings WHERE binding_key=?")?
            .exists([binding])?
    );
    drop(plugin);
    drop(root);
    let root = Root::open(
        &parent.path().join("active"),
        Intent::Resume { expected: "" },
        key,
    )?;
    let reinstalled = root.record_session("notes", &uid(552), true, true, &Plugin)?;
    assert_eq!(
        call(&reinstalled, "files.grants.list", json!({}))?,
        json!([])
    );
    assert_eq!(
        call(&reinstalled, "files.read", json!({"fileId":uid(201)}))?["versionId"],
        ack["versionId"]
    );
    assert_eq!(fs::read(&source)?, b"original");
    Ok(())
}
#[test]
fn managed_writes_commit_before_publication_and_keep_original_operations() -> Result<()> {
    let (_parent, _proof, root) = create()?;
    root.prepare_sync_identity()?;
    let epoch = id()?;
    let generation = id()?;
    {
        let s = root.inner.lock().unwrap();
        s.db[0].execute(
            "INSERT INTO app_settings VALUES(?,'sync-v1-binding',?,?)",
            params![
                format!("device:{}", s.g.device_id),
                canonical(&json!({"serverKey":digest("server"),"role":"client","epoch":epoch,"memberGeneration":generation}))?,
                now()
            ],
        )?;
    }
    root.accept_fixture_seal(&epoch, &generation)?;
    let plugin = session(&root)?;
    let request = json!({"typeKey":"entries","requestId":uid(302),"entityId":uid(301),"values":{"title":"x"}});
    call(&plugin, "data.create", request.clone())?;
    call(&plugin, "data.create", request)?;
    call(&plugin, "files.write", write())?;
    call(&plugin, "files.write", write())?;
    {
        let stores = root.inner.lock().unwrap();
        assert_eq!(
            stores.db[1].query_row(
                "SELECT count(*) FROM local_commits WHERE finished=1",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            2
        );
        assert!(
            !stores.db[1]
                .prepare("SELECT 1 FROM sync_outbox")?
                .exists([])?
        );
        assert!(!present(
            &stores.g.directory(&stores.path).join("sync.sqlite")
        )?);
    }
    let pending = root.pending_batches(&epoch)?;
    assert_eq!(pending.len(), 2);
    let records: sync::Batch = serde_json::from_slice(&pending[0])?;
    assert_eq!(records.units[0].changes[0].domain, "notes");
    assert_eq!(records.units[0].changes[1].kind, "entity-ownership");
    let projection = json!({"deleted":false,"fields":records.units[0].changes[0].fields});
    let (_peer_dir, _peer_secrets, peer) = create()?;
    {
        let stores = peer.inner.lock().unwrap();
        let transaction = stores.db[1].unchecked_transaction()?;
        let mut installed = None;
        for _ in 0..2 {
            records::apply_replica(
                &transaction,
                &mut installed,
                "notes",
                "entries",
                &uid(301),
                &projection,
            )?;
        }
        let mut malformed = projection.clone();
        malformed["fields"]["reeflatCollectionSchema"]["value"] = json!("{}");
        assert!(
            records::apply_replica(
                &transaction,
                &mut installed,
                "notes",
                "entries",
                &uid(301),
                &malformed
            )
            .is_err()
        );
        transaction.commit()?;
    }
    let mut exported = vec![];
    peer.export_sparse(&mut exported, None)?;
    let lines = String::from_utf8(exported).unwrap();
    assert!(lines.contains(&uid(301)) && lines.contains("title"));
    let files: sync::Batch = serde_json::from_slice(&pending[1])?;
    assert_eq!(files.units[0].changes.len(), 3);
    assert_eq!(files.units[0].transaction.member_generation, generation);
    Ok(())
}

#[test]
fn local_history_keeps_each_record_edit_and_rejected_group_is_absent() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let plugin = session(&root)?;
    let entity = id()?;
    let requests = [id()?, id()?, id()?];
    for (index, value) in ["A", "B", "A"].into_iter().enumerate() {
        let operation = if index == 0 {
            "data.create"
        } else {
            "data.update"
        };
        let mut input = json!({"requestId":requests[index],"typeKey":"entries","entityId":entity,"values":{"title":value}});
        if index > 0 {
            input["expectedRevision"] = json!(index);
        }
        call(&plugin, operation, input)?;
    }
    let invalid = id()?;
    assert!(call(&plugin, "data.update", json!({"requestId":invalid,"typeKey":"entries","entityId":entity,"expectedRevision":1,"values":{"title":"wrong"}})).is_err());
    let store = root.inner.lock().unwrap();
    let db = &store.db[1];
    let mut select = db.prepare("SELECT c.commit_seq,c.request_id,e.prior_json,e.result_json FROM local_commits c JOIN local_commit_edits e USING(commit_seq) WHERE e.entity_id=? AND e.entity_kind='record' AND finished=1 ORDER BY c.commit_seq,e.edit_seq")?;
    let mut rows = select.query([&entity])?;
    let mut prior_result = None;
    let mut previous_sequence = 0;
    for (index, request) in requests.iter().enumerate() {
        let row = rows.next()?.ok_or(BAD)?;
        let seq: i64 = row.get(0)?;
        assert!(seq > previous_sequence);
        assert_eq!(row.get::<_, String>(1)?, *request);
        assert_eq!(row.get::<_, Option<String>>(2)?, prior_result);
        let result = row.get::<_, String>(3)?;
        let value: Value = serde_json::from_str(&result)?;
        assert_eq!(value["revision"], (index + 1) as u64);
        assert_eq!(value["deleted"], 0);
        prior_result = Some(result);
        previous_sequence = seq;
    }
    assert!(rows.next()?.is_none());
    drop(rows);
    assert!(
        !db.prepare("SELECT 1 FROM local_commits WHERE request_id=?")?
            .exists([invalid])?
    );
    assert!(
        db.execute(
            "DELETE FROM local_commit_edits WHERE entity_id=?",
            [&entity]
        )
        .is_err()
    );
    assert!(
        db.execute(
            "UPDATE local_commits SET command_json='null' WHERE request_id=?",
            [&requests[0]]
        )
        .is_err()
    );
    assert!(
        !db.prepare("SELECT 1 FROM local_commits WHERE finished=0")?
            .exists([])?
    );
    Ok(())
}

#[test]
fn local_history_migrates_exact_previous_shape_and_keeps_records() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let entity = id()?;
    let request = id()?;
    {
        let plugin = session(&root)?;
        call(
            &plugin,
            "data.create",
            json!({"requestId":request,"typeKey":"entries","entityId":entity,"values":{"title":"preserved"}}),
        )?;
    }
    let g = root.generation();
    let path = parent.path().join("active");
    let directory = g.directory(&path);
    drop(root);
    let original_payload;
    {
        let state = database::connect(&directory, 1, false)?;
        let index = database::connect(&directory, 2, false)?;
        original_payload = state.query_row(
            "SELECT payload FROM sparse_records WHERE entity_id=?",
            [&entity],
            |row| row.get::<_, String>(0),
        )?;
        let triggers = database::rows(
            &state,
            "SELECT name FROM sqlite_master WHERE type='trigger' AND name GLOB 'local_commit*' OR type='trigger' AND name GLOB 'local_edit_*' OR type='trigger' AND name GLOB 'workbench_merge_*'",
        )?;
        for item in triggers {
            let name = item["name"].as_str().ok_or(BAD)?;
            require(
                name.bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
                BAD,
            )?;
            state.execute_batch(&format!("DROP TRIGGER {name}"))?;
        }
        database::create_bounded_table(&state, 1)?;
        state.execute_batch("DROP TABLE local_commit_edits; DROP TABLE local_commits; DROP TABLE managed_file_branches; DROP TABLE workbench_merge_status;")?;
        state.execute(
            "UPDATE shared_state_schema_identity SET schema_shape_fingerprint=?",
            [database::PREVIOUS_STATE],
        )?;
        index.execute(
            "UPDATE index_metadata SET source_shape_fingerprint=?",
            [database::PREVIOUS_STATE],
        )?;
        assert_eq!(
            digest(canonical(&database::shape(&state)?)?),
            database::PREVIOUS_STATE
        );
        database::verify_known(&state, 1, &g)?;
        assert!(database::verify(&state, 1, &g).is_err());
    }
    let root = Root::open(
        &path,
        Intent::Resume {
            expected: &g.space_id,
        },
        secrets.clone(),
    )?;
    assert_eq!(root.generation(), g);
    {
        let stores = root.inner.lock().unwrap();
        let state = &stores.db[1];
        database::verify(state, 1, &g)?;
        database::verify(&stores.db[2], 2, &g)?;
        assert_eq!(
            state.query_row(
                "SELECT payload FROM sparse_records WHERE entity_id=?",
                [&entity],
                |r| r.get::<_, String>(0)
            )?,
            original_payload
        );
        assert!(
            state
                .prepare("SELECT 1 FROM local_command_receipts WHERE request_id=?")?
                .exists([&request])?
        );
        assert_eq!(
            state.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            1
        );
    }
    {
        let plugin = session(&root)?;
        call(
            &plugin,
            "data.update",
            json!({"requestId":id()?,"typeKey":"entries","entityId":entity,"expectedRevision":1,"values":{"title":"after upgrade"}}),
        )?;
    }
    drop(root);
    let again = Root::open(
        &path,
        Intent::Resume {
            expected: &g.space_id,
        },
        secrets,
    )?;
    let stores = again.inner.lock().unwrap();
    database::verify(&stores.db[1], 1, &g)?;
    assert_eq!(
        stores.db[1].query_row("SELECT count(*) FROM local_commits", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    Ok(())
}
