use super::*;
struct Writer;
impl records::Authority for Writer {
    fn current(&self) -> bool {
        true
    }
}
#[test]
fn events_after_wait_and_handshake_require_current_grants() -> Result<()> {
    let pair = Pair::new()?;
    let request = pair.probe()?;
    let denied = WriteApproval {
        remote: &|| Ok(std::time::Instant::now()),
        order: None,
        current: &|| Err(Error("device_revoked")),
    };
    let ms = now() * 1000;
    let rejected = pair.hub.serve_checked(
        "POST",
        "/api/sync/handshake",
        "",
        &encode(&request)?,
        Some(denied),
        ms,
    );
    assert_eq!(rejected.status, 403);
    let welcome = pair.handshake()?;
    let admission = WriteApproval {
        remote: &|| {
            assert!(pair.root.inner.try_lock().is_ok());
            Err(Error("device_revoked"))
        },
        order: None,
        current: &|| Ok(()),
    };
    let result = pair.hub.serve_checked(
        "GET",
        "/api/sync/events?afterSeq=0&waitMs=1",
        &format!("Bearer {}", text(&welcome, "lease")),
        &[],
        Some(admission),
        ms,
    );
    assert_eq!(result.status, 403);
    assert_eq!(parse(&result.body)?["error"], "device_revoked");
    Ok(())
}

struct Pair {
    _dir: tempfile::TempDir,
    root: Arc<Root>,
    epoch: String,
    hub: SyncHub,
    client: Arc<Root>,
    account: String,
    generation: String,
}
impl Pair {
    fn new() -> Result<Self> {
        let (dir, proof, root) = create()?;
        Self::from_local(dir, proof, Arc::new(root))
    }
    fn from_local(
        dir: tempfile::TempDir,
        proof: Arc<crate::workspace::tests::Proof>,
        root: Arc<Root>,
    ) -> Result<Self> {
        let epoch = id()?;
        let account = id()?;
        let hub = SyncHub::with_server_key(
            root.clone(),
            epoch.clone(),
            account.clone(),
            ISSUER.into(),
            keys(),
            hosted_test_pin()?,
        )?;
        let client = Arc::new(Root::open(
            &dir.path().join("peer"),
            Intent::Join {
                space: &root.generation().space_id,
                device: &id()?,
            },
            proof,
        )?);
        hub.approve(&root.generation().device_id, &root.prepare_sync_identity()?)?;
        let generation = hub.approve(
            &client.generation().device_id,
            &client.prepare_sync_identity()?,
        )?;
        for (r, role) in [(&root, "hub"), (&client, "client")] {
            let mut s = r.inner.lock().unwrap();
            let binding = json!({"role":role,"epoch":epoch,"serverKey":hub.server_key()});
            s.db[0].execute(
                "INSERT INTO app_settings VALUES(?,'sync-v1-binding',?,1)",
                params![format!("device:{}", s.g.device_id), canonical(&binding)?],
            )?;
            s.refresh_publication()?;
            s.db[1].execute(
                "INSERT OR IGNORE INTO sync_cursor(space_id,epoch) VALUES(?,?)",
                [&s.g.space_id, &epoch],
            )?;
            assert_eq!(s.maintenance_review(&binding, true)?["stage"], "pending");
            assert_eq!(
                s.check_sync_write(&epoch),
                Err(Error("sync_switch_pending"))
            );
        }
        Ok(Self {
            root,
            epoch,
            _dir: dir,
            hub,
            client,
            account,
            generation,
        })
    }
    fn probe(&self) -> Result<Value> {
        self.client.signed_probe(
            &self.hub.server_key(),
            Some(&self.epoch),
            &ticket(&self.client, &self.account, now() * 1000)?,
            Some(json!({"platform":1,"content":1})),
        )
    }
    fn handshake(&self) -> Result<Value> {
        let probe = self.probe()?;
        let w = self.hub.handshake(&probe, false, true, now() * 1000)?;
        self.client.accept_seal(
            &self.epoch,
            &self.hub.server_key(),
            &w["maintenance"],
            &probe["position"],
            false,
        )?;
        Ok(w)
    }
    fn change(&self, action: &str, id: &str) -> Result<Value> {
        self.root.inner.lock().unwrap().change_maintenance(
            &self.epoch,
            &json!({"action":action,"decisionId":id,"deviceId":self.client.generation().device_id}),
        )
    }
    fn retire(&self) -> Result<String> {
        let w = self.handshake()?;
        let epoch = &self.epoch;
        let decision = text(&w["maintenance"], "decisionId");
        assert_eq!(w["maintenance"]["stage"], "sealed");
        assert!(self.change("activate", decision).is_err());
        assert!(self.change("retire", &id()?).is_err());
        let d = self.change("retire", decision)?;
        assert_eq!(d["stage"], "sealed");
        assert_eq!(d["members"][0]["state"], "retired");
        let ms = now() * 1000;
        let token = text(&w, "lease");
        assert_eq!(
            self.hub.pull(token, Sequence(0), 1, ms),
            Err(Error("device_retired"))
        );
        let error = self.hub.serve(
            "POST",
            "/api/sync/handshake",
            "",
            &encode(&self.probe()?)?,
            true,
            ms,
        );
        assert_eq!(error.status, 403);
        let response = parse(&error.body)?;
        assert_eq!(response["error"], "device_retired");
        self.client.accept_seal(
            epoch,
            &self.hub.server_key(),
            &response["details"],
            &Value::Null,
            true,
        )?;
        assert_eq!(self.probe(), Err(Error("device_retired")));
        assert_eq!(self.change("activate", decision)?["stage"], "active");
        assert_eq!(self.change("seal", "")?["decisionId"], decision);
        Ok(decision.to_owned())
    }
}
#[test]
fn maintenance_publish_before_seal_and_compact_only_active() -> Result<()> {
    let p = Pair::new()?;
    let epoch = &p.epoch;
    let stamp = now();
    {
        let s = p.root.inner.lock().unwrap();
        let db = &s.db[1];
        db.execute("INSERT INTO sync_entity_clock VALUES('platform','entry',?,1,0,NULL,x'7b7d',x'7b7d',x'5b5d',x'5b5d')",[id()?])?;
        db.execute(
            "INSERT INTO hub_sync_log VALUES(1,?,?,?,0,1)",
            params![s.g.device_id, id()?, b"{}".as_slice()],
        )?;
        db.execute("UPDATE sync_cursor SET latest_seq=1 WHERE epoch=?", [epoch])?;
        s.db[3].execute(
            "INSERT INTO editor_recovery_drafts VALUES('e','d','s','{}',2,1,1)",
            [],
        )?;
        assert_eq!(
            s.change_maintenance(epoch, &json!({"action":"seal"})),
            Err(Error("sync_switch_unsettled"))
        );
    }
    assert_eq!(
        p.hub.local_publication(stamp * 1000),
        Err(Error("sync_switch_pending"))
    );
    assert_eq!(p.root.watermark(epoch)?, (1, 0, 0));
    let d = p.change("seal", "")?;
    let decision = text(&d, "decisionId");
    assert_eq!(d["sealSeq"], "1");
    p.change("retire", decision)?;
    p.change("activate", decision)?;
    p.hub.local_publication(stamp * 1000)?;
    assert_eq!(p.root.watermark(epoch)?, (1, 1, 0));
    Ok(())
}

#[test]
fn packed_baseline_survives_compaction_and_empty_install() -> Result<()> {
    let (parent, proof, root) = create()?;
    let root = Arc::new(root);
    let items = (0..65)
        .map(|n| {
            Ok(records::FileImport {
                file_id: id()?,
                request_id: id()?,
                path: format!("imports/hot/{n}.txt"),
                content: format!("small {n}").into_bytes(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    {
        let session = root.record_session("notes", &id()?, true, true, &Writer)?;
        for page in items.chunks(64) {
            assert!(
                session
                    .import_file_page(page, &std::sync::atomic::AtomicBool::new(false))?
                    .iter()
                    .all(Result::is_ok)
            );
        }
    }
    assert!(root.preflight_workbench_baseline()?);
    let pair = Pair::from_local(parent, proof.clone(), root.clone())?;
    pair.handshake()?;
    pair.handshake()?;
    let epoch = &pair.epoch;
    let (_, lease) = pair.hub.local_publication(now() * 1000)?;
    let binding = root.inner.lock().unwrap().sync_binding()?;
    let mut pages = 0;
    while root.stage_workbench_baseline(&binding, &Value::Null)? {
        assert_eq!(pair.hub.consume_local(&lease, &|| Ok(()), now() * 1000)?, 1);
        pages += 1;
        assert!(pages <= 6);
    }
    assert!(pages >= 3);
    pair.hub.local_publication((now() + 31 * 86400) * 1000)?;
    let source = root.generation();
    let floor = root.watermark(epoch)?.1;
    assert!(floor > 1);
    let lagging = pair.handshake()?;
    let authors = BTreeMap::from([(
        source.device_id.clone(),
        root.signing_identity()?.verifying_key().to_bytes().to_vec(),
    )]);
    for after in 0..floor {
        let page = pair
            .hub
            .pull(text(&lagging, "lease"), Sequence(after), 1, now() * 1000)?;
        let entry = &page["entries"][0];
        assert_eq!(entry["seq"], json!(Sequence(after + 1)));
        for committed in entry["units"].as_array().ok_or(MISSING)? {
            let unit: Unit = serde_json::from_value(committed["original"].clone())?;
            for blob in unit.changes.iter().flat_map(|change| &change.blobs) {
                assert!(blob.bytes.0 <= WINDOW_BYTES as i64);
                pair.client
                    .store_sync_object(blob, root.sync_object(blob)?)?;
            }
        }
        pair.client.receive_window(epoch, &page, &authors)?;
        assert_eq!(pair.client.watermark(epoch)?.2, after + 1);
    }
    assert_eq!(pair.client.watermark(epoch)?.2, floor);
    let path = pair._dir.path().join("empty");
    let receiver = Root::open(
        &path,
        Intent::Join {
            space: &source.space_id,
            device: &id()?,
        },
        proof.clone(),
    )?;
    let ms = now() * 1000;
    let recipient = super::windows::open_peer(&receiver, &pair.hub, epoch, &pair.account, ms)?;
    let auth = format!("Bearer {}", text(&recipient, "lease"));
    {
        let _building = pair.hub.preparing_export.lock().unwrap();
        let busy = pair
            .hub
            .serve("GET", "/api/sync/cold-v2", &auth, &[], true, ms);
        assert_eq!(busy.status, 200);
        assert_eq!(parse(&busy.body)?["preparing"], true);
    }
    let offered = pair
        .hub
        .serve("GET", "/api/sync/cold-v2", &auth, &[], true, ms);
    assert_eq!(offered.status, 200);
    let offer = parse(&offered.body)?;
    let remote: ColdCut = serde_json::from_value(offer["cut"].clone())?;
    let fingerprint = remote.id()?;
    let index: Blob = serde_json::from_value(offer["blob"].clone())?;
    let mut offset = 0;
    while offset < index.bytes.0 as u64 {
        let frame = pair.hub.serve(
            "GET",
            &format!("/api/sync/cold-v2?cut={fingerprint}&offset={offset}"),
            &auth,
            &[],
            true,
            ms,
        );
        assert_eq!(frame.status, 200);
        let next = receiver.receive_part(&fingerprint, &index, Some((offset, &frame.body)))?;
        assert!(next > offset);
        offset = next;
    }
    let key = decode(text(&recipient, "hubSigningKey"))?;
    let before = receiver.generation();
    let attempt = |approval| {
        receiver.install_stream(
            &remote,
            Anchor {
                epoch,
                hub: &source.device_id,
                generation: text(&recipient["maintenance"], "memberGeneration"),
                key: &key,
            },
            receiver.sync_object(&index)?,
            1 << 24,
            Some(&|_| Err(MISSING)),
            approval,
        )
    };
    let recheck = || {
        assert!(receiver.inner.try_lock().is_ok());
        Ok(std::time::Instant::now())
    };
    let revoked = WriteApproval {
        remote: &recheck,
        current: &|| Err(Error("device_revoked")),
        order: None,
    };
    assert_eq!(attempt(Some(revoked)), Err(Error("device_revoked")));
    assert_eq!(receiver.generation(), before);
    attempt(None)?;
    assert_eq!(receiver.watermark(epoch)?.2, remote.latest_seq.0);
    let receiver = Root::open(
        &pair._dir.path().join("archive-import"),
        Intent::Join {
            space: &source.space_id,
            device: &id()?,
        },
        proof.clone(),
    )?;
    let recipient = super::windows::open_peer(&receiver, &pair.hub, epoch, &pair.account, ms)?;
    let path = pair._dir.path().join("archive-import");
    let mut wire = Vec::new();
    let cut = pair
        .hub
        .cold_pack(text(&recipient, "lease"), ms, &mut wire)?;
    let key = decode(text(&recipient, "hubSigningKey"))?;
    receiver.install_cold(
        &cut,
        Anchor {
            epoch,
            hub: &source.device_id,
            generation: text(&recipient["maintenance"], "memberGeneration"),
            key: &key,
        },
        &wire[..],
        1 << 24,
    )?;
    drop(receiver);
    let reopened = Root::open(
        &path,
        Intent::Resume {
            expected: &source.space_id,
        },
        proof,
    )?;
    assert_eq!(reopened.watermark(epoch)?.2, cut.latest_seq.0);
    let stores = reopened.inner.lock().unwrap();
    for item in items {
        let object: String = stores.db[1].query_row(
            "SELECT object_id FROM managed_file_versions WHERE request_id=?",
            [item.request_id],
            |row| row.get(0),
        )?;
        assert_eq!(
            database::payload(&stores.db[1], &object)?,
            Some(item.content)
        );
    }
    recovery::closure(&stores.path, &stores.db[1], &stores.g)
}

#[test]
fn pull_pages_respect_json_bytes_and_values() -> Result<()> {
    let pair = Pair::new()?;
    pair.handshake()?;
    let client = pair.handshake()?;
    let lease = text(&client, "lease");
    {
        let stores = pair.root.inner.lock().unwrap();
        let db = &stores.db[1];
        for seq in 1..=8 {
            let entry = if seq <= 4 {
                json!({"seq":seq,"values":vec![0;20000]})
            } else {
                json!({"seq":seq,"payload":"a".repeat(740000)})
            };
            db.execute(
                "INSERT INTO hub_sync_log VALUES(?,?,?,?,1,?)",
                params![seq, stores.g.device_id, id()?, encode(&entry)?, now()],
            )?;
        }
        db.execute("INSERT OR REPLACE INTO sync_cursor(space_id,epoch,visible_seq,latest_seq) VALUES(?,?,8,8)",params![stores.g.space_id,pair.epoch])?;
    }
    let mut after = 0;
    let mut pages = 0;
    while after < 8 {
        let raw = pair.hub.pull(lease, Sequence(after), 32, now() * 1000)?;
        let page = wire::decode_value(&encode(&raw)?).unwrap();
        for item in page["entries"].as_array().unwrap() {
            after += 1;
            assert_eq!(item["seq"], after);
        }
        assert_eq!(page["nextAfterSeq"], after.to_string());
        assert_eq!(page["hasMore"], after < 8);
        pages += 1;
        assert!(pages <= 8);
    }
    assert!(pages >= 3);
    Ok(())
}

#[test]
fn expired_write_approval_rolls_back_before_retry() -> Result<()> {
    let pair = Pair::new()?;
    pair.handshake()?;
    let client = pair.handshake()?;
    let lease = text(&client, "lease");
    let at = now() * 1000;
    let mut items = Vec::new();
    for _ in 0..2 {
        let unit = pair.client.enqueue(
            &pair.epoch,
            &pair.generation,
            &id()?,
            vec![edit(&id()?, "sample", vec![])],
        )?;
        items.push(encode(&unit)?);
    }
    let requests = items.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let checks = std::cell::Cell::new(0);
    let verify = || {
        checks.set(checks.get() + 1);
        if checks.get() == 2 {
            std::thread::sleep(std::time::Duration::from_millis(105));
        }
        Ok(())
    };
    let order = std::sync::Mutex::new(());
    let approval = WriteApproval {
        remote: &|| Ok(std::time::Instant::now()),
        order: Some(&order),
        current: &verify,
    };
    let initial = pair.root.watermark(&pair.epoch)?;
    let aged = WriteApproval {
        remote: &|| Ok(std::time::Instant::now() - Duration::from_millis(105)),
        current: &|| Ok(()),
        order: Some(&order),
    };
    assert_eq!(
        pair.hub.push_checked(lease, &requests, at, aged),
        Err(Error("sync_switch_pending"))
    );
    assert_eq!(pair.root.watermark(&pair.epoch)?, initial);
    assert_eq!(
        pair.hub.push_checked(lease, &requests, at, approval),
        Err(Error("sync_switch_pending"))
    );
    assert_eq!(pair.root.watermark(&pair.epoch)?, initial);
    let receipts = pair
        .hub
        .push_checked(lease, &requests, now() * 1000, approval)?;
    assert_eq!(receipts.len(), 2);
    assert_eq!(pair.root.watermark(&pair.epoch)?.0, initial.0 + 2);
    Ok(())
}

#[test]
fn reference_resilience_in_live_cold_and_restored_spaces() -> Result<()> {
    use catalog::tests::{
        call,
        services::{service_fixture, view_call},
    };
    let _fixture = service_fixture();
    let pair = Pair::new()?;
    pair.handshake()?;
    let welcome = pair.handshake()?;
    let epoch = &pair.epoch;
    let source = pair.root.generation();
    let open_host = |root: Arc<Root>, name: &str| -> Result<Arc<catalog::Host>> {
        let settings = pair._dir.path().join(name);
        fs::create_dir(&settings)?;
        let packages = catalog::builtin_packages()?
            .into_iter()
            .filter(|p| matches!(p.key(), "notes" | "tasks"))
            .collect();
        catalog::Host::new(
            root,
            catalog::Options {
                settings,
                installation: id()?,
                backend: "android".into(),
                frontend: "mobile".into(),
                capabilities: vec![],
                platform: None,
                force_safe: false,
            },
            packages,
        )
    };
    let host = open_host(pair.root.clone(), "writer")?;
    let api = host.api();
    let view = |plugin: &str| {
        call(
            &api,
            "platform.views.open",
            json!({"mount":"mobilePrimary","pluginKey":plugin,"viewKey":"main","dialogs":true}),
        )
    };
    let notes = view("notes");
    let tasks = view("tasks");
    let file = id()?;
    view_call(
        &api,
        &notes,
        "notes/create",
        json!({"requestId":id()?,"noteId":file,"title":"Source","body":"Article","tags":[]}),
    )?;
    let target = id()?;
    let relation = id()?;
    let create_task = |task: &str, link: Option<Value>| -> Result<()> {
        let mut input = json!({"taskId":task,"requestId":id()?,"values":{"title":"Review","statusKey":"open","sortKey":1,"priorityKey":null,"startAt":null,"dueAt":null}});
        if let Some(link) = link {
            input["source"] = link;
        }
        view_call(&api, &tasks, "tasks/create", input)?;
        Ok(())
    };
    create_task(
        &target,
        Some(json!({"provider":"notes","sourceKey":"note","entityId":file,"relationId":relation})),
    )?;
    let later = id()?;
    create_task(&later, None)?;
    host.close();
    let read = |root: &Root| -> Result<Value> {
        let session = root.record_session("tasks", &id()?, true, false, &Writer)?;
        let row = session.execute(
            "data.get",
            &encode(&json!({"typeKey":"source-reference","entityId":relation}))?,
        )?;
        assert_eq!(row["sourceId"], file);
        assert_eq!(row["targetId"], target);
        session.execute(
            "data.get",
            &encode(&json!({"typeKey":"task","entityId":later}))?,
        )?;
        Ok(row)
    };
    let (_, lease) = pair.hub.local_publication(now() * 1000)?;
    for _ in 0..16 {
        if pair.hub.consume_local(&lease, &|| Ok(()), now() * 1000)? == 0 {
            break;
        }
    }
    let key = pair.root.signing_identity()?.verifying_key().to_bytes();
    let authors = BTreeMap::from([(source.device_id.clone(), key.to_vec())]);
    let page = pair
        .hub
        .pull(text(&welcome, "lease"), Sequence(0), 32, now() * 1000)?;
    for entry in page["entries"].as_array().ok_or(BAD)? {
        for committed in entry["units"].as_array().ok_or(BAD)? {
            let unit: Unit = serde_json::from_value(committed["original"].clone())?;
            for blob in unit.changes.iter().flat_map(|change| &change.blobs) {
                pair.client
                    .store_sync_object(blob, pair.root.sync_object(blob)?)?;
            }
        }
    }
    let peer = open_host(pair.client.clone(), "reader")?;
    pair.client.apply_page(epoch, &page, &authors)?;
    let expected = read(&pair.root)?;
    assert_eq!(read(&pair.client)?, expected);
    let mut candidate = pair.root.entity("tasks", "source-reference", &relation)?;
    let fresh = id()?;
    candidate["fields"]["relationId"]["value"] = json!(fresh);
    candidate["fields"]["targetId"]["value"] = json!(later);
    let replay = |row: &Value| -> Result<()> {
        let stores = pair.client.inner.lock().unwrap();
        let tx = stores.db[1].unchecked_transaction()?;
        let result =
            records::apply_replica(&tx, &mut None, "tasks", "source-reference", &fresh, row);
        tx.rollback()?;
        result
    };
    replay(&candidate)?;
    let mut redirect = candidate.clone();
    redirect["fields"]["relationId"]["value"] = json!(relation);
    redirect["fields"]["revision"]["value"] = json!(2);
    {
        let stores = pair.client.inner.lock().unwrap();
        let tx = stores.db[1].unchecked_transaction()?;
        assert!(
            records::apply_replica(
                &tx,
                &mut None,
                "tasks",
                "source-reference",
                &relation,
                &redirect
            )
            .is_err()
        );
        tx.rollback()?;
    }
    for (field, value) in [
        ("targetId", file.as_str()),
        ("targetDomainKey", "notes"),
        ("targetEntityTypeKey", "other"),
        ("sourceProvider", "tasks"),
        ("sourceDomainKey", "other"),
        ("sourceKind", "other"),
        ("sourceKey", "bad/key"),
        ("sourceId", later.as_str()),
        ("relationTypeKey", "other"),
    ] {
        let mut forged = candidate.clone();
        forged["fields"][field]["value"] = json!(value);
        assert!(replay(&forged).is_err(), "{field}");
    }
    peer.close();
    let high = pair.root.watermark(epoch)?.0;
    assert!(high > 0);
    assert_eq!(pair.client.watermark(epoch)?.2, high);
    let proof = Arc::new(crate::workspace::tests::Proof::default());
    let receiver = Root::open(
        &pair._dir.path().join("cold"),
        Intent::Join {
            space: &source.space_id,
            device: &id()?,
        },
        proof.clone(),
    )?;
    let ms = now() * 1000;
    let third = super::windows::open_peer(&receiver, &pair.hub, epoch, &pair.account, ms)?;
    let mut pack = Vec::new();
    let cut = pair.hub.cold_pack(text(&third, "lease"), ms, &mut pack)?;
    receiver.install_cold(
        &cut,
        Anchor {
            epoch,
            hub: &source.device_id,
            generation: text(&third["maintenance"], "memberGeneration"),
            key: &key,
        },
        &pack[..],
        1 << 25,
    )?;
    assert_eq!(read(&receiver)?, expected);
    assert_eq!(receiver.watermark(epoch)?.2, high);
    let archive = pair._dir.path().join("space.zip");
    let restored = pair._dir.path().join("restored");
    receiver.create_backup(&archive)?;
    receiver.prepare_restore(&archive, &restored)?;
    drop(receiver);
    let restored = Root::open(
        &restored,
        Intent::Resume {
            expected: &source.space_id,
        },
        proof,
    )?;
    assert_eq!(read(&restored)?, expected);
    assert_eq!(restored.watermark(epoch)?.2, high);
    Ok(())
}

#[test]
fn local_publication_keeps_the_latest_edit_while_older_echoes_drain() -> Result<()> {
    let pair = Pair::new()?;
    pair.handshake()?;
    pair.handshake()?;
    let session = pair
        .root
        .record_session("notes", &id()?, true, true, &Writer)?;
    let entity = id()?;
    for revision in 0..70 {
        let mut command = json!({"typeKey":"entries","entityId":entity,"requestId":id()?,"values":{"title":revision.to_string()}});
        let operation = if revision == 0 {
            "data.create"
        } else {
            command["expectedRevision"] = json!(revision);
            "data.update"
        };
        session.execute(operation, &encode(&command)?)?;
    }
    let (_, lease) = pair.hub.local_publication(now() * 1000)?;
    let mut published = 0;
    while published < 70 {
        let advanced = pair.hub.consume_local(&lease, &|| Ok(()), now() * 1000)?;
        assert!(advanced > 0);
        published += advanced;
        let value = session.execute(
            "data.get",
            &encode(&json!({"typeKey":"entries","entityId":entity}))?,
        )?;
        assert_eq!(value["title"], "69");
        assert_eq!(value["revision"], 70);
    }
    assert_eq!(published, 70);
    assert!(pair.root.pending_batches(&pair.epoch)?.is_empty());
    Ok(())
}

#[test]
fn packed_history_is_once_only_after_losing_the_consumer() -> Result<()> {
    let pair = Pair::new()?;
    pair.handshake()?;
    pair.handshake()?;
    let epoch = &pair.epoch;
    let session = pair
        .root
        .record_session("notes", &id()?, true, true, &Writer)?;
    let items = (0..32)
        .map(|n| {
            Ok(records::FileImport {
                file_id: id()?,
                request_id: id()?,
                path: format!("imports/hot/{n}.txt"),
                content: format!("queued {n}").into_bytes(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let results = session.import_file_page(&items, &std::sync::atomic::AtomicBool::new(false))?;
    assert!(results.iter().all(Result::is_ok));
    let pending = pair.root.pending_batches(epoch)?;
    assert_eq!(pending.len(), 1);
    let batch: Batch = serde_json::from_slice(&pending[0])?;
    for item in &items {
        assert!(
            batch.units[0]
                .changes
                .iter()
                .any(|change| change.entity_id == item.file_id)
        );
    }
    let path = {
        let stores = pair.root.inner.lock().unwrap();
        assert_eq!(stores.sync_counts(epoch)?["unprepared"], 0);
        stores.g.directory(&stores.path).join("sync.sqlite")
    };
    fs::remove_file(&path)?;
    assert_eq!(pair.root.pending_batches(epoch)?, pending);
    let (_, lease) = pair.hub.local_publication(now() * 1000)?;
    assert_eq!(pair.hub.consume_local(&lease, &|| Ok(()), now() * 1000)?, 1);
    fs::remove_file(&path)?;
    assert!(pair.root.pending_batches(epoch)?.is_empty());
    Ok(())
}

#[test]
fn own_page_advances_to_remote_change_then_idle() -> Result<()> {
    let pair = Pair::new()?;
    pair.handshake()?;
    let peer = pair.handshake()?;
    let epoch = &pair.epoch;
    let ms = now() * 1000;
    let (generation, primary) = pair.hub.local_publication(ms)?;
    let lease = text(&peer, "lease");
    let authors = [&pair.root, &pair.client]
        .into_iter()
        .map(|r| {
            Ok((
                r.generation().device_id,
                r.signing_identity()?.verifying_key().to_bytes().to_vec(),
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    for _ in 0..32 {
        let batch = pair.client.enqueue(
            epoch,
            &pair.generation,
            &id()?,
            vec![edit(&id()?, "self", vec![])],
        )?;
        let replies = pair.hub.push(lease, &[&encode(&batch)?], ms)?;
        pair.client.acknowledge(epoch, &replies[0])?;
    }
    let key = id()?;
    let batch = pair.root.enqueue(
        epoch,
        &generation,
        &id()?,
        vec![edit(&key, "remote", vec![])],
    )?;
    pair.hub.push(&primary, &[&encode(&batch)?], ms)?;
    pair.hub.local_publication(ms + 31 * 86400 * 1000)?;
    assert_eq!(pair.root.watermark(epoch)?.1, 32);
    for expected in [32, 33, 33] {
        let page = pair
            .hub
            .pull(lease, Sequence(pair.client.fetch_after(epoch)?), 32, ms)?;
        pair.client.receive_window(epoch, &page, &authors)?;
        assert_eq!(pair.client.watermark(epoch)?.2, expected);
    }
    assert_eq!(
        pair.client.entity("content", "entry", &key)?["revision"],
        "1"
    );
    let cut = pair.root.inner.lock().unwrap().verified_cut(epoch)?;
    pair.hub.local_publication(ms + 31 * 86400 * 1000)?;
    assert_eq!(pair.root.watermark(epoch)?.1, 33);
    let stores = pair.root.inner.lock().unwrap();
    assert_eq!(stores.verified_cut(epoch)?, cut);
    assert_eq!(stores.db[1].execute("DELETE FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type='cold-log' AND entity_id=printf('%020d',2)",[epoch])?,1);
    assert_eq!(stores.verified_cut(epoch), Err(MISSING));
    Ok(())
}

#[test]
fn local_hub_decision_and_queue_receipt_share_the_same_commit() -> Result<()> {
    let pair = Pair::new()?;
    pair.handshake()?;
    pair.handshake()?;
    let (_, lease) = pair.hub.local_publication(now() * 1000)?;
    let binding = pair.root.inner.lock().unwrap().sync_binding()?;
    assert!(pair.root.stage_workbench_baseline(&binding, &Value::Null)?);
    let queued = pair.root.pending_batches(&pair.epoch)?;
    assert!(!queued.is_empty());
    let batch: Batch = serde_json::from_slice(&queued[0])?;
    let hash = digest(&queued[0]);
    let states = || -> Result<(String, i64, i64)> {
        let s = pair.root.inner.lock().unwrap();
        Ok(s.db[1].query_row("SELECT q.status,coalesce(q.server_seq,0),coalesce(r.server_seq,0) FROM sync_outbox q LEFT JOIN hub_sync_receipts r ON r.writer_id=? AND r.request_id=q.request_id AND r.body_sha256=q.body_sha256 WHERE q.epoch=? AND q.request_id=? AND q.body_sha256=?",params![s.g.device_id,pair.epoch,batch.request_id,hash],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?)
    };
    let calls = std::cell::Cell::new(0);
    let revoked_before_commit = || {
        calls.set(calls.get() + 1);
        require(calls.get() < 4, DENY)
    };
    assert_eq!(
        pair.hub
            .consume_local(&lease, &revoked_before_commit, now() * 1000),
        Err(DENY)
    );
    assert!(calls.get() >= 4);
    assert_eq!(states()?, ("queued".into(), 0, 0));
    assert_eq!(pair.root.watermark(&pair.epoch)?.0, 0);
    assert!(pair.hub.consume_local(&lease, &|| Ok(()), now() * 1000)? > 0);
    let (status, local, decided) = states()?;
    assert_eq!(status, "terminal");
    assert_eq!(local, decided);
    assert!(local > 0 && pair.root.watermark(&pair.epoch)?.0 >= local);
    Ok(())
}
#[test]
fn hosting_existing_workbench_preserves_space_and_drains_once() -> Result<()> {
    verify_publication(Pair::new()?)
}
pub(super) fn publish_existing(
    dir: tempfile::TempDir,
    proof: Arc<crate::workspace::tests::Proof>,
    root: Arc<Root>,
) -> Result<()> {
    verify_publication(Pair::from_local(dir, proof, root)?)
}
fn verify_publication(pair: Pair) -> Result<()> {
    let identity = pair.root.generation().space_id;
    pair.handshake()?;
    pair.handshake()?;
    let (_, lease) = pair.hub.local_publication(now() * 1000)?;
    let binding = pair.root.inner.lock().unwrap().sync_binding()?;
    let mut batches = 0;
    for _ in 0..128 {
        if !pair.root.stage_workbench_baseline(&binding, &Value::Null)? {
            break;
        }
        batches += pair.root.push_pending(&pair.epoch, |window| {
            for frame in frames(window)? {
                let batch: Batch = serde_json::from_slice(frame)?;
                for blob in batch
                    .units
                    .iter()
                    .flat_map(|unit| &unit.changes)
                    .flat_map(|change| &change.blobs)
                {
                    pair.client
                        .store_sync_object(blob, pair.root.sync_object(blob)?)?;
                }
            }
            Ok(json!({"receipts":pair.hub.push(&lease,&frames(window)?,now()*1000)?}))
        })?;
    }
    assert!(batches > 0);
    assert!(!pair.root.stage_workbench_baseline(&binding, &Value::Null)?);
    assert_eq!(identity, pair.root.generation().space_id);
    let cut = pair.root.inner.lock().unwrap().verified_cut(&pair.epoch)?;
    let page = pair.hub.pull(&lease, Sequence(0), 32, now() * 1000)?;
    let authors = BTreeMap::from([(
        pair.root.generation().device_id,
        pair.root
            .signing_identity()?
            .verifying_key()
            .to_bytes()
            .to_vec(),
    )]);
    pair.client.apply_page(&pair.epoch, &page, &authors)?;
    {
        let replica = pair.client.inner.lock().unwrap();
        recovery::closure(&replica.path, &replica.db[1], &replica.g)?;
    }
    assert_eq!(
        cut,
        pair.client
            .inner
            .lock()
            .unwrap()
            .verified_cut(&pair.epoch)?
    );
    Ok(())
}
#[test]
fn handover_preserves_the_cut_receipt_and_rejects_old_leases() -> Result<()> {
    let pair = Pair::new()?;
    pair.handshake()?;
    let welcome = pair.handshake()?;
    let epoch = &pair.epoch;
    let request = id()?;
    let payload = b"water level chart";
    let object = Blob {
        sha256: digest(payload),
        bytes: Sequence(payload.len() as i64),
    };
    for replica in [&pair.root, &pair.client] {
        replica.store_sync_object(&object, payload.as_slice())?;
    }
    let batch = pair.client.enqueue(
        epoch,
        &pair.generation,
        &request,
        vec![edit(&id()?, "water level", vec![object.clone()])],
    )?;
    let body = encode(&batch)?;
    let lease = text(&welcome, "lease");
    let receipt = pair.hub.push(lease, &[&body], now() * 1000)?.remove(0);
    pair.client.acknowledge(epoch, &receipt)?;
    let page = pair.hub.pull(lease, Sequence(0), 32, now() * 1000)?;
    let device = pair.client.generation().device_id;
    let key = pair
        .client
        .signing_identity()?
        .verifying_key()
        .to_bytes()
        .to_vec();
    let authors = BTreeMap::from([(device.clone(), key)]);
    pair.client.apply_page(epoch, &page, &authors)?;
    let cut = pair.root.inner.lock().unwrap().verified_cut(epoch)?;
    {
        let replica = pair.client.inner.lock().unwrap();
        let file = replica
            .path
            .join("files/.platform/transfers")
            .join(&object.sha256);
        std::fs::remove_file(file)?;
        assert_eq!(replica.verified_cut(epoch), Err(MISSING));
        let missing = replica.missing_history(epoch)?;
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].sha256, object.sha256);
        replica.db[1].execute(
            "UPDATE sync_cursor SET last_applied_seq=0,visible_seq=0 WHERE epoch=?",
            [epoch],
        )?;
        replica.db[1].execute_batch("CREATE TEMP TRIGGER reject_duplicate BEFORE INSERT ON sync_entity_clock BEGIN SELECT RAISE(ABORT,'replayed entity'); END; CREATE TEMP TRIGGER reject_update BEFORE UPDATE ON sync_entity_clock BEGIN SELECT RAISE(ABORT,'reapplied entity'); END;")?;
    }
    assert_eq!(pair.client.apply_page(epoch, &page, &authors), Err(MISSING));
    assert_eq!(pair.client.watermark(epoch)?.2, 0);
    pair.client
        .store_sync_object(&object, pair.root.sync_object(&object)?)?;
    let mut collision = page.clone();
    collision["entries"][0]["units"][0]["kind"] = json!("changed");
    assert_eq!(
        pair.client.apply_page(epoch, &collision, &authors),
        Err(CONFLICT)
    );
    assert_eq!(pair.client.watermark(epoch)?.2, 0);
    assert!(pair.client.apply_page(epoch, &page, &authors)?.is_empty());
    assert_eq!(pair.client.watermark(epoch)?.2, 1);
    let mut stale = page.clone();
    stale["entries"] = json!([]);
    stale["latestSeq"] = json!("0");
    assert_eq!(
        pair.client.apply_page(epoch, &stale, &authors),
        Err(CONFLICT)
    );
    assert_eq!(
        pair.client
            .receive_page(epoch, &stale, &authors, &BTreeSet::new()),
        Err(CONFLICT)
    );
    stale["epoch"] = json!(id()?);
    stale["latestSeq"] = json!("1");
    assert_eq!(
        pair.client.apply_page(epoch, &stale, &authors),
        Err(INVALID)
    );
    assert_eq!(pair.client.watermark(epoch)?.2, 1);
    println!(
        "missing replay object and altered log rejected; exact receipt repaired cursor only; stale sequence and epoch refused"
    );
    let pin = pair.client.hosted_server_key()?;
    {
        let replica = pair.client.inner.lock().unwrap();
        assert_eq!(replica.verified_cut(epoch)?, cut);
        assert_eq!(replica.change_replica_role(epoch, "hub")?, pair.generation);
        replica.db[0].execute("UPDATE app_settings SET value_json=json_set(value_json,'$.role','hub','$.serverKey',?) WHERE setting_key='sync-v1-binding'",[&pin])?;
    }
    let next = SyncHub::with_server_key(
        pair.client.clone(),
        epoch.clone(),
        pair.account.clone(),
        ISSUER.into(),
        keys(),
        pin,
    )?;
    assert!(next.pull(lease, Sequence(0), 32, now() * 1000).is_err());
    let (_, token) = next.local_publication(now() * 1000)?;
    let query = json!({"epoch":epoch,"requestHash":digest(&body),"requestId":request});
    assert_eq!(
        next.receipt(&token, &query, now() * 1000)?["receipt"],
        receipt
    );
    assert_eq!(next.push(&token, &[&body], now() * 1000)?[0], receipt);
    assert_eq!(pair.client.watermark(epoch)?.0, 1);
    Ok(())
}
#[test]
fn maintenance_positions_receipt_and_fences() -> Result<()> {
    let p = Pair::new()?;
    let epoch = &p.epoch;
    let client = &p.client;
    let first = p.handshake()?;
    let mut seal = first["maintenance"].clone();
    assert_eq!(seal["stage"], "sealed");
    let probe = p.probe()?;
    assert_eq!(probe["position"]["positionHash"], seal["sealHash"]);
    seal["decisionId"] = json!(id()?);
    assert!(
        client
            .accept_seal(epoch, &p.hub.server_key(), &seal, &Value::Null, false)
            .is_err()
    );
    let welcome = p.handshake()?;
    assert_eq!(welcome["maintenance"]["stage"], "active");
    assert!(
        client
            .accept_seal(
                epoch,
                &p.hub.server_key(),
                &first["maintenance"],
                &Value::Null,
                false
            )
            .is_err()
    );
    let request = id()?;
    client.enqueue(
        epoch,
        &p.generation,
        &request,
        vec![edit(&id()?, "sample", vec![])],
    )?;
    let sent = client.push_pending(epoch, |window| {
        p.hub
            .push(text(&welcome, "lease"), &frames(window)?, now() * 1000)?;
        Err(UNKNOWN)
    });
    assert_eq!(sent, Err(UNKNOWN));
    assert_eq!(p.probe()?["position"]["requestId"], request);
    let renewed = p.handshake()?;
    assert_eq!(renewed["maintenance"]["receipt"]["requestId"], request);
    assert!(client.pending_batches(epoch)?.is_empty());
    let s = client.inner.lock().unwrap();
    assert!(s.check_sync_write(&id()?).is_err());
    assert_eq!(s.sync_counts(epoch)?["unknown"], 0);
    Ok(())
}
fn broker(host: &catalog::Host, operation: &str, mut v: Value) -> Result<Value> {
    v["context"] = json!(host.context());
    let frame = json!({"format":1,"operationId":format!("platform.sync.maintenance.{operation}"),"id":"maintenance","input":v});
    let response = json!(
        host.api()
            .handle_frame(&Default::default(), &encode(&frame)?)
    );
    assert_eq!(response["ok"], true, "{response}");
    Ok(response["result"].clone())
}
#[test]
fn maintenance_signed_archive_native_round_trip() -> Result<()> {
    let p = Pair::new()?;
    let epoch = &p.epoch;
    let decision = p.retire()?;
    let dir = p._dir.path();
    let source = shared(p.client.clone(), &dir.join("source"))?;
    let dest = shared(p.root.clone(), &dir.join("dest"))?;
    let mut bytes = vec![0; 25 << 20];
    getrandom::fill(&mut bytes).unwrap();
    let blob = Blob {
        sha256: digest(&bytes),
        bytes: Sequence(bytes.len() as i64),
    };
    p.client.store_sync_object(&blob, bytes.as_slice())?;
    {
        let s = p.client.inner.lock().unwrap();
        for (status, seq) in [
            ("terminal", Some(0)),
            ("terminal", Some(2)),
            ("terminal", None),
            ("queued", None),
            ("blocked", None),
            ("sent", None),
        ] {
            let request = id()?;
            let body = encode(
                &json!({"requestId":request,"epoch":epoch,"units":[{"changes":[{"blobs":[blob]}],"fileResolution":{"blob":blob}}]}),
            )?;
            s.db[1].execute("INSERT INTO sync_outbox(request_id,epoch,body,body_sha256,status,server_seq) VALUES(?,?,?,?,?,?)",params![request,epoch,body,digest(&body),status,seq])?;
        }
        s.db[3].execute(
            "INSERT INTO editor_recovery_drafts VALUES('e','d','s','{}',2,1,1)",
            [],
        )?;
        for phase in ["waiting", "delivered"] {
            s.db[3].execute("INSERT INTO plugin_dialog_drafts VALUES(?1,'i','m','w','p','v','d',1,?1,x'7b7d','h',2,1,1)",[phase])?;
        }
    }
    let export = broker(&source, "change", json!({"action":"export"}))?;
    let key = text(&export, "id");
    let size = export["size"].as_u64().unwrap();
    assert!(size > 24 << 20);
    let first = broker(&source, "read", json!({"id":key,"offset":0}))?;
    assert_eq!(first.as_object().unwrap().len(), 2);
    assert_eq!(decode(text(&first, "chunk"))?.len(), 8192);
    assert!(
        p.client
            .inner
            .lock()
            .unwrap()
            .read_difference(key, size)
            .is_err()
    );
    let target = dir.join("difference.zip");
    fs::write(&target, b"prior")?;
    assert!(
        source
            .save_difference(key, &target, |n, _| n < 8192)
            .is_err()
    );
    assert_eq!(fs::read(&target)?, b"prior");
    assert!(
        source
            .save_difference(
                key,
                &dir.join("peer").join(text(&export, "path")),
                |_, _| true
            )
            .is_err()
    );
    let mut sent = 0;
    source.save_difference(key, &target, |n, _| {
        sent = n;
        true
    })?;
    assert_eq!(sent, size);
    let upload = dest.upload_difference(&target, |n, _| {
        sent = n;
        true
    })?;
    assert_eq!(sent, size);
    let uploaded = text(&upload, "id");
    assert_eq!(broker(&dest, "read", json!({}))?["imports"], json!([]));
    let input = json!({"action":"import","id":uploaded,"decisionId":decision});
    let r = broker(&dest, "change", input.clone())?;
    assert_eq!(r["imports"][0]["count"], 7);
    assert_eq!(broker(&dest, "change", input)?, r);
    let s = p.root.inner.lock().unwrap();
    assert_eq!(
        s.db[1].query_row("SELECT count(*) FROM hub_sync_log", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert_eq!(
        fs::read(
            s.path
                .join(format!("files/.platform/sync-differences/{uploaded}.zip"))
        )?,
        fs::read(target)?
    );
    println!("native stream bytes={size} confirmed=7 archive=identical");
    Ok(())
}

#[test]
#[ignore]
fn difference_stream_scale_round_trip() -> Result<()> {
    let p = Pair::new()?;
    let decision = p.retire()?;
    let epoch = &p.epoch;
    let dir = p._dir.path();
    let source = shared(p.client.clone(), &dir.join("source"))?;
    let dest = shared(p.root.clone(), &dir.join("dest"))?;
    let payload_size = 130u64 << 20;
    let large = Blob {
        sha256: reeflat_contract::sha256(std::io::repeat(42).take(payload_size)).unwrap(),
        bytes: Sequence(payload_size as i64),
    };
    p.client
        .store_sync_object(&large, std::io::repeat(42).take(payload_size))?;
    let mut request_bytes = 0usize;
    let mut object_count = 1usize;
    {
        let s = p.client.inner.lock().unwrap();
        let folder = s.path.join("files/.platform/transfers");
        let tx = s.db[1].unchecked_transaction()?;
        let padding = "a".repeat(960 << 10);
        for n in 0..140 {
            let mut refs = vec![large.clone()];
            for i in 0..118 {
                let bytes = (n * 118u64 + i).to_le_bytes();
                let hash = digest(bytes);
                fs::write(folder.join(&hash), bytes)?;
                refs.push(Blob {
                    sha256: hash,
                    bytes: Sequence(8),
                });
                object_count += 1;
            }
            let request = id()?;
            let body = encode(
                &json!({"requestId":request,"epoch":epoch,"units":[{"changes":[{"blobs":refs,"text":padding}]}]}),
            )?;
            request_bytes += body.len();
            tx.execute("INSERT INTO sync_outbox(request_id,epoch,body,body_sha256,status) VALUES(?,?,?,?,'queued')",params![request,epoch,body,digest(&body)])?;
        }
        tx.commit()?;
    }
    assert!(request_bytes > 128 << 20 && object_count > 16385);
    let export = broker(&source, "change", json!({"action":"export"}))?;
    let bytes = export["size"].as_u64().unwrap();
    assert!(bytes > 256 << 20);
    let target = dir.join("portable.zip");
    source.save_difference(text(&export, "id"), &target, |_, _| true)?;
    let upload = dest.upload_difference(&target, |_, _| true)?;
    let command = json!({"action":"import","id":upload["id"],"decisionId":decision});
    let reviewed = broker(&dest, "change", command)?;
    assert_eq!(reviewed["imports"][0]["count"], 140);
    let s = p.root.inner.lock().unwrap();
    let path = s.path.join(format!(
        "files/.platform/sync-differences/{}.zip",
        text(&upload, "id")
    ));
    assert_eq!(recovery::hash_file(&target)?, recovery::hash_file(&path)?);
    let rows=s.db[1].query_row("SELECT count(*) FROM plugin_metadata WHERE plugin_key='platform' AND setting_key LIKE 'sync-return:%'",[],|r|r.get::<_,usize>(0))?;
    assert_eq!(rows, 140);
    eprintln!(
        "offline-difference-stream-v2 archiveBytes={bytes} requestBytes={request_bytes} objects={object_count} verifiedRequests={rows} rehash=true"
    );
    Ok(())
}

#[test]
fn maintenance_rejects_invalid_returns_and_retries_after_move() -> Result<()> {
    use zip::{ZipWriter, write::SimpleFileOptions};
    let p = Pair::new()?;
    let epoch = &p.epoch;
    let decision = p.retire()?;
    let s = p.root.inner.lock().unwrap();
    let device = p.client.generation().device_id;
    let signing = p.client.signing_identity()?;
    let request = id()?;
    let hash = digest(b"abc");
    let archive = |fault: &str| -> Result<Vec<u8>> {
        let raw = encode(
            &json!({"requestId":request,"epoch":epoch,"units":[{"changes":[{"blobs":[{"sha256":hash,"bytes":"3"}]}]}],"extra":fault=="collision"}),
        )?;
        let mut index = serde_json::to_vec(
            &json!({"request":{"id":request,"status":"queued","sequence":null,"original":STANDARD.encode(&raw)}}),
        )?;
        index.push(b'\n');
        if fault == "duplicate_request" {
            index.extend_from_within(..);
        }
        let mut header = json!({"format":"offline-difference-stream-v2","spaceId":s.g.space_id,"epoch":epoch,"deviceId":device,"decisionId":decision,"after":"0",
            "indexSha256":digest(&index),"indexBytes":index.len(),"counts":{"requestBytes":raw.len(),"requests":1,"drafts":0,"objects":1,"objectBytes":3}});
        match fault {
            "wrong_space" => header["spaceId"] = json!(id()?),
            "wrong_epoch" => header["epoch"] = json!(id()?),
            "wrong_decision" => header["decisionId"] = json!(id()?),
            "missing_ref" => header["counts"]["objects"] = json!(0),
            "unsupported" => header["format"] = json!("unknown"),
            _ => {}
        }
        let mut sig = signing
            .sign(
                format!(
                    "reeflat-workspace-sync:2:offline-difference-stream-v2\n{}",
                    digest(serde_json::to_vec(&header)?)
                )
                .as_bytes(),
            )
            .to_bytes();
        if fault == "signature" {
            sig[0] ^= 1;
        }
        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .large_file(true);
        zip.start_file("difference_payload.bin", options)?;
        if fault != "missing" {
            zip.write_all(if fault == "tampered" { b"bad" } else { b"abc" })?;
        }
        if fault == "duplicate" {
            zip.write_all(b"abc")?;
        }
        zip.start_file("difference_requests.ndjson", options)?;
        if fault == "tampered_request" {
            index[2] ^= 1;
        }
        zip.write_all(&index)?;
        zip.start_file("difference_seal.json", options)?;
        zip.write_all(&serde_json::to_vec(
            &json!({"header":header,"signature":STANDARD.encode(sig)}),
        )?)?;
        let mut bytes = zip.finish()?.into_inner();
        if fault == "missing_tail" {
            bytes.truncate(bytes.len() - 40);
        }
        Ok(bytes)
    };
    let upload = |fault: &str| -> Result<String> {
        let bytes = archive(fault)?;
        Ok(text(&s.upload_difference(epoch, "", 0, &bytes)?, "id").to_owned())
    };
    for n in [0, 8193] {
        assert!(s.upload_difference(epoch, "", 0, &vec![0; n]).is_err());
    }
    assert!(s.upload_difference(epoch, "", 1, b"x").is_err());
    let block = s.upload_difference(epoch, "", 0, &[1; 8192])?;
    let key = text(&block, "id");
    for offset in [0, 8191, 8193, 256 << 20, u64::MAX] {
        assert!(s.upload_difference(epoch, key, offset, b"x").is_err());
    }
    assert_eq!(s.upload_difference(epoch, key, 8192, b"x")?["offset"], 8193);
    for fault in [
        "signature",
        "wrong_space",
        "wrong_epoch",
        "wrong_decision",
        "missing_ref",
        "unsupported",
        "tampered_request",
        "missing_tail",
        "duplicate_request",
        "missing",
        "duplicate",
        "tampered",
    ] {
        let bad = upload(fault)?;
        assert!(
            s.import_difference(epoch, &decision, &bad).is_err(),
            "{fault}"
        );
    }
    let key = upload("")?;
    let db = &s.db[1];
    let name = format!("sync-maintenance:{epoch}");
    let change = |field: &str, value: &str| -> Result<()> {
        db.execute(
            "UPDATE plugin_metadata SET value=json_set(value,?,?) WHERE setting_key=?",
            params![format!("$.members[0].{field}"), value, name],
        )?;
        Ok(())
    };
    change("generation", &id()?)?;
    assert!(s.import_difference(epoch, &decision, &key).is_err());
    change("generation", &p.generation)?;
    change("state", "confirmed")?;
    assert!(s.import_difference(epoch, &decision, &key).is_err());
    change("state", "retired")?;
    let revoke = |flag: &str| -> Result<()> {
        s.db[0].execute("UPDATE app_settings SET value_json=json_set(value_json,'$.revoked',json(?)) WHERE scope=? AND setting_key=?",params![flag,format!("sync-v1-members:{epoch}"),device])?;
        Ok(())
    };
    revoke("true")?;
    assert!(s.import_difference(epoch, &decision, &key).is_err());
    revoke("false")?;
    assert_eq!(
        s.maintenance_review(&s.sync_binding()?, true)?["imports"],
        json!([])
    );
    let fail = "CREATE TEMP TRIGGER fail_decision BEFORE INSERT ON plugin_metadata WHEN NEW.setting_key LIKE 'sync-maintenance:%' BEGIN SELECT RAISE(ABORT,'commit'); END";
    db.execute_batch(fail)?;
    assert!(s.import_difference(epoch, &decision, &key).is_err());
    assert!(
        s.path
            .join(format!("files/.platform/sync-differences/{key}.zip"))
            .is_file()
    );
    db.execute_batch("DROP TRIGGER fail_decision")?;
    s.import_difference(epoch, &decision, &key)?;
    s.import_difference(epoch, &decision, &upload("")?)?;
    assert_eq!(
        s.import_difference(epoch, &decision, &upload("collision")?),
        Err(CONFLICT)
    );
    let imports = s.maintenance_review(&s.sync_binding()?, true)?["imports"].clone();
    assert_eq!(imports.as_array().unwrap().len(), 1);
    assert_eq!(imports[0]["count"], 1);
    Ok(())
}

#[test]
fn local_queue_does_not_block_independent_incoming_changes() -> Result<()> {
    let pair = Pair::new()?;
    pair.handshake()?;
    let welcome = pair.handshake()?;
    let epoch = &pair.epoch;
    let (member, bearer) = pair.hub.local_publication(now() * 1000)?;
    let remote_id = id()?;
    let update = pair.root.enqueue(
        epoch,
        &member,
        &id()?,
        vec![edit(&remote_id, "received", vec![])],
    )?;
    pair.hub.push(&bearer, &[&encode(&update)?], now() * 1000)?;
    let session = pair
        .client
        .record_session("notes", &id()?, true, true, &Writer)?;
    let local_id = id()?;
    for index in 0..48 {
        let key = if index == 47 { local_id.clone() } else { id()? };
        session.execute("data.create",&encode(&json!({"typeKey":"entries","entityId":key,"requestId":id()?,"values":{"title":"current"}}))?)?;
    }
    let page = pair
        .hub
        .pull(text(&welcome, "lease"), Sequence(0), 32, now() * 1000)?;
    let authors = BTreeMap::from([(
        pair.root.generation().device_id,
        pair.root
            .signing_identity()?
            .verifying_key()
            .to_bytes()
            .to_vec(),
    )]);
    pair.client.receive_window(epoch, &page, &authors)?;
    assert_eq!(
        pair.client.entity("content", "entry", &remote_id)?["revision"],
        "1"
    );
    assert_eq!(pair.client.watermark(epoch)?.2, 1);
    assert!(
        pair.client.inner.lock().unwrap().sync_counts(epoch)?["unprepared"]
            .as_i64()
            .ok_or(BAD)?
            > 0
    );
    let record = session.execute(
        "data.get",
        &encode(&json!({"typeKey":"entries","entityId":local_id}))?,
    )?;
    assert_eq!(record["title"], "current");
    Ok(())
}

#[test]
fn history_consumer_preserves_independent_receipts_and_parent_order() -> Result<()> {
    let pair = Pair::new()?;
    pair.handshake()?;
    pair.handshake()?;
    let session = pair
        .root
        .record_session("notes", &id()?, true, true, &Writer)?;
    let first = id()?;
    let mut requests = Vec::new();
    for entity in [first.clone(), id()?, id()?, id()?] {
        let request = id()?;
        session.execute("data.create",&encode(&json!({"requestId":request,"typeKey":"entries","entityId":entity,"values":{"title":"first"}}))?)?;
        requests.push(request);
    }
    let update = id()?;
    session.execute("data.update",&encode(&json!({"requestId":update,"typeKey":"entries","entityId":first,"expectedRevision":1,"values":{"title":"next"}}))?)?;
    requests.push(update);
    let raw = pair.root.pending_batches(&pair.epoch)?;
    assert_eq!(pair.root.pending_batches(&pair.epoch)?, raw);
    let batches = raw
        .iter()
        .map(|body| serde_json::from_slice::<Batch>(body))
        .collect::<serde_json::Result<Vec<_>>>()?;
    assert_eq!(
        batches
            .iter()
            .map(|b| b.request_id.clone())
            .collect::<Vec<_>>(),
        requests
    );
    let parent = &batches[0].units[0].transaction.id;
    assert!(
        batches[4].units[0]
            .transaction
            .dependencies
            .iter()
            .any(|d| d.head == *parent)
    );
    Ok(())
}
#[test]
fn history_consumer_rebuilds_after_missing_cursor_and_corruption() -> Result<()> {
    struct SigningFault {
        proof: Arc<crate::workspace::tests::Proof>,
        fail: std::sync::atomic::AtomicBool,
    }
    impl SecretProtector for SigningFault {
        fn kind(&self) -> &str {
            self.proof.kind()
        }
        fn protect(&self, scope: &str, plain: &[u8]) -> Result<Vec<u8>> {
            self.proof.protect(scope, plain)
        }
        fn unprotect(&self, scope: &str, sealed: &[u8]) -> Result<Vec<u8>> {
            if scope.starts_with("sync-signing:")
                && self.fail.load(std::sync::atomic::Ordering::Acquire)
            {
                return Err(DENY);
            }
            self.proof.unprotect(scope, sealed)
        }
    }
    let dir = tempfile::tempdir()?;
    let proof = Arc::new(crate::workspace::tests::Proof::default());
    let fault = Arc::new(SigningFault {
        proof: proof.clone(),
        fail: std::sync::atomic::AtomicBool::new(false),
    });
    let root = Arc::new(Root::open(
        &dir.path().join("active"),
        Intent::Create,
        fault.clone(),
    )?);
    let pair = Pair::from_local(dir, proof, root)?;
    let session = pair
        .root
        .record_session("notes", &id()?, true, true, &Writer)?;
    let entity = id()?;
    let requests = [id()?, id()?, id()?, id()?];
    let put = |index: usize, value: &str| -> Result<Value> {
        let mut cmd = json!({"requestId":requests[index],"typeKey":"entries","entityId":entity,"values":{"title":value}});
        if index > 0 {
            cmd["expectedRevision"] = json!(index);
        }
        session.execute(
            if index == 0 {
                "data.create"
            } else {
                "data.update"
            },
            &encode(&cmd)?,
        )
    };
    let path = {
        let stores = pair.root.inner.lock().unwrap();
        stores.g.directory(&stores.path).join("sync.sqlite")
    };
    for (index, value) in ["A", "B", "A"].into_iter().enumerate() {
        put(index, value)?;
    }
    assert!(!present(&path)?);
    {
        let stores = pair.root.inner.lock().unwrap();
        assert!(
            !stores.db[1]
                .prepare("SELECT 1 FROM sync_outbox WHERE request_id IN (?,?,?)")?
                .exists(params![requests[0], requests[1], requests[2]])?
        );
        assert_eq!(stores.sync_counts(&pair.epoch)?["unprepared"], 3);
    }
    pair.handshake()?;
    pair.handshake()?;
    let queued = pair.root.pending_batches(&pair.epoch)?;
    let batches = queued
        .iter()
        .map(|raw| serde_json::from_slice::<Batch>(raw))
        .collect::<serde_json::Result<Vec<_>>>()?;
    assert_eq!(batches.len(), 3);
    let mut parent = String::new();
    for (index, batch) in batches.iter().enumerate() {
        let unit = &batch.units[0];
        assert_eq!(batch.request_id, requests[index]);
        let change = unit
            .changes
            .iter()
            .find(|c| c.entity_id == entity && c.domain == "notes")
            .ok_or(BAD)?;
        assert_eq!(
            change.fields["title"].value,
            if index == 1 { "B" } else { "A" }
        );
        let dependency = unit
            .transaction
            .dependencies
            .iter()
            .find(|d| d.key == format!("{}:{}/{}", change.domain, change.kind, change.entity_id))
            .ok_or(BAD)?;
        assert_eq!(dependency.head, parent);
        parent = unit.transaction.id.clone();
    }
    assert!(present(&path)?);
    fs::remove_file(&path)?;
    assert_eq!(pair.root.pending_batches(&pair.epoch)?, queued);
    fault.fail.store(true, std::sync::atomic::Ordering::Release);
    put(3, "C")?;
    assert_eq!(pair.root.pending_batches(&pair.epoch).err(), Some(DENY));
    fault
        .fail
        .store(false, std::sync::atomic::Ordering::Release);
    fs::write(&path, b"corrupt derived state")?;
    let file = id()?;
    let file_request = id()?;
    session.execute("files.write",&encode(&json!({"fileId":file,"requestId":file_request,"expectedRevision":0,"text":"saved while consumer is unavailable"}))?)?;
    let file_revision = session.execute("files.read", &encode(&json!({"fileId":file}))?)?;
    assert_eq!(
        file_revision["contentBase64"],
        STANDARD.encode("saved while consumer is unavailable")
    );
    assert!(pair.root.pending_batches(&pair.epoch).is_err());
    fs::remove_file(&path)?;
    let all = pair.root.pending_batches(&pair.epoch)?;
    assert_eq!(&all[..3], queued.as_slice());
    assert_eq!(all.len(), 5);
    {
        let stores = pair.root.inner.lock().unwrap();
        let counts = stores.sync_counts(&pair.epoch)?;
        assert_eq!(counts["pending"], 5);
        assert_eq!(counts["unprepared"], 0);
        assert_eq!(
            stores.db[1].query_row(
                "SELECT count(*) FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND type='prepared-commit'",
                [],
                |row| row.get::<_, i64>(0),
            )?,
            5
        );
    }
    let (_, lease) = pair.hub.local_publication(now() * 1000)?;
    assert_eq!(pair.hub.consume_local(&lease, &|| Ok(()), now() * 1000)?, 5);
    assert!(pair.root.pending_batches(&pair.epoch)?.is_empty());
    let stored = session.execute(
        "data.get",
        &encode(&json!({"entityId":entity,"typeKey":"entries"}))?,
    )?;
    assert_eq!(stored["revision"], 4);
    let stores = pair.root.inner.lock().unwrap();
    assert_eq!(
        stores.db[1].query_row(
            "SELECT count(*) FROM sync_outbox WHERE epoch=? AND status='terminal'",
            [&pair.epoch],
            |r| r.get::<_, i64>(0)
        )?,
        5
    );
    Ok(())
}

#[test]
fn all_local_operations_survive_deleted_corrupt_and_readonly_sync_state() -> Result<()> {
    for fault in ["deleted", "corrupt", "readonly"] {
        let (parent, proof, root) = crate::workspace::tests::create()?;
        let pair = Pair::from_local(parent, proof.clone(), Arc::new(root))?;
        pair.handshake()?;
        assert_eq!(pair.handshake()?["maintenance"]["stage"], "active");
        let root = pair.client.clone();
        let g = root.generation();
        let path = pair._dir.path().join("peer");
        let sidecar = g.directory(&path).join("sync.sqlite");
        let installation = id()?;
        let existing = id()?;
        let branch = id()?;
        {
            let session = root.record_session("notes", &installation, true, true, &Writer)?;
            let saved=session.execute("files.write",&encode(&json!({"fileId":existing,"requestId":id()?,"expectedRevision":0,"text":"existing branch body"}))?)?;
            let reference = json!({"baseSha256":saved["contentHash"],"sha256":saved["contentHash"],"bytes":"20"});
            let conflict = json!({"id":id()?,"requestId":branch,"kind":"field","baseRevision":"1","current":{},"incoming":{"body":{"value":reference,"base":null,"clock":{}}},"blobs":[]});
            let stores = root.inner.lock().unwrap();
            stores.db[1].execute("INSERT INTO sync_entity_clock VALUES('platform','managed-file',?,1,0,NULL,x'7b7d',x'7b7d',x'5b5d',?)",params![existing,encode(&[conflict])?])?;
        }
        assert_eq!(root.pending_batches(&pair.epoch)?.len(), 1);
        let original = sidecar.metadata()?.permissions();
        match fault {
            "deleted" => fs::remove_file(&sidecar)?,
            "corrupt" => fs::write(&sidecar, b"invalid derived database")?,
            "readonly" => {
                let mut permissions = original.clone();
                permissions.set_readonly(true);
                fs::set_permissions(&sidecar, permissions)?;
            }
            _ => unreachable!(),
        }
        let before = if present(&sidecar)? {
            Some(recovery::hash_file(&sidecar)?)
        } else {
            None
        };
        drop(root);
        drop(pair.client);
        let root = Root::open(
            &path,
            Intent::Resume {
                expected: &g.space_id,
            },
            proof.clone(),
        )?;
        assert_eq!(root.generation(), g);
        {
            let session = root.record_session("notes", &installation, true, true, &Writer)?;
            let call = |op: &str, input: Value| -> Result<Value> {
                let result = session.execute(op, &encode(&input)?);
                assert!(result.is_ok(), "{fault} {op}: {result:?}");
                result
            };
            assert_eq!(
                call("files.read", json!({"fileId":existing}))?["contentBase64"],
                STANDARD.encode("existing branch body")
            );
            let note = id()?;
            let record = id()?;
            call(
                "data.create",
                json!({"requestId":id()?,"typeKey":"entries","entityId":record,"values":{"title":"created"}}),
            )?;
            call(
                "files.write",
                json!({"fileId":note,"requestId":id()?,"expectedRevision":0,"text":"first draft"}),
            )?;
            call(
                "data.update",
                json!({"requestId":id()?,"typeKey":"entries","entityId":record,"expectedRevision":1,"values":{"title":"edited"}}),
            )?;
            call(
                "files.write",
                json!({"fileId":note,"requestId":id()?,"expectedRevision":1,"text":"saved draft"}),
            )?;
            assert_eq!(
                call("files.read", json!({"fileId":note}))?["contentBase64"],
                STANDARD.encode("saved draft")
            );
            let attachment = id()?;
            let version = id()?;
            let object = id()?;
            let bytes = b"attachment content";
            call(
                "data.attachment.write",
                json!({"requestId":id()?,"expectedRevision":0,"manifest":{"attachmentId":attachment,"versionId":version,"objectId":object,"sha256":digest(bytes),"layout":"whole","bytes":bytes.len()},"offset":0,"name":"sample.txt","mime":"text/plain","contentBase64":STANDARD.encode(bytes)}),
            )?;
            let imported = call(
                "data.attachment.read",
                json!({"attachmentId":attachment,"versionId":version,"offset":0}),
            )?;
            assert_eq!(
                digest(
                    STANDARD
                        .decode(text(&imported, "contentBase64"))
                        .map_err(|_| BAD)?
                ),
                digest(bytes)
            );
            let undo =
                call("files.read", json!({"fileId":note,"revision":1}))?["contentBase64"].clone();
            call(
                "files.write",
                json!({"fileId":note,"requestId":id()?,"expectedRevision":2,"contentBase64":undo}),
            )?;
            assert_eq!(
                call("files.read", json!({"fileId":note}))?["contentBase64"],
                STANDARD.encode("first draft")
            );
            assert_eq!(
                call("files.read", json!({"fileId":note,"revision":2}))?["contentBase64"],
                STANDARD.encode("saved draft")
            );
            let list = call("files.conflicts.list", json!({}))?;
            let item = list["items"]
                .as_array()
                .ok_or(BAD)?
                .iter()
                .find(|item| item["fileId"] == existing)
                .ok_or(BAD)?;
            let remote = call(
                "files.conflicts.read",
                json!({"fileId":existing,"fingerprint":item["fingerprint"],"transactionId":branch,"encoding":"utf8"}),
            )?;
            assert_eq!(remote["text"], "existing branch body");
            call(
                "data.delete",
                json!({"requestId":id()?,"entityId":record,"typeKey":"entries","expectedRevision":2}),
            )?;
            call(
                "data.restore",
                json!({"requestId":id()?,"entityId":record,"typeKey":"entries","expectedRevision":3}),
            )?;
            assert_eq!(
                call("data.get", json!({"typeKey":"entries","entityId":record}))?["title"],
                "edited"
            );
        }
        drop(root);
        let after = if present(&sidecar)? {
            Some(recovery::hash_file(&sidecar)?)
        } else {
            None
        };
        assert_eq!(
            before, after,
            "local operations changed damaged synchronization state: {fault}"
        );
        if fault == "readonly" {
            fs::set_permissions(&sidecar, original)?;
        }
        println!("{fault}: eight local operations and unchanged derived state");
    }
    Ok(())
}

#[test]
fn history_baseline_uses_original_values_before_local_catchup() -> Result<()> {
    let (dir, proof, root) = create()?;
    let root = Arc::new(root);
    let existing = id()?;
    {
        let session = root.record_session("notes", &id()?, true, true, &Writer)?;
        session.execute("data.create",&encode(&json!({"requestId":id()?,"typeKey":"entries","entityId":existing,"values":{"title":"original"}}))?)?;
    }
    let pair = Pair::from_local(dir, proof, root)?;
    let later = id()?;
    let change = id()?;
    let create_after = id()?;
    let session = pair
        .root
        .record_session("notes", &id()?, true, true, &Writer)?;
    session.execute("data.update",&encode(&json!({"requestId":change,"typeKey":"entries","entityId":existing,"expectedRevision":1,"values":{"title":"later"}}))?)?;
    session.execute("data.create",&encode(&json!({"requestId":create_after,"typeKey":"entries","entityId":later,"values":{"title":"new"}}))?)?;
    pair.handshake()?;
    pair.handshake()?;
    let (_, lease) = pair.hub.local_publication(now() * 1000)?;
    let binding = pair.root.inner.lock().unwrap().sync_binding()?;
    let mut done = false;
    for _ in 0..128 {
        if !pair.root.stage_workbench_baseline(&binding, &Value::Null)? {
            done = true;
            break;
        }
        pair.hub.consume_local(&lease, &|| Ok(()), now() * 1000)?;
    }
    assert!(done);
    assert_eq!(
        pair.root.entity("notes", "entries", &existing)?["fields"]["title"]["value"],
        "original"
    );
    assert_eq!(
        pair.root.entity("notes", "entries", &later)?["revision"],
        "0"
    );
    assert_eq!(
        session.execute(
            "data.get",
            &encode(&json!({"typeKey":"entries","entityId":existing}))?
        )?["title"],
        "later"
    );
    let pending = pair.root.pending_batches(&pair.epoch)?;
    let ids = pending
        .iter()
        .map(|raw| serde_json::from_slice::<Batch>(raw).map(|batch| batch.request_id))
        .collect::<serde_json::Result<Vec<_>>>()?;
    assert_eq!(ids, vec![change, create_after]);
    assert_eq!(pair.hub.consume_local(&lease, &|| Ok(()), now() * 1000)?, 2);
    assert_eq!(
        pair.root.entity("notes", "entries", &existing)?["fields"]["title"]["value"],
        "later"
    );
    assert_eq!(
        pair.root.entity("notes", "entries", &later)?["fields"]["title"]["value"],
        "new"
    );
    Ok(())
}

#[test]
fn durable_decision_survives_interrupted_publication_and_lost_reply() -> Result<()> {
    let (dir, proof, root) = create()?;
    let pair = Pair::from_local(dir, proof.clone(), Arc::new(root))?;
    pair.handshake()?;
    let welcome = pair.handshake()?;
    let epoch = &pair.epoch;
    let request = id()?;
    let entity = id()?;
    let original = pair.client.enqueue(
        epoch,
        &pair.generation,
        &request,
        vec![edit(&entity, "committed", vec![])],
    )?;
    let signed = encode(&original)?;
    let hash = digest(&signed);
    let pin = pair.hub.server_key();
    let space = pair.root.generation().space_id;
    {
        let stores = pair.root.inner.lock().unwrap();
        stores.db[1].execute_batch(
            "CREATE TEMP TRIGGER stop_publication BEFORE UPDATE OF published ON hub_sync_log WHEN NEW.published=1 BEGIN SELECT RAISE(ABORT,'publication interrupted'); END;"
        )?;
    }
    let sent = pair.client.push_pending(epoch, |window| {
        let frames = frames(window)?;
        assert_eq!(frames, vec![signed.as_slice()]);
        assert!(
            pair.hub
                .push(text(&welcome, "lease"), &frames, now() * 1000)
                .is_err()
        );
        Err(UNKNOWN)
    });
    assert_eq!(sent, Err(UNKNOWN));
    assert_eq!(pair.root.watermark(epoch)?.0, 0);
    {
        let stores = pair.root.inner.lock().unwrap();
        assert!(stores.db[1].prepare("SELECT 1 FROM hub_sync_log l JOIN hub_sync_receipts r USING(writer_id,request_id,server_seq) WHERE server_seq=1 AND published=0 AND request_id=? AND r.body_sha256=?")?.exists(params![request,hash])?);
    }
    drop(pair.hub);
    drop(pair.root);
    let root = Arc::new(Root::open(
        &pair._dir.path().join("active"),
        Intent::Resume { expected: &space },
        proof,
    )?);
    let hub = SyncHub::with_server_key(
        root.clone(),
        epoch.clone(),
        pair.account.clone(),
        ISSUER.into(),
        keys(),
        pin.clone(),
    )?;
    hub.local_publication(now() * 1000)?;
    assert_eq!(root.watermark(epoch)?.0, 1);
    let probe = pair.client.signed_probe(
        &pin,
        Some(epoch),
        &ticket(&pair.client, &pair.account, now() * 1000)?,
        Some(json!({"content":1})),
    )?;
    assert_eq!(probe["position"]["requestId"], request);
    assert_eq!(probe["position"]["requestHash"], hash);
    let reply = hub.handshake(&probe, false, true, now() * 1000)?;
    assert_eq!(reply["maintenance"]["receipt"]["requestId"], request);
    pair.client.accept_seal(
        epoch,
        &pin,
        &reply["maintenance"],
        &probe["position"],
        false,
    )?;
    assert!(pair.client.pending_batches(epoch)?.is_empty());
    let stored: Vec<u8> = pair.client.inner.lock().unwrap().db[1].query_row(
        "SELECT body FROM sync_outbox WHERE request_id=? AND status='terminal' AND server_seq=1",
        [&request],
        |row| row.get(0),
    )?;
    assert_eq!(stored, signed);
    let mut collision = pair.client.enqueue(
        epoch,
        &pair.generation,
        &id()?,
        vec![edit(&id()?, "different", vec![])],
    )?;
    collision.request_id = request;
    assert_eq!(
        hub.push(text(&reply, "lease"), &[&encode(&collision)?], now() * 1000),
        Err(CONFLICT)
    );
    assert_eq!(root.watermark(epoch)?.0, 1);
    assert_eq!(
        root.entity("content", "entry", &entity)?["fields"]["title"]["value"],
        "committed"
    );
    println!(
        "publication interrupted after durable decision; reopened seq=1, unchanged signed dependencies, queried original receipt; collision rejected"
    );
    Ok(())
}

fn authors(pair: &Pair) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut keys = BTreeMap::new();
    for root in [&pair.client, &pair.root] {
        keys.insert(
            root.generation().device_id,
            root.signing_identity()?.verifying_key().to_bytes().to_vec(),
        );
    }
    Ok(keys)
}
fn copy_objects(from: &Root, to: &Root, frame: &[u8]) -> Result<Batch> {
    let batch: Batch = serde_json::from_slice(frame)?;
    for blob in batch
        .units
        .iter()
        .flat_map(|u| &u.changes)
        .flat_map(|c| &c.blobs)
    {
        to.store_sync_object(blob, from.sync_object(blob)?)?;
    }
    Ok(batch)
}
#[test]
fn offline_hub_rejoins_with_its_original_unpublished_note() -> Result<()> {
    let mut pair = Pair::new()?;
    pair.handshake()?;
    pair.handshake()?;
    let epoch = &pair.epoch;
    let file = id()?;
    let request = id()?;
    let installation = id()?;
    let body = "saved on the disconnected hub";
    pair.root
        .record_session("notes", &installation, true, true, &Writer)?
        .execute(
            "files.write",
            &encode(&json!({"fileId":file,"requestId":request,"expectedRevision":0,"text":body}))?,
        )?;
    let queued = pair.root.pending_batches(epoch)?;
    assert_eq!(queued.len(), 1);
    assert_eq!(pair.client.watermark(epoch)?.0, 0);
    let pin = pair.client.hosted_server_key()?;
    for (replica, role) in [(&pair.client, "hub"), (&pair.root, "client")] {
        let stores = replica.inner.lock().unwrap();
        let member = stores.change_replica_role(epoch, role)?;
        let mut binding = stores.sync_binding()?;
        binding["role"] = json!(role);
        binding["serverKey"] = json!(pin);
        binding["memberGeneration"] = json!(member);
        stores.db[0].execute(
            "UPDATE app_settings SET value_json=? WHERE scope=? AND setting_key='sync-v1-binding'",
            params![
                canonical(&binding)?,
                format!("device:{}", stores.g.device_id)
            ],
        )?;
    }
    assert!(pair.hub.local_publication(now() * 1000).is_err());
    std::mem::swap(&mut pair.client, &mut pair.root);
    pair.hub = SyncHub::with_server_key(
        pair.root.clone(),
        epoch.clone(),
        pair.account.clone(),
        ISSUER.into(),
        keys(),
        pin,
    )?;
    let welcome = pair.handshake()?;
    let lease = text(&welcome, "lease");
    assert_eq!(pair.client.pending_batches(epoch)?, queued);
    let batch = copy_objects(&pair.client, &pair.root, &queued[0])?;
    assert_eq!(batch.request_id, request);
    let submit = || pair.hub.push(lease, &[&queued[0]], now() * 1000);
    let receipts = submit()?;
    assert_eq!(receipts, submit()?);
    assert_eq!(receipts.len(), 1);
    pair.client.acknowledge(epoch, &receipts[0])?;
    let page = pair.hub.pull(lease, Sequence(0), 2, now() * 1000)?;
    assert!(
        pair.client
            .apply_page(epoch, &page, &authors(&pair)?)?
            .is_empty()
    );
    assert!(pair.client.pending_batches(epoch)?.is_empty());
    for replica in [&pair.root, &pair.client] {
        assert_eq!(replica.watermark(epoch)?.0, 1);
        assert_eq!(replica.file_conflicts(&Value::Null)?["unresolved"], 0);
        let note = replica.record_session("notes", &installation, true, true, &Writer)?;
        let saved = note.execute("files.read", &encode(&json!({"fileId":file,"revision":1}))?)?;
        assert_eq!(saved["contentBase64"], STANDARD.encode(body));
    }
    Ok(())
}

#[test]
fn delayed_self_echo_recovers_from_local_history_after_missed_notification() -> Result<()> {
    let (dir, proof, root) = create()?;
    let mut pair = Pair::from_local(dir, proof.clone(), Arc::new(root))?;
    pair.handshake()?;
    pair.handshake()?;
    let installation = id()?;
    let file = id()?;
    let requests = [id()?, id()?, id()?];
    {
        let session = pair
            .client
            .record_session("notes", &installation, true, true, &Writer)?;
        for (i, request) in requests.iter().enumerate() {
            session.execute("files.write",&encode(&json!({"fileId":file,"expectedRevision":i,"requestId":request,"text":format!("A{}",i+1)}))?)?;
        }
        let stores = pair.client.inner.lock().unwrap();
        assert_eq!(stores.sync_counts(&pair.epoch)?["unprepared"], 3);
        assert!(
            !stores.db[1]
                .prepare("SELECT 1 FROM sync_outbox")?
                .exists([])?
        );
    }
    let space = pair.client.generation().space_id;
    drop(pair.client);
    pair.client = Arc::new(Root::open(
        &pair._dir.path().join("peer"),
        Intent::Resume { expected: &space },
        proof,
    )?);
    let client = &pair.client;
    let epoch = &pair.epoch;
    let queued = client.pending_batches(epoch)?;
    assert_eq!(queued.len(), 3);
    let session = client.record_session("notes", &installation, true, true, &Writer)?;
    let current = || session.execute("files.read", &encode(&json!({"fileId":file}))?);
    let mut parent = String::new();
    let mut replies = vec![];
    let welcome = pair.handshake()?;
    let lease = text(&welcome, "lease");
    for (index, frame) in queued.iter().enumerate() {
        let batch = copy_objects(client, &pair.root, frame)?;
        assert_eq!(batch.request_id, requests[index]);
        let tx = &batch.units[0].transaction;
        let dep = tx
            .dependencies
            .iter()
            .find(|d| d.key == format!("platform:managed-file/{file}"))
            .ok_or(BAD)?;
        assert_eq!(dep.head, parent);
        parent = tx.id.clone();
        replies.push(pair.hub.push(lease, &[frame], now() * 1000)?.remove(0));
    }
    let keys = authors(&pair)?;
    for index in [2, 1, 0] {
        client.acknowledge(epoch, &replies[index])?;
        assert_eq!(current()?["contentBase64"], STANDARD.encode("A3"));
    }
    for after in 0..3 {
        let page = pair.hub.pull(lease, Sequence(after), 1, now() * 1000)?;
        assert!(client.apply_page(epoch, &page, &keys)?.is_empty());
        assert_eq!(client.watermark(epoch)?.2, after + 1);
        if after == 0 {
            let mut rollback = page.clone();
            rollback["entries"] = json!([]);
            rollback["latestSeq"] = json!("2");
            assert_eq!(
                client.receive_page(epoch, &rollback, &keys, &BTreeSet::new()),
                Err(CONFLICT)
            );
        }
        assert_eq!(current()?["contentBase64"], STANDARD.encode("A3"));
        assert_eq!(client.file_conflicts(&Value::Null)?["unresolved"], 0);
    }
    for replica in [client, &pair.root] {
        let view = replica.record_session("notes", &installation, true, true, &Writer)?;
        for revision in 1..=3 {
            let body = view.execute(
                "files.read",
                &encode(&json!({"fileId":file,"revision":revision}))?,
            )?;
            assert_eq!(
                body["contentBase64"],
                STANDARD.encode(format!("A{revision}"))
            );
        }
    }
    assert!(client.pending_batches(epoch)?.is_empty());
    println!(
        "missed 3 wakeups, reopened and sent A1->A2->A3 once; acknowledgements A3,A2,A1 and late echoes left A3 visible; both histories intact"
    );
    Ok(())
}

#[test]
fn concurrent_note_and_sparse_attachment_recover_on_empty_peer() -> Result<()> {
    let (dir, proof, root) = create()?;
    let pair = Pair::from_local(dir, proof.clone(), Arc::new(root))?;
    pair.handshake()?;
    let welcome = pair.handshake()?;
    let lease = text(&welcome, "lease");
    let epoch = &pair.epoch;
    let installation = id()?;
    let view = pair
        .client
        .record_session("notes", &installation, true, true, &Writer)?;
    let file = id()?;
    let entity = id()?;
    let attachment = id()?;
    let version = id()?;
    let payload = b"attachment\0image\xff";
    view.execute("data.create",&encode(&json!({"requestId":id()?,"typeKey":"entries","entityId":entity,"values":{"title":"recovered record"}}))?)?;
    view.execute("data.attachment.write",&encode(&json!({"requestId":id()?,"expectedRevision":0,"manifest":{"attachmentId":attachment,"versionId":version,"objectId":id()?,"sha256":digest(payload),"layout":"whole","bytes":payload.len()},"offset":0,"name":"recover.bin","mime":"application/octet-stream","contentBase64":STANDARD.encode(payload)}))?)?;
    let write = |root: &Root, rev: i64, body: &str| -> Result<String> {
        let request = id()?;
        let session = root.record_session("notes", &installation, true, true, &Writer)?;
        session.execute(
            "files.write",
            &encode(
                &json!({"requestId":request,"fileId":file,"expectedRevision":rev,"text":body}),
            )?,
        )?;
        Ok(request)
    };
    write(&pair.client, 0, "A1")?;
    let second = write(&pair.client, 1, "A2")?;
    let queued = pair.client.pending_batches(epoch)?;
    assert_eq!(queued.len(), 4);
    let mut parent = String::new();
    for frame in &queued {
        let batch = copy_objects(&pair.client, &pair.root, frame)?;
        if batch.request_id == second {
            parent = batch.units[0].transaction.id.clone();
        }
        let reply = pair.hub.push(lease, &[frame], now() * 1000)?.remove(0);
        assert_eq!(reply["results"][0]["state"], "accepted");
        pair.client.acknowledge(epoch, &reply)?;
    }
    assert!(hash_valid(&parent));
    let keys = authors(&pair)?;
    let initial = pair.hub.pull(lease, Sequence(0), 32, now() * 1000)?;
    pair.client.apply_page(epoch, &initial, &keys)?;
    let fork = write(&pair.client, 2, "A3")?;
    let remote = write(&pair.root, 2, "R")?;
    let mut pending = vec![];
    for (source, receiver, request) in [
        (&pair.root, &pair.client, &remote),
        (&pair.client, &pair.root, &fork),
    ] {
        let mut frames = source.pending_batches(epoch)?;
        assert_eq!(frames.len(), 1);
        let frame = frames.remove(0);
        let batch = copy_objects(source, receiver, &frame)?;
        assert_eq!(&batch.request_id, request);
        let dep = batch.units[0]
            .transaction
            .dependencies
            .iter()
            .find(|d| d.key == format!("platform:managed-file/{file}"))
            .ok_or(BAD)?;
        assert_eq!(dep.head, parent);
        pending.push(frame);
    }
    let (_, local) = pair.hub.local_publication(now() * 1000)?;
    assert_eq!(pair.hub.consume_local(&local, &|| Ok(()), now() * 1000)?, 1);
    let reply = pair
        .hub
        .push(lease, &[&pending[1]], now() * 1000)?
        .remove(0);
    assert_eq!(reply["results"][0]["state"], "conflict");
    pair.client.acknowledge(epoch, &reply)?;
    let page = pair.hub.pull(lease, Sequence(4), 32, now() * 1000)?;
    pair.client
        .apply_page(epoch, &page, &keys)
        .expect("replay R and concurrent A3");
    {
        let stores = pair.client.inner.lock().unwrap();
        recovery::closure(&stores.path, &stores.db[1], &stores.g)?;
        assert!(stores.db[1].prepare("SELECT 1 FROM managed_file_branches b JOIN file_objects o USING(object_id) JOIN managed_file_versions p ON p.version_id=b.previous_version_id JOIN managed_file_versions r ON r.version_id=b.replaced_by_version_id WHERE b.request_id=? AND p.request_id=? AND r.request_id=? AND o.content_hash=? AND p.revision=2 AND r.revision=b.revision")?.exists(params![fork,second,remote,digest("A3")])?);
    }
    println!("R and A3 share parent A2; preserved original A3 version and object on client");
    let primary = pair.root.generation();
    let destination = pair._dir.path().join("empty");
    assert!(!present(&destination)?);
    let blank = Root::open(
        &destination,
        Intent::Join {
            space: &primary.space_id,
            device: &id()?,
        },
        proof.clone(),
    )?;
    let ms = now() * 1000;
    let recipient = pair.hub.handshake(
        &blank.signed_probe(
            &pair.hub.server_key(),
            Some(epoch),
            &ticket(&blank, &pair.account, ms)?,
            Some(json!({"platform":1,"content":1})),
        )?,
        false,
        true,
        ms,
    )?;
    let mut wire = vec![];
    let cut = pair
        .hub
        .cold_pack(text(&recipient, "lease"), ms, &mut wire)?;
    let anchor = Anchor {
        epoch,
        hub: &primary.device_id,
        generation: text(&recipient["maintenance"], "memberGeneration"),
        key: &keys[&primary.device_id],
    };
    blank
        .install_cold(&cut, anchor, wire.as_slice(), 1 << 24)
        .expect("install nonempty cold pack");
    println!("installed cold pack, reopening destination");
    drop(blank);
    let restored = Root::open(
        &destination,
        Intent::Resume {
            expected: &primary.space_id,
        },
        proof,
    )?;
    let mut baseline = None;
    for replica in [&*pair.root, &*pair.client, &restored] {
        let session = replica.record_session("notes", &installation, true, true, &Writer)?;
        let get = |op: &str, v: Value| session.execute(op, &encode(&v)?);
        let record = get("data.get", json!({"typeKey":"entries","entityId":entity}))?;
        assert_eq!(record["title"], "recovered record");
        let record_hash = digest(encode(&record)?);
        assert_eq!(
            baseline.get_or_insert_with(|| record_hash.clone()),
            &record_hash
        );
        let imported = get(
            "data.attachment.read",
            json!({"attachmentId":attachment,"versionId":version,"offset":0}),
        )?;
        assert_eq!(
            digest(
                STANDARD
                    .decode(text(&imported, "contentBase64"))
                    .map_err(|_| BAD)?
            ),
            digest(payload)
        );
        for (revision, expected) in [(1, "A1"), (2, "A2"), (3, "R")] {
            let body = get("files.read", json!({"fileId":file,"revision":revision}))?;
            assert_eq!(
                digest(
                    STANDARD
                        .decode(text(&body, "contentBase64"))
                        .map_err(|_| BAD)?
                ),
                digest(expected)
            );
        }
        let conflicts = replica.file_conflicts(&Value::Null)?;
        assert_eq!(conflicts["unresolved"], 1);
        let item = &conflicts["items"][0];
        let alternative = replica.file_choice(
            &json!({"fileId":file,"conflictFingerprint":item["fingerprint"],"transactionId":fork}),
        )?;
        let mut bytes = vec![];
        replica.sync_object(&alternative)?.read_to_end(&mut bytes)?;
        assert_eq!(digest(&bytes), digest("A3"));
        let stores = replica.inner.lock().unwrap();
        assert!(
            stores.db[1]
                .prepare("SELECT 1 FROM sparse_records WHERE entity_id=?")?
                .exists([&entity])?
        );
        recovery::closure(&stores.path, &stores.db[1], &stores.g)?;
        println!(
            "record={record_hash} attachment={} history={},{},{} branch={}",
            digest(payload),
            digest("A1"),
            digest("A2"),
            digest("R"),
            digest(&bytes)
        );
    }
    Ok(())
}

#[test]
fn previous_mobile_space_loads_workbench_and_catalog_with_confirmed_history() -> Result<()> {
    let pair = Pair::new()?;
    pair.handshake()?;
    pair.handshake()?;
    let epoch = pair.epoch.clone();
    let mut entities = Vec::new();
    {
        let session = pair
            .root
            .record_session("notes", &id()?, true, true, &Writer)?;
        for value in ["one", "two", "three", "four", "five"] {
            let entity = id()?;
            session.execute("data.create", &encode(&json!({"requestId":id()?,"typeKey":"entries","entityId":entity,"values":{"title":value}}))?)?;
            entities.push((entity, value));
        }
    }
    let (_, lease) = pair.hub.local_publication(now() * 1000)?;
    assert_eq!(pair.hub.consume_local(&lease, &|| Ok(()), now() * 1000)?, 5);
    let g = pair.root.generation();
    let (path, secrets) = {
        let stores = pair.root.inner.lock().unwrap();
        assert_eq!(
            stores.db[1].query_row(
                "SELECT count(*) FROM sync_outbox WHERE status='terminal'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            5
        );
        let member = stores.change_replica_role(&epoch, "client")?;
        let mut binding = stores.sync_binding()?;
        binding["role"] = json!("client");
        binding["accountId"] = json!(pair.account);
        binding["memberGeneration"] = json!(member);
        stores.db[0].execute(
            "UPDATE app_settings SET value_json=? WHERE scope=? AND setting_key='sync-v1-binding'",
            params![canonical(&binding)?, format!("device:{}", g.device_id)],
        )?;
        (stores.path.clone(), stores.secrets.clone())
    };
    let Pair {
        _dir: parent,
        root,
        client,
        hub,
        ..
    } = pair;
    drop(hub);
    drop(client);
    drop(root);
    let directory = g.directory(&path);
    {
        let state = database::connect(&directory, 1, false)?;
        let index = database::connect(&directory, 2, false)?;
        for item in database::rows(
            &state,
            "SELECT name FROM sqlite_master WHERE type='trigger' AND (name GLOB 'local_commit*' OR name GLOB 'local_edit_*' OR name GLOB 'workbench_merge_*')",
        )? {
            let name = item["name"].as_str().ok_or(BAD)?;
            require(
                name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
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
        index.execute("UPDATE domain_search_metadata SET source_shape_fingerprint=? WHERE source_state_database_id=?", params![database::PREVIOUS_STATE,g.state_id])?;
        assert_eq!(
            digest(canonical(&database::shape(&state)?)?),
            database::PREVIOUS_STATE
        );
        database::verify_known(&state, 1, &g)?;
    }
    let root = Arc::new(Root::open(
        &path,
        Intent::Resume {
            expected: &g.space_id,
        },
        secrets,
    )?);
    assert_eq!(root.generation(), g);
    let settings = parent.path().join("mobile-settings");
    fs::create_dir(&settings)?;
    let host = catalog::Host::new(
        root.clone(),
        catalog::Options {
            settings,
            installation: id()?,
            backend: "android".into(),
            frontend: "mobile".into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        },
        catalog::builtin_packages()?,
    )?;
    let startup = host.start_replication()?;
    assert_eq!(startup.stage, "ready", "{startup:?}");
    assert_eq!(startup.upstream, "auth");
    let seed = host.appearance_seed()?;
    assert!(seed["theme"].is_string());
    let api = host.api();
    let call = |operation: &str, input: Value| -> Result<Value> {
        let packet = json!({"format":1,"id":"mobile","operationId":operation,"input":input});
        let result = json!(api.handle_frame(&Default::default(), &encode(&packet)?));
        assert_eq!(result["ok"], true, "{operation}: {result}");
        Ok(result["result"].clone())
    };
    call("system.status", json!({}))?;
    let workbench = call("platform.workspaces.read", json!({}))?;
    assert!(!workbench["workspaces"].as_array().ok_or(BAD)?.is_empty());
    let mut cursor = Value::Null;
    let mut count = 0;
    loop {
        let mut input = json!({"kind":"plugin","limit":16});
        if cursor.is_string() {
            input["cursor"] = cursor;
        }
        let page = call("platform.plugins.list", input)?;
        count += page["items"].as_array().ok_or(BAD)?.len();
        cursor = page["nextCursor"].clone();
        if cursor.is_null() || cursor == "" {
            break;
        }
        require(count < 128, BAD)?;
    }
    assert!(count >= 10);
    let home = call(
        "platform.settings.shared.read",
        json!({"key":"mobile-home","defaultValue":null}),
    )?;
    assert!(!home["value"]["cards"].as_array().ok_or(BAD)?.is_empty());
    for (entity, value) in entities {
        let session = root.record_session("notes", &id()?, true, true, &Writer)?;
        let result = session.execute(
            "data.get",
            &encode(&json!({"entityId":entity,"typeKey":"entries"}))?,
        )?;
        assert_eq!(result["title"], value);
    }
    {
        let stores = root.inner.lock().unwrap();
        database::verify(&stores.db[1], 1, &g)?;
        assert_eq!(
            stores.db[1].query_row(
                "SELECT count(*) FROM sync_outbox WHERE status='terminal'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            5
        );
    }
    host.close();

    drop(host);
    struct OldDirectory {
        account: String,
        epoch: String,
    }
    impl catalog::AccountTransport for OldDirectory {
        fn send(
            &self,
            request: catalog::AccountRequest<'_>,
        ) -> std::io::Result<catalog::AccountResponse> {
            let stamp = |seconds| {
                time::OffsetDateTime::from_unix_timestamp(seconds)
                    .unwrap()
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap()
            };
            let body = match request.path {
                "/api/reeflat/login" => {
                    json!({"account":{"accountId":self.account,"emailLabel":"","membership":"permanent","membershipState":"permanent","expiresAt":null},"entitlements":[SYNC_CAPABILITY],"redemptionAvailable":true,"accessToken":"fixture-access","refreshToken":"fixture-refresh","accessExpiresAt":stamp(now()+1000),"refreshExpiresAt":stamp(now()+2000)})
                }
                "/api/reeflat/hub/selection" => json!({"active":{"epoch":self.epoch}}),
                _ => return Err(std::io::ErrorKind::NotConnected.into()),
            };
            Ok(catalog::AccountResponse {
                status: 200,
                bytes: encode(&body).unwrap(),
                retry_after: None,
            })
        }
    }
    let binding = root.inner.lock().unwrap().sync_binding()?;
    let settings = parent.path().join("old-account-mobile");
    fs::create_dir(&settings)?;
    let host = catalog::Host::with_account(
        root.clone(),
        catalog::Options {
            settings,
            installation: id()?,
            backend: "android".into(),
            frontend: "mobile".into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        },
        catalog::builtin_packages()?,
        Some(Arc::new(OldDirectory {
            account: text(&binding, "accountId").into(),
            epoch: epoch.clone(),
        })),
    )?;
    let input = serde_json::value::to_raw_value(
        &json!({"context":host.context(),"email":"fixture","password":"fixture-password"}),
    )?;
    let login = host
        .api()
        .invoke(&Default::default(), "platform.account.login", Some(&input));
    assert!(login.error.is_none(), "{:?}", login.error);
    let startup = host.start_replication();
    assert!(
        startup.is_ok(),
        "old mobile with unavailable synchronization key: {:?}",
        host.startup_snapshot()
    );
    let startup = startup?;
    assert_eq!(
        (startup.stage.as_str(), startup.upstream.as_str()),
        ("ready", "deferred")
    );
    assert!(host.appearance_seed()?["theme"].is_string());
    let input = serde_json::value::to_raw_value(&json!({}))?;
    for op in ["system.status", "platform.workspaces.read"] {
        let reply = host.api().invoke(&Default::default(), op, Some(&input));
        assert!(reply.error.is_none(), "{op}: {:?}", reply.error);
    }
    host.close();
    Ok(())
}
