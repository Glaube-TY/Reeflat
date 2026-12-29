use super::*;

fn begin_upload(plugin: &Session<'_>, request: i32, size: usize) -> Result<Value> {
    call(
        plugin,
        "files.upload.begin",
        json!({"fileId":uid(request+1000),"requestId":uid(request),"expectedRevision":0,"totalBytes":size,"fileExtension":"md"}),
    )
}

fn discard_upload(plugin: &Session<'_>, request: i32, revision: i64) -> Result<()> {
    call(
        plugin,
        "files.upload.discard",
        json!({"fileId":uid(request+1000),"requestId":uid(request),"revision":revision}),
    )?;
    Ok(())
}

fn no_staging(root: &Root, plugin: &Session<'_>) -> Result<()> {
    assert_eq!(call(plugin, "files.pending", Value::Null)?, json!([]));
    let stores = root.inner.lock().unwrap();
    for table in [
        "plugin_file_uploads",
        "document_stages",
        "plugin_file_buffers",
        "plugin_file_write_intents",
    ] {
        let query = format!("SELECT count(*) FROM {table}");
        assert_eq!(
            stores.db[3].query_row(&query, [], |row| row.get::<_, usize>(0))?,
            0,
            "{table}"
        );
    }
    Ok(())
}

#[test]
fn upload_lost_reply_rollback_restart_and_commit_once() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let path = parent.path().join("active");
    let mut plugin = session(&root)?;
    let request = json!({"requestId":uid(510)});
    let prefix = "a".repeat(FRAME);
    let next = json!({"requestId":uid(510),"revision":1,"offset":FRAME,"text":"尾"});
    let size = FRAME + "尾".len();
    begin_upload(&plugin, 510, size)?;
    let first = json!({"requestId":uid(510),"revision":0,"offset":0,"text":prefix});
    call(&plugin, "files.upload.append", first.clone())?;
    let saved = call(&plugin, "files.upload.state", request.clone())?;
    assert_eq!(saved["receivedBytes"], FRAME);
    assert_eq!(saved["revision"], 1);
    assert_eq!(begin_upload(&plugin, 510, size)?, saved);
    assert_eq!(
        call(&plugin, "files.upload.append", first),
        Err(Error("conflict"))
    );
    let mut wrong_offset = next.clone();
    wrong_offset["offset"] = json!(FRAME - 1);
    assert_eq!(
        call(&plugin, "files.upload.append", wrong_offset),
        Err(Error("conflict"))
    );
    plugin.interrupt = Some("append_persisted");
    assert_eq!(
        call(&plugin, "files.upload.append", next.clone()),
        Err(UNKNOWN)
    );
    {
        let stores = root.inner.lock().unwrap();
        let tail: Vec<u8> = stores.db[3].query_row(
            "SELECT substr(body,?1) FROM plugin_file_buffers WHERE request_id=?2",
            params![FRAME + 1, uid(510)],
            |row| row.get(0),
        )?;
        assert_eq!(tail, vec![0u8; "尾".len()]);
    }
    drop(plugin);
    drop(root);
    let root = Root::open(&path, Intent::Resume { expected: "" }, secrets.clone())?;
    let mut plugin = session(&root)?;
    assert_eq!(call(&plugin, "files.upload.state", request.clone())?, saved);
    let partial = call(&plugin, "files.upload.read", request.clone())?;
    assert_eq!(partial["contentBase64"], STANDARD.encode(prefix.as_bytes()));
    assert!(partial["nextOffset"].is_null());
    let ready = call(&plugin, "files.upload.append", next)?;
    assert_eq!(ready["ready"], true);
    assert_eq!(ready["revision"], 2);
    let commit = json!({"requestId":uid(510),"revision":2});
    let mut tail = commit.clone();
    tail["offset"] = json!(FRAME);
    assert_eq!(
        call(&plugin, "files.upload.read", tail)?["contentBase64"],
        STANDARD.encode("尾")
    );
    plugin.interrupt = Some("committed");
    assert_eq!(
        call(&plugin, "files.upload.commit", commit.clone()),
        Err(UNKNOWN)
    );
    assert_eq!(
        call(&plugin, "files.pending", Value::Null)?,
        json!([uid(510)])
    );
    drop(plugin);
    drop(root);
    let root = Root::open(&path, Intent::Resume { expected: "" }, secrets)?;
    let plugin = session(&root)?;
    let receipt = call(&plugin, "files.outcome", request.clone())?;
    assert_eq!(receipt["status"], "committed");
    assert_eq!(receipt["revision"], 1);
    assert_eq!(receipt["contentHash"], digest(format!("{prefix}尾")));
    for (operation, input) in [
        ("files.upload.state", request),
        ("files.upload.commit", commit),
        (
            "files.reconcile",
            json!({"fileId":uid(1510),"requestId":uid(510),"expectedRevision":0}),
        ),
    ] {
        let result = call(&plugin, operation, input)?;
        assert_eq!(result["status"], "committed");
        assert_eq!(result["versionId"], receipt["versionId"]);
    }
    for (offset, expected) in [(0, prefix.as_str()), (FRAME, "尾")] {
        let frame = call(
            &plugin,
            "files.read.chunk",
            json!({"fileId":uid(1510),"offset":offset}),
        )?;
        assert_eq!(frame["contentBase64"], STANDARD.encode(expected));
    }
    no_staging(&root, &plugin)
}

#[test]
fn upload_capacity_counts_reserved_bytes_and_releases_slots() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let plugin = session(&root)?;
    for (count, size) in [(10, 4 << 20), (128, 1)] {
        for request in 600..600 + count {
            begin_upload(&plugin, request, size)?;
        }
        assert_eq!(begin_upload(&plugin, 600, size)?["receivedBytes"], 0);
        if count == 128 {
            assert_eq!(begin_upload(&plugin, 800, 1), Err(Error("body_too_large")));
        } else {
            begin_upload(&plugin, 800, 1)?;
            discard_upload(&plugin, 800, 0)?;
        }
        let pending = call(&plugin, "files.pending", Value::Null)?;
        assert_eq!(pending.as_array().unwrap().len(), count as usize);
        discard_upload(&plugin, 600, 0)?;
        begin_upload(&plugin, 800, 1)?;
        discard_upload(&plugin, 800, 0)?;
        for request in 601..600 + count {
            discard_upload(&plugin, request, 0)?;
        }
        no_staging(&root, &plugin)?;
    }
    Ok(())
}

#[test]
fn upload_spill_preserves_existing_notes_and_other_drafts() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    for (module, limit) in [("notes", 4 << 20), ("journal", 1 << 20)] {
        let plugin = root.record_session(module, &uid(200), true, true, &Plugin)?;
        begin_upload(&plugin, 810, limit)?;
        let first = json!({"requestId":uid(810),"revision":0,"offset":0,"text":"保留"});
        let saved = call(&plugin, "files.upload.append", first)?;
        let large = begin_upload(&plugin, 811, limit + 1)?;
        assert_eq!(large["totalBytes"], limit + 1);
        discard_upload(&plugin, 811, 0)?;
        let request = json!({"requestId":uid(810)});
        assert_eq!(call(&plugin, "files.upload.state", request.clone())?, saved);
        let original = call(&plugin, "files.upload.read", request)?;
        assert_eq!(original["contentBase64"], STANDARD.encode("保留"));
        assert_eq!(original["contentHash"], digest("保留"));
        assert_eq!(discard_upload(&plugin, 810, 0), Err(Error("conflict")));
        discard_upload(&plugin, 810, 1)?;
        no_staging(&root, &plugin)?;
    }
    Ok(())
}

#[test]
fn upload_commit_rechecks_storage_after_cached_read() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let plugin = session(&root)?;
    begin_upload(&plugin, 820, 5)?;
    let chunk = json!({"requestId":uid(820),"revision":0,"offset":0,"text":"hello"});
    call(&plugin, "files.upload.append", chunk)?;
    let request = json!({"requestId":uid(820),"revision":1});
    let original = call(&plugin, "files.upload.read", request.clone())?;
    assert_eq!(original["contentHash"], digest("hello"));
    assert_eq!(
        root.inner.lock().unwrap().db[3].execute(
            "UPDATE plugin_file_buffers SET body=zeroblob(length(body)) WHERE request_id=?",
            [uid(820)],
        )?,
        1
    );
    assert!(call(&plugin, "files.upload.commit", request).is_err());
    assert_eq!(
        call(&plugin, "files.pending", Value::Null)?,
        json!([uid(820)])
    );
    assert_eq!(
        call(&plugin, "files.read", json!({"fileId":uid(1820)})),
        Err(Error("not_found"))
    );
    discard_upload(&plugin, 820, 1)?;
    no_staging(&root, &plugin)
}

#[test]
fn file_conflict_slices_distinguish_base_local_and_durable_remote() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let plugin = session(&root)?;
    let base = call(&plugin, "files.write", write())?;
    let change =
        json!({"fileId":uid(201),"requestId":uid(203),"expectedRevision":1,"text":"local"});
    let local = call(&plugin, "files.write", change)?;
    let remote = uid(204);
    let set_remote = |text: &str| -> Result<Value> {
        let hash = digest(text);
        let reference =
            json!({"baseSha256":base["contentHash"],"sha256":hash,"bytes":text.len().to_string()});
        let branch = json!({"id":uid(205),"requestId":remote,"kind":"field","baseRevision":"1","current":{},"incoming":{"body":{"value":reference,"base":null,"clock":{}}},"blobs":[]});
        {
            let stores = root.inner.lock().unwrap();
            let folder = stores.path.join("files/.platform/sync-blobs/durable");
            fs::create_dir_all(&folder)?;
            fs::write(folder.join(hash), text)?;
            stores.db[1].execute(
                "INSERT INTO sync_entity_clock VALUES('platform','managed-file',?,2,0,NULL,x'7b7d',x'7b7d',x'5b5d',?)
                 ON CONFLICT(domain,type,entity_id) DO UPDATE SET revision=2,conflicts=excluded.conflicts",
                params![uid(201), encode(&[branch])?],
            )?;
        }
        let list = call(&plugin, "files.conflicts.list", json!({}))?;
        assert_eq!(list["totalCount"], 1);
        Ok(
            json!({"fileId":uid(201),"fingerprint":list["items"][0]["fingerprint"],"encoding":"utf8"}),
        )
    };
    let mut ancestor = set_remote("river")?;
    let mut resident = ancestor.clone();
    let mut incoming = ancestor.clone();
    ancestor["base"] = json!(true);
    resident["transactionId"] = local["requestId"].clone();
    incoming["transactionId"] = json!(remote);
    file_cache::take();
    for (input, version, text, revision) in [
        (&ancestor, &base["versionId"], "hello", 1),
        (&incoming, &incoming["transactionId"], "river", 2),
        (&resident, &local["versionId"], "local", 2),
    ] {
        for offset in [0, 2] {
            let mut slice = input.clone();
            slice["offset"] = json!(offset);
            let frame = call(&plugin, "files.conflicts.read", slice)?;
            assert_eq!(frame["revision"], revision);
            assert_eq!(&frame["versionId"], version);
            assert_eq!(frame["text"], &text[offset..]);
        }
    }
    let work = file_cache::take();
    assert_eq!(
        (work.object_reads, work.read_hash_bytes, work.chunk_calls),
        (3, 15, 6)
    );
    let mut changed = set_remote("shore")?;
    assert_ne!(incoming["fingerprint"], changed["fingerprint"]);
    assert_eq!(
        call(&plugin, "files.conflicts.read", incoming),
        Err(Error("conflict"))
    );
    changed["transactionId"] = json!(remote);
    assert_eq!(
        call(&plugin, "files.conflicts.read", changed)?["text"],
        "shore"
    );
    let mut wide = set_remote(&format!("{}终", "x".repeat(5 << 20)))?;
    wide["transactionId"] = json!(remote);
    let head = call(&plugin, "files.conflicts.read", wide.clone())?;
    assert_eq!(head["text"], "x".repeat(2048));
    wide["readTicket"] = head["readTicket"].clone();
    wide["offset"] = json!("5242880");
    file_cache::take();
    assert_eq!(
        call(&plugin, "files.conflicts.read", wide.clone())?["text"],
        "终"
    );
    assert_eq!(file_cache::take().read_hash_bytes, 3);
    set_remote("replacement")?;
    assert_eq!(
        call(&plugin, "files.conflicts.read", wide),
        Err(Error("conflict"))
    );
    Ok(())
}
