use super::*;
pub(super) mod local;
#[test]
fn configuration_boundaries() {
    let creds = json!({"username":"example","password":"testing"});
    for uri in [
        "http://example.org",
        "https://user@example.org",
        "https://host/%2e%2e",
        "https://host/path?#",
        "http://127.0.0.2",
        "https://host/../files",
    ] {
        assert!(
            Endpoint::new(
                &json!({"kind":"webdav","endpoint":uri,"prefix":"private"}),
                &creds
            )
            .is_err()
        )
    }
    for prefix in ["..", "a/../b", "%2e", "a\\b", "/root", "a?b", "a#b", "a//b"] {
        assert!(
            Endpoint::new(
                &json!({"kind":"webdav","endpoint":"https://host","prefix":prefix}),
                &creds
            )
            .is_err()
        )
    }
}
#[test]
fn bounded_publication_and_batch_ownership() -> Result<()> {
    let previous: Head = serde_json::from_value(json!({
        "header": {"format": 2, "generation":1, "kdf": 1, "slot": opaque()?, "directory": ""},
        "control":""
    }))?;
    let packet = encode(&Batch {
        epoch: id()?,
        request_id: "x".repeat(1 << 20),
        units: vec![],
    })?;
    let page = Page::pending(previous.clone(), &vec![packet; 5])?;
    assert_eq!(page.batches.len(), 3);
    assert!(encode(&page)?.len() < OBJECT);
    let oversized = encode(&Batch {
        epoch: id()?,
        request_id: "x".repeat(OBJECT),
        units: vec![],
    })?;
    assert!(matches!(
        Page::pending(previous, &[oversized]),
        Err(Error("bucket_page_too_large"))
    ));
    let files = |bytes| {
        let blob = Blob {
            sha256: digest("file"),
            bytes: Sequence(bytes),
        };
        BTreeMap::from([(blob.sha256.clone(), blob)])
    };
    assert!(!page.needs_index(&files((1i64 << 32) + 1))?);
    assert!(page.needs_index(&files((1i64 << 34) + 1))?);
    let first = collection::batch_key(7)?;
    let sibling = collection::batch_key(7)?;
    let next = collection::batch_key(8)?;
    let block = Object {
        key: collection::part_key(&first)?,
        hash: digest("part"),
    };
    collection::member(&block, Some(&first))?;
    assert_eq!(collection::member(&block, Some(&sibling)), Err(INTEGRITY));
    assert_eq!(collection::member(&block, Some(&next)), Err(INTEGRITY));
    assert_eq!(collection::member(&block, None), Err(INTEGRITY));
    assert!(!collection::valid_key("../head"));
    let mut front = Front {
        revision: 7,
        list_format: Some(LIST_FORMAT.into()),
        recycle_generation: Some(7),
        page: Object {
            key: first,
            hash: digest("page"),
        },
        mode: Office::new()?.session()?.mode()?,
        previous: digest("previous"),
        writers: BTreeMap::new(),
        ready: true,
        updated: utc()?,
        request: id()?,
    };
    front.validate_format()?;
    front.recycle_generation = Some(8);
    assert_eq!(front.validate_format(), Err(OLD));
    front.recycle_generation = None;
    front.list_format = None;
    assert_eq!(front.validate_format(), Err(OLD));
    front.page.key = opaque()?;
    assert_eq!(front.validate_format(), Err(OLD));
    front.list_format = Some("unknown".into());
    assert_eq!(front.validate_format(), Err(OLD));
    Ok(())
}

#[test]
#[ignore]
fn isolated_collection() -> Result<()> {
    let config = std::env::var("BUCKET_FIXTURES").map_err(|_| BAD)?;
    let fixtures: Value = serde_json::from_str(&config)?;
    for fixture in fixtures.as_array().ok_or(BAD)? {
        let mut location = fixture["location"].clone();
        let weak = fixture["weak"] == true;
        location["prefix"] = json!(format!("collection/{}", opaque()?));
        let endpoint = Endpoint::new(&location, &fixture["credentials"])?;
        if location["kind"] == "s3" {
            endpoint.create_test_bucket()?;
        }
        let grade = endpoint.probe()?;
        println!("{} grade={grade:?}", location["kind"]);
        assert_eq!(grade == Grade::RecoveryOnly, weak);
        if weak {
            let unknown = opaque()?;
            endpoint.put(&unknown, "*", b"retained")?;
            assert!(!endpoint.probe_delete()?);
            assert_eq!(endpoint.get(&unknown, 256)?.unwrap().body, b"retained");
            println!("recovery only, no business objects removed");
        } else {
            collect_losing_batch(&endpoint, None)?;
        }
    }
    Ok(())
}

fn collect_losing_batch(endpoint: &Endpoint, audit: Option<&local::Audit>) -> Result<()> {
    let office = Office::new()?;
    let alice = office.session()?;
    let (folder, protector, root) = create()?;
    let root = Arc::new(root);
    let password = opaque()?;
    let mut bucket = endpoint.host_empty(&root, &alice, &password)?;
    let file = sized_attachment(&root, 2 * BLOCK_BYTES as u64)?;
    let mode = alice.mode()?;
    let (mark, current) = bucket.pull(&root, &alice, &mode)?;
    let packets = root.pending_batches(bucket.keys.epoch())?;
    let proposed = || Page::pending(Head::parse(&current.body)?, &packets);
    assert!(blobs(&proposed()?.batches)?.contains_key(&file.sha256));
    let publish = || {
        bucket.publish(
            &root,
            &alice,
            &mode,
            (&mark, Some(&current.tag)),
            proposed()?,
            true,
        )
    };
    assert!(publish()?);
    let winner = endpoint.inventory(false)?;
    assert!(!publish()?);
    let after_conflict = endpoint.inventory(false)?;
    let orphaned = after_conflict
        .difference(&winner)
        .cloned()
        .collect::<Vec<_>>();
    assert!(orphaned.len() >= 2);
    assert_eq!(endpoint.faults.conflicts.load(Ordering::SeqCst), 1);
    println!(
        "412 orphaned={}, uploaded in a distinct batch",
        orphaned.len()
    );
    bucket.step(&root, &alice)?;
    let prior = opaque()?;
    endpoint.put(&prior, "*", b"unowned")?;
    let before = endpoint.inventory(false)?;
    let analysis = root.bucket_maintenance(&alice, false)?;
    println!("analysis {analysis}");
    assert_eq!(analysis["complete"], true);
    assert_eq!(analysis["owned"], orphaned.len());
    assert_eq!(analysis["removed"], 0);
    assert_eq!(endpoint.inventory(false)?, before);
    office.revoked.store(true, Ordering::SeqCst);
    assert_eq!(bucket.maintain(&root, &alice, true), Err(REVOKED));
    office.revoked.store(false, Ordering::SeqCst);
    if let Some(audit) = audit {
        let deletes = audit.deletes.load(Ordering::SeqCst);
        audit.truncate.store(true, Ordering::SeqCst);
        let incomplete = bucket.maintain(&root, &alice, true)?;
        assert_eq!(incomplete["complete"], false);
        assert_eq!(incomplete["owned"], 0);
        assert_eq!(audit.deletes.load(Ordering::SeqCst), deletes);
        assert_eq!(endpoint.inventory(false)?, before);
        eprintln!(
            "S11L3 {}",
            json!({"truncated":true,"deleteRequests":0,"objects":before.len()})
        );
    }
    endpoint.faults.lost_delete.store(true, Ordering::SeqCst);
    let result = bucket.maintain(&root, &alice, true)?;
    println!("conditional deletion {result}");
    if audit.is_some() {
        assert_eq!(result["conditionalDelete"], true);
    }
    if result["conditionalDelete"] == true {
        assert_eq!(result["removed"], orphaned.len());
        assert!(!endpoint.faults.lost_delete.load(Ordering::SeqCst));
        for key in &orphaned {
            assert!(endpoint.get(key, MAX_PACKET)?.is_none());
        }
        assert_eq!(root.bucket_maintenance(&alice, true)?["removed"], 0);
        println!(
            "stale ETag refused, body intact, lost response reconciled, same-name recreation checked"
        );
    } else {
        assert_eq!(result["removed"], 0);
        assert_eq!(endpoint.inventory(false)?, before);
        println!("conditional deletion unsupported, preserved all objects");
    }
    assert_eq!(endpoint.get(&prior, 256)?.unwrap().body, b"unowned");
    let bob = office.session()?;
    let dest = folder.path().join("after-collection");
    endpoint.join(
        endpoint.preview(&bob, &password)?,
        &bob,
        &id()?,
        &dest,
        protector.clone(),
    )?;
    let peer = Root::open(
        &dest,
        Intent::Resume {
            expected: &root.generation().space_id,
        },
        protector,
    )?;
    let mut stored = peer.sync_object(&file)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; BLOCK_BYTES];
    let mut length = 0u64;
    loop {
        let read = stored.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        length += read as u64;
        hash.update(&buffer[..read]);
    }
    assert_eq!(length, file.bytes.0 as u64);
    assert_eq!(hex(&hash.finalize()), file.sha256);
    println!("genesis to latest verified on a blank peer, bytes={length}");
    Ok(())
}

#[test]
#[ignore]
fn isolated_services() -> Result<()> {
    let config = std::env::var("BUCKET_FIXTURES").map_err(|_| BAD)?;
    let fixtures: Value = serde_json::from_str(&config)?;
    for fixture in fixtures.as_array().ok_or(BAD)? {
        let mut location = fixture["location"].clone();
        let kind = text(&location, "kind").to_owned();
        let weak = fixture["weak"] == true;
        location["prefix"] = json!(format!("probe/{}", opaque()?));
        let endpoint = Endpoint::new(&location, &fixture["credentials"])?;
        let mut mismatch = location.clone();
        mismatch["certificateSha256"] = json!(digest("other"));
        assert!(matches!(
            Endpoint::new(&mismatch, &fixture["credentials"])?.inspect(),
            Err(DOWN)
        ));
        println!("wrong certificate refused");
        println!("checking {kind} weak={weak}");
        if kind == "s3" {
            endpoint.create_test_bucket()?;
        }
        assert!(!endpoint.inspect()?);
        let grade = endpoint.probe()?;
        println!("{kind} grade={grade:?}");
        assert_eq!(
            grade,
            if weak {
                Grade::RecoveryOnly
            } else {
                Grade::Strong
            }
        );
        assert!(!endpoint.inspect()?);
        if !weak {
            lifecycle(&endpoint)?;
        } else {
            let (_folder, _, root) = create()?;
            assert!(matches!(
                endpoint.host(&root, &Office::new()?.session()?, &opaque()?),
                Err(WEAK)
            ));
        }
        location["prefix"] = json!(format!("probe/{}", opaque()?));
        let foreign = Endpoint::new(&location, &fixture["credentials"])?;
        foreign.probe()?;
        foreign.put("legacy", "*", b"unknown")?;
        assert!(matches!(foreign.inspect(), Err(OLD)));
        assert_eq!(foreign.get("legacy", 65536)?.unwrap().body, b"unknown");
    }
    Ok(())
}

#[test]
#[ignore]
fn isolated_handover() -> Result<()> {
    let config = std::env::var("BUCKET_FIXTURES").map_err(|_| BAD)?;
    let fixtures: Value = serde_json::from_str(&config)?;
    for fixture in fixtures
        .as_array()
        .ok_or(BAD)?
        .iter()
        .filter(|v| v["weak"] == false)
    {
        let mut location = fixture["location"].clone();
        location["prefix"] = json!(format!("archive/{}", opaque()?));
        let archive = Endpoint::new(&location, &fixture["credentials"])?;
        if location["kind"] == "s3" {
            archive.create_test_bucket()?;
        }
        assert_eq!(archive.probe()?, Grade::Strong);
        println!("{} handover", location["kind"]);
        exercise_mode_history(Some(&archive))?;
    }
    Ok(())
}

#[test]
fn cross_mode_history_preserves_receipts_tombstones_and_pending_edits() -> Result<()> {
    exercise_mode_history(None)
}

fn exercise_mode_history(archive: Option<&Endpoint>) -> Result<()> {
    fn edit(entity: &str) -> Change {
        Change {
            domain: "content".into(),
            kind: "entry".into(),
            entity_id: entity.into(),
            op: "upsert".into(),
            base_revision: None,
            fields: BTreeMap::from([(
                "title".into(),
                FieldChange {
                    value: json!("retained"),
                    base: None,
                    clock: (Sequence(1000), 0),
                },
            )]),
            patch: None,
            clock: None,
            blobs: vec![],
        }
    }

    fn atomic(
        root: &Root,
        operation: impl FnOnce(&Connection, &Path, &str) -> Result<Vec<Value>>,
    ) -> Result<()> {
        let stores = root.inner.lock().unwrap();
        let tx = stores.db[1].unchecked_transaction()?;
        operation(&tx, &stores.path, &stores.g.space_id)?;
        tx.commit()?;
        Ok(())
    }

    let (directory, protector, source) = create()?;
    let peer = Root::open(
        &directory.path().join("peer"),
        Intent::Join {
            space: &source.generation().space_id,
            device: &id()?,
        },
        protector.clone(),
    )?;
    source.prepare_sync_identity()?;
    peer.prepare_sync_identity()?;
    let epoch = id()?;
    let generation = id()?;
    let public = source.signing_identity()?.verifying_key();
    let submit = |batch: &Batch, key: &[u8]| {
        atomic(&source, |db, path, space| {
            engine::accept_bucket_batch(db, path, space, &epoch, batch, key)
        })
    };
    let accept = |record: &engine::HistoryRecord| {
        atomic(&peer, |db, path, space| {
            engine::accept_history(db, path, space, &epoch, record)
        })
    };
    let bytes = vec![17u8; if archive.is_some() { OBJECT + 37 } else { 19 }];
    let blob = Blob {
        sha256: digest(&bytes),
        bytes: Sequence(bytes.len() as i64),
    };
    source.store_sync_object(&blob, &bytes[..])?;
    let entity = id()?;
    let mut change = edit(&entity);
    change.blobs.push(blob.clone());
    let request = id()?;
    let first = source.enqueue(&epoch, &generation, &request, vec![change])?;
    assert!(submit(&first, &[0; 32]).is_err());
    assert_eq!(source.watermark(&epoch)?.0, 0);
    submit(&first, public.as_bytes())?;
    submit(&first, public.as_bytes())?;
    assert_eq!(source.watermark(&epoch)?.0, 1);
    let mut deleted = edit(&entity);
    deleted.op = "delete".into();
    deleted.base_revision = Some(Sequence(1));
    deleted.fields.clear();
    deleted.clock = Some((Sequence(2000), 0));
    let removal = source.enqueue(&epoch, &generation, &id()?, vec![deleted])?;
    submit(&removal, public.as_bytes())?;
    for _ in 2..17 {
        let batch = source.enqueue(&epoch, &generation, &id()?, vec![edit(&id()?)])?;
        submit(&batch, public.as_bytes())?;
    }
    assert!(source.pending_batches(&epoch)?.is_empty());
    atomic(&source, |db, _, _| {
        db.execute(
            "INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body)
             SELECT 0,?1,'cold-log',printf('%020d',server_seq),body FROM hub_sync_log WHERE server_seq=1",
            [&epoch],
        )?;
        db.execute("DELETE FROM hub_sync_log WHERE server_seq=1", [])?;
        db.execute("UPDATE sync_cursor SET floor_seq=1 WHERE epoch=?", [&epoch])?;
        Ok(vec![])
    })?;
    let page = source.bucket_history(&epoch, 0, 17)?;
    assert_eq!(page.len(), 16);
    assert_eq!(page[0].request_id(), request);
    assert_eq!(page[0].blobs().collect::<Vec<_>>(), vec![&blob]);
    assert!(accept(&page[1]).is_err());
    assert!(accept(&page[0]).is_err());
    peer.store_sync_object(&blob, source.sync_object(&blob)?)?;
    let mut altered = json!(page[0]);
    altered["units"][0]["original"]["transaction"]["signature"] = json!(STANDARD.encode([0; 64]));
    assert!(accept(&serde_json::from_value(altered)?).is_err());
    let mut forged = json!(page[0]);
    forged["units"][0]["changes"][0]["deleted"] = json!(true);
    assert!(accept(&serde_json::from_value(forged)?).is_err());
    assert_eq!(peer.watermark(&epoch)?.0, 0);
    accept(&page[0])?;
    peer.enqueue(&epoch, &id()?, &id()?, vec![edit(&id()?)])?;
    let pending = peer.pending_batches(&epoch)?;
    assert_eq!(pending.len(), 1);
    for record in &page {
        accept(record)?;
    }
    let tail = source.bucket_history(&epoch, 16, 17)?;
    assert_eq!(tail.len(), 1);
    accept(&tail[0])?;
    assert_eq!(peer.watermark(&epoch)?, (17, 0, 17));
    assert_eq!(peer.pending_batches(&epoch)?, pending);
    assert_eq!(peer.entity("content", "entry", &entity)?["deleted"], true);
    assert_eq!(
        peer.entity("content", "entry", &entity)?,
        source.entity("content", "entry", &entity)?
    );
    assert_eq!(
        encode(&peer.bucket_history(&epoch, 0, 17)?)?,
        encode(&page)?
    );
    assert_eq!(
        encode(&peer.bucket_history(&epoch, 16, 17)?)?,
        encode(&tail)?
    );
    if let Some(endpoint) = archive {
        let office = Office::new()?;
        let account = office.session()?;
        let password = opaque()?;
        let mode = account.mode()?;
        let origin = source.generation();
        let keys = Keyring::create(
            &password,
            &account.account,
            &origin.space_id,
            &Barrier {
                generation: epoch.clone(),
                ..mode.clone()
            },
        )?;
        let mut bucket = Bucket {
            endpoint,
            keys,
            paused: None,
        };
        assert!(matches!(bucket.snapshot(&source, 16), Err(STALE)));
        let snapshot = bucket.snapshot(&source, 17)?;
        let cut = Barrier {
            baseline: snapshot.digest()?,
            ..mode
        };
        bucket.keys.bind_cut(&password, &epoch, &cut)?;
        let blank = Root::open(
            &directory.path().join("empty-receiver"),
            Intent::Join {
                space: &origin.space_id,
                device: &id()?,
            },
            protector,
        )?;
        blank.prepare_sync_identity()?;
        blank.connect_bucket(&bucket, &account)?;
        account.bind(&blank)?;
        let live = account.mode()?;
        let mut permit = authority::Reader::admit(&blank, &blank, &account, &live)?;
        let mut download =
            lan::Download::new(&blank, &bucket.keys, &account, &live, String::new(), false)?;
        let mut altered = snapshot.clone();
        altered.through = Sequence(16);
        assert_eq!(
            bucket.restore_snapshot(&blank, &altered, &mut permit, &mut download),
            Err(STALE)
        );
        assert_eq!(blank.watermark(&epoch)?.0, 0);
        bucket.restore_snapshot(&blank, &snapshot, &mut permit, &mut download)?;
        assert_eq!(blank.watermark(&epoch)?.0, 17);
        assert_eq!(
            blank.entity("content", "entry", &entity)?,
            source.entity("content", "entry", &entity)?
        );
        assert_eq!(
            encode(&blank.bucket_history(&epoch, 0, 17)?)?,
            encode(&page)?
        );
        assert_eq!(
            encode(&blank.bucket_history(&epoch, 16, 17)?)?,
            encode(&tail)?
        );
        blank.sync_object(&blob)?;
        peer.connect_bucket(&bucket, &account)?;
        account.bind(&peer)?;
        let mut peer_permit = authority::Reader::admit(&peer, &peer, &account, &live)?;
        let mut reader =
            lan::Download::new(&peer, &bucket.keys, &account, &live, String::new(), false)?;
        bucket.restore_snapshot(&peer, &snapshot, &mut peer_permit, &mut reader)?;
        assert_eq!(peer.pending_batches(&epoch)?, pending);
        assert_eq!(peer.watermark(&epoch)?.0, 17);
        let (mut location, credentials): (Value, Value) =
            serde_json::from_slice(&endpoint.settings)?;
        location["prefix"] = json!(format!("handover/{}", opaque()?));
        let target = Endpoint::new(&location, &credentials)?;
        println!("archive verified on blank and edited peer");
        let plan = source.stage_bucket(&target, &account, &password, &epoch, Some(17))?;
        assert!(target.head()?.is_none());
        assert!(
            source
                .activate_bucket(&account, &password, &plan, &office.epoch)
                .is_err()
        );
        *office.baseline.lock().unwrap() = text(&plan, "digest").to_owned();
        let activated = source.activate_bucket(&account, &password, &plan, &office.epoch)?;
        println!("cloud generation accepted");
        let resumed = source.activate_bucket(&account, &password, &plan, &office.epoch)?;
        assert_eq!(activated["header"], resumed["header"]);
        let (saved, origin) = source.local_bucket(&account, &resumed)?;
        source.connect_bucket(
            &Bucket {
                endpoint: &saved,
                keys: origin.keys,
                paused: None,
            },
            &account,
        )?;
        source.synchronize_bucket(&account)?;
        assert!(source.bucket_revision(&account, &resumed, true)? > 0);
        println!("genesis recovered and materialized");
        let operation = id()?;
        let attempt = source.stage_return(&account, &password, &operation)?;
        println!("fixed root candidate verified");
        let extra = id()?;
        write(&source, &extra, 0, "race")?;
        source.synchronize_bucket(&account)?;
        println!("competing write published");
        assert_eq!(
            source.seal_return(&account, &attempt, &password),
            Err(STALE)
        );
        assert!(source.superseded_return(&account, &attempt)?);
        let cut = source.stage_return(&account, &password, &id()?)?;
        source.seal_return(&account, &cut, &password)?;
        office.unbound.store(true, Ordering::SeqCst);
        assert_eq!(source.seal_return(&account, &cut, &password), Err(REVOKED));
        assert!(!source.superseded_return(&account, &cut)?);
        office.unbound.store(false, Ordering::SeqCst);
        source.seal_return(&account, &cut, &password)?;
        assert!(!source.superseded_return(&account, &cut)?);
        assert!(
            source
                .rotate_bucket(&account, &password, &opaque()?)
                .is_err()
        );
        assert_eq!(source.synchronize_bucket(&account), Err(MIGRATING));
        println!(
            "verified 17-entry snapshot, two-part archive, lost ack, competing cut and irreversible seal"
        );
    } else {
        let held: Batch = serde_json::from_slice(&pending[0])?;
        let writer = peer.signing_identity()?.verifying_key();
        submit(&held, writer.as_bytes())?;
        submit(&held, writer.as_bytes())?;
        assert_eq!(source.watermark(&epoch)?.0, 18);
        let echoed = source.bucket_history(&epoch, 17, 18)?;
        assert_eq!(echoed.len(), 1);
        assert_eq!(echoed[0].request_id(), held.request_id);
        accept(&echoed[0])?;
        accept(&echoed[0])?;
        assert!(peer.pending_batches(&epoch)?.is_empty());
        assert_eq!(peer.watermark(&epoch)?.0, 18);
        let resumed = &held.units[0].changes[0].entity_id;
        let received = source.entity("content", "entry", resumed)?;
        assert_eq!(received["revision"], "1");
        assert_eq!(peer.entity("content", "entry", resumed)?, received);
        assert_eq!(peer.entity("content", "entry", &entity)?["deleted"], true);
    }
    Ok(())
}

use crate::workspace::tests::create;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
struct Writer;
impl records::Authority for Writer {
    fn current(&self) -> bool {
        true
    }
}
struct Office {
    epoch: String,
    baseline: Mutex<String>,
    account: String,
    members: AtomicU64,
    revoked: AtomicBool,
    unbound: AtomicBool,
    age: AtomicU64,
}
impl Office {
    fn new() -> Result<Self> {
        Ok(Self {
            epoch: id()?,
            baseline: Mutex::new(digest("origin")),
            account: id()?,
            members: AtomicU64::new(3),
            revoked: AtomicBool::new(false),
            unbound: AtomicBool::new(false),
            age: AtomicU64::new(0),
        })
    }
    fn session(&self) -> Result<Account<'_>> {
        let installation = id()?;
        let mut keys = crate::account::KeyHistory::default();
        let issuer = SigningKey::from_bytes(&[17; 32]);
        keys.rotate(serde_json::from_value(json!({"minGeneration":2,"keys":[{"keyId":"edge","algorithm":"Ed25519","purpose":"account-entitlement","status":"active","generation":2,"publicKey":B64.encode(issuer.verifying_key().as_bytes())}]}))?).map_err(|_|BAD)?;
        let installation_id = installation.clone();
        let challenge = Mutex::new((String::new(), String::new()));
        let request = move |path: &str, input: Option<Value>| {
            let input = input.unwrap_or_default();
            let members = self.members.load(Ordering::SeqCst);
            let now = elapsed().as_millis() as u64;
            if self.revoked.load(Ordering::SeqCst) {
                return Err(REVOKED);
            }
            match path {
                "sync/mode" => {
                    require(input.is_null(), BAD)?;
                    Ok(
                        json!({"mode":"bucket","term":7,"memberGen":members,"pending":null,"bucket":{"generation":self.epoch,"digest":*self.baseline.lock().unwrap()}}),
                    )
                }
                "signing-keys/challenge" => {
                    let message = format!(
                        "Reeflat signing key v1\n{}",
                        json!({"accountId":self.account,"installationId":installation_id,"purpose":"bind","publicKey":input["publicKey"],"memberGen":members,"expiresAt":now+60000,"nonce":B64.encode(random::<32>()?)})
                    );
                    require(
                        input["purpose"] == "bind" && input.as_object().unwrap().len() == 2,
                        DENY,
                    )?;
                    *challenge.lock().unwrap() =
                        (message.clone(), text(&input, "publicKey").into());
                    Ok(json!({"message":message,"expiresAt":now+60000}))
                }
                "signing-keys/bind" => {
                    let (message, key) = challenge.lock().unwrap().clone();
                    require(
                        input["previousSignature"] == "" && input.as_object().unwrap().len() == 2,
                        DENY,
                    )?;
                    verify_signature(
                        &B64.decode(key).unwrap(),
                        message.as_bytes(),
                        &B64.decode(text(&input, "signature")).unwrap(),
                    )?;
                    Ok(json!({"bound":true}))
                }
                "sync/writer-proof" => {
                    require(!self.unbound.load(Ordering::SeqCst), REVOKED)?;
                    require(
                        input.as_object().unwrap().len() == 6
                            && input["term"] == "7"
                            && text(&input, "memberGen").parse::<u64>() == Ok(members)
                            && input["mode"] == "bucket"
                            && input["publicKey"] == challenge.lock().unwrap().1,
                        DENY,
                    )?;
                    let issued = now - self.age.load(Ordering::SeqCst);
                    let payload=B64.encode(encode(&json!({"iss":"https://issuer.example","keyId":"edge","purpose":"reeflat.writer.v1","scope":"self_hosted_sync","accountId":self.account,"installationId":installation_id,"deviceId":input["deviceId"],"dataSpaceId":input["dataSpaceId"],"publicKey":input["publicKey"],"mode":"bucket","term":7,"memberGen":members,"issuedAt":issued,"expiresAt":issued+30000}))?);
                    let signature = B64.encode(
                        issuer
                            .sign(format!("Reeflat writer proof v1\n{payload}").as_bytes())
                            .to_bytes(),
                    );
                    Ok(json!({"payload":payload,"signature":signature}))
                }
                _ => Err(DENY),
            }
        };
        Ok(Account {
            network: None,
            permits: Box::new(|term, members| {
                term == 7
                    && self.members.load(Ordering::SeqCst) == members
                    && !self.revoked.load(Ordering::SeqCst)
            }),
            account: self.account.clone(),
            issuer: "https://issuer.example".into(),
            installation,
            keys,
            request: Box::new(request),
        })
    }
}
fn write(root: &Root, file: &str, revision: i64, content: &str) -> Result<()> {
    let row=root.record_session("notes",&id()?,true,true,&Writer)?.execute("files.write",&encode(&json!({"fileId":file,"requestId":id()?,"expectedRevision":revision,"text":content}))?)?;
    require(row["status"] == "committed", CONFLICT)
}
fn read_note(root: &Root, file: &str, revision: i64, content: &str) -> Result<()> {
    let row = root
        .record_session("notes", &id()?, true, true, &Writer)?
        .execute(
            "files.read",
            &encode(&json!({"fileId":file,"revision":revision}))?,
        )?;
    require(row["contentBase64"] == STANDARD.encode(content), INTEGRITY)
}
#[cfg(any(windows, target_os = "linux"))]
mod cache;
fn lifecycle(endpoint: &Endpoint) -> Result<()> {
    let office = Office::new()?;
    let alice = office.session()?;
    let bob = office.session()?;
    let (folder, protector, root) = create()?;
    let root = Arc::new(root);
    let file = id()?;
    write(&root, &file, 0, "original")?;
    let password = opaque()?;
    println!("first publication");
    let other = office.session()?;
    let (other_folder, other_protector, other_root) = create()?;
    let other_root = Arc::new(other_root);
    write(&other_root, &file, 0, "original")?;
    assert!(!endpoint.inspect()?);
    endpoint.faults.wait.store(2, Ordering::SeqCst);
    let (left, right) = std::thread::scope(|scope| {
        let task = scope.spawn(|| endpoint.host_empty(&root, &alice, &password));
        let right = endpoint.host_empty(&other_root, &other, &password);
        (task.join().unwrap(), right)
    });
    let lost = Error("bucket_already_created");
    let (alice, folder, protector, root, mut a) = match (left, right) {
        (Ok(a), Err(e)) if e == lost => {
            other_root.bucket_available()?;
            read_note(&other_root, &file, 1, "original")?;
            (alice, folder, protector, root, a)
        }
        (Err(e), Ok(a)) if e == lost => {
            root.bucket_available()?;
            read_note(&root, &file, 1, "original")?;
            (other, other_folder, other_protector, other_root, a)
        }
        (x, y) => panic!("creation: {:?} {:?}", x.err(), y.err()),
    };
    assert!(endpoint.inspect()?);
    assert_eq!(endpoint.faults.conflicts.load(Ordering::SeqCst), 1);
    println!("first race one 412, loser unbound with local content");
    println!("host ready");
    assert!(matches!(
        endpoint.preview(&bob, "other password"),
        Err(Error("sync_password_mismatch"))
    ));
    let preview = endpoint.preview(&bob, &password)?;
    assert_eq!(preview.space, root.generation().space_id);
    let dest = folder.path().join("peer");
    let device = id()?;
    let mut b = endpoint.join(preview, &bob, &device, &dest, protector.clone())?;
    let peer = Arc::new(Root::open(
        &dest,
        Intent::Resume {
            expected: &root.generation().space_id,
        },
        protector.clone(),
    )?);
    bob.bind(&peer)?;
    read_note(&peer, &file, 1, "original")?;
    println!("verified empty join");
    let left = id()?;
    let right = id()?;
    write(&root, &left, 0, "left")?;
    write(&peer, &right, 0, "right")?;
    let prior = endpoint.faults.conflicts.load(Ordering::SeqCst);
    endpoint.faults.wait.store(2, Ordering::SeqCst);
    std::thread::scope(|scope| -> Result<()> {
        let task = scope.spawn(|| a.step(&root, &alice));
        b.step(&peer, &bob)?;
        task.join().unwrap()?;
        Ok(())
    })?;
    assert_eq!(endpoint.faults.conflicts.load(Ordering::SeqCst), prior + 1);
    a.step(&root, &alice)?;
    b.step(&peer, &bob)?;
    println!("412 contention converged");
    read_note(&root, &right, 1, "right")?;
    read_note(&peer, &left, 1, "left")?;
    println!("verified bilateral notes");
    write(&root, &file, 1, "one")?;
    write(&peer, &file, 1, "two")?;
    let prior = endpoint.faults.conflicts.load(Ordering::SeqCst);
    endpoint.faults.wait.store(2, Ordering::SeqCst);
    std::thread::scope(|scope| -> Result<()> {
        let task = scope.spawn(|| a.step(&root, &alice));
        b.step(&peer, &bob)?;
        task.join().unwrap()?;
        Ok(())
    })?;
    assert_eq!(endpoint.faults.conflicts.load(Ordering::SeqCst), prior + 1);
    a.step(&root, &alice)?;
    b.step(&peer, &bob)?;
    println!("412 contention converged");
    let first = root.file_conflicts(&Value::Null)?;
    let second = peer.file_conflicts(&Value::Null)?;
    assert_eq!(
        first["items"][0]["fingerprint"],
        second["items"][0]["fingerprint"]
    );
    assert_eq!(
        second["items"][0]["versions"].as_array().ok_or(BAD)?.len(),
        2
    );
    {
        let retained = |root: &Root| -> Result<i64> {
            let db = root.inner.lock().unwrap();
            let count: i64 = db.db[1].query_row(
                "SELECT count(*) FROM managed_file_branches WHERE file_id=?",
                [&file],
                |row| row.get(0),
            )?;
            Ok(count)
        };
        assert!(retained(&peer)? + retained(&root)? > 0);
    }
    println!("verified retained branches");
    let saved = endpoint.head()?.unwrap();
    assert!(!peer.synchronize_bucket(&bob)?);
    endpoint.faults.lost.store(true, Ordering::SeqCst);
    let reply = id()?;
    write(&root, &reply, 0, "recover")?;
    assert!(a.step(&root, &alice)?);
    assert!(!a.step(&root, &alice)?);
    b.step(&peer, &bob)?;
    read_note(&peer, &reply, 1, "recover")?;
    let now = endpoint.head()?.unwrap();
    endpoint.put(HEAD, &now.tag, &saved.body)?;
    assert!(matches!(b.pull(&peer, &bob, &bob.mode()?), Err(STALE)));
    endpoint.put(HEAD, &endpoint.head()?.unwrap().tag, &now.body)?;
    println!("lost acknowledgement recovered; rollback refused");
    let (stored, preview) = root.saved_bucket(&alice)?;
    let mut a = Bucket::resume(&stored, preview, &root, &alice)?;
    let mut corrupt = B64.decode(a.keys.control(b"message")?).map_err(|_| BAD)?;
    corrupt[20] ^= 1;
    assert!(a.keys.read_control(&B64.encode(&corrupt)).is_err());
    assert!(
        a.keys
            .read_control(&B64.encode(&corrupt[..corrupt.len() - 1]))
            .is_err()
    );
    assert!(!a.step(&root, &alice)?);
    large(&mut a, &mut b, &alice, &bob, &root, &peer)?;
    let offline = id()?;
    write(&peer, &offline, 0, "delayed")?;
    let next = opaque()?;
    assert!(root.rotate_bucket(&alice, "wrong password", &next).is_err());
    root.rotate_bucket(&alice, &password, &next)?;
    assert!(endpoint.preview(&bob, &password).is_err());
    assert_eq!(b.step(&peer, &bob), Err(UNLOCK_REQUIRED));
    assert!(peer.unlock_bucket(&bob, &password).is_err());
    peer.unlock_bucket(&bob, &next)?;
    root.synchronize_bucket(&alice)?;
    read_note(&root, &offline, 1, "delayed")?;
    let password = next;
    let (left_endpoint, left_preview) = root.saved_bucket(&alice)?;
    let (right_endpoint, right_preview) = peer.saved_bucket(&bob)?;
    let mut a = Bucket::resume(&left_endpoint, left_preview, &root, &alice)?;
    let mut b = Bucket::resume(&right_endpoint, right_preview, &peer, &bob)?;
    println!("rotation rejects old password and retains offline change");
    office.members.fetch_add(1, Ordering::SeqCst);
    assert!(matches!(endpoint.preview(&bob, &password), Err(STALE)));
    assert!(a.step(&root, &alice)?);
    b.step(&peer, &bob)?;
    let preview = endpoint.preview(&bob, &password)?;
    assert_eq!(preview.space, root.generation().space_id);
    let candidate = folder.path().join("witness");
    let third = office.session()?;
    let unlocked = endpoint.join(preview, &third, &id()?, &candidate, protector)?;
    assert_eq!(unlocked.keys.space(), root.generation().space_id);
    println!("old generation refused, fresh witness admitted new peer");
    let live = alice.mode()?;
    let current = endpoint.head()?.unwrap();
    let mut head = Head::parse(&current.body)?;
    let mut signed: Signed = serde_json::from_slice(&a.keys.read_control(&head.control)?)?;
    signed
        .front
        .writers
        .get_mut(&root.generation().device_id)
        .ok_or(BAD)?
        .hash = digest("fork");
    let sum = digest(encode(&(&head.header, &signed.front))?);
    signed.seal = alice.sign(&root, &live, &sum)?.0;
    head.control = a.keys.control(&encode(&signed)?)?;
    endpoint.put(HEAD, &current.tag, &encode(&head)?)?;
    assert_eq!(a.step(&root, &alice), Err(FORK));
    assert_eq!(a.status(), Some(FORK));
    assert!(root.bucket_binding()?["fork"].is_object());
    read_note(&root, &reply, 1, "recover")?;
    endpoint.put(HEAD, &endpoint.head()?.unwrap().tag, &current.body)?;
    println!("signed same-sequence fork frozen and retained");
    office.revoked.store(true, Ordering::SeqCst);
    assert_eq!(b.step(&peer, &bob), Err(REVOKED));
    assert!(b.storage_revocation_required());
    office.revoked.store(false, Ordering::SeqCst);
    assert_eq!(b.step(&peer, &bob), Err(REVOKED));
    assert!(matches!(peer.saved_bucket(&bob), Err(REVOKED)));
    println!("device revoked: persisted stop, provider credentials require separate removal");
    read_note(&peer, &left, 1, "left")?;
    Ok(())
}

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::AtomicUsize;
struct Tracked;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static HIGH: AtomicUsize = AtomicUsize::new(0);
#[global_allocator]
static ALLOCATOR: Tracked = Tracked;
unsafe impl GlobalAlloc for Tracked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let address = unsafe { System.alloc(layout) };
        if !address.is_null() {
            let count = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            HIGH.fetch_max(count, Ordering::Relaxed);
        }
        address
    }
    unsafe fn dealloc(&self, address: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(address, layout) }
    }
}
fn attachment(root: &Arc<Root>) -> Result<Blob> {
    sized_attachment(root, 72 * 1024 * 1024)
}
fn sized_attachment(root: &Arc<Root>, size: u64) -> Result<Blob> {
    let mut writer = root.attachment_writer(Some(size))?;
    let mut chunk = vec![0; BLOCK_BYTES];
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    for _ in 0..size / BLOCK_BYTES as u64 {
        getrandom::fill(&mut chunk).map_err(|_| BAD)?;
        hash.update(&chunk);
        writer.append(&chunk)?;
    }
    let grant = writer.finish()?;
    let file = id()?;
    let hash = attachments::hex_digest(hash);
    assert_eq!(grant["hash"], hash);
    let request = json!({"fileId":file,"requestId":id()?,"expectedRevision":0,"totalBytes":grant["size"],"fileExtension":"csv","path":format!("attachments/{}/{file}.csv",&hash[..2]),"mime":"application/octet-stream","attachment":{"name":"sheet.csv","ticket":grant["ticket"],"hash":hash,"metadataId":id()?,"metadataRequestId":id()?}});
    let outcome = root
        .record_session("notes", &id()?, true, true, &Writer)?
        .execute("files.upload.begin", &encode(&request)?)?;
    require(outcome["status"] == "committed", CONFLICT)?;
    Ok(Blob {
        sha256: hash,
        bytes: Sequence(size as i64),
    })
}
fn large(
    a: &mut Bucket<'_>,
    b: &mut Bucket<'_>,
    alice: &Account<'_>,
    bob: &Account<'_>,
    root: &Arc<Root>,
    peer: &Root,
) -> Result<()> {
    let base = LIVE.load(Ordering::SeqCst);
    HIGH.store(base, Ordering::SeqCst);
    let blob = attachment(root)?;
    let started = Instant::now();
    for _ in 0..8 {
        if !a.step(root, alice)? {
            break;
        }
    }
    let sent = started.elapsed();
    let head = b.endpoint.head()?.unwrap();
    let verified = Head::parse(&head.body)?.verify(&b.keys, bob, &bob.mode()?, false, false)?;
    let page: Page =
        serde_json::from_slice(&b.keys.download(b.endpoint, &verified.front.page, None)?)?;
    let parts = &page
        .files
        .iter()
        .find(|p| p.blob() == &blob)
        .ok_or(BAD)?
        .parts;
    assert_eq!(parts.len(), 18);
    let mut wrong = page
        .files
        .iter()
        .find(|p| p.blob() == &blob)
        .unwrap()
        .clone();
    let live = bob.mode()?;
    let mut download = lan::Download::new(peer, &b.keys, bob, &live, verified.hash, false)?;
    wrong.parts.pop();
    assert_eq!(
        b.keys.receive(b.endpoint, &wrong, peer, &mut download),
        Err(INTEGRITY)
    );
    wrong.parts.push(parts[17].clone());
    wrong.parts.push(parts[17].clone());
    assert_eq!(
        b.keys.receive(b.endpoint, &wrong, peer, &mut download),
        Err(INTEGRITY)
    );
    assert!(b.keys.download(b.endpoint, &parts[1], Some(0)).is_err());
    let key = &parts[9].key;
    let existing = b.endpoint.get(key, MAX_PACKET)?.unwrap();
    b.endpoint.remove_block(key, &existing.tag)?;
    assert_eq!(b.step(peer, bob), Err(MISSING));
    b.endpoint.put(key, "*", &existing.body)?;
    drop(existing);
    b.step(peer, bob)?;
    println!("18 objects, missing tenth rejected and resumed");
    let mut file = peer.sync_object(&blob)?;
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut block = vec![0; BLOCK_BYTES];
    loop {
        let n = file.read(&mut block)?;
        if n == 0 {
            break;
        }
        digest.update(&block[..n]);
    }
    let actual = attachments::hex_digest(digest);
    let peak = HIGH.load(Ordering::SeqCst);
    println!(
        "72 MiB expected={} received={} bytes={} elapsed={:?} upload={sent:?} active_heap={} baseline={base}",
        blob.sha256,
        actual,
        file.metadata()?.len(),
        started.elapsed(),
        peak
    );
    assert_eq!(actual, blob.sha256);
    assert_eq!(file.metadata()?.len(), blob.bytes.0 as u64);
    assert!(peak < base + 48 * 1024 * 1024);
    Ok(())
}

#[test]
fn reader_requires_space_membership_even_with_an_active_seat() -> Result<()> {
    let office = Office::new()?;
    let account = office.session()?;
    let (_folder, _, root) = create()?;
    account.bind(&root)?;
    let endpoint = Endpoint::new(
        &json!({"kind":"webdav","endpoint":"https://host","prefix":"private"}),
        &json!({"username":"example","password":"testing"}),
    )?;
    let live = account.mode()?;
    let bucket = Bucket {
        keys: Keyring::create(
            &opaque()?,
            &account.account,
            &root.generation().space_id,
            &live,
        )?,
        endpoint: &endpoint,
        paused: None,
    };
    root.connect_bucket(&bucket, &account)?;
    let mut reader = authority::Reader::admit(&root, &root, &account, &live)?;
    let cut = Handover::new(&bucket.keys, &digest("cut"), &id()?, &account.installation)?;
    cut.authorize_retry(&root, &account, &live)?;
    office.unbound.store(true, Ordering::SeqCst);
    assert!(account.mode()? == live);
    assert_eq!(reader.renew(&root), Err(REVOKED));
    assert_eq!(cut.authorize_retry(&root, &account, &live), Err(REVOKED));
    office.members.fetch_add(1, Ordering::SeqCst);
    office.unbound.store(false, Ordering::SeqCst);
    assert_eq!(cut.authorize_retry(&root, &account, &live), Err(STALE));
    assert_eq!(reader.valid(), Err(STALE));
    assert_eq!(reader.renew(&root), Err(STALE));
    let latest = account.mode()?;
    cut.authorize_retry(&root, &account, &latest)?;
    let permit = authority::Reader::admit(&root, &root, &account, &latest)?;
    root.pause_bucket(&bucket.keys, REVOKED, None)?;
    assert_eq!(permit.check(&root.inner.lock().unwrap()), Err(STALE));
    Ok(())
}

#[test]
fn blank_candidate_rechecks_its_device_after_inspection_and_before_publish() -> Result<()> {
    let office = Office::new()?;
    let account = office.session()?;
    let (_folder, _, root) = create()?;
    account.bind(&root)?;
    let generation = root.generation();
    let key = root.signing_identity()?;
    let original = account.mode()?;
    let confirm = || account.confirm_candidate(&generation, &key, &original);
    office.unbound.store(true, Ordering::SeqCst);
    assert!(matches!(confirm(), Err(REVOKED)));
    office.unbound.store(false, Ordering::SeqCst);
    office.age.store(3600000, Ordering::SeqCst);
    assert!(matches!(confirm(), Err(DENY)));
    office.age.store(0, Ordering::SeqCst);
    let authorized = confirm()?;
    authorized()?;
    office.members.fetch_add(1, Ordering::SeqCst);
    assert_eq!(authorized(), Err(STALE));
    assert!(matches!(confirm(), Err(STALE)));
    Ok(())
}

#[test]
fn delayed_delivery_needs_the_same_live_frontier() -> Result<()> {
    let office = Office::new()?;
    let account = office.session()?;
    let (_folder, _, root) = create()?;
    account.bind(&root)?;
    let g = root.generation();
    let key = root.signing_identity()?;
    let mode = account.mode()?;
    let sum = digest("sample");
    let (fresh, _) = account.sign(&root, &mode, &sum)?;
    account.verify(&fresh, &mode, &g.space_id, &sum, true)?;
    assert!(
        account
            .verify(&fresh, &mode, &g.space_id, &digest("other"), false)
            .is_err()
    );
    office.age.store(3600000, Ordering::SeqCst);
    assert!(matches!(account.sign(&root, &mode, &sum), Err(DENY)));
    let body = json!({"deviceId":g.device_id,"dataSpaceId":g.space_id,"publicKey":B64.encode(key.verifying_key().as_bytes()),"memberGen":"3","mode":"bucket","term":"7"});
    let proof: authority::Proof =
        serde_json::from_value((account.request)("sync/writer-proof", Some(body))?)?;
    let payload = serde_json::to_value(&proof)?;
    let signature = B64.encode(
        key.sign(format!("Reeflat manifest v1\n{}\n{sum}", text(&payload, "payload")).as_bytes())
            .to_bytes(),
    );
    let delayed: Seal = serde_json::from_value(json!({"proof":proof,"signature":signature}))?;
    assert!(
        account
            .verify(&delayed, &mode, &g.space_id, &sum, true)
            .is_err()
    );
    account.verify(&delayed, &account.mode()?, &g.space_id, &sum, false)?;
    let mut next = mode;
    next.term += 1;
    assert!(
        account
            .verify(&delayed, &next, &g.space_id, &sum, false)
            .is_err()
    );
    office.members.fetch_add(1, Ordering::SeqCst);
    assert!(
        account
            .verify(&delayed, &account.mode()?, &g.space_id, &sum, false)
            .is_err()
    );
    Ok(())
}
