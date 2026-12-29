use super::*;
use std::io::{Seek, SeekFrom, Write};
use std::time::Instant;

fn begin(file: &str, request: &str, rev: i64) -> Value {
    json!({"requestId":request,"fileId":file,"expectedRevision":rev,"fileExtension":"md","mime":"text/markdown"})
}
fn commit(plugin: &Session<'_>, stage: &Value) -> Result<Value> {
    call(
        plugin,
        "files.upload.commit",
        json!({"requestId":stage["requestId"],"revision":stage["revision"]}),
    )
}
const HEADER: &str = "\u{feff}---\n\"title\": \"海岸🌊\"\n---\n潮汐\r\n";
fn source(size: u64) -> impl Read {
    let start = if size > 0 { HEADER } else { "" };
    start
        .as_bytes()
        .chain(std::io::repeat(b'x').take(size - start.len() as u64))
}
fn content_path(root: &Root, file: &str) -> Result<PathBuf> {
    let stores = root.inner.lock().unwrap();
    let name=stores.db[1].query_row("SELECT o.relative_path FROM file_objects o JOIN managed_file_versions v USING(object_id) WHERE file_id=? ORDER BY revision DESC LIMIT 1",[file],|r|r.get::<_,String>(0))?;
    Ok(stores.path.join("files").join(name))
}
fn write_source(plugin: &Session<'_>, file: &str, size: u64) -> Result<Value> {
    let mut command = begin(file, &id()?, 0);
    command["totalBytes"] = json!(size.to_string());
    let upload = plugin.stage_document(&command, source(size))?;
    assert_eq!(upload["receivedBytes"], size);
    let done = commit(plugin, &upload)?;
    assert_eq!(done["contentHash"], upload["contentHash"]);
    Ok(done)
}
fn window(plugin: &Session<'_>, file: &str, start: u64) -> Result<Value> {
    call(
        plugin,
        "files.read.chunk",
        json!({"fileId":file,"encoding":"utf8","offset":start.to_string(),"maxTextBytes":FRAME}),
    )
}
#[test]
fn document_scales_and_bounded_range_io() -> Result<()> {
    let mut sizes = vec![0, 10 << 20, 20 << 20, 50 << 20, 200 << 20];
    for threshold in [65536, 1 << 20, 4 << 20, 16 << 20, 40 << 20, 64 << 20] {
        sizes.extend([threshold - 1, threshold, threshold + 1]);
    }
    sizes.sort_unstable();
    for size in sizes {
        let (_directory, _proof, root) = create()?;
        let plugin = session(&root)?;
        let file = id()?;
        file_cache::take();
        let clock = Instant::now();
        let ack = write_source(&plugin, &file, size)?;
        let sealed = clock.elapsed();
        let work = file_cache::take();
        assert_eq!(
            (
                work.stage_bytes,
                work.seal_bytes as u64,
                work.projection_bytes
            ),
            (size, size, size)
        );
        let first = window(&plugin, &file, 0)?;
        let start = file_cache::take();
        assert_eq!(first["size"], size);
        if size > 0 {
            assert!(first["text"].as_str().unwrap().starts_with(HEADER));
            assert_eq!(window(&plugin, &file, size - 1)?["text"], "x");
        } else {
            assert_eq!(first["text"], "");
        }
        if size > 4 << 20 {
            assert_eq!((start.read_hash_bytes, start.seal_bytes), (65536, 0));
            assert_eq!(first["bodyRevision"], ack["bodyRevision"]);
            assert!(first["readTicket"].is_string());
        }
        assert!(window(&plugin, &file, size)?["nextOffset"].is_null());
        assert_eq!(
            recovery::hash_file(&content_path(&root, &file)?)?.1,
            ack["contentHash"]
        );
        println!(
            "L2_SIZE {}",
            json!({"size":size,"sealMs":sealed.as_millis() as u64,"write":work,"first":start,"sha256":ack["contentHash"]})
        );
    }
    Ok(())
}

#[test]
fn document_stream_edits_recheck_parent_and_restore_history() -> Result<()> {
    let (directory, secrets, root) = create()?;
    let plugin = session(&root)?;
    let file = id()?;
    let size = 10 << 20;
    let a = write_source(&plugin, &file, size)?;
    let at = HEADER.len() as u64;
    let update = json!({"fileId":file,"requestId":id()?,"expectedRevision":1,"expectedVersionId":a["versionId"],"edits":[
        {"start":at.to_string(),"end":(at+1).to_string(),"text":"始"},
        {"start":size/2,"end":size/2+1,"text":"🌊"},
        {"start":size-1,"end":size,"text":"尾\r\n\r\n"}]});
    let mut other = update.clone();
    other["requestId"] = json!(id()?);
    let stale = call(&plugin, "files.edit.prepare", other)?;
    file_cache::take();
    let stage = call(&plugin, "files.edit.prepare", update.clone())?;
    assert_eq!(stage, call(&plugin, "files.edit.prepare", update.clone())?);
    let b = commit(&plugin, &stage)?;
    let work = file_cache::take();
    println!(
        "L2_EDIT {}",
        json!({"before":size,"after":b["size"],"counts":work})
    );
    assert_eq!(work.seal_bytes as u64, work.stage_bytes);
    assert_eq!(work.projection_bytes, work.stage_bytes);
    let mut expected = Vec::new();
    source(size).read_to_end(&mut expected)?;
    for edit in update["edits"].as_array().unwrap().iter().rev() {
        let index = |key: &str| {
            edit[key]
                .as_u64()
                .unwrap_or_else(|| edit[key].as_str().unwrap().parse().unwrap())
                as usize
        };
        expected.splice(
            index("start")..index("end"),
            edit["text"].as_str().unwrap().bytes(),
        );
    }
    assert_eq!(fs::read(content_path(&root, &file)?)?, expected);
    assert_eq!(b["metadataRevision"], a["metadataRevision"]);
    assert_ne!(b["bodyRevision"], a["bodyRevision"]);
    assert_eq!(commit(&plugin, &stale), Err(CONFLICT));
    for (op, revision) in [("files.delete", 2), ("files.restore", 3)] {
        let request = json!({"fileId":file,"expectedRevision":revision,"requestId":id()?});
        let reply = call(&plugin, op, request.clone())?;
        assert_eq!(reply["contentHash"], b["contentHash"]);
        assert_eq!(call(&plugin, op, request)?["revision"], revision + 1);
        assert_eq!(window(&plugin, &file, 0).is_err(), revision == 2);
    }
    let old = call(
        &plugin,
        "files.read.chunk",
        json!({"fileId":file,"revision":1,"encoding":"utf8"}),
    )?;
    assert_eq!(old["contentHash"], a["contentHash"]);
    let path = directory.path().join("active");
    drop(plugin);
    drop(root);
    let root = Root::open(&path, Intent::Resume { expected: "" }, secrets)?;
    assert_eq!(
        window(&session(&root)?, &file, 0)?["contentHash"],
        b["contentHash"]
    );
    Ok(())
}

#[test]
fn document_checkpoints_backup_and_resume_once() -> Result<()> {
    let (directory, secrets, root) = create()?;
    let plugin = session(&root)?;
    let file = id()?;
    let prior = write_source(&plugin, &file, 10 << 20)?;
    let request = id()?;
    let mut next = begin(&file, &request, 1);
    next["totalBytes"] = json!("5242881");
    call(&plugin, "files.upload.begin", next)?;
    let block = json!({"requestId":request,"revision":0,"offset":"0","text":"跨段"});
    let progress = call(&plugin, "files.upload.append", block.clone())?;
    assert_eq!(
        call(&plugin, "files.upload.append", block.clone())?,
        progress
    );
    let mut changed = block.clone();
    changed["text"] = json!("冲突");
    assert_eq!(call(&plugin, "files.upload.append", changed), Err(CONFLICT));
    let archive = directory.path().join("external.reeflat-backup");
    let source_path = content_path(&root, &file)?;
    root.create_backup(&archive)?;
    drop(plugin);
    drop(root);
    let restored = directory.path().join("restored");
    restore_backup(&archive, &restored, secrets.as_ref())?;
    let copy = Root::open(&restored, Intent::Resume { expected: "" }, secrets)?;
    let reader = session(&copy)?;
    file_cache::take();
    for _ in 0..2 {
        assert_eq!(
            call(&reader, "files.upload.state", json!({"requestId":request}))?,
            progress
        );
    }
    assert_eq!(file_cache::take().prefix_reads, 1);
    let recovered = call(
        &reader,
        "files.upload.read",
        json!({"requestId":request,"encoding":"utf8"}),
    )?;
    assert_eq!(recovered["text"], "跨段");
    let target = content_path(&copy, &file)?;
    assert_eq!(
        recovery::hash_file(&source_path)?,
        recovery::hash_file(&target)?
    );
    assert_eq!(
        window(&reader, &file, 0)?["contentHash"],
        prior["contentHash"]
    );
    let continued = call(
        &reader,
        "files.upload.append",
        json!({"requestId":request,"revision":1,"offset":"6","text":"x"}),
    )?;
    assert_eq!(continued["receivedBytes"], 7);
    println!(
        "L2_RESTORE {}",
        json!({"size":prior["size"],"sha256":prior["contentHash"],"watermark":progress["receivedBytes"],"resumed":continued["receivedBytes"]})
    );
    Ok(())
}

#[test]
fn document_all_durable_boundaries() -> Result<()> {
    for phase in [
        "append_persisted",
        "intent",
        "version",
        "preparing",
        "committed",
        "projected",
        "ready",
        "cleaned",
    ] {
        let (directory, secrets, root) = create()?;
        let file = id()?;
        let request = id()?;
        let mut plugin = session(&root)?;
        let cmd = begin(&file, &request, 0);
        call(&plugin, "files.upload.begin", cmd)?;
        let mut input = json!({"requestId":request,"revision":0,"offset":0,"text":"海"});
        call(&plugin, "files.upload.append", input.clone())?;
        input["offset"] = json!("3");
        input["revision"] = json!(1);
        input["text"] = json!("🌊");
        let mut ready = json!({"requestId":request,"revision":2});
        if phase != "append_persisted" {
            call(&plugin, "files.upload.append", input.clone())?;
        }
        plugin.interrupt = Some(phase);
        assert_eq!(
            if phase == "append_persisted" {
                call(&plugin, "files.upload.append", input.clone())
            } else {
                commit(&plugin, &ready)
            },
            Err(UNKNOWN)
        );
        drop(plugin);
        drop(root);
        let root = Root::open(
            &directory.path().join("active"),
            Intent::Resume { expected: "" },
            secrets,
        )?;
        let plugin = session(&root)?;
        let state = call(&plugin, "files.upload.state", json!({"requestId":request}))?;
        if phase == "append_persisted" {
            assert_eq!(state["receivedBytes"], 3);
            ready = call(&plugin, "files.upload.append", input)?;
        }
        assert_eq!(commit(&plugin, &ready)?["revision"], 1);
        assert_eq!(commit(&plugin, &ready)?["revision"], 1);
        assert_eq!(window(&plugin, &file, 0)?["text"], "海🌊");
        assert_eq!(call(&plugin, "files.pending", Value::Null)?, json!([]));
        println!(
            "L2_BOUNDARY {}",
            json!({"phase":phase,"recovered":state["status"],"revision":1})
        );
    }
    Ok(())
}

#[test]
fn document_range_integrity_and_scope() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Permission(AtomicBool);
    impl Authority for Permission {
        fn current(&self) -> bool {
            self.0.load(Ordering::Acquire)
        }
    }
    let (directory, _secrets, root) = create()?;
    let permission = Permission(AtomicBool::new(true));
    let reader = root.record_session("notes", &uid(200), true, true, &permission)?;
    let plugin = session(&root)?;
    let file = id()?;
    let size = 5 << 20;
    write_source(&plugin, &file, size)?;
    let first = window(&reader, &file, 0)?;
    let ticket = first["readTicket"].as_str().unwrap();
    let proof = json!({"fileId":file,"offset":65535,"readTicket":ticket,"encoding":"utf8"});
    assert_eq!(
        call(&reader, "files.read.chunk", proof.clone())?["text"],
        "x".repeat(2048)
    );
    let outsider = root.record_session("notes", &uid(201), true, true, &Plugin)?;
    assert_eq!(
        call(&outsider, "files.read.chunk", proof.clone()),
        Err(DENIED)
    );
    permission.0.store(false, Ordering::Release);
    assert_eq!(
        call(&reader, "files.read.chunk", proof.clone()),
        Err(DENIED)
    );
    assert_eq!(call(&plugin, "files.read.chunk", proof), Err(DENIED));
    let fresh = window(&plugin, &file, 0)?;
    let ticket = fresh["readTicket"].as_str().unwrap();
    let proof = json!({"fileId":file,"offset":65535,"readTicket":ticket,"encoding":"utf8"});
    root.file_cache
        .lock()
        .unwrap()
        .ranges
        .get_mut(ticket)
        .unwrap()
        .2 -= Duration::from_secs(31);
    assert_eq!(call(&plugin, "files.read.chunk", proof), Err(DENIED));
    let path = content_path(&root, &file)?;
    let table = directory
        .path()
        .join("active/files/.platform/document-seals")
        .join(path.file_name().unwrap());
    for missing in [true, false] {
        if missing {
            fs::remove_file(&table)?;
        } else {
            fs::write(&table, [0; 32])?;
        }
        file_cache::take();
        assert_eq!(window(&plugin, &file, 0)?["text"], first["text"]);
        assert_eq!(file_cache::take().seal_bytes as u64, size);
    }
    let mut writer = File::options().write(true).open(&path)?;
    for offset in [size - 1, 65536] {
        writer.seek(SeekFrom::Start(offset))?;
        writer.write_all(b"z")?;
        assert_eq!(window(&plugin, &file, offset), Err(CHANGED));
        writer.seek(SeekFrom::Start(offset))?;
        writer.write_all(b"x")?;
    }
    writer.set_len(size - 1)?;
    assert_eq!(window(&plugin, &file, 0), Err(CHANGED));
    drop(writer);
    let displaced = directory.path().join("original");
    fs::rename(&path, &displaced)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&displaced, &path)?;
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_file(&displaced, &path) {
        require(error.raw_os_error() == Some(1314), BAD)?;
        fs::hard_link(&displaced, &path)?;
        println!("L2_IDENTITY hardlink");
    } else {
        println!("L2_IDENTITY symlink");
    }
    assert_eq!(window(&plugin, &file, 0), Err(UNSAFE));
    Ok(())
}

#[test]
fn document_rejects_space_overcommit_and_unsafe_offsets() -> Result<()> {
    let (dir, _secrets, root) = create()?;
    let plugin = session(&root)?;
    let file = id()?;
    let free = snapshots::available(dir.path())?.1;
    let request = id()?;
    let mut cmd = begin(&file, &request, 0);
    cmd["totalBytes"] = json!((free / 3).to_string());
    call(&plugin, "files.upload.begin", cmd.clone())?;
    call(
        &plugin,
        "files.upload.append",
        json!({"requestId":request,"revision":0,"offset":"0","text":"original"}),
    )?;
    cmd["requestId"] = json!(id()?);
    assert_eq!(
        call(&plugin, "files.upload.begin", cmd.clone()),
        Err(Error("insufficient_storage"))
    );
    let state = call(&plugin, "files.upload.state", json!({"requestId":request}))?;
    assert_eq!(state["receivedBytes"], 8);
    for offset in [
        json!("-1"),
        json!("09"),
        json!("9223372036854775808"),
        json!(9007199254740992_i64),
    ] {
        assert_eq!(
            call(
                &plugin,
                "files.upload.append",
                json!({"requestId":request,"revision":1,"offset":offset,"text":"x"})
            ),
            Err(INVALID)
        );
    }
    let probe = dir.path().join("wide");
    let mut wide = File::create_new(&probe)?;
    let offset = 4_294_967_300u64;
    wide.seek(SeekFrom::Start(offset))?;
    assert_eq!(wide.stream_position()?, offset);
    Ok(())
}

#[test]
fn document_stream_does_not_hold_workspace_writer() -> Result<()> {
    struct Probe<'a>(&'a Root, u64);
    impl Read for Probe<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            assert!(self.0.inner.try_lock().is_ok());
            let count = self.1.min(buf.len() as u64) as usize;
            buf[..count].fill(b'z');
            self.1 -= count as u64;
            Ok(count)
        }
    }
    let (_dir, _secrets, root) = create()?;
    let plugin = session(&root)?;
    let progress = plugin.stage_document(&begin(&id()?, &id()?, 0), Probe(&root, 5 << 20))?;
    commit(&plugin, &progress)?;
    Ok(())
}

#[test]
fn document_derived_request_binds_action_and_verifies_source_before_ready() -> Result<()> {
    let (_dir, _secrets, root) = create()?;
    let mut plugin = session(&root)?;
    let file = id()?;
    let size = 5 << 20;
    let prior = write_source(&plugin, &file, size)?;
    let mut cmd = begin(&file, &id()?, 1);
    cmd["edits"] = json!([{"start":0,"end":size-1,"text":"a"}]);
    cmd.as_object_mut().unwrap().remove("mime");
    cmd.as_object_mut().unwrap().remove("fileExtension");
    let path = content_path(&root, &file)?;
    let mut writer = File::options().write(true).open(&path)?;
    writer.seek(SeekFrom::Start(size - 1))?;
    writer.write_all(b"z")?;
    plugin.interrupt = Some("append_committed");
    assert_eq!(
        call(&plugin, "files.edit.prepare", cmd.clone()),
        Err(UNKNOWN)
    );
    plugin.interrupt = None;
    let state = call(
        &plugin,
        "files.upload.state",
        json!({"requestId":cmd["requestId"]}),
    )?;
    assert_eq!(state["ready"], false);
    assert_eq!(commit(&plugin, &state), Err(CONFLICT));
    assert_eq!(
        call(&plugin, "files.edit.prepare", cmd.clone()),
        Err(CHANGED)
    );
    writer.seek(SeekFrom::Start(size - 1))?;
    writer.write_all(b"x")?;
    drop(writer);
    let idempotent = json!({"fileId":file,"requestId":id()?,"expectedRevision":1});
    plugin.interrupt = Some("intent");
    assert_eq!(
        call(&plugin, "files.delete", idempotent.clone()),
        Err(UNKNOWN)
    );
    plugin.interrupt = None;
    assert_eq!(
        call(&plugin, "files.restore", idempotent.clone()),
        Err(CONFLICT)
    );
    assert_eq!(window(&plugin, &file, 0)?["versionId"], prior["versionId"]);
    assert_eq!(call(&plugin, "files.delete", idempotent)?["deleted"], true);
    Ok(())
}

#[test]
fn document_metadata_spans_blocks_and_tail_is_independent() -> Result<()> {
    let (_dir, _secrets, root) = create()?;
    let plugin = session(&root)?;
    let file = id()?;
    let metadata = format!("\"tags\": [\"{}\"]\n\"title\": \"A\"", "海".repeat(23000));
    let front = format!("---\n{metadata}\n\"updated\": \"yesterday\"\n---\n");
    let body = (4 << 20) + 5;
    let stage = plugin.stage_document(
        &begin(&file, &id()?, 0),
        front.as_bytes().chain(std::io::repeat(b'x').take(body)),
    )?;
    let ack = commit(&plugin, &stage)?;
    assert_eq!(ack["metadataRevision"], digest(&metadata));
    assert_eq!(
        ack["bodyRevision"],
        reeflat_contract::sha256(std::io::repeat(b'x').take(body)).unwrap()
    );
    Ok(())
}
