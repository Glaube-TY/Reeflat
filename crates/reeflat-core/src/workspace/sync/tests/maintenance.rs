use super::*;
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
            Some(json!({"content":1})),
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
    pair.client
        .apply_page(epoch, &page, &BTreeMap::from([(device.clone(), key)]))?;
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
    }
    pair.client
        .store_sync_object(&object, pair.root.sync_object(&object)?)?;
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
        let mut manifest = json!({"format":1,"spaceId":s.g.space_id,"epoch":epoch,"deviceId":device,"decisionId":decision,"after":"0","objects":{hash.clone():3},"requests":[{"id":request,"status":"queued","sequence":null,"original":STANDARD.encode(raw)}],"drafts":null});
        match fault {
            "wrong_space" => manifest["spaceId"] = json!(id()?),
            "wrong_epoch" => manifest["epoch"] = json!(id()?),
            "wrong_decision" => manifest["decisionId"] = json!(id()?),
            "missing_ref" => manifest["objects"] = json!({}),
            "duplicate_request" => {
                manifest["requests"] = json!([manifest["requests"][0], manifest["requests"][0]])
            }
            _ => {}
        }
        let body = serde_json::to_vec_pretty(&manifest)?;
        let mut sig = signing
            .sign(
                format!(
                    "reeflat-workspace-sync:2:offline-difference\n{}",
                    digest(&body)
                )
                .as_bytes(),
            )
            .to_bytes();
        if fault == "signature" {
            sig[0] ^= 1
        }
        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        zip.start_file("manifest.json", options)?;
        zip.write_all(&body)?;
        zip.start_file("signature", options)?;
        zip.write_all(&sig)?;
        if fault != "missing" {
            zip.start_file(format!("objects/{hash}"), options)?;
            zip.write_all(if fault == "tampered" { b"bad" } else { b"abc" })?;
        }
        if fault == "duplicate" {
            zip.start_file(format!("objects/{}", "f".repeat(64)), options)?;
            zip.write_all(b"abc")?;
        }
        let mut bytes = zip.finish()?.into_inner();
        if fault == "duplicate" {
            while let Some(i) = bytes.windows(64).position(|w| w == [b'f'; 64]) {
                bytes[i..i + 64].copy_from_slice(hash.as_bytes())
            }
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
