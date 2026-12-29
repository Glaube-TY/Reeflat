use super::*;

#[test]
#[ignore = "requires offline author samples"]
fn large_extension_checkpoint() -> Result<()> {
    use std::io::Seek;
    let _fixture = catalog::tests::services::service_fixture();
    for (name, expected) in [
        ("1.0.0.zip", 17),
        ("1.0.1.zip", 33),
        ("1.0.2.zip", 64),
        ("1.0.3.zip", 71),
    ] {
        let (directory, protector, source) = create()?;
        let source = Arc::new(source);
        let source_id = source.generation();
        let join = |name: &str| {
            Root::open(
                &directory.path().join(name),
                Intent::Join {
                    space: &source_id.space_id,
                    device: &id()?,
                },
                protector.clone(),
            )
            .map(Arc::new)
        };
        let target = join("target")?;
        let epoch = id()?;
        let account = id()?;
        let hub = SyncHub::new(
            source.clone(),
            epoch.clone(),
            account.clone(),
            ISSUER.into(),
            keys(),
        )?;
        let clock = now() * 1000;
        let authorize = |root: &Root| {
            hub.handshake(
                &root.signed_probe(
                    &hub.server_key(),
                    Some(&epoch),
                    &ticket(root, &account, clock)?,
                    Some(json!({"content":1,"platform":1})),
                )?,
                false,
                true,
                clock,
            )
        };
        let writer = authorize(&source)?;
        let last = authorize(&target)?;
        let lease = text(&writer, "lease");
        let generation = text(&writer["maintenance"], "memberGeneration");
        let key = source.signing_identity()?.verifying_key().to_bytes();

        let sender = shared(
            source.clone(),
            &directory.path().join("sender-configuration"),
        )?;
        let digest = sender.load_archive_fixture(name)?;
        let receiver = shared(
            target.clone(),
            &directory.path().join("receiver-configuration"),
        )?;
        receiver.trust_fixture();
        let requests = {
            let s = source.inner.lock().unwrap();
            let mut stmt=s.db[1].prepare("SELECT v.request_id FROM managed_file_versions v JOIN managed_files f USING(file_id) WHERE f.module_key='platform' AND f.logical_path LIKE 'extensions/tide-atlas/%' ORDER BY f.logical_path")?;
            stmt.query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let count = requests.len();
        assert_eq!(count, expected + (expected + 15) / 16 + 1);
        for request in requests {
            let batch = source.enqueue_file(&epoch, generation, &request)?;
            hub.push(lease, &[&encode(&batch)?], clock)?;
        }

        let mut stream = tempfile::tempfile()?;
        let cut = hub.cold_pack(text(&last, "lease"), clock, &mut stream)?;
        let bytes = stream.stream_position()?;
        stream.rewind()?;
        let anchor = || Anchor {
            epoch: &epoch,
            hub: &source_id.device_id,
            generation: text(&last["maintenance"], "memberGeneration"),
            key: &key,
        };

        assert!(receiver.active_archive_digest().is_none());
        let installed = target.install_cold(&cut, anchor(), &mut stream, 512 << 20)?;
        assert_eq!(installed.len(), 1);
        let started = std::time::Instant::now();
        while receiver.active_archive_digest().is_none()
            && started.elapsed() < Duration::from_secs(30)
        {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(receiver.active_archive_digest().as_ref(), Some(&digest));
        println!(
            "COLD {}",
            json!({"sha256":digest,"file":name,"chunks":expected,"files":count,"packBytes":bytes,"generationEvents":installed,"activationMs":started.elapsed().as_millis()})
        );
    }
    Ok(())
}

#[test]
fn managed_note_checkpoint_reopens_with_original_hash() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let source = Arc::new(root);
    let origin = source.generation();
    let receiver = Root::open(
        &parent.path().join("reader"),
        Intent::Join {
            space: &origin.space_id,
            device: &id()?,
        },
        secrets,
    )?;
    let epoch = id()?;
    let account = id()?;
    let clock = now() * 1000;
    let hub = SyncHub::new(
        source.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let writer = windows::open_peer(&source, &hub, &epoch, &account, clock)?;
    let reader = windows::open_peer(&receiver, &hub, &epoch, &account, clock)?;
    let (file, request, blob) =
        engine::managed::documents::write_note(&source, (5 << 20) + 17, "# 海湾\n")?;
    let batch = source.enqueue_file(
        &epoch,
        text(&writer["maintenance"], "memberGeneration"),
        &request,
    )?;
    hub.push(text(&writer, "lease"), &[&encode(&batch)?], clock)?;
    {
        let mut s = source.inner.lock().unwrap();
        let tx = s.db[1].transaction()?;
        assert_eq!(checkpoint(&tx)?, 1);
        tx.execute("DELETE FROM hub_sync_log", [])?;
        tx.execute("UPDATE sync_cursor SET floor_seq=1 WHERE epoch=?", [&epoch])?;
        tx.commit()?;
    }
    let mut stream = Vec::new();
    let cut = hub.cold_pack(text(&reader, "lease"), clock, &mut stream)?;
    let key = source.signing_identity()?.verifying_key().to_bytes();
    let anchor = Anchor {
        epoch: &epoch,
        hub: &origin.device_id,
        generation: text(&reader["maintenance"], "memberGeneration"),
        key: &key,
    };
    receiver.install_cold(&cut, anchor, stream.as_slice(), 128 << 20)?;
    let s = receiver.inner.lock().unwrap();
    let current:String=s.db[1].query_row("SELECT o.content_hash FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN file_objects o USING(object_id) WHERE f.file_id=?",[file], |r|r.get(0))?;
    assert_eq!(current, blob.sha256);
    println!(
        "L3_BASELINE_FILE {}",
        json!({"bytes":blob.bytes.0,"sha256":current})
    );
    Ok(())
}

#[test]
#[ignore]
fn checkpoint_queue_and_late_selection() -> Result<()> {
    let _fixture = catalog::tests::services::service_fixture();
    let (directory, protector, source) = create()?;
    let source = Arc::new(source);
    let source_id = source.generation();
    let join = |name: &str| {
        Root::open(
            &directory.path().join(name),
            Intent::Join {
                space: &source_id.space_id,
                device: &id()?,
            },
            protector.clone(),
        )
        .map(Arc::new)
    };
    let waiting = join("waiting")?;
    let target = join("target")?;
    let epoch = id()?;
    let account = id()?;
    let hub = SyncHub::new(
        source.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let clock = now() * 1000;
    let authorize = |root: &Root| {
        hub.handshake(
            &root.signed_probe(
                &hub.server_key(),
                Some(&epoch),
                &ticket(root, &account, clock)?,
                Some(json!({"content":1,"platform":1})),
            )?,
            false,
            true,
            clock,
        )
    };
    let writer = authorize(&source)?;
    let first = authorize(&waiting)?;
    let last = authorize(&target)?;
    let lease = text(&writer, "lease");
    let generation = text(&writer["maintenance"], "memberGeneration");
    let key = source.signing_identity()?.verifying_key().to_bytes();
    let authors = BTreeMap::from([(source_id.device_id.clone(), key.to_vec())]);
    let bytes: i64 = {
        let mut s = source.inner.lock().unwrap();
        let tx = s.db[1].transaction()?;
        for n in 0..=520 {
            let length = if n == 0 { 5 << 20 } else { 24576 };
            tx.execute("INSERT INTO sync_entity_clock VALUES('archive','entry',?,1,0,NULL,?,x'7B7D',x'5B5D',x'5B5D')",params![id()?,encode(&json!({"value":"a".repeat(length)}))?])?;
        }
        assert_eq!(checkpoint(&tx)?, 1);
        let bytes = tx.query_row(
            "SELECT sum(length(body)) FROM hub_sync_checkpoint WHERE checkpoint_seq=1",
            [],
            |r| r.get(0),
        )?;
        tx.execute("INSERT INTO sync_cursor(space_id,epoch,visible_seq,latest_seq,floor_seq)VALUES(?,?,1,1,1) ON CONFLICT(space_id,epoch) DO UPDATE SET visible_seq=1,latest_seq=1,floor_seq=1",params![source_id.space_id,epoch])?;
        tx.commit()?;
        bytes
    };
    assert!(bytes > 16 << 20);
    let reader = text(&first, "lease");
    let challenge = hub.pull(reader, Sequence(0), 1, clock)?;
    let route = format!(
        "/api/sync/pull?limit=32&baselineToken={}",
        text(&challenge, "baselineToken")
    );
    let mut page = route.clone();
    let mut entities = BTreeSet::new();
    let mut large = Vec::new();
    let mut ranges = 0;
    loop {
        let response = hub.serve("GET", &page, &format!("Bearer {reader}"), &[], true, clock);
        assert_eq!(response.status, 200);
        let body = parse(&response.body)?;
        for row in body["entities"].as_array().ok_or(BAD)? {
            assert!(entities.insert(text(row, "entityId").to_owned()));
        }
        if let Some(window) = body.get("entityWindow") {
            let block = base64::engine::general_purpose::STANDARD
                .decode(text(window, "body"))
                .map_err(|_| BAD)?;
            assert_eq!(window["offset"], large.len());
            assert_eq!(window["sha256"], digest(&block));
            large.extend_from_slice(&block);
            ranges += 1;
            if window["bytes"] == large.len() {
                let row: Value = serde_json::from_slice(&large)?;
                assert_eq!(text(&row["fields"], "value").len(), 5 << 20);
                assert!(entities.insert(text(&row, "entityId").to_owned()));
            }
        }
        let Some(next) = body["nextPageToken"].as_str() else {
            break;
        };
        page = format!("{route}&pageToken={next}");
    }
    assert_eq!(entities.len(), 521);
    assert!(ranges > 1);
    let mut stream = vec![];
    let cut = hub.cold_pack(text(&first, "lease"), clock, &mut stream)?;
    let anchor = || Anchor {
        epoch: &epoch,
        hub: &source_id.device_id,
        generation: text(&first["maintenance"], "memberGeneration"),
        key: &key,
    };
    let original = waiting.generation();
    assert!(
        waiting
            .install_cold(&cut, anchor(), &stream[..], 20 << 20)
            .is_err()
    );
    assert_eq!(original, waiting.generation());
    waiting.install_cold(&cut, anchor(), &stream[..], 256 << 20)?;
    assert_eq!(waiting.watermark(&epoch)?, (1, 1, 1));
    let mut queued = 0;
    let mut history_events = 0;
    for position in 1..=19 {
        let mut edits = vec![];
        for _ in 0..32 {
            edits.push(edit(&id()?, &"q".repeat(16384), vec![]))
        }
        let batch = source.enqueue(&epoch, generation, &id()?, edits)?;
        hub.push(lease, &[&encode(&batch)?], clock)?;
        let page = hub.pull(text(&first, "lease"), Sequence(position), 1, clock)?;
        let entries = &page["entries"];
        history_events += entries[0]["units"][0]["changes"]
            .as_array()
            .ok_or(BAD)?
            .len();
        queued += encode(entries)?.len();
        assert_eq!(
            waiting.receive_page(&epoch, &page, &authors, &BTreeSet::new()),
            Err(MISSING)
        );
        if position == 1 {
            let mut forged = page.clone();
            forged["entries"][0]["requestId"] = json!(id()?);
            assert_ne!(
                waiting.receive_page(&epoch, &forged, &authors, &BTreeSet::new()),
                Err(MISSING)
            );
            assert_eq!(
                waiting.receive_page(&epoch, &page, &authors, &BTreeSet::new()),
                Err(MISSING)
            );
        }
        assert_eq!(waiting.watermark(&epoch)?.2, 1);
    }
    assert!(history_events > 512 && queued > 16 << 20);
    let domains = BTreeSet::from(["content".to_owned()]);
    assert!(
        waiting
            .replay_held(&epoch, &BTreeMap::new(), &domains)
            .is_err()
    );
    let mut recovered = 0;
    for position in 1..=19 {
        recovered += waiting.replay_held(&epoch, &authors, &domains)?.len();
        assert_eq!(waiting.watermark(&epoch)?.2, position + 1);
    }
    assert_eq!(recovered, history_events);
    assert!(waiting.replay_held(&epoch, &authors, &domains)?.is_empty());
    let sender = shared(
        source.clone(),
        &directory.path().join("sender-configuration"),
    )?;
    sender.publish_fixture()?;
    let receiver = shared(
        target.clone(),
        &directory.path().join("receiver-configuration"),
    )?;
    receiver.trust_fixture();
    let requests = {
        let s = source.inner.lock().unwrap();
        let mut stmt=s.db[1].prepare("SELECT v.request_id FROM managed_file_versions v JOIN managed_files f USING(file_id) WHERE f.module_key='platform' AND f.logical_path LIKE 'extensions/alpha/%' ORDER BY f.logical_path")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    assert_eq!(requests.len(), 2);
    for request in requests {
        let batch = source.enqueue_file(&epoch, generation, &request)?;
        hub.push(lease, &[&encode(&batch)?], clock)?;
    }
    stream.clear();
    let cut = hub.cold_pack(text(&last, "lease"), clock, &mut stream)?;
    assert_eq!(cut.latest_seq.0, 22);
    let anchor = || Anchor {
        epoch: &epoch,
        hub: &source_id.device_id,
        generation: text(&last["maintenance"], "memberGeneration"),
        key: &key,
    };
    assert!(!receiver.fixture_loaded());
    let installed = target.install_cold(&cut, anchor(), &stream[..], 256 << 20)?;
    assert_eq!(installed.len(), 1);
    assert_eq!(target.watermark(&epoch)?, (22, 1, 22));
    let started = std::time::Instant::now();
    while !receiver.fixture_loaded() && started.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(receiver.fixture_loaded());
    println!(
        "L3_CHECKPOINT {}",
        json!({"checkpointBytes":bytes,"entities":521,"largest":5<<20,"heldBytes":queued,"recovered":recovered,"pages":19,"entityWindows":ranges,"mutationRejected":true,"lateExtension":true,"generationEvent":installed,"lowBudgetUnchanged":true})
    );
    Ok(())
}
