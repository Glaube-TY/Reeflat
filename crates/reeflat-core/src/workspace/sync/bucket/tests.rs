use super::*;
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
    account: String,
    members: AtomicU64,
    revoked: AtomicBool,
    age: AtomicU64,
}
impl Office {
    fn new() -> Result<Self> {
        Ok(Self {
            epoch: id()?,
            account: id()?,
            members: AtomicU64::new(3),
            revoked: AtomicBool::new(false),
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
                        json!({"mode":"bucket","term":7,"memberGen":members,"pending":null,"bucket":{"generation":self.epoch,"digest":digest("origin")}}),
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
    let size = 72 * 1024 * 1024;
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
    wrong.parts.pop();
    assert_eq!(b.keys.receive(b.endpoint, &wrong, peer), Err(INTEGRITY));
    wrong.parts.push(parts[17].clone());
    wrong.parts.push(parts[17].clone());
    assert_eq!(b.keys.receive(b.endpoint, &wrong, peer), Err(INTEGRITY));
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
