use super::*;
mod maintenance;
mod memory;
mod mobile;
mod windows;
#[test]
fn limits() {
    assert_eq!(capabilities()["bytes"], 1048641)
}
use crate::{account::KeyHistory, workspace::tests::create};
use reeflat_contract::account::{ISSUER, SYNC_CAPABILITY};
fn keys() -> KeyHistory {
    let mut h = KeyHistory::default();
    h.rotate(serde_json::from_value(json!({"minGeneration":2,"keys":[{"keyId":"edge","algorithm":"Ed25519","purpose":"account-entitlement","status":"active","generation":2,"publicKey":B64.encode(SigningKey::from_bytes(&[17;32]).verifying_key().as_bytes())}]})).unwrap()).unwrap();
    h
}
fn ticket(r: &Root, account: &str, at: i64) -> Result<String> {
    let g = r.generation();
    let bytes = encode(
        &json!({"proofVersion":1,"keyId":"edge","issuer":ISSUER,"accountId":account,"deviceId":g.device_id,"dataSpaceId":g.space_id,"entitlementId":"grant+A","issuedAt":at/1000,"capability":SYNC_CAPABILITY}),
    )?;
    Ok(format!(
        "{}.{}",
        B64.encode(&bytes),
        B64.encode(SigningKey::from_bytes(&[17; 32]).sign(&bytes).to_bytes())
    ))
}
#[test]
fn oracle() -> Result<()> {
    let handshake = json!({"requiredFeatures":[SPARSE_FORMAT,STREAM_FORMAT,LIST_FORMAT],"protocol":2,"spaceId":"space","deviceId":"device","epoch":null,"afterSeq":Sequence(9007199254740993),"domains":{"notes":1},"entitlement":"","nonce":"nonce","devicePublicKey":"key","deviceSignature":""});
    for v in [
        json!("01"),
        json!("-1"),
        json!("+1"),
        json!(0),
        json!("9223372036854775808"),
    ] {
        assert!(serde_json::from_value::<Sequence>(v).is_err())
    }
    let packed = window(&[b"first", b"next"])?;
    assert_eq!(frames(&packed)?, [b"first".as_slice(), b"next"]);
    assert!(frames(&packed[1..]).is_err());
    let (_dir, _proof, root) = create()?;
    let hub = SyncHub::new(Arc::new(root), id()?, id()?, ISSUER.into(), keys())?;
    let error = hub.serve(
        "POST",
        "/api/sync/handshake",
        "",
        br#"{"protocol":0}"#,
        false,
        0,
    );
    assert_eq!(error.status, 426);
    println!(
        "PROTOCOL {}",
        json!({"handshake":handshake,"limits":capabilities(),"response":String::from_utf8(error.body).unwrap(),"signed":String::from_utf8(signing_bytes(&handshake,"server",false)?).unwrap(),"window":STANDARD.encode(packed)})
    );
    let key = SigningKey::from_bytes(&[17; 32]);
    let cut = ColdCut {
        epoch: "epoch".into(),
        latest_seq: Sequence(22),
        floor_seq: Sequence(2),
        space: "space".into(),
        receiver: "receiver".into(),
        generation: "generation".into(),
        hub: "hub".into(),
        state: "state".into(),
        history: "history".into(),
        key: STANDARD.encode(key.verifying_key().as_bytes()),
    };
    let mut wire = vec![];
    write_segments(&cut, &key, &b"sample"[..], &mut wire)?;
    let mut c = GroupControl::default();
    let limits = [100, 101, 151, 59, 59, 60, 59, 59, 59, 59]
        .map(|ms| c.observe(Duration::from_millis(ms), 8));
    println!(
        "COLD {}",
        json!({"cut":cut,"id":cut.id()?,"wire":STANDARD.encode(&wire),"limits":limits})
    );
    assert!(receive_segments(&cut, &wire[..], std::io::sink(), 5).is_err());
    *wire.last_mut().unwrap() ^= 1;
    assert!(receive_segments(&cut, &wire[..], std::io::sink(), 6).is_err());
    let keys = RelayKeys::new(&[37; 32], "space", "epoch")?;
    let recovery = RelayKeys::recovery(&[37; 32]);
    assert_eq!(RelayKeys::recover(&recovery)?, [37; 32]);
    let name = format!("blobs/{}", keys.opaque("", &Sha256::digest(b"sample"))?);
    let wire = "AQAAAAAAAAAGfteDaCbkPHfIVNhKrybC+o977HpDsUai7zTakyf5Z9wp/W7jqqbjeuTnLfo4D6jgnD2iHJcuCUy91C+UEWotT35et5NBzVOzONUSl0zj6f/2uCcTmBrESDdmf1W4GA==";
    assert_eq!(keys.open("blob", &name, &decode(wire)?)?, b"sample");
    let s3 = bucket("https://objects.example.org")?;
    let url = url::Url::parse(
        "https://objects.example.org/bucket?continuation-token=next&list-type=2&prefix=notes%2F",
    )
    .unwrap();
    let auth = s3.authorization(
        "GET",
        &url,
        &BTreeMap::from([
            ("host".into(), "objects.example.org".into()),
            ("x-amz-content-sha256".into(), digest([])),
            ("x-amz-date".into(), "20231114T221320Z".into()),
        ]),
    )?;
    println!(
        "RELAY {}",
        json!({"auth":auth,"recovery":recovery,"name":name,"wire":wire})
    );
    Ok(())
}
fn bucket(endpoint: &str) -> Result<S3> {
    S3::new(
        &json!({"endpoint":endpoint,"bucket":"bucket","prefix":"notes","region":"us-east-1"}),
        &json!({"accessKeyId":"demo","secretAccessKey":"test"}),
    )
}
#[test]
fn stages() -> Result<()> {
    let mut states = vec![];
    for required in [false, true] {
        let mut h = Startup::new("instance", "context");
        h.state.attempt = "attempt".into();
        for wait in [false, true] {
            h.begin(required, 123000);
            for n in [1000, 5000, 10000, 30000, 40000] {
                h.tick(123000 + n);
                states.push(h.state.clone());
                if n == 1000 && wait {
                    assert_eq!(
                        h.action("instance", "context", "attempt", "wait", 124000)
                            .is_ok(),
                        !required
                    )
                }
            }
        }
        for stage in ["sync", "verify", "publish"] {
            h.begin(required, 123000);
            h.claim(123000)?;
            h.advance(stage, 0, 0, 123000)?;
            for n in [5000, 10000, 30000, 40000] {
                h.tick(123000 + n);
                states.push(h.state.clone())
            }
        }
    }
    println!("STARTUP {}", json!(states));
    let mut gate = Startup::new("i", "s");
    gate.begin(false, 0);
    gate.tick(1000);
    assert!(gate.action("i", "s", "old", "skip", 1000).is_err());
    gate.action("i", "s", "s", "skip", 1000)?;
    assert!(gate.finish(1000, false, false).is_err());
    gate.finish(1001, true, false)?;
    gate.begin(true, 2000);
    gate.claim(2000)?;
    gate.advance("verify", 30, 10, 30000)?;
    gate.tick(41000);
    assert_eq!(gate.state.stage, "verify");
    assert!(gate.finish(42000, true, false).is_err());
    gate.action("i", "s", "s", "retry", 43000)?;
    assert_ne!(gate.state.attempt, "s");
    Ok(())
}
fn edit(entity: &str, title: &str, blobs: Vec<Blob>) -> Change {
    Change {
        patch: None,
        domain: "content".into(),
        kind: "entry".into(),
        entity_id: entity.into(),
        op: "upsert".into(),
        base_revision: None,
        fields: BTreeMap::from([(
            "title".into(),
            FieldChange {
                value: json!(title),
                base: None,
                clock: (Sequence(1000), 0),
            },
        )]),
        clock: None,
        blobs,
    }
}
fn hosted_test_pin() -> Result<String> {
    let cert = rcgen::generate_simple_self_signed(vec!["test.invalid".into()]).map_err(|_| BAD)?;
    assert!(endpoint_pin(cert.cert.der(), "wrong.invalid").is_err());
    endpoint_pin(cert.cert.der(), "test.invalid")
}
#[test]
fn signed_local_echo_skips_business_writes() -> Result<()> {
    let (directory, _proof, root) = create()?;
    root.prepare_sync_identity()?;
    let stores = root.inner.lock().unwrap();
    let db = stores.db[1].unchecked_transaction()?;
    let epoch = id()?;
    let member = id()?;
    for table in [
        "workspaces",
        "workspace_panels",
        "managed_files",
        "managed_file_versions",
        "file_objects",
        "platform_user_preferences",
        "domain_query_states",
        "record_collections",
        "sparse_records",
        "sparse_history",
        "sparse_attachments",
        "sparse_assets",
        "plugin_record_references",
    ] {
        for verb in ["INSERT", "UPDATE", "DELETE"] {
            db.execute_batch(&format!(
                "CREATE TEMP TRIGGER deny_{table}_{verb} BEFORE {verb} ON {table} BEGIN SELECT RAISE(ABORT,'unexpected business write'); END;"
            )).expect("business write guard");
        }
    }
    for (domain, kind) in [
        ("platform", "workspace"),
        ("platform", "workspace-panel"),
        ("platform", "user-preferences"),
        ("platform", "managed-file"),
        ("platform", "managed-file-version"),
        ("notes", "note"),
        ("tasks", "task"),
        ("journal", "entry"),
        ("calendar", "event"),
        ("accounting", "entry"),
        ("capsules", "capsule"),
        ("sample", "entry"),
        ("sample", "reeflat-attachments"),
    ] {
        let mut change = edit(&id()?, "local", vec![]);
        change.domain = domain.into();
        change.kind = kind.into();
        let batch = stores
            .signed_batch(&epoch, &member, &id()?, vec![change], None)
            .expect("signed local operation");
        let unit = &batch.units[0];
        let (_, outcome) =
            engine::project_unit(&db, directory.path(), unit, None).expect("project echo");
        assert_eq!(outcome["echo"], true, "{domain}/{kind}");
        assert_eq!(outcome["state"], "accepted");
        assert!(!db.prepare("SELECT 1 FROM sync_pending")?.exists([])?);
        println!("echo {domain}/{kind} accepted without business writes");
    }
    Ok(())
}
#[test]
fn slow_confirmation_does_not_delay_local_commits() -> Result<()> {
    struct LocalWriter;
    impl records::Authority for LocalWriter {
        fn current(&self) -> bool {
            true
        }
    }
    let (_directory, _protection, root) = create()?;
    let root = Arc::new(root);
    let epoch = id()?;
    let account = id()?;
    let at = now() * 1000;
    let hub = SyncHub::new(
        root.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let probe = root.signed_probe(
        &hub.server_key(),
        Some(&epoch),
        &ticket(&root, &account, at)?,
        Some(json!({"platform":1,"content":1})),
    )?;
    let welcome = hub.handshake(&probe, false, true, at)?;
    let lease = text(&welcome, "lease");
    let batch = encode(&root.enqueue(
        &epoch,
        text(&welcome["maintenance"], "memberGeneration"),
        &id()?,
        vec![edit(&id()?, "draft", vec![])],
    )?)?;
    let release = std::sync::Barrier::new(4);
    let checking = std::sync::atomic::AtomicBool::new(false);
    let elapsed = std::thread::scope(|group| -> Result<Vec<[u128; 5]>> {
        let mut workers = Vec::new();
        for module in ["notes", "tasks", "journal"] {
            let root = &root;
            let release = &release;
            let checking = &checking;
            workers.push(group.spawn(move || -> Result<Vec<[u128;5]>> {
                let plugin = root.record_session(module, &id()?, true, true, &LocalWriter)?;
                release.wait();
                let mut samples = Vec::new();
                for _ in 0..12 {
                    let entity = id()?;
                    let request = json!({"entityId":entity,"requestId":id()?,"typeKey":"entries","values":{"title":"saved"}});
                    let start = std::time::Instant::now();
                    let (receipt, spans) = crate::workspace::tests::save_timing::measure(|| plugin.execute("data.create", &encode(&request)?))?;
                    samples.push([start.elapsed().as_micros(),spans[0],spans[1],spans[2],u128::from(checking.load(std::sync::atomic::Ordering::Acquire))]);
                    let read = plugin.execute("data.get", &encode(&json!({"typeKey":"entries","entityId":entity}))?)?;
                    assert_eq!(read["entityId"], entity);
                    assert_eq!(read["title"], "saved");
                    assert_eq!(receipt["revision"], 1);
                }
                assert!(samples.iter().any(|s| s[4] == 1));
                Ok(samples)
            }));
        }
        let denied = || {
            checking.store(true, std::sync::atomic::Ordering::Release);
            release.wait();
            std::thread::sleep(std::time::Duration::from_secs(2));
            checking.store(false, std::sync::atomic::Ordering::Release);
            Err(Error("device_revoked"))
        };
        let refused = hub.push_checked(lease, &[&batch], at, WriteApproval::direct(&denied));
        assert_eq!(refused, Err(Error("device_revoked")));
        let mut latencies = Vec::new();
        for worker in workers {
            latencies.extend(worker.join().unwrap()?);
        }
        Ok(latencies)
    })?;
    assert_eq!(elapsed.len(), 36);
    let mut metrics = json!({});
    for (n, label) in ["saveUs", "rootWaitUs", "rootHeldUs", "transactionUs"]
        .iter()
        .enumerate()
    {
        let mut samples = elapsed.iter().map(|s| s[n]).collect::<Vec<_>>();
        samples.sort_unstable();
        assert!(samples[35] < 2_000_000);
        metrics[*label] = json!({"p50":samples[17],"p95":samples[34],"max":samples[35]});
    }
    assert!(elapsed.iter().all(|s| s[2] >= s[3] && s[3] > 0));
    println!(
        "{}",
        json!({"metrics":metrics,"samples":elapsed,"during":elapsed.iter().filter(|s|s[4]==1).count(),"verifiedSaves":36,"visibleSqliteBusy":0,"revoked":true})
    );
    assert_eq!(hub.pull(lease, Sequence(0), 16, at)?["latestSeq"], "0");
    Ok(())
}
#[test]
fn sealed_admission_rejects_write_query_and_unsigned_revocation() -> Result<()> {
    for endpoint in [
        "push",
        "push-window",
        "blob-window",
        "object-window",
        "handshake",
        "receipt",
    ] {
        for suffix in ["?", "?publish=0", "?a=1&a=2", "%3f", "#invalid"] {
            let target = format!("{PREFIX}/{endpoint}{suffix}");
            assert_eq!(hub_target("POST", &target), Err(INVALID));
        }
    }
    assert_eq!(
        hub_target("GET", "/api/sync/pull?limit=2")?,
        ("pull", "limit=2")
    );
    let channel = Channel {
        fence: HubFence::default(),
        generation: id()?,
        term: 1,
        deadline: std::time::Instant::now() + Duration::from_secs(30),
        key: Arc::new(SyncKey::derive("test-secret", None)?),
    };
    let request = channel.request("/api/sync/events", "lease", None)?;
    let revoked = Response::revoked()?;
    let mut body = revoked.status.to_be_bytes().to_vec();
    body.extend(revoked.body);
    let sealed = channel
        .key
        .seal_frames(RESPONSE, &channel.scope(&digest(&request))?, &body)?;
    assert_eq!(
        channel.reply(&request, 403, &body),
        Err(Error("hub_lease_expired"))
    );
    assert_ne!(
        channel.reply(b"another", 200, &sealed),
        Err(Error("device_revoked"))
    );
    assert_eq!(
        channel.reply(&request, 200, &sealed),
        Err(Error("device_revoked"))
    );
    Ok(())
}

#[test]
fn publication_proofs_do_not_cross_members_or_mode_terms() -> Result<()> {
    let author = SigningKey::from_bytes(&[2; 32]);
    let mut channel = Channel {
        generation: id()?,
        term: 5,
        fence: HubFence {
            mode_term: 7,
            member_gen: 3,
        },
        deadline: std::time::Instant::now() + Duration::from_secs(30),
        key: Arc::new(SyncKey::derive("proof-scope", None)?),
    };
    let target = "/api/sync/push-window";
    let key = B64.encode(author.verifying_key().as_bytes());
    let original = channel.binding()?;
    let body = b"request";
    let signature = author
        .sign(&channel.release_message(target, "lease", body)?)
        .to_bytes();
    let packet = [signature.as_slice(), body].concat();
    assert_eq!(
        channel.verify_release(target, "lease", &key, &packet)?,
        body
    );
    assert!(
        channel
            .verify_release(target, "other", &key, &packet)
            .is_err()
    );
    channel.fence.member_gen += 1;
    assert_ne!(channel.binding()?, original);
    assert!(
        channel
            .verify_release(target, "lease", &key, &packet)
            .is_err()
    );
    channel.fence.member_gen -= 1;
    channel.fence.mode_term += 1;
    assert_ne!(channel.binding()?, original);
    assert!(
        channel
            .verify_release(target, "lease", &key, &packet)
            .is_err()
    );
    Ok(())
}

#[test]
fn three_devices() -> Result<()> {
    let (dir, proof, root) = create()?;
    let a = Arc::new(root);
    let g = a.generation();
    let join = |name: &str| {
        Root::open(
            &dir.path().join(name),
            Intent::Join {
                space: &g.space_id,
                device: &id()?,
            },
            proof.clone(),
        )
    };
    let b = join("second")?;
    let c = join("third")?;
    let epoch = id()?;
    let account = id()?;
    let at = now() * 1000;
    a.prepare_sync_identity()?;
    let pin = hosted_test_pin()?;
    let device_key = server_fingerprint(a.signing_identity()?.verifying_key().as_bytes());
    assert_ne!(pin, device_key);
    let hub = Arc::new(SyncHub::with_server_key(
        a.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
        pin.clone(),
    )?);
    assert_eq!(hub.server_key(), pin);
    let wrong = b.signed_probe(&device_key, None, &ticket(&b, &account, at)?, None)?;
    assert!(hub.handshake(&wrong, true, true, at).is_err());
    let local = Loopback::start(Some(hub.clone()))?;
    let welcome = |r: &Root, ms: i64| -> Result<Value> {
        let probe = r.signed_probe(
            &hub.server_key(),
            Some(&epoch),
            &ticket(r, &account, ms)?,
            Some(json!({"platform":1,"content":1})),
        )?;
        hub.handshake(&probe, false, true, ms)
    };
    let probe = b.signed_probe(&hub.server_key(), None, &ticket(&b, &account, at)?, None)?;
    let post = |path: &str, token: &str, bytes: &[u8]| -> Result<Value> {
        let mut req = ureq::post(format!("{}/api/sync/{path}", local.endpoint));
        if !token.is_empty() {
            req = req.header("Authorization", format!("Bearer {token}"))
        }
        parse(&req.send(bytes).unwrap().body_mut().read_to_vec().unwrap())
    };
    let get = |path: &str, token: &str| {
        ureq::get(format!("{}/api/sync/{path}", local.endpoint))
            .header("Authorization", format!("Bearer {token}"))
            .call()
            .unwrap()
            .body_mut()
            .read_to_vec()
            .unwrap()
    };
    assert_eq!(post("space-join", "", &encode(&probe)?)?["epoch"], epoch);
    assert!(hub.handshake(&probe, true, true, at).is_err());
    let hello = a.signed_probe(
        &hub.server_key(),
        Some(&epoch),
        &ticket(&a, &account, at)?,
        Some(json!({"platform":1,"content":1})),
    )?;
    let first = post("handshake", "", &encode(&hello)?)?;
    let second = welcome(&b, at)?;
    let token = text(&first, "lease");
    assert_eq!(parse(&get("capabilities", token))?, capabilities());
    let sample = b"small object";
    let object = Blob {
        sha256: digest(sample),
        bytes: Sequence(sample.len() as i64),
    };
    let query = client::missing_query(&epoch, &object)?;
    assert_eq!(
        post("blobs/missing", token, &query)?["missing"],
        json!([object])
    );
    let location = format!("blobs/{}", object.sha256);
    let put = ureq::put(format!("{}/api/sync/{location}", local.endpoint))
        .header("Authorization", format!("Bearer {token}"))
        .send(sample.as_slice())
        .unwrap();
    assert_eq!(put.status(), 201);
    assert_eq!(get(&location, token), sample);
    assert_eq!(post("blobs/missing", token, &query)?["missing"], json!([]));
    assert!(!renewal_due(&first, at + 107999)?);
    assert!(renewal_due(&first, at + 108000)?);
    let renewed = welcome(&a, at + 108000)?;
    assert!(
        hub.pull(text(&first, "lease"), Sequence(0), 16, at + 120000)
            .is_err()
    );
    hub.pull(text(&renewed, "lease"), Sequence(0), 16, at + 120000)?;
    let entity = id()?;
    let send = |r: &Root, w: &Value, c: Change| -> Result<Vec<u8>> {
        let batch = r.enqueue(
            &epoch,
            text(&w["maintenance"], "memberGeneration"),
            &id()?,
            vec![c],
        )?;
        encode(&batch)
    };
    let left = send(&a, &first, edit(&entity, "left", vec![]))?;
    let right = send(&b, &second, edit(&entity, "right", vec![]))?;
    let lease = text(&first, "lease");
    let other = text(&second, "lease");
    let before = hub.pull(lease, Sequence(0), 16, at)?;
    assert_eq!(
        hub.push_checked(
            lease,
            &[&left],
            at,
            WriteApproval::direct(&|| Err(Error("device_revoked")))
        ),
        Err(Error("device_revoked"))
    );
    assert_eq!(hub.pull(lease, Sequence(0), 16, at)?, before);
    let mut response = ureq::post(format!("{}/api/sync/push-window", local.endpoint))
        .header("Authorization", format!("Bearer {lease}"))
        .header("Content-Type", PUSH_MEDIA)
        .send(window(&[&left])?.as_slice())
        .unwrap();
    let receipt: Vec<Value> = serde_json::from_value(
        parse(&response.body_mut().read_to_vec().unwrap())?["receipts"].clone(),
    )?;
    assert_eq!(hub.push(lease, &[&left], at)?, receipt);
    a.acknowledge(&epoch, &receipt[0])?;
    let conflict = [post("push", other, &right)?];
    assert_eq!(conflict[0]["results"][0]["state"], "conflict");
    b.acknowledge(&epoch, &conflict[0])?;
    assert_eq!(b.watermark(&epoch)?.2, 0);
    let authors = BTreeMap::from([
        (
            g.device_id.clone(),
            a.signing_identity()?.verifying_key().to_bytes().to_vec(),
        ),
        (
            b.generation().device_id,
            b.signing_identity()?.verifying_key().to_bytes().to_vec(),
        ),
    ]);
    let page = parse(&get("pull?afterSeq=0&limit=16", other))?;
    assert!(
        String::from_utf8(get("events", other))
            .unwrap()
            .contains("event: latest")
    );
    println!("HTTP join handshake capabilities push push-window pull events missing put get");
    let mut gap = page.clone();
    gap["entries"].as_array_mut().unwrap().remove(0);
    assert!(b.apply_page(&epoch, &gap, &authors).is_err());
    assert!(
        b.receive_page(&epoch, &page, &authors, &BTreeSet::new())
            .is_err()
    );
    assert_eq!(b.watermark(&epoch)?.2, 0);
    let held_cache = {
        let s = b.inner.lock().unwrap();
        assert!(s.db[1].prepare("SELECT 1 FROM sync_cursor WHERE epoch=? AND pending_entry IS NOT NULL AND held_entries IS NULL")?.exists([&epoch])?);
        s.g.directory(&s.path).join("sync.sqlite")
    };
    fs::remove_file(&held_cache)?;
    assert!(
        b.replay_held(&epoch, &authors, &BTreeSet::from(["content".into()]))?
            .is_empty()
    );
    assert_eq!(b.watermark(&epoch)?.2, 0);
    assert!(
        b.receive_page(&epoch, &page, &authors, &BTreeSet::new())
            .is_err()
    );
    assert_eq!(
        b.replay_held(&epoch, &authors, &BTreeSet::from(["content".into()]))?
            .len(),
        2
    );
    assert_eq!(
        a.entity("content", "entry", &entity)?,
        b.entity("content", "entry", &entity)?
    );
    hub.revoke(&b.generation().device_id)?;
    assert_eq!(hub.grant(other, at), Err(Error("device_revoked")));
    assert_ne!(hub.grant("invalid", at), Err(Error("device_revoked")));
    assert!(welcome(&b, at).is_err());
    hub.approve(&b.generation().device_id, &b.prepare_sync_identity()?)?;
    assert!(hub.pull(other, Sequence(2), 16, at).is_err());
    let second = welcome(&b, at)?;
    let other = text(&second, "lease");
    for _ in 0..8 {
        send(&b, &second, edit(&id()?, "queued", vec![]))?;
    }
    let pending = b.pending_batches(&epoch)?;
    assert_eq!(pending.len(), 8);
    assert_eq!(
        b.push_pending(&epoch, |bytes| {
            hub.push(other, &frames(bytes)?, at)?;
            Err(UNKNOWN)
        }),
        Err(UNKNOWN)
    );
    assert_eq!(b.pending_batches(&epoch)?, pending);
    assert_eq!(
        b.push_pending(&epoch, |_| panic!("unverified retry")),
        Err(UNKNOWN)
    );
    assert_eq!(
        b.reconcile_pending(&epoch, |query| hub.receipt(other, query, at))?,
        8
    );
    assert!(b.pending_batches(&epoch)?.is_empty());
    assert_eq!(b.watermark(&epoch)?.2, 2);
    let mut payload = vec![0; MAX_OBJECT];
    getrandom::fill(&mut payload).unwrap();
    let blob = Blob {
        sha256: digest(&payload),
        bytes: Sequence(payload.len() as i64),
    };
    let file = send(&a, &first, edit(&id()?, "attachment", vec![blob.clone()]))?;
    assert!(hub.push(lease, &[&file], at).is_err());
    assert_eq!(a.watermark(&epoch)?.0, 10);
    a.store_sync_object(&blob, &payload[..])?;
    drop(payload);
    hub.push(lease, &[&file], at)?;
    let third = welcome(&c, at)?;
    let mut wire = vec![];
    let token = text(&third, "lease");
    let cut: ColdCut = serde_json::from_slice(&get("cold-v1", token))?;
    let mut response = ureq::get(format!(
        "{}/api/sync/cold-v1/pack?cut={}",
        local.endpoint,
        cut.id()?
    ))
    .header("Authorization", format!("Bearer {token}"))
    .call()
    .unwrap();
    assert_eq!(response.headers().get("Content-Type").unwrap(), COLD_MEDIA);
    response
        .body_mut()
        .as_reader()
        .take((MAX_OBJECT * 2) as u64)
        .read_to_end(&mut wire)?;
    assert!(wire.len() > MAX_OBJECT);
    let before = c.generation();
    let anchor = || Anchor {
        epoch: &epoch,
        hub: &g.device_id,
        generation: text(&third["maintenance"], "memberGeneration"),
        key: authors[&g.device_id].as_slice(),
    };
    assert!(c.install_cold(&cut, anchor(), &wire[..], 50).is_err());
    assert_eq!(before, c.generation());
    let limit = (MAX_OBJECT * 4) as u64;
    assert!(
        c.install_cold(
            &cut,
            Anchor {
                key: &[0; 32],
                ..anchor()
            },
            &wire[..],
            limit
        )
        .is_err()
    );
    let mut changed = wire.clone();
    *changed.last_mut().unwrap() ^= 1;
    assert!(c.install_cold(&cut, anchor(), &changed[..], limit).is_err());
    assert_eq!(before, c.generation());
    let events = c.install_cold(&cut, anchor(), &wire[..], (MAX_OBJECT * 4) as u64)?;
    assert_eq!(events.len(), 11);
    assert_ne!(before, c.generation());
    assert_eq!(c.watermark(&epoch)?, (11, 0, 11));
    assert_eq!(c.sync_object(&blob)?.metadata()?.len(), MAX_OBJECT as u64);
    assert_eq!(
        a.entity("content", "entry", &entity)?,
        c.entity("content", "entry", &entity)?
    );
    let branch = a.entity("content", "entry", &entity)?;
    let summary = engine::managed::branch_summary(&branch)?;
    let incoming = &summary["versions"][1];
    assert_eq!(incoming["content"]["title"], "right");
    let choice = json!({"fileId":entity,"transactionId":incoming["transactionId"],"conflictFingerprint":summary["fingerprint"]});
    let raw = encode(&a.queue_choice(
        &epoch,
        text(&first["maintenance"], "memberGeneration"),
        &id()?,
        choice,
    )?)?;
    a.inner.lock().unwrap().db[1].execute_batch("CREATE TEMP TRIGGER block_publish BEFORE UPDATE OF published ON hub_sync_log BEGIN SELECT RAISE(ABORT,'power loss');END;")?;
    assert!(hub.push(lease, &[&raw], at).is_err());
    assert_eq!(a.watermark(&epoch)?.0, 11);
    assert_eq!(hub.pull(other, Sequence(11), 16, at)?["entries"], json!([]));
    a.inner.lock().unwrap().db[1].execute_batch("DROP TRIGGER block_publish")?;
    let verdict = hub.push(lease, &[&raw], at)?;
    assert_eq!(verdict[0]["results"][0]["state"], "accepted");
    a.acknowledge(&epoch, &verdict[0])?;
    c.apply_page(&epoch, &hub.pull(other, Sequence(11), 16, at)?, &authors)?;
    let resolved = c.entity("content", "entry", &entity)?;
    assert_eq!(resolved["conflicts"], json!([]));
    assert_eq!(resolved["fields"]["title"]["value"], "right");
    assert_eq!(resolved, a.entity("content", "entry", &entity)?);
    println!("RESOLVE signed=1 fault=hidden retry=visible sequence=12");
    println!(
        "HUB {}",
        json!({"requests":["cold-v1","cold-v1/pack"],"cut":cut.id()?,"history":cut.history,"state":cut.state,"watermark":c.watermark(&epoch)?,"bytes":wire.len(),"events":events.len(),"groups":hub.measurements()})
    );
    relay_transfer(&a, &b, &account, at)?;
    Ok(())
}
use std::{
    io::{BufRead, BufReader},
    net::{TcpListener, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    thread,
};
#[test]
fn pinned_blob_resume_and_download() -> Result<()> {
    let (dir, proof, root) = create()?;
    let root = Arc::new(root);
    let space = root.generation().space_id;
    let join = |path: &str| {
        Root::open(
            &dir.path().join(path),
            Intent::Join {
                space: &space,
                device: &id()?,
            },
            proof.clone(),
        )
    };
    let sender = join("sender")?;
    let receiver = join("receiver")?;
    let epoch = id()?;
    let account = id()?;
    let leaf = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).map_err(|_| BAD)?;
    let pin = endpoint_pin(leaf.cert.der(), "127.0.0.1")?;
    #[expect(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf.cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(leaf.signing_key.serialize_der()).into(),
        )
        .unwrap();
    let hub = SyncHub::with_server_key(
        root.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
        pin.clone(),
    )?;
    let local = Loopback::listen(Some(Arc::new(hub)), Some(Arc::new(tls)))?;
    let client = HubClient {
        channel: None,
        address: local.endpoint.clone(),
        remote_address: String::new(),
        server_key: pin,
    };
    let welcome = |peer: &Root| {
        let probe = peer.signed_probe(
            &client.server_key,
            Some(&epoch),
            &ticket(peer, &account, now() * 1000)?,
            Some(json!({"platform":1,"content":1})),
        )?;
        client.handshake(peer, &probe, false, || Ok(()))
    };
    let first = welcome(&sender)?;
    let bytes = b"\0\xffbinary";
    let blob = Blob {
        sha256: digest(bytes),
        bytes: Sequence(bytes.len() as i64),
    };
    sender.store_sync_object(&blob, &bytes[..])?;
    sender.enqueue(
        &epoch,
        text(&first["maintenance"], "memberGeneration"),
        &id()?,
        vec![edit(&id()?, "attachment", vec![blob.clone()])],
    )?;
    assert_eq!(
        client.replicate(&sender, &first, &epoch, false, None, || root
            .sync_object(&blob)
            .is_err()),
        Err(DENY)
    );
    root.sync_object(&blob)?;
    assert_eq!(root.watermark(&epoch)?.0, 0);
    assert_eq!(sender.pending_batches(&epoch)?.len(), 1);
    for _ in 0..2 {
        client.replicate(&sender, &welcome(&sender)?, &epoch, false, None, || true)?;
    }
    assert!(sender.pending_batches(&epoch)?.is_empty());
    assert_eq!(root.watermark(&epoch)?.0, 1);
    client.replicate(&receiver, &welcome(&receiver)?, &epoch, false, None, || {
        true
    })?;
    let mut fetched = Vec::new();
    receiver.sync_object(&blob)?.read_to_end(&mut fetched)?;
    assert_eq!(fetched, bytes);
    assert_eq!(receiver.watermark(&epoch)?.2, 1);
    Ok(())
}
trait TestStream: Read + Write {}
impl<T: Read + Write> TestStream for T {}
#[derive(Default)]
struct Bucket {
    objects: BTreeMap<String, Vec<u8>>,
    writes: Vec<String>,
    pages: usize,
    downloads: usize,
}
pub(in crate::workspace) struct Loopback {
    pub endpoint: String,
    store: Arc<Mutex<Bucket>>,
    worker: Option<thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}
impl Drop for Loopback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.endpoint.split_once("://").unwrap().1);
        self.worker.take().unwrap().join().unwrap()
    }
}
impl Loopback {
    pub(in crate::workspace) fn start(hub: Option<Arc<SyncHub>>) -> Result<Self> {
        Self::listen(hub, None)
    }
    fn listen(hub: Option<Arc<SyncHub>>, tls: Option<Arc<rustls::ServerConfig>>) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let scheme = if tls.is_some() { "https" } else { "http" };
        let endpoint = format!("{scheme}://{}", listener.local_addr()?);
        let store = Arc::new(Mutex::new(Bucket::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let shared = store.clone();
        let stopping = stop.clone();
        let worker = thread::spawn(move || {
            for stream in listener.incoming() {
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                let socket = stream.unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut socket: Box<dyn TestStream> = match &tls {
                    Some(config) => Box::new(rustls::StreamOwned::new(
                        rustls::ServerConnection::new(config.clone()).unwrap(),
                        socket,
                    )),
                    None => Box::new(socket),
                };
                let mut input = BufReader::new(&mut socket);
                let mut first = String::new();
                input.read_line(&mut first).unwrap();
                let mut words = first.split_whitespace();
                let method = words.next().unwrap();
                let target = words.next().unwrap();
                let mut headers = BTreeMap::new();
                let mut body = vec![];
                loop {
                    let mut line = String::new();
                    assert!(input.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    let (k, v) = line.split_once(':').unwrap();
                    headers.insert(k.to_lowercase(), v.trim().to_owned());
                }
                let n = headers
                    .get("content-length")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                body.resize(n, 0);
                input.read_exact(&mut body).unwrap();
                let mut media = "application/octet-stream";
                let (status, reply) = if let Some(hub) = &hub {
                    if tls.is_some() && target.starts_with("/api/sync/blobs/") {
                        if target == "/api/sync/blobs/missing" {
                            assert_eq!(method, "POST");
                            assert_eq!(headers["content-type"], "application/json");
                        } else {
                            assert!(matches!(method, "GET" | "PUT"));
                            assert_eq!(headers["content-type"], "application/octet-stream");
                        }
                    }
                    let r = hub.serve(
                        method,
                        target,
                        headers.get("authorization").map_or("", String::as_str),
                        &body,
                        true,
                        now() * 1000,
                    );
                    media = r.media;
                    if let Some(stream) = r.stream {
                        assert!(r.body.is_empty());
                        write!(
                            socket,
                            "HTTP/1.1 200 OK\r\nContent-Type: {media}\r\nConnection: close\r\n\r\n"
                        )
                        .unwrap();
                        stream(&mut socket).unwrap();
                        continue;
                    }
                    (r.status, r.body)
                } else {
                    assert!(headers["authorization"].starts_with("AWS4-HMAC-SHA256 "));
                    assert_eq!(headers["x-amz-content-sha256"], digest(&body));
                    let mut bucket = shared.lock().unwrap();
                    let path = target.strip_prefix("/bucket/").unwrap();
                    if let Some(query) = path.strip_prefix('?') {
                        let query = url::form_urlencoded::parse(query.as_bytes())
                            .into_owned()
                            .collect::<BTreeMap<_, _>>();
                        let offset = query
                            .get("continuation-token")
                            .map_or(0, |n| n.parse::<usize>().unwrap());
                        bucket.pages += 1;
                        let keys = bucket
                            .objects
                            .keys()
                            .filter(|name| name.starts_with(&query["prefix"]))
                            .skip(offset)
                            .collect::<Vec<_>>();
                        let more = keys.len() > 1;
                        let entries = keys.first().map_or_else(String::new, |name| {
                            format!("<Contents><Key>{name}</Key></Contents>")
                        });
                        (200,format!("<ListBucketResult><EncodingType>url</EncodingType><IsTruncated>{more}</IsTruncated><NextContinuationToken>{}</NextContinuationToken>{entries}</ListBucketResult>",offset+1).into_bytes())
                    } else if method == "PUT" {
                        if headers.contains_key("if-none-match")
                            && bucket.objects.contains_key(path)
                        {
                            (412, vec![])
                        } else {
                            bucket.writes.push(path.into());
                            bucket.objects.insert(path.into(), body);
                            (200, vec![])
                        }
                    } else {
                        bucket.downloads += 1;
                        bucket
                            .objects
                            .get(path)
                            .map_or((404, vec![]), |bytes| (200, bytes.clone()))
                    }
                };
                write!(
                    socket,
                    "HTTP/1.1 {status} reply\r\nContent-Type: {media}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    reply.len()
                )
                .unwrap();
                socket.write_all(&reply).unwrap()
            }
        });
        Ok(Self {
            endpoint,
            store,
            worker: Some(worker),
            stop,
        })
    }
}
fn relay_transfer(a: &Arc<Root>, b: &Root, account: &str, ms: i64) -> Result<()> {
    let service = Loopback::start(None)?;
    let s3 = bucket(&service.endpoint)?;
    let g = a.generation();
    let epoch = id()?;
    let scope = PeerScope::new(&g.space_id, &epoch)?;
    let key = a.signing_identity()?;
    let trust = PeerTrust {
        scope: scope.clone(),
        account: account.into(),
        administrator: key.verifying_key().to_bytes().to_vec(),
        verified_at: ms / 1000,
        paused: false,
    };
    let m = a.sign_member(PeerMember {
        scope,
        account_id: account.into(),
        stream_id: id()?,
        device_id: g.device_id.clone(),
        generation: id()?,
        public_key: STANDARD.encode(&trust.administrator),
        revision: Sequence(1),
        revoked: false,
    })?;
    let audience = b.generation().device_id;
    let challenge = trust.offer(&m, &audience, "server", ms)?;
    let answer = a.answer_peer(&challenge, &audience, "server", ms)?;
    assert!(trust.accept(&m, challenge.clone(), &[0; 64], ms).is_err());
    let lease = trust.accept(&m, challenge, &answer, ms)?;
    let keys = RelayKeys::new(&[42; 32], &g.space_id, &epoch)?;
    let stream = RelayStream {
        trust: &trust,
        member: &m,
        s3: &s3,
        keys: &keys,
    };
    let src = b"payload";
    let blob = Blob {
        sha256: digest(src),
        bytes: Sequence(src.len() as i64),
    };
    a.store_sync_object(&blob, &src[..])?;
    let batch = a.enqueue(
        &epoch,
        &m.member.generation,
        &id()?,
        vec![edit(&id()?, "sealed", vec![blob.clone()])],
    )?;
    let name = stream.publish(a, batch.clone(), BTreeMap::new(), ms)?;
    {
        let store = service.store.lock().unwrap();
        assert!(
            store.writes[0].contains("blobs/")
                && store.writes[1].contains("batches/")
                && store.writes[2].ends_with("head.enc")
        );
        assert!(
            !store
                .objects
                .values()
                .any(|bytes| bytes.windows(src.len()).any(|w| w == src))
        );
    }
    let mut lan = LanPeer::new(a.clone(), trust.clone())?;
    lan.update(m.clone())?;
    let receiver = a.sign_member(PeerMember {
        scope: trust.scope.clone(),
        account_id: account.into(),
        stream_id: id()?,
        device_id: audience.clone(),
        generation: id()?,
        public_key: STANDARD.encode(b.signing_identity()?.verifying_key().as_bytes()),
        revision: Sequence(1),
        revoked: false,
    })?;
    lan.update(receiver.clone())?;
    let ip = std::net::IpAddr::from([127, 0, 0, 1]);
    let challenge = trust.offer(&m, &audience, "server", ms)?;
    let offer = encode(&json!({"device":audience,"challenge":challenge}))?;
    let proof = lan.control("/api/sync/peer/offer", ip, &offer, ms)?;
    trust.accept(&m, challenge, &decode(text(&proof, "signature"))?, ms)?;
    let response = b.answer_peer(
        &serde_json::from_value(proof["challenge"].clone())?,
        &g.device_id,
        "client",
        ms,
    )?;
    let accept = encode(
        &json!({"device":audience,"nonce":proof["challenge"]["nonce"],"signature":STANDARD.encode(response)}),
    )?;
    let reply = lan.control("/api/sync/peer/accept", ip, &accept, ms)?;
    assert!(
        lan.control("/api/sync/peer/accept", ip, &accept, ms)
            .is_err()
    );
    let auth = format!("Bearer {}", text(&reply, "token"));
    let direct = |path: &str| {
        lan.sealed(
            &format!("/api/sync/peer/sealed?key={path}"),
            ip,
            &auth,
            ms,
            |name| Ok(service.store.lock().unwrap().objects[&format!("notes/{name}")].clone()),
        )
        .ok()
    };
    let received = stream
        .next(b, &BTreeMap::new(), ms, direct)?
        .ok_or(MISSING)?;
    let expected = &batch.units[0].changes[0].entity_id;
    assert_eq!(stream.receive(b, ms, direct)?.len(), 1);
    assert_eq!(
        b.entity("content", "entry", expected)?["fields"]["title"]["value"],
        "sealed"
    );
    let mut revoke = receiver.member;
    revoke.revoked = true;
    revoke.revision = Sequence(2);
    lan.update(a.sign_member(revoke)?)?;
    assert!(
        lan.sealed(
            "/api/sync/peer/sealed?key=blobs/key",
            ip,
            &auth,
            ms,
            |_| Ok(vec![])
        )
        .is_err()
    );
    assert_eq!(encode(&received)?, encode(&batch)?);
    assert_eq!(service.store.lock().unwrap().downloads, 0);
    stream
        .next(b, &BTreeMap::new(), ms, |_| Some(vec![0; 100]))?
        .ok_or(MISSING)?;
    assert_eq!(service.store.lock().unwrap().downloads, 2);
    assert_eq!(b.sync_object(&blob)?.metadata()?.len(), src.len() as u64);
    let mut revoked = m.member.clone();
    revoked.revoked = true;
    let retired = a.sign_member(revoked)?;
    assert!(lease.sealed(&trust, &retired, ms, || Ok(vec![])).is_err());
    assert!(
        trust
            .offer(&m, &audience, "server", ms + 604801000)
            .is_err()
    );
    let batch = a.enqueue(
        &epoch,
        &m.member.generation,
        &id()?,
        vec![edit(&id()?, "second", vec![])],
    )?;
    let heads = BTreeMap::from([(m.member.stream_id.clone(), Sequence(1))]);
    stream.publish(a, batch, heads.clone(), ms)?;
    assert_eq!(stream.receive(b, ms, |_| None)?.len(), 1);
    assert!(stream.receive(b, ms, |_| None)?.is_empty());
    service
        .store
        .lock()
        .unwrap()
        .objects
        .remove(&format!("notes/{name}"));
    assert!(matches!(
        stream.next(b, &BTreeMap::new(), ms, |_| None),
        Err(Error("peer_waiting_dependency"))
    ));
    let store = service.store.lock().unwrap();
    println!(
        "PEER pages={} writes={} direct=4 applied=2 fallback=2 gap=blocked revoked=blocked expired=blocked",
        store.pages,
        store.writes.len()
    );
    Ok(())
}
fn shared(root: Arc<Root>, path: &Path) -> Result<Arc<catalog::Host>> {
    fs::create_dir(path)?;
    catalog::Host::new(
        root,
        catalog::Options {
            settings: path.into(),
            installation: id()?,
            backend: "windows".into(),
            frontend: "desktop".into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        },
        vec![],
    )
}
#[test]
fn merge_preserves_placement_but_uses_destination_list() -> Result<()> {
    let (dir, _proof, root) = create()?;
    let root = Arc::new(root);
    let host = shared(root.clone(), &dir.path().join("settings"))?;
    let workspace = id()?;
    let input = json!({"action":"create","name":"Harbor","workspaceId":workspace,"context":host.context(),"requestId":id()?,"state":root.read_workbench()?["state"]});
    let packet = json!({"format":1,"id":"placement","operationId":"platform.workspaces.change","input":input});
    let reply = json!(
        host.api()
            .handle_frame(&Default::default(), &encode(&packet)?)
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let (_target_dir, _target_proof, target) = create()?;
    let target = target.inner.lock().unwrap();
    let source = root.inner.lock().unwrap();
    let original = position::placement(&source.db[1], &workspace)?;
    let destination = &target.g.space_id;
    let batches = source.migration_batches(destination)?;
    let change = batches
        .iter()
        .flat_map(|(_, changes)| changes)
        .find(|change| change.entity_id == workspace)
        .ok_or(MISSING)?;
    let placement = &change.fields["placement"].value;
    let mut expected = original.clone();
    expected["listGeneration"] = json!(destination);
    assert_eq!(placement, &expected);
    assert_eq!(position::placement(&source.db[1], &workspace)?, original);
    let accept =
        |value| position::accept(&target.db[1], destination, &workspace, value, &Value::Null);
    assert_eq!(accept(&original), Err(INVALID));
    assert!(accept(placement)?);
    Ok(())
}
#[test]
fn baseline_requires_intact_objects_and_verified_retirement() -> Result<()> {
    let (dir, _proof, root) = create()?;
    let root = Arc::new(root);
    let path = {
        let s = root.inner.lock().unwrap();
        let path: String =
            s.db[1].query_row("SELECT relative_path FROM file_objects", [], |r| r.get(0))?;
        s.path.join("files").join(path)
    };
    assert!(root.preflight_workbench_baseline()?);
    let original = fs::read(&path)?;
    let mut corrupt = original.clone();
    corrupt[0] ^= 1;
    fs::write(&path, corrupt)?;
    assert_eq!(root.preflight_workbench_baseline(), Err(CONFLICT));
    fs::remove_file(&path)?;
    assert_eq!(root.preflight_workbench_baseline(), Err(CONFLICT));
    fs::write(&path, original)?;
    assert!(root.preflight_workbench_baseline()?);
    let host = shared(root.clone(), &dir.path().join("settings"))?;
    let call = |op: &str, input: Value| -> Result<Value> {
        let raw = serde_json::value::to_raw_value(&input)?;
        let reply = host.api().invoke(
            &reeflat_contract::broker::Context::default(),
            op,
            Some(&raw),
        );
        Ok(serde_json::from_str(reply.value.ok_or(BAD)?.get())?)
    };
    let home = call(
        "platform.settings.shared.read",
        json!({"key":"mobile-home","defaultValue":null}),
    )?;
    let mut value = home["value"].clone();
    value["tabs"] = json!(["welcome/main"]);
    call(
        "platform.settings.shared.change",
        json!({"key":"mobile-home","state":home["state"],"requestId":id()?,"value":value}),
    )?;
    assert!(root.preflight_workbench_baseline()?);
    let s = root.inner.lock().unwrap();
    assert!(s.sync_binding()?.is_null());
    assert!(!s.db[1].prepare("SELECT 1 FROM sync_outbox")?.exists([])?);
    drop(s);
    host.close();
    drop(host);
    maintenance::publish_existing(dir, _proof, root)
}
#[test]
fn managed_roundtrip() -> Result<()> {
    let (parent, proof, root) = create()?;
    let a = Arc::new(root);
    let g = a.generation();
    let b = Arc::new(Root::open(
        &parent.path().join("other"),
        Intent::Join {
            space: &g.space_id,
            device: &id()?,
        },
        proof.clone(),
    )?);
    let c = Arc::new(Root::open(
        &parent.path().join("blank"),
        Intent::Join {
            space: &g.space_id,
            device: &id()?,
        },
        proof,
    )?);
    let sender = shared(a.clone(), &parent.path().join("first-settings"))?;
    let account = id()?;
    let epoch = id()?;
    let hub = SyncHub::new(
        a.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let handshake = |root: &Root| -> Result<Value> {
        let ms = now() * 1000;
        hub.handshake(
            &root.signed_probe(
                &hub.server_key(),
                Some(&epoch),
                &ticket(root, &account, ms)?,
                Some(json!({"platform":1,"content":1})),
            )?,
            false,
            true,
            ms,
        )
    };
    let first = handshake(&a)?;
    let welcome = handshake(&b)?;
    let third = handshake(&c)?;
    let call = |h: &catalog::Host, name: &str, v: Value| -> Result<Value> {
        let raw = serde_json::value::to_raw_value(&v)?;
        let answer = h.api().invoke(
            &reeflat_contract::broker::Context::default(),
            name,
            Some(&raw),
        );
        assert!(answer.error.is_none(), "{name}: {:?}", answer.error);
        Ok(serde_json::from_str(answer.value.ok_or(BAD)?.get())?)
    };
    let read = |h: &catalog::Host| {
        call(
            h,
            "platform.settings.shared.read",
            json!({"key":"accent","defaultValue":"blue"}),
        )
    };
    let request = id()?;
    let prior = read(&sender)?;
    let selected = call(
        &sender,
        "platform.settings.shared.change",
        json!({"key":"accent","value":"red","requestId":request,"state":prior["state"]}),
    )?;
    let batch = a.enqueue_file(
        &epoch,
        text(&first["maintenance"], "memberGeneration"),
        &request,
    )?;
    let blob = batch.units[0].changes[0].blobs[0].clone();
    let mut bytes = vec![];
    a.sync_object(&blob)?.read_to_end(&mut bytes)?;
    let ms = now() * 1000;
    assert_eq!(first["inlineFile"], 1);
    let frame = window(&[&encode(&batch)?])?;
    let inline = inline_bytes(&a, &batch.units, frame.len())?.ok_or(BAD)?;
    assert_eq!(inline, bytes);
    let mut request_frame = attach_inline(&frame, &inline)?;
    let auth = format!("Bearer {}", text(&first, "lease"));
    assert_ne!(
        hub.serve(
            "POST",
            "/api/sync/push-window?extra=1",
            &auth,
            &request_frame,
            true,
            ms
        )
        .status,
        200
    );
    assert_eq!(a.watermark(&epoch)?.0, 0);
    request_frame[4] ^= 1;
    assert_ne!(
        hub.serve(
            "POST",
            "/api/sync/push-window",
            &auth,
            &request_frame,
            true,
            ms
        )
        .status,
        200
    );
    assert_eq!(a.watermark(&epoch)?.0, 0);
    request_frame[4] ^= 1;
    assert_eq!(
        hub.serve(
            "POST",
            "/api/sync/push-window",
            &auth,
            &request_frame,
            true,
            ms
        )
        .status,
        200
    );
    let receipt = hub.push(text(&first, "lease"), &[&encode(&batch)?], ms)?;
    let packed = hub.serve(
        "GET",
        "/api/sync/pull?afterSeq=0&limit=1&inline=1",
        &format!("Bearer {}", text(&welcome, "lease")),
        &[],
        true,
        ms,
    );
    assert_eq!(packed.status, 200);
    let (payload, inline) = split_inline(&packed.body)?;
    assert_eq!(inline, Some(bytes.as_slice()));
    assert_eq!(parse(payload)?["entries"][0]["requestId"], request);
    assert_eq!(a.watermark(&epoch)?.0, 1);
    a.acknowledge(&epoch, &receipt[0])?;
    let authors = BTreeMap::from([(
        g.device_id.clone(),
        a.signing_identity()?.verifying_key().to_bytes().to_vec(),
    )]);
    let page = hub.pull(text(&welcome, "lease"), Sequence(0), 32, ms)?;
    let peer = shared(b.clone(), &parent.path().join("second-settings"))?;
    assert!(b.apply_page(&epoch, &page, &authors).is_err());
    assert_eq!(peer.content_revision("platform"), 0);
    assert_eq!(b.watermark(&epoch)?.2, 0);
    b.store_sync_object(&blob, &bytes[..])?;
    assert_eq!(b.apply_page(&epoch, &page, &authors)?.len(), 3);
    assert!(peer.content_revision("platform") > 0);
    assert_eq!(read(&peer)?, selected);
    let mut wire = vec![];
    let cut = hub.cold_pack(text(&third, "lease"), ms, &mut wire)?;
    let anchor = || Anchor {
        epoch: &epoch,
        hub: &g.device_id,
        generation: text(&third["maintenance"], "memberGeneration"),
        key: &authors[&g.device_id],
    };
    let before = c.generation();
    for index in 0..4 {
        struct Concurrent<'a> {
            input: &'a [u8],
            root: &'a Root,
            index: Option<usize>,
        }
        impl Read for Concurrent<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if let Some(i) = self.index.take() {
                    let s = self.root.inner.lock().unwrap();
                    s.db[i]
                        .execute("UPDATE store_generation SET generation=generation", [])
                        .unwrap();
                }
                self.input.read(buf)
            }
        }
        let concurrent = Concurrent {
            input: &wire,
            root: &c,
            index: Some(index),
        };
        assert_eq!(
            c.install_cold(&cut, anchor(), concurrent, 1 << 24),
            Err(CONFLICT)
        );
        assert_eq!(c.generation(), before);
        assert_eq!(c.watermark(&epoch)?, (0, 0, 0))
    }
    c.install_cold(&cut, anchor(), &wire[..], 1 << 24)?;
    let fresh = shared(c.clone(), &parent.path().join("third-settings"))?;
    assert_eq!(read(&fresh)?, selected);
    let modify = |h: &catalog::Host, root: &Root, w: &Value, color: &str| -> Result<Batch> {
        let request = id()?;
        call(
            h,
            "platform.settings.shared.change",
            json!({"key":"accent","value":color,"requestId":request,"state":selected["state"]}),
        )?;
        root.enqueue_file(
            &epoch,
            text(&w["maintenance"], "memberGeneration"),
            &request,
        )
    };
    let left = modify(&sender, &a, &first, "amber")?;
    let right = modify(&peer, &b, &welcome, "green")?;
    let remote = &right.units[0].changes[0].blobs[0];
    a.store_sync_object(remote, b.sync_object(remote)?)?;
    let wrong = mobile::invalid_version(right.clone(), &b, "previousVersionId", json!(id()?))?;
    assert!(
        hub.push(text(&handshake(&b)?, "lease"), &[&wrong], now() * 1000)
            .is_err()
    );
    for (root, batch, expected) in [(&a, &left, "accepted"), (&b, &right, "conflict")] {
        let object = &batch.units[0].changes[0].blobs[0];
        c.store_sync_object(object, root.sync_object(object)?)?;
        if expected == "conflict" {
            a.store_sync_object(object, root.sync_object(object)?)?
        }
        let renewed = handshake(root)?;
        let response = hub.push(text(&renewed, "lease"), &[&encode(batch)?], now() * 1000)?;
        assert_eq!(response[0]["results"][0]["state"], expected);
        root.acknowledge(&epoch, &response[0])?;
    }
    let mut owners = authors.clone();
    owners.insert(
        b.generation().device_id,
        b.signing_identity()?.verifying_key().to_bytes().to_vec(),
    );
    let accepted = &left.units[0].changes[0].blobs[0];
    b.store_sync_object(accepted, a.sync_object(accepted)?)?;
    b.apply_page(
        &epoch,
        &hub.pull(
            text(&handshake(&b)?, "lease"),
            Sequence(1),
            32,
            now() * 1000,
        )?,
        &owners,
    )
    .expect("the writer must replay its own conflict");
    let summary = a.file_conflicts(&Value::Null)?;
    let other = b.file_conflicts(&Value::Null)?;
    {
        let replica = b.inner.lock().unwrap();
        recovery::closure(&replica.path, &replica.db[1], &replica.g)?;
        let branch=replica.db[1].query_row("SELECT b.version_id,b.object_id,b.previous_version_id,b.replaced_by_version_id,o.content_hash,o.size,o.relative_path FROM managed_file_branches b JOIN file_objects o USING(object_id) WHERE b.request_id=?",[&right.request_id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,String>(4)?,row.get::<_,u64>(5)?,row.get::<_,String>(6)?)))?;
        assert_ne!(branch.0, branch.3);
        assert_eq!(branch.4, remote.sha256);
        let actual = if let Some(payload) = database::payload(&replica.db[1], &branch.1)? {
            (payload.len() as u64, digest(payload))
        } else {
            recovery::hash_file(&replica.path.join("files").join(&branch.6))?
        };
        assert_eq!(actual, (branch.5, branch.4));
        assert_eq!(replica.db[1].query_row("SELECT count(*) FROM entity_ownerships WHERE entity_id IN (?,?) AND purged_at IS NULL",params![branch.0,branch.1],|row|row.get::<_,i64>(0))?,2);
    }
    assert_eq!(
        summary["items"][0]["fingerprint"],
        other["items"][0]["fingerprint"]
    );
    assert_eq!(
        other["items"][0]["versions"][1]["transactionId"],
        right.request_id
    );
    assert_eq!(read(&peer)?, read(&sender)?);
    assert_eq!(summary["unresolved"], 1);
    let item = &summary["items"][0];
    assert_eq!(item["versions"][1]["transactionId"], right.request_id);
    let ancestor = json!({"fileId":item["fileId"],"conflictFingerprint":item["fingerprint"],"transactionId":null});
    assert_eq!(a.file_choice(&ancestor)?, blob);
    assert_eq!(b.file_choice(&ancestor)?, blob);
    let choice = json!({"fileId":item["fileId"],"conflictFingerprint":item["fingerprint"],"transactionId":right.request_id});
    let decision = a.queue_choice(
        &epoch,
        text(&first["maintenance"], "memberGeneration"),
        &id()?,
        choice,
    )?;
    let renewed = handshake(&a)?;
    let outcome = hub.push(
        text(&renewed, "lease"),
        &[&encode(&decision)?],
        now() * 1000,
    )?;
    assert_eq!(outcome[0]["results"][0]["state"], "accepted");
    c.apply_page(
        &epoch,
        &hub.pull(
            text(&handshake(&c)?, "lease"),
            Sequence(1),
            32,
            now() * 1000,
        )?,
        &owners,
    )?;
    assert_eq!(read(&sender)?["value"], "green");
    assert_eq!(read(&fresh)?, read(&sender)?);
    assert_eq!(c.file_conflicts(&Value::Null)?["unresolved"], 0);
    println!("FILE branch=2 decision=signed selected=remote peer=verified");
    let home = |h: &catalog::Host| {
        call(
            h,
            "platform.settings.shared.read",
            json!({"key":"mobile-home","defaultValue":null}),
        )
    };
    let baseline = a.mobile_baseline(&epoch)?.ok_or(BAD)?;
    let batch = a.enqueue_file(
        &epoch,
        text(&first["maintenance"], "memberGeneration"),
        &baseline,
    )?;
    let blob = &batch.units[0].changes[0].blobs[0];
    c.store_sync_object(blob, a.sync_object(blob)?)?;
    let receipt = hub.push(
        text(&handshake(&a)?, "lease"),
        &[&encode(&batch)?],
        now() * 1000,
    )?;
    a.acknowledge(&epoch, &receipt[0])?;
    assert_eq!(a.mobile_baseline(&epoch)?, None);
    c.apply_page(
        &epoch,
        &hub.pull(
            text(&handshake(&c)?, "lease"),
            Sequence(4),
            32,
            now() * 1000,
        )?,
        &owners,
    )?;
    let initial = home(&sender)?;
    println!("mobile baseline sent");
    assert_eq!(initial, home(&fresh)?);
    println!("mobile baseline received");
    for (host, device, tab, expected) in [
        (&sender, &a, "welcome/main", "accepted"),
        (&fresh, &c, "journal/main", "conflict"),
    ] {
        let mut value = initial["value"].clone();
        value["tabs"] = json!([tab]);
        let request = id()?;
        call(
            host,
            "platform.settings.shared.change",
            json!({"key":"mobile-home","value":value,"state":initial["state"],"requestId":request}),
        )?;
        let session = handshake(device)?;
        let batch = device.enqueue_file(
            &epoch,
            text(&session["maintenance"], "memberGeneration"),
            &request,
        )?;
        let blob = &batch.units[0].changes[0].blobs[0];
        if expected == "conflict" {
            a.store_sync_object(blob, device.sync_object(blob)?)?;
        }
        let receipt = hub.push(text(&session, "lease"), &[&encode(&batch)?], now() * 1000)?;
        assert_eq!(receipt[0]["results"][0]["state"], expected);
    }
    let split = home(&sender)?;
    assert_eq!(split["value"], initial["value"]);
    let branches = split["conflict"]["branches"].as_array().ok_or(BAD)?;
    assert_eq!(branches.len(), 2);
    let heads: Vec<String> = serde_json::from_value(split["conflict"]["heads"].clone())?;
    assert!(heads[0] < heads[1]);
    assert_eq!(
        split["state"],
        digest(format!("mobile-home\0{}", heads.join("\0")))
    );
    assert_eq!(split["state"], split["conflict"]["fingerprint"]);
    assert_ne!(branches[0]["value"]["tabs"], branches[1]["value"]["tabs"]);
    println!("MOBILE_HOME branches=2 signed=true sorted=true fingerprint=verified");
    sender.close();
    peer.close();
    fresh.close();
    println!(
        "MANAGED file/version/object=3 queued=1 missing=blocked concurrent=4 visible=1 cold=1"
    );
    Ok(())
}
#[test]
fn membership_and_baseline() -> Result<()> {
    let (_dir, _proof, root) = create()?;
    let a = Arc::new(root);
    let epoch = id()?;
    let account = id()?;
    let ms = now() * 1000;
    let hub = SyncHub::new(
        a.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let auth = |at| -> Result<String> {
        let probe = a.signed_probe(
            &hub.server_key(),
            Some(&epoch),
            &ticket(&a, &account, at)?,
            Some(json!({"platform":1,"content":1})),
        )?;
        Ok(format!(
            "Bearer {}",
            text(&hub.handshake(&probe, false, true, at)?, "lease")
        ))
    };
    let bearer = auth(ms)?;
    for seed in 1..128 {
        hub.approve(
            &id()?,
            &B64.encode(
                SigningKey::from_bytes(&[seed; 32])
                    .verifying_key()
                    .to_bytes(),
            ),
        )?;
    }
    assert_eq!(hub.approve(&id()?, &a.prepare_sync_identity()?), Err(DENY));
    {
        let s = a.inner.lock().unwrap();
        s.db[1].execute(
            "UPDATE sync_cursor SET latest_seq=1,visible_seq=1,floor_seq=1 WHERE epoch=?",
            [&epoch],
        )?;
        for key in ["a", "b"] {
            s.db[1].execute("INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(1,'content','entry',?,?)",params![key,encode(&json!({"entityId":key}))?])?;
        }
    }
    let get = |suffix: &str, b: &str, time| {
        hub.serve(
            "GET",
            &format!("/api/sync/pull?limit=1&{suffix}"),
            b,
            &[],
            true,
            time,
        )
    };
    let prompt = get("afterSeq=0", &bearer, ms);
    assert_eq!(prompt.status, 410);
    let query = format!(
        "baselineToken={}",
        text(&parse(&prompt.body)?, "baselineToken")
    );
    let first = parse(&get(&query, &bearer, ms).body)?;
    assert_eq!(first["entities"][0]["entityId"], "a", "{first}");
    let next = format!("{query}&pageToken={}", text(&first, "nextPageToken"));
    let second = parse(&get(&next, &bearer, ms).body)?;
    assert_eq!(second["entities"][0]["entityId"], "b");
    assert_eq!(get(&next, &auth(ms + 601000)?, ms + 601000).status, 410);
    let mut batch = a.enqueue(
        &epoch,
        &a.member_generation(&epoch)?.ok_or(BAD)?,
        &id()?,
        vec![edit(&id()?, "prefix", vec![])],
    )?;
    let good = encode(&batch)?;
    batch.request_id = id()?;
    let token = bearer.strip_prefix("Bearer ").unwrap();
    let prefix = hub.push(token, &[&good, &encode(&batch)?], ms)?;
    assert_eq!(prefix.len(), 1);
    assert_eq!(a.watermark(&epoch)?.0, 2);
    assert_eq!(hub.push(token, &[&good], ms)?, prefix);
    println!("MEMBERS cap=128 denied=129 baseline=2 expired=410 prefix=1 replay=1");
    Ok(())
}
#[test]
fn parallel_windows() -> Result<()> {
    let (_dir, _proof, root) = create()?;
    let a = Arc::new(root);
    let epoch = id()?;
    let account = id()?;
    let ms = now() * 1000;
    let hub = SyncHub::new(
        a.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let probe = a.signed_probe(
        &hub.server_key(),
        Some(&epoch),
        &ticket(&a, &account, ms)?,
        Some(json!({"content":1})),
    )?;
    let auth = hub.handshake(&probe, false, true, ms)?;
    let generation = text(&auth["maintenance"], "memberGeneration");
    let lease = text(&auth, "lease");
    let mut windows = vec![];
    for _ in 0..4 {
        let mut batch = vec![];
        for _ in 0..8 {
            batch.push(encode(&a.enqueue(
                &epoch,
                generation,
                &id()?,
                vec![edit(&id()?, "parallel", vec![])],
            )?)?);
        }
        windows.push(batch)
    }
    let barrier = std::sync::Barrier::new(windows.len());
    let pending = thread::scope(|scope| {
        let jobs = windows
            .iter()
            .map(|window| {
                scope.spawn(|| {
                    barrier.wait();
                    hub.push(
                        lease,
                        &window.iter().map(Vec::as_slice).collect::<Vec<_>>(),
                        ms,
                    )
                })
            })
            .collect::<Vec<_>>();
        jobs.into_iter()
            .map(|job| job.join().unwrap())
            .collect::<Result<Vec<_>>>()
    })?;
    assert!(pending.iter().all(|reply| reply.len() == 8));
    assert_eq!(a.watermark(&epoch)?.0, 32);
    let page = hub.pull(lease, Sequence(0), 32, ms)?;
    assert_eq!(page["entries"].as_array().unwrap().len(), 32);
    println!("PARALLEL {}", json!(hub.measurements()));
    Ok(())
}

#[test]
fn rename_echo_then_create() -> Result<()> {
    use crate::workspace::catalog::{Host, Options, builtin_packages};
    let _fixtures = crate::workspace::tests::SERVICE_FIXTURES
        .each_ref()
        .map(|slot| slot.lock().unwrap_or_else(|error| error.into_inner()));
    let (dir, proof, root) = create()?;
    let a = Arc::new(root);
    let g = a.generation();
    let b = Root::open(
        &dir.path().join("replica"),
        Intent::Join {
            space: &g.space_id,
            device: &id()?,
        },
        proof,
    )?;
    let settings = dir.path().join("installation");
    std::fs::create_dir(&settings)?;
    let host = Host::new(
        a.clone(),
        Options {
            settings,
            installation: id()?,
            backend: "windows".into(),
            frontend: "desktop".into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        },
        builtin_packages()?,
    )?;
    let epoch = id()?;
    let account = id()?;
    let at = now() * 1000;
    let hub = SyncHub::new(
        a.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let connect = |r: &Root| -> Result<Value> {
        let probe = r.signed_probe(
            &hub.server_key(),
            Some(&epoch),
            &ticket(r, &account, at)?,
            Some(json!({"platform":1,"content":1})),
        )?;
        hub.handshake(&probe, false, true, at)
    };
    let first = connect(&a)?;
    let second = connect(&b)?;
    let binding = json!({"role":"hub","epoch":epoch,"memberGeneration":first["maintenance"]["memberGeneration"]});
    a.inner.lock().unwrap().db[0].execute(
        "INSERT OR REPLACE INTO app_settings VALUES(?,'sync-v1-binding',?,?)",
        params![
            format!("device:{}", g.device_id),
            canonical(&binding)?,
            now()
        ],
    )?;
    a.inner.lock().unwrap().refresh_publication()?;
    let workspace = id()?;
    let panel = id()?;
    for (operation, mut input) in [
        (
            "preferences",
            json!({"preferences":{"id":id()?,"revision":0,"globalThemeKey":"kestrel-web","workspaceSidebarVisible":true,"panelHeadersVisible":true}}),
        ),
        (
            "change",
            json!({"action":"create","workspaceId":workspace,"name":"shared"}),
        ),
        (
            "change",
            json!({"action":"createPanel","workspaceId":workspace,"panelId":panel,"moduleKey":"welcome","viewKey":"main"}),
        ),
    ] {
        input["requestId"] = json!(id()?);
        input["context"] = json!(host.context());
        if operation == "change" {
            input["state"] = a.read_workbench()?["state"].clone();
        }
        let packet = json!({"format":1,"id":"workbench","operationId":format!("platform.workspaces.{operation}"),"input":input});
        let response = json!(
            host.api()
                .handle_frame(&Default::default(), &encode(&packet)?)
        );
        assert_eq!(response["ok"], true, "{response}");
        let batches = a.pending_batches(&epoch)?;
        assert_eq!(batches.len(), 1);
        let reply = hub.push(text(&first, "lease"), &[&batches[0]], now() * 1000)?;
        a.acknowledge(&epoch, &reply[0])?;
    }
    let page = hub.pull(text(&second, "lease"), Sequence(0), 16, at)?;
    b.apply_page(
        &epoch,
        &page,
        &BTreeMap::from([(
            g.device_id.clone(),
            a.signing_identity()?.verifying_key().to_bytes().to_vec(),
        )]),
    )?;
    let result = b.read_workbench()?;
    assert_eq!(result["preferences"]["globalThemeKey"], "kestrel-web");
    assert_eq!(result["panels"][0]["panelId"], panel);
    for (root, width, sidebar) in [(a.as_ref(), 0.55, 192), (&b, 0.85, 280)] {
        let device = root.generation().device_id;
        let widths = root.sidebar(&device, None)?;
        root.sidebar(
            &device,
            Some((text(&widths, "state"), "workspace-sidebar", sidebar)),
        )?;
        assert_eq!(
            root.sidebar(&device, None)?["widths"]["workspace-sidebar"],
            sidebar
        );
        let state = root.panel_layout(&device, &workspace, &panel, None)?;
        let layout = PanelLayout {
            x: 0.,
            y: 0.,
            width,
            height: 1.,
            z_index: 0,
            locked: false,
            view_config_json: "{}".into(),
        };
        root.panel_layout(
            &device,
            &workspace,
            &panel,
            Some((&state.layout_state, &layout)),
        )?;
        assert!(root.pending_batches(&epoch)?.is_empty());
    }
    assert_ne!(
        a.panel_layout(&g.device_id, &workspace, &panel, None)?
            .layout,
        b.panel_layout(&b.generation().device_id, &workspace, &panel, None)?
            .layout
    );
    let b = Arc::new(b);
    let peer = b.generation().device_id;
    let settings = dir.path().join("second-installation");
    std::fs::create_dir(&settings)?;
    let second_host = Host::new(
        b.clone(),
        Options {
            settings,
            installation: id()?,
            backend: "windows".into(),
            frontend: "desktop".into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        },
        builtin_packages()?,
    )?;
    let peer_binding = json!({"role":"client","serverKey":hub.server_key(),"epoch":epoch,"memberGeneration":second["maintenance"]["memberGeneration"]});
    b.inner.lock().unwrap().db[0].execute(
        "INSERT OR REPLACE INTO app_settings VALUES(?,'sync-v1-binding',?,?)",
        params![format!("device:{peer}"), canonical(&peer_binding)?, now()],
    )?;
    b.inner.lock().unwrap().refresh_publication()?;
    b.accept_seal(
        &epoch,
        &hub.server_key(),
        &second["maintenance"],
        &Value::Null,
        false,
    )?;
    let authors = BTreeMap::from([(
        peer,
        b.signing_identity()?.verifying_key().to_bytes().to_vec(),
    )]);
    let mut preferences = result["preferences"].clone();
    preferences["globalThemeKey"] = json!("reeflat-default");
    let mut before_echo = None;
    let mut cursor: Sequence = serde_json::from_value(page["latestSeq"].clone())?;
    let rename = |name: &str| -> Result<()> {
        let input = json!({"action":"rename","name":name,"workspaceId":workspace,"context":second_host.context(),"requestId":id()?,"state":b.read_workbench()?["state"]});
        let packet = json!({"format":1,"id":"rename","operationId":"platform.workspaces.change","input":input});
        let response = json!(
            second_host
                .api()
                .handle_frame(&Default::default(), &encode(&packet)?)
        );
        assert_eq!(response["ok"], true, "{response}");
        Ok(())
    };
    let neighbor = id()?;
    let submit = |mut input: Value| -> Result<()> {
        input["requestId"] = json!(id()?);
        input["context"] = json!(second_host.context());
        input["state"] = b.read_workbench()?["state"].clone();
        let packet = json!({"format":1,"id":"placement","operationId":"platform.workspaces.change","input":input});
        let response = json!(
            second_host
                .api()
                .handle_frame(&Default::default(), &encode(&packet)?)
        );
        assert_eq!(response["ok"], true, "{response}");
        Ok(())
    };
    let mut previous = String::new();
    for index in 74..=78 {
        if index == 74 {
            submit(json!({"action":"create","workspaceId":neighbor,"name":"Calendar"}))?;
        } else {
            let (left, right) = if index % 2 == 1 {
                (neighbor.as_str(), "")
            } else {
                ("", neighbor.as_str())
            };
            submit(
                json!({"action":"reorder","workspaceId":workspace,"listGeneration":g.space_id,"leftId":left,"rightId":right}),
            )?;
        }
        let pending = b.pending_batches(&epoch)?;
        assert_eq!(pending.len(), 1);
        let batch: Batch = serde_json::from_slice(&pending[0])?;
        let unit = &batch.units[0];
        assert_eq!(unit.changes.len(), 1);
        let change = &unit.changes[0];
        if index != 74 {
            assert_eq!(change.entity_id, workspace);
            assert!(!change.fields.contains_key("order"));
            assert!(change.fields.contains_key("placement"));
            if !previous.is_empty() {
                assert_eq!(unit.transaction.dependencies[0].head, previous);
            }
            previous = unit.transaction.id.clone();
            println!(
                "move {index} predecessor={} operation={previous}",
                unit.transaction.dependencies[0].head
            );
        }
        let replies = hub.push(text(&second, "lease"), &[&pending[0]], now() * 1000)?;
        assert_eq!(replies[0]["results"][0]["state"], "accepted");
        b.acknowledge(&epoch, &replies[0])?;
    }
    let visible = b.read_workbench()?;
    let delayed = hub.pull(text(&second, "lease"), Sequence(cursor.0 + 2), 1, at)?;
    assert!(b.apply_page(&epoch, &delayed, &authors).is_err());
    assert_eq!(visible, b.read_workbench()?);
    for _ in 74..=78 {
        b.apply_page(
            &epoch,
            &hub.pull(text(&second, "lease"), cursor, 1, at)?,
            &authors,
        )?;
        cursor = Sequence(cursor.0 + 1);
        assert_eq!(visible, b.read_workbench()?);
    }
    let observed_order = |snapshot: &Value| {
        snapshot["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["id"] == workspace || row["id"] == neighbor)
            .map(|row| row["id"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        observed_order(&a.read_workbench()?),
        observed_order(&visible)
    );
    assert_eq!(observed_order(&visible)[0], workspace);
    let mut prior = String::new();
    for name in ["draft", "shared", "draft", "shared"] {
        rename(name)?;
        let pending = b.pending_batches(&epoch)?;
        assert_eq!(pending.len(), 1);
        let batch: Batch = serde_json::from_slice(&pending[0])?;
        let unit = &batch.units[0];
        assert_eq!(unit.changes[0].fields["name"].value, name);
        if !prior.is_empty() {
            assert_eq!(unit.transaction.dependencies[0].head, prior);
        }
        prior = unit.transaction.id.clone();
        let replies = hub.push(text(&second, "lease"), &[&pending[0]], now() * 1000)?;
        assert_eq!(replies[0]["results"][0]["state"], "accepted");
        b.acknowledge(&epoch, &replies[0])?;
    }
    let visible = b.read_workbench()?;
    let notifications = second_host.content_revision("platform");
    for _ in 0..4 {
        let page = hub.pull(text(&second, "lease"), cursor, 1, at)?;
        b.apply_page(&epoch, &page, &authors).expect("local echo");
        cursor = Sequence(cursor.0 + 1);
        assert_eq!(b.read_workbench()?, visible);
        assert_eq!(second_host.content_revision("platform"), notifications);
    }
    assert_eq!(
        a.entity("platform", "workspace", &workspace)?["conflicts"],
        json!([])
    );
    println!(
        "four unprojected acknowledgements, reverse edits and delayed echoes preserved the visible state"
    );
    for (operation, mut input) in [
        ("preferences", json!({"preferences":preferences})),
        (
            "change",
            json!({"action":"rename","workspaceId":workspace,"name":"revised"}),
        ),
        (
            "change",
            json!({"action":"create","workspaceId":id()?,"name":"Reading"}),
        ),
        (
            "change",
            json!({"action":"removePanel","workspaceId":workspace,"panelId":panel}),
        ),
        ("change", json!({"action":"remove","workspaceId":workspace})),
    ] {
        input["requestId"] = json!(id()?);
        input["context"] = json!(second_host.context());
        if operation == "change" {
            input["state"] = before_echo
                .take()
                .unwrap_or(b.read_workbench()?["state"].clone());
        }
        let packet = json!({"format":1,"id":"return","operationId":format!("platform.workspaces.{operation}"),"input":input});
        let response = json!(
            second_host
                .api()
                .handle_frame(&Default::default(), &encode(&packet)?)
        );
        assert_eq!(response["ok"], true, "{response}");
        let batches = b.pending_batches(&epoch)?;
        assert_eq!(batches.len(), 1);
        let baseline = b.read_workbench()?["state"].clone();
        let remote = a.read_workbench()?["state"].clone();
        let reply = hub.push(text(&second, "lease"), &[&batches[0]], now() * 1000)?;
        b.acknowledge(&epoch, &reply[0])?;
        assert_eq!(baseline, b.read_workbench()?["state"]);
        let page = hub.pull(text(&second, "lease"), cursor, 16, at)?;
        b.apply_page(&epoch, &page, &authors)?;
        cursor = serde_json::from_value(page["latestSeq"].clone())?;
        if operation == "change" {
            assert_ne!(remote, a.read_workbench()?["state"]);
            assert_eq!(baseline, b.read_workbench()?["state"]);
            assert_eq!(b.watermark(&epoch)?.2, cursor.0);
            if input["action"] == "rename" {
                before_echo = Some(baseline);
                let stores = b.inner.lock().unwrap();
                let tx = stores.db[1].unchecked_transaction()?;
                let state = || crate::workspace::preferences::workbench_state(&stores.g, &tx);
                let batch: Batch = serde_json::from_slice(&batches[0])?;
                let mut concurrent = batch.units[0].clone();
                concurrent.transaction.id = id()?;
                concurrent.transaction.request_id = id()?;
                concurrent.transaction.writer_id = g.device_id.clone();
                concurrent.changes[0].fields.get_mut("name").unwrap().value = json!("another name");
                let before = state()?;
                let (_, reply) =
                    engine::project_unit(&tx, &stores.path, &concurrent, None).expect("concurrent");
                assert_eq!(reply["state"], "conflict");
                let conflicted = state()?;
                assert_ne!(before, conflicted);
                let mut resolve = batch.units[0].clone();
                let head = resolve.transaction.id.clone();
                resolve.transaction.id = id()?;
                resolve.transaction.request_id = id()?;
                for dep in &mut resolve.transaction.dependencies {
                    if dep.write {
                        dep.head = head.clone();
                        dep.readers = vec![concurrent.transaction.id.clone()];
                    }
                }
                let branch = engine::read_entity(&tx, "platform", "workspace", &workspace)?;
                let summary = engine::managed::branch_summary(&branch)?;
                let mut choice = json!({"fileId":workspace,"transactionId":concurrent.transaction.request_id,"conflictFingerprint":summary["fingerprint"]});
                resolve.changes[0] =
                    engine::managed::branch_choice(&branch, &choice, (Sequence(at), 1))?;
                choice["conflictFingerprint"] = json!(digest("stale"));
                resolve.file_resolution = Some(choice);
                assert!(engine::project_unit(&tx, &stores.path, &resolve, None).is_err());
                resolve.file_resolution.as_mut().unwrap()["conflictFingerprint"] =
                    summary["fingerprint"].clone();
                let (_, reply) =
                    engine::project_unit(&tx, &stores.path, &resolve, None).expect("resolve");
                assert_eq!(reply["state"], "accepted");
                let conflicts: Vec<u8> = tx.query_row(
                    "SELECT conflicts FROM sync_entity_clock WHERE entity_id=?",
                    [&workspace],
                    |row| row.get(0),
                )?;
                assert_eq!(serde_json::from_slice::<Value>(&conflicts)?, json!([]));
                assert_ne!(conflicted, state()?);
                tx.rollback()?;
            }
        }
        let received = a.read_workbench()?;
        assert_eq!(received["preferences"]["globalThemeKey"], "reeflat-default");
        assert_eq!(received["preferences"]["revision"], 2);
        assert_eq!(received["preferences"], b.read_workbench()?["preferences"]);
        let workspaces = received["workspaces"].as_array().unwrap();
        let found = workspaces.iter().find(|item| item["id"] == workspace);
        match input["action"].as_str() {
            Some("rename") => assert_eq!(found.unwrap()["name"], "revised"),
            Some("remove") => assert!(found.is_none()),
            _ => assert!(found.is_some()),
        }
        assert!(a.pending_batches(&epoch)?.is_empty());
        println!("B to A confirmed {operation} {}", input["action"]);
    }
    assert_eq!(
        a.sidebar(&g.device_id, None)?["widths"]["workspace-sidebar"],
        192
    );
    assert_eq!(
        b.sidebar(&b.generation().device_id, None)?["widths"]["workspace-sidebar"],
        280
    );
    println!(
        "A to B kestrel-web, B to A reeflat-default. Local widths 0.55 and 0.85, sidebars 192 and 280"
    );
    let call = |name: &str, input: Value| -> Result<Value> {
        let packet = json!({"format":1,"id":"record","operationId":name,"input":input});
        let response = json!(
            second_host
                .api()
                .handle_frame(&Default::default(), &encode(&packet)?)
        );
        assert_eq!(response["ok"], true, "{name} {response}");
        Ok(response["result"].clone())
    };
    let bench = b.read_workbench()?;
    let workspace = &bench["workspaces"][0]["id"];
    let panel = id()?;
    call(
        "platform.workspaces.change",
        json!({"context":second_host.context(),"state":bench["state"],"action":"createPanel","panelId":panel,"workspaceId":workspace,"moduleKey":"tasks","viewKey":"main","requestId":id()?}),
    )?;
    let view = call(
        "platform.views.open",
        json!({"mount":"desktop","key":"tasks","viewKey":"main","workspaceId":workspace,"panelId":panel,"dialogs":false}),
    )?;
    let send = |op: &str, input: Value| {
        call(
            "platform.views.invoke",
            json!({"operationId":format!("tasks/{op}"),"surfaceId":view["surfaceId"],"input":input}),
        )
    };
    let parent = id()?;
    for (title, task, related) in [
        ("Reading", parent.clone(), Value::Null),
        ("Review", id()?, json!(parent)),
    ] {
        send(
            "create",
            json!({"taskId":task,"requestId":id()?,"values":{"title":title,"statusKey":"open","priorityKey":null,"startAt":null,"dueAt":"2035-06-01T12:00:00.000Z","sortKey":100,"parentId":related}}),
        )?;
    }
    let reminder = id()?;
    send(
        "write-reminder",
        json!({"requestId":id()?,"reminderId":reminder,"action":"create","ownerKind":"task","ownerId":parent,"expectedRevision":0,"values":{"anchorKind":"due","offsetSecondsBefore":3600,"enabled":true}}),
    )?;
    let batches = b.pending_batches(&epoch)?;
    let frames = batches.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let before = host.content_revision("tasks");
    let replies = hub.push(text(&second, "lease"), &frames, now() * 1000)?;
    assert_eq!(replies.len(), frames.len());
    for receipt in &replies {
        assert_eq!(receipt["results"][0]["state"], "accepted");
        b.acknowledge(&epoch, receipt)?;
    }
    assert!(host.content_revision("tasks") > before);
    assert_eq!(host.content_revision("calendar"), 0);
    let page = hub.pull(text(&second, "lease"), cursor, 16, now() * 1000)?;
    b.apply_page(&epoch, &page, &authors)?;
    assert!(b.pending_batches(&epoch)?.is_empty());
    assert_eq!(a.entity("tasks", "task", &parent)?["conflicts"], json!([]));
    assert_eq!(
        a.entity("tasks", "reminder", &reminder)?["fields"]["taskId"]["value"],
        parent
    );
    struct AttachmentPlugin;
    impl records::Authority for AttachmentPlugin {
        fn current(&self) -> bool {
            true
        }
        fn open(&self, _: &Path, _: &str, _: usize) -> Result<()> {
            Err(DENY)
        }
        fn field(&self, _: &str, _: &str, _: bool) -> bool {
            true
        }
    }
    let installation = id()?;
    let producer = b.record_session("sample", &installation, true, true, &AttachmentPlugin)?;
    let consumer = a.record_session("sample", &installation, true, true, &AttachmentPlugin)?;
    let attachment = id()?;
    let mut predecessor = String::new();
    let mut after: Sequence = serde_json::from_value(page["latestSeq"].clone())?;
    for revision in 0..2 {
        let version = id()?;
        let bytes = (0..(records::FRAME + 37))
            .map(|n| (n + revision) as u8)
            .collect::<Vec<_>>();
        let manifest = json!({"attachmentId":attachment,"versionId":version,"objectId":id()?,"sha256":digest(&bytes),"layout":"whole","bytes":bytes.len()});
        let request = id()?;
        for (index, part) in bytes.chunks(records::FRAME).enumerate() {
            let mut input = json!({"requestId":request,"expectedRevision":revision,"manifest":manifest,"offset":index*records::FRAME,"name":"example.txt","mime":"application/octet-stream","contentBase64":STANDARD.encode(part)});
            if revision > 0 {
                input["predecessor"] = json!(predecessor);
            }
            producer
                .execute("data.attachment.write", &encode(&input)?)
                .expect("attachment write");
        }
        let pending = b.pending_batches(&epoch)?;
        assert_eq!(pending.len(), 1);
        let batch: Batch = serde_json::from_slice(&pending[0])?;
        let blob = &batch.units[0].changes[0].blobs[0];
        assert_eq!(blob.sha256, digest(&bytes));
        assert!(a.sync_object(blob).is_err());
        a.store_sync_object(blob, b.sync_object(blob).expect("source object"))
            .expect("target object");
        let receipt = hub
            .push(text(&second, "lease"), &[&pending[0]], now() * 1000)
            .expect("attachment projection");
        b.acknowledge(&epoch, &receipt[0])?;
        let page = hub.pull(text(&second, "lease"), after, 16, now() * 1000)?;
        b.apply_page(&epoch, &page, &authors).expect("local echo");
        after = serde_json::from_value(page["latestSeq"].clone())?;
        let mut received = vec![];
        while received.len() < bytes.len() {
            let range=consumer.execute("data.attachment.read",&encode(&json!({"attachmentId":attachment,"versionId":version,"offset":received.len()}))?).expect("range read");
            let part = STANDARD
                .decode(text(&range, "contentBase64"))
                .map_err(|_| BAD)?;
            assert!(!part.is_empty());
            received.extend(part);
        }
        assert_eq!(digest(&received), blob.sha256);
        println!(
            "attachment {} bytes={} sha256={}",
            revision + 1,
            received.len(),
            blob.sha256
        );
        predecessor = version;
    }
    second_host.close();
    host.close();
    Ok(())
}
