use super::*;
use crate::workspace::{records::Authority, tests::create};
use ed25519_dalek::{Signer, SigningKey};
use std::collections::VecDeque;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
const DEVICE: &str = "01812345-0000-7000-8000-000000000001";
const SPACE: &str = "01812345-0000-7000-8000-000000000002";
const KEY: &str = "edge@+._:-1";
include!("checkout_tests.rs");
#[test]
fn consumer_directory_and_purchase_history_are_strict() {
    for invalid in [
        json!(1234567890),
        json!("0123456789"),
        json!("123456789"),
        json!("123456789０"),
    ] {
        assert!(profile(json!({"displayName":"A","accountNo":invalid})).is_err());
    }
    let mut directory = json!({"seatLimit":9,"truncated":{"sessions":false,"workspaceDevices":false},"installations":[],"sessions":[],"workspaceDevices":[{"installationId":null,"platform":"android","displayName":"Phone","deviceId":DEVICE,"lastActiveAt":date(now()),"current":false}]});
    assert!(devices(&directory).is_ok());
    directory["truncated"]["sessions"] = json!(true);
    assert!(devices(&directory).is_err());
    directory["truncated"]["sessions"] = json!(false);
    directory["workspaceDevices"][0]
        .as_object_mut()
        .unwrap()
        .remove("installationId");
    assert!(devices(&directory).is_err());
    let purchase = json!({"grantId":DEVICE,"entitlementKey":"self_hosted_sync","grantType":"permanent","startsAt":date(now()),"endsAt":null,"status":"active","sourceType":"payment"});
    let mut history = json!({"accountId":SPACE,"grants":vec![purchase;31],"redemptions":[],"effectiveAccess":{"selfHostedSync":{"state":"permanent","endsAt":null},"officialCloudHub":{"state":"none","endsAt":null,"purchasable":false}}});
    assert_eq!(
        grants(&history, SPACE).unwrap()["grants"]
            .as_array()
            .unwrap()
            .len(),
        31
    );
    history["grants"][0]["sourceType"] = json!("unexpected");
    assert!(grants(&history, SPACE).is_err());
}

fn date(at: i64) -> String {
    OffsetDateTime::from_unix_timestamp(at)
        .unwrap()
        .format(&Rfc3339)
        .unwrap()
}
fn key(name: &str, material: &[u8]) -> Value {
    json!({"keyId":name,"algorithm":"Ed25519","purpose":"account-entitlement","status":"active","generation":2,"publicKey":B64.encode(material)})
}
fn signer() -> SigningKey {
    SigningKey::from_bytes(&[17; 32])
}
fn ring(name: &str) -> Value {
    json!({"minGeneration":2,"keys":[key(name,signer().verifying_key().as_bytes())]})
}
fn claims(binding: &AccountBinding, at: i64) -> Value {
    json!({"proofVersion":1,"keyId":KEY,"issuer":"api.reeflat.cn","accountId":binding.account_id,"deviceId":binding.device_id,"dataSpaceId":binding.data_space_id,"entitlementId":"grant+A","issuedAt":at,"capability":SYNC_CAPABILITY})
}
fn sign(v: &Value) -> String {
    let bytes = encode(v).unwrap();
    format!(
        "{}.{}",
        B64.encode(&bytes),
        B64.encode(signer().sign(&bytes).to_bytes())
    )
}
#[test]
fn account_binding_vectors() {
    let mut results = json!({});
    let mut history = KeyHistory::default();
    history
        .rotate(serde_json::from_value(ring(KEY)).unwrap())
        .unwrap();
    let binding = AccountBinding {
        account_id: "a+b".into(),
        device_id: DEVICE.into(),
        data_space_id: SPACE.into(),
    };
    for (label, field, value, expected) in [
        ("independent", "entitlementId", json!("grant+A"), true),
        ("permanent", "issuedAt", json!(1), true),
        ("30s", "issuedAt", json!(100030), true),
        ("31s", "issuedAt", json!(100031), false),
        ("negative", "issuedAt", json!(-1), false),
        ("upper", "issuedAt", json!(253402300800_i64), false),
        ("wrongIssuer", "issuer", json!("wrong"), false),
        ("wrongAccount", "accountId", json!("other"), false),
        ("wrongDevice", "deviceId", json!("other"), false),
        ("wrongSpace", "dataSpaceId", json!("other"), false),
        ("badId", "entitlementId", json!("!"), false),
        ("256", "entitlementId", json!("x".repeat(256)), true),
        ("257", "entitlementId", json!("x".repeat(257)), false),
        ("extra", "expiresAt", Value::Null, false),
        ("version", "proofVersion", json!(2), false),
        ("capability", "capability", json!("other"), false),
        ("kid", "keyId", json!("other"), false),
    ] {
        let mut v = claims(&binding, 100000);
        v[field] = value;
        let ok = history.verify(&sign(&v), &binding, 100000).is_ok();
        assert_eq!(ok, expected, "{label}");
        results[label] = json!(ok)
    }
    let mut cache = KeyHistory::default();
    let rows = |start: i32, count: i32| {
        (start..start + count)
            .map(|n| {
                let name = format!("key-{n}");
                key(&name, &Sha256::digest(name.as_bytes()))
            })
            .collect::<Vec<_>>()
    };
    let mut put = |label: &str, minimum: u32, keys: Vec<Value>, expected: bool| {
        let ok = cache
            .rotate(serde_json::from_value(json!({"minGeneration":minimum,"keys":keys})).unwrap())
            .is_ok();
        assert_eq!(ok, expected, "{label}");
        results[label] = json!(ok)
    };
    put("33", 2, rows(0, 33), false);
    put("32", 2, rows(0, 32), true);
    put("rollback", 1, rows(0, 2), false);
    let mut renamed = rows(0, 1);
    renamed[0]["keyId"] = json!("new");
    put("rename", 2, renamed, false);
    let mut revoked = rows(0, 2);
    revoked[0]["status"] = json!("revoked");
    put("revoke", 2, revoked, true);
    put("revive", 2, rows(0, 2), false);
    for n in (32..1024).step_by(32) {
        put("1024", 2, rows(n, 32), true)
    }
    put("1025", 2, rows(1024, 1), false);
    assert_eq!(json!(cache)["seen"].as_object().unwrap().len(), 1024);
    let mut bad = json!(cache);
    bad["seen"]["key-0"]["publicKey"] = json!("bad");
    assert!(
        serde_json::from_value::<KeyHistory>(bad)
            .unwrap()
            .validate(None)
            .is_err()
    );
    println!("VECTORS {results}")
}
type AdmissionHook = Arc<dyn Fn(&str, u16) + Send + Sync>;

#[derive(Default)]
struct Service {
    admission_hook: Mutex<Option<AdmissionHook>>,
    calls: std::sync::atomic::AtomicUsize,
    replies: Mutex<VecDeque<(String, u16, Value)>>,
    requests: Mutex<Vec<String>>,
}
impl Service {
    fn reply(&self, path: &str, status: u16, value: Value) {
        self.replies
            .lock()
            .unwrap()
            .push_back((format!("/api/reeflat/{path}"), status, value))
    }
    fn ok(&self, path: &str, value: Value) {
        self.reply(path, 200, value)
    }
}
impl AccountTransport for Service {
    fn send(&self, r: AccountRequest<'_>) -> std::io::Result<AccountResponse> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let (path, status, mut reply) = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected {}", r.path));
        assert_eq!(r.path, path);
        if path.contains("/checkout/") {
            assert!(r.installation.is_some() && !r.access.is_empty());
            if path.ends_with("/start") {
                let input = wire::decode_value(r.body.unwrap()).unwrap();
                assert!(shape(
                    &input,
                    "requestId channelId offerRevision entitlementKey",
                    ""
                ));
                self.requests
                    .lock()
                    .unwrap()
                    .push(string(&input, "requestId").to_owned());
            }
        }
        if reply["selection"]["generation"] == "requested-generation" {
            let claim = wire::decode_value(r.body.unwrap()).unwrap();
            assert_eq!(claim["previous"], "");
            assert!(is_id(string(&claim, "generation")));
            reply["selection"]["generation"] = claim["generation"].clone();
            for (_, _, item) in self.replies.lock().unwrap().iter_mut() {
                for field in ["active", "selection", "hub"] {
                    if item[field]["generation"] == "requested-generation" {
                        item[field]["generation"] = claim["generation"].clone();
                    }
                }
            }
        }
        let hook = self.admission_hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(&path, status);
        }
        if path == "account/installations/name" {
            let header = wire::decode_value(&B64.decode(r.installation.unwrap()).unwrap()).unwrap();
            let input = wire::decode_value(r.body.unwrap()).unwrap();
            assert!(shape(&header, "key displayName platform", ""));
            if input["mode"] == "auto" {
                assert_eq!(input["displayName"], header["displayName"])
            }
        }
        if path.ends_with("/devices/restore") {
            assert!(!r.access.is_empty());
            let registration = wire::decode_value(r.body.unwrap()).unwrap();
            let header = wire::decode_value(&B64.decode(r.installation.unwrap()).unwrap()).unwrap();
            assert!(shape(
                &registration,
                "deviceId dataSpaceId displayName platform",
                ""
            ));
            assert!(shape(&header, "key displayName platform", ""));
            assert_eq!(registration["platform"], header["platform"]);
            assert_eq!(registration["displayName"], header["displayName"]);
            self.requests.lock().unwrap().push(registration.to_string());
        }
        if path.ends_with("/sync/mode") {
            assert!(r.installation.is_some() && r.body.is_none() && !r.access.is_empty());
        }
        if path.starts_with("/api/reeflat/sync/mode/") {
            assert!(r.installation.is_some() && !r.access.is_empty());
            let intent = wire::decode_value(r.body.unwrap()).unwrap();
            assert!(shape(
                &intent,
                "expectedMode expectedTerm requestId targetMode generation hubId digest offline",
                ""
            ));
            assert!(intent.as_object().unwrap().values().all(Value::is_string));
        }
        if path.ends_with("/sync/writer-proof") {
            let fields = wire::decode_value(r.body.unwrap()).unwrap();
            assert_eq!(fields["memberGen"], "7");
            assert!(r.installation.is_some());
        }
        if path.starts_with("/api/reeflat/hub/") {
            assert!(r.installation.is_some());
        }
        if let Some(header) = r.installation {
            let v = wire::decode_value(&B64.decode(header).unwrap()).unwrap();
            assert_eq!(B64.decode(string(&v, "key")).unwrap().len(), 32)
        }
        if path.ends_with("/login/replace") {
            let input = wire::decode_value(r.body.unwrap()).unwrap();
            assert!(is_id(string(&input, "requestId")));
            self.requests
                .lock()
                .unwrap()
                .push(string(&input, "requestId").into());
        }
        if path.ends_with("/account")
            || path.ends_with("/devices")
            || path.ends_with("/entitlements")
        {
            assert!(!r.access.is_empty())
        }
        if status == 0 {
            return Err(std::io::ErrorKind::NotConnected.into());
        }
        Ok(AccountResponse {
            status,
            bytes: encode(&reply).unwrap(),
            retry_after: Some(20),
        })
    }
}
fn start(root: Root, settings: &Path, service: Arc<Service>) -> Result<Arc<Host>> {
    start_on(root, settings, service, "windows")
}
fn start_on(
    root: Root,
    settings: &Path,
    service: Arc<Service>,
    backend: &str,
) -> Result<Arc<Host>> {
    fs::create_dir_all(settings)?;
    Host::with_account(
        Arc::new(root),
        Options {
            settings: settings.into(),
            installation: DEVICE.into(),
            backend: backend.into(),
            frontend: "desktop".into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        },
        vec![],
        Some(service),
    )
}
pub(super) fn migration_host(root: Root, settings: &Path) -> Result<Arc<Host>> {
    migration_endpoint(root, settings, "windows")
}
pub(super) fn migration_endpoint(root: Root, settings: &Path, backend: &str) -> Result<Arc<Host>> {
    let service = Arc::new(Service::default());
    let host = start_on(root, settings, service.clone(), backend)?;
    service.ok("login", login());
    call(&host, "login", credentials());
    let mut history = KeyHistory::default();
    history.rotate(serde_json::from_value(ring(KEY))?).unwrap();
    let vault = &host.accounts.client.as_ref().unwrap().vault;
    vault.save(KEYS, "", &vault.load(KEYS, "")?, json!(history), None)?;
    Ok(host)
}
fn invoke(h: &Host, name: &str, mut input: Value) -> AccountResult<Value> {
    input["context"] = json!(h.context);
    let effect = h.api().invoke(
        &Context::default(),
        &format!("platform.account.{name}"),
        Some(&raw(&input).unwrap()),
    );
    if let Some(e) = effect.error {
        return Err(e);
    }
    let v = unpack(effect).unwrap();
    for secret in [
        "accessToken",
        "refreshToken",
        "deviceCode",
        "ticket",
        "credential",
        "fixture-bearer",
    ] {
        assert!(!v.to_string().contains(secret))
    }
    Ok(v)
}
fn call(h: &Host, op: &str, v: Value) -> Value {
    invoke(h, op, v).unwrap_or_else(|e| panic!("{op}: {e:?}"))
}
fn info() -> Value {
    json!({"account":{"accountId":SPACE,"emailLabel":"","membership":"permanent","membershipState":"permanent","expiresAt":null},"entitlements":[SYNC_CAPABILITY,"officialCloudHub"],"redemptionAvailable":true})
}
fn login() -> Value {
    let mut v = info();
    v["accessToken"] = json!("fixture-bearer");
    v["refreshToken"] = json!("fixture-refresh");
    v["accessExpiresAt"] = json!(date(now() + 1000));
    v["refreshExpiresAt"] = json!(date(now() + 2000));
    v
}
fn credentials() -> Value {
    json!({"email":"demo","password":"fixture"})
}
fn login_limit() -> Value {
    json!({"error":"device_limit_reached","ticket":"fixture","devices":[{"id":B64.encode([3;32]),"displayName":"Device","platform":"windows","currentHub":false,"online":false,"lastSeenAt":date(now())}],"limit":1})
}
fn proof_reply(h: &Host, kid: &str) -> Value {
    let issued = now();
    let mut v = claims(&proof::binding(h, SPACE), issued);
    v["keyId"] = json!(kid);
    json!({"token":sign(&v),"capability":SYNC_CAPABILITY,"issuedAt":date(issued)})
}
#[test]
fn independent_copy_keeps_user_history_without_sync_identity() -> Result<()> {
    let (host, _, _, _parent) = admission_fixture()?;
    let before = host.setting("sync-v1-binding")?;
    let (original, secrets, source_path) = {
        let source = host.root.inner.lock().unwrap();
        let tx = source.db[1].unchecked_transaction()?;
        let request: String = tx.query_row("SELECT request_id FROM local_command_receipts WHERE owner_domain_key='platform' LIMIT 1",[],|row| row.get(0))?;
        local_history::begin(
            &tx,
            &source.g.device_id,
            &request,
            "platform",
            &json!({"name":"retained"}),
        )?;
        tx.execute("UPDATE workspaces SET name='retained'", [])?;
        local_history::finish(&tx)?;
        tx.commit()?;
        (
            source.g.clone(),
            source.secrets.clone(),
            source.path.clone(),
        )
    };
    let payload = vec![0x51; 300_000];
    let hash = digest(&payload);
    let member = Path::new("files/.platform/transfers").join(&hash);
    write_new(&source_path.join(&member), &payload)?;
    let copied = host.independent_copy(&Context::default())?;
    let path = Path::new(string(&copied, "targetDir"));
    assert_eq!(
        recovery::hash_file(&path.join(&member))?,
        (payload.len() as u64, hash)
    );
    assert_ne!(
        file_id(&path.join(&member))?,
        file_id(&source_path.join(&member))?
    );
    assert_eq!(path.parent(), source_path.parent());
    assert_ne!(path, source_path);
    assert_ne!(copied["spaceId"], original.space_id);
    assert_ne!(copied["deviceId"], original.device_id);
    let opened = Root::open(
        path,
        Intent::Resume {
            expected: string(&copied, "spaceId"),
        },
        secrets,
    )?;
    let replica = opened.inner.lock().unwrap();
    assert_eq!(local_history::latest(&replica.db[1])?, 1);
    assert!(
        replica.db[1]
            .prepare("SELECT 1 FROM local_commit_edits WHERE entity_kind='workspace'")?
            .exists([])?
    );
    assert!(
        replica.db[1]
            .prepare("SELECT 1 FROM workspaces WHERE name='retained'")?
            .exists([])?
    );
    assert!(!replica.db[0].prepare("SELECT 1 FROM app_settings WHERE setting_key IN ('sync-v1-binding','bucket-binding')")?.exists([])?);
    assert!(!replica.g.directory(path).join("sync.sqlite").exists());
    recovery::references(path, &replica.db[1])?;
    assert_eq!(host.setting("sync-v1-binding")?, before);
    assert_eq!(host.root.generation(), original);
    Ok(())
}

fn bind(service: &Service) {
    service.ok("account", info());
    service.ok("devices", json!({"bound":true}))
}
fn admission_fixture() -> Result<(Arc<Host>, Arc<Service>, String, tempfile::TempDir)> {
    let (parent, _secrets, root) = create()?;
    let service = Arc::new(Service::default());
    let host = start_on(
        root,
        &parent.path().join("settings"),
        service.clone(),
        "docker",
    )?;
    service.ok("login", login());
    call(&host, "login", credentials());
    let binding = json!({"accountId":SPACE,"role":"hub","epoch":id()?});
    host.save("sync-v1-binding", None, &binding)?;
    let generation = id()?;
    *host.channel.lock().unwrap() = Some(Arc::new(sync::Channel {
        fence: sync::HubFence::default(),
        key: Arc::new(sync::SyncKey::derive("admission-fixture", None)?),
        generation: generation.clone(),
        term: 1,
        deadline: Instant::now() + Duration::from_secs(30),
    }));
    let query = format!(
        "hub/devices?writer={}&spaceId={}&generation={generation}&term=1&publish=0",
        id()?,
        host.space
    );
    Ok((host, service, query, parent))
}
#[test]
fn binding_revocation_requires_a_complete_current_device_listing() -> Result<()> {
    let (host, service, _, _parent) = admission_fixture()?;
    let account = host.sync_access().unwrap();
    let proof = json!({"deviceId":host.device,"dataSpaceId":host.space,"term":"4","memberGen":"7"});
    let own = &host.accounts.client.as_ref().unwrap().vault.installation;
    let overview = json!({"seatLimit":5,"truncated":{"sessions":false,"workspaceDevices":false},"installations":[{"installationId":own,"current":true,"displayName":"Server","nameRevision":0,"nameSource":"auto","currentHub":false,"online":true,"platform":"docker","lastActiveAt":date(now())}],"sessions":[],"workspaceDevices":[]});
    let devices = format!("account/devices?dataSpaceId={}", host.space);
    let binding = json!({"deviceId":host.device,"platform":"docker","current":true,"installationId":own,"displayName":"Server","lastActiveAt":date(now())});
    let check = || host.bucket_request(&account, "sync/writer-proof", Some(proof.clone()));
    for count in [1, 100, 0] {
        let mut listed = overview.clone();
        let mut item = binding.clone();
        if count == 100 {
            item["deviceId"] = json!(id()?)
        }
        listed["truncated"]["workspaceDevices"] = json!(count == 100);
        listed["workspaceDevices"] = json!(
            (0..count)
                .map(|_| {
                    let mut row = item.clone();
                    if count == 100 {
                        row["deviceId"] = json!(id().unwrap())
                    }
                    row
                })
                .collect::<Vec<_>>()
        );
        service.reply(
            "sync/writer-proof",
            401,
            json!({"error":"authentication_required"}),
        );
        service.ok(&devices, listed);
        if count == 0 {
            service.ok("sync/mode",json!({"mode":"bucket","bucket":{"generation":id()?,"digest":digest("head")},"term":4,"memberGen":7,"pending":null,"candidates":[]}));
            assert_eq!(check(), Err(Error("device_revoked")));
        } else {
            assert_eq!(check(), Err(Error("authentication_required")));
        }
    }
    service.reply(
        "sync/writer-proof",
        403,
        json!({"error":"entitlement_required"}),
    );
    assert_eq!(check(), Err(Error("entitlement_required")));
    service.reply("sync/writer-proof", 409, json!({"error":"conflict"}));
    assert_eq!(check(), Err(Error("hub_selection_changed")));
    Ok(())
}
#[test]
fn observed_members_invalidate_old_grants_even_after_restoration() -> Result<()> {
    let (host, service, _, _parent) = admission_fixture()?;
    let account = host.sync_access().unwrap();
    let binding = host.setting("sync-v1-binding")?.unwrap();
    let own = &host.accounts.client.as_ref().unwrap().vault.installation;
    let prior = host.channel.lock().unwrap().clone().unwrap();
    let leader = json!({"hubId":own,"epoch":binding["epoch"],"generation":prior.generation,"leaseUntil":reeflat_contract::now_ms()+30000});
    let ctx = Context::default();
    let fence = sync::HubFence {
        member_gen: 7,
        mode_term: 9,
    };
    let channel = sync::Channel {
        key: prior.key.clone(),
        term: prior.term,
        generation: prior.generation.clone(),
        deadline: prior.deadline,
        fence,
    };
    live_hub(&service, &leader, 9);
    host.confirm_hub_channel(&ctx, &channel, &binding)?;
    assert!(account.permits(fence));
    let revision = host.hub_revision.load(Ordering::Acquire);
    host.save("sync-v1-binding", Some(&binding), &binding)?;
    assert_eq!(host.hub_revision.load(Ordering::Acquire), revision);
    let mut revoked = binding.clone();
    revoked["revoked"] = json!(true);
    host.save("sync-v1-binding", Some(&binding), &revoked)?;
    host.save("sync-v1-binding", Some(&revoked), &binding)?;
    assert_ne!(host.hub_revision.load(Ordering::Acquire), revision);
    let mut active = leader.clone();
    active["head"] = json!(digest("published"));
    service.ok("sync/mode", json!({"mode":"hub","term":9,"memberGen":9,"hub":active,"bucket":null,"pending":null,"candidates":[]}));
    assert_eq!(
        host.confirm_hub_channel(&ctx, &channel, &binding),
        Err(Error("hub_lease_expired"))
    );
    assert!(!account.permits(fence));
    live_hub(&service, &leader, 9);
    assert_eq!(host.cloud_mode(&ctx), Err(Error("hub_lease_expired")));
    assert!(!account.permits(fence));
    assert!(account.permits(sync::HubFence {
        member_gen: 9,
        mode_term: 9
    }));
    assert!(service.replies.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn moved_client_keeps_unpublished_note_only_on_this_device_after_reopen() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let settings = parent.path().join("settings");
    let service = Arc::new(Service::default());
    let host = start(root, &settings, service.clone())?;
    service.ok("login", login());
    call(&host, "login", credentials());
    let binding = host.initialize_hub()?;
    let epoch = string(&binding, "epoch");
    host.root
        .inner
        .lock()
        .unwrap()
        .change_maintenance(epoch, &json!({"action":"seal"}))?;
    let key = sync::SyncKey::derive("offline-hub-key", None)?;
    host.store_key(&key, SPACE, "")?;
    host.set_hub_address("https://127.0.0.1:8443".into());
    let space = host.root.generation();
    let file = id()?;
    let request = id()?;
    let body = "offline note left on this device";
    host.root
        .record_session("notes", DEVICE, true, true, &Local)?
        .execute(
            "files.write",
            &encode(&json!({"fileId":file,"requestId":request,"expectedRevision":0,"text":body}))?,
        )?;
    let queued = host.root.pending_batches(epoch)?;
    assert_eq!(queued.len(), 1);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let remote = B64.encode([8; 32]);
    let pin = digest("new leader");
    let fingerprint = digest(encode(&(epoch, &pin))?);
    let active = json!({"hubId":remote,"epoch":epoch,"hubIdentity":fingerprint,"term":5,"generation":id()?,"phase":"active","leaseUntil":reeflat_contract::now_ms()+45000});
    service.ok("hub/presence", json!({"published":true}));
    service.ok("hub/devices", json!({"devices":[{"id":remote,"displayName":"Next","platform":"windows","lastSeenAt":date(now()),"currentHub":false,"online":true,"location":{"format":"2","capability":"hub","epoch":epoch,"identity":fingerprint,"serverKey":pin,"address":endpoint,"remoteAddress":""}}]}));
    let welcome = json!({"protocol":2,"requiredFeatures":sync::required_features(),"spaceId":host.space,"epoch":epoch,"summary":{}});
    let replacement = std::thread::spawn(move || -> Result<()> {
        use std::io::{BufRead, BufReader, Read, Write};
        let (mut socket, _) = listener.accept()?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut input = BufReader::new(&mut socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert!(input.read_line(&mut headers)? > 0);
        }
        assert!(headers.starts_with("POST /api/sync/header "));
        let mut challenge = [0u8; 32];
        input.read_exact(&mut challenge)?;
        let scope = encode(&("header", SPACE, &remote, &fingerprint, challenge))?;
        let response = key.seal(&scope, &encode(&welcome)?)?;
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
            response.len()
        )?;
        socket.write_all(&response)?;
        Ok(())
    });
    let ctx = Context::default();
    let state = json!({"active":active,"selection":active});
    assert_eq!(
        host.coordinate_hub(&ctx, &binding, &state)?["changed"],
        true
    );
    replacement.join().unwrap()?;
    assert!(host.authority()?.is_none());
    let client = host.setting("sync-v1-binding")?.ok_or(BAD)?;
    assert_eq!(client["role"], "client");
    assert_eq!(client["epoch"], epoch);
    assert_eq!(client["serverKey"], pin);
    assert_eq!(host.root.pending_batches(epoch)?, queued);
    let mode = json!({"mode":"bucket","term":9,"memberGen":7,"hub":null,"bucket":{"generation":id()?,"digest":digest("cut")},"pending":null,"candidates":[]});
    service.ok("sync/mode", mode.clone());
    let status = host.synchronize(
        &ctx,
        "platform.sync.bucket.read",
        &encode(&json!({"context":host.context}))?,
    )?;
    assert_eq!(status["moved"], true);
    assert_eq!(status["dirty"], 1);
    service.ok("sync/mode", mode);
    host.synchronize(
        &ctx,
        "platform.sync.bucket.change",
        &encode(&json!({"context":host.context,"action":"local"}))?,
    )?;
    assert!(host.setting("sync-v1-binding")?.is_none());
    assert!(host.setting("bucket-binding")?.is_none());
    host.close();
    drop(host);
    let reopened = Root::open(
        &parent.path().join("active"),
        Intent::Resume {
            expected: &space.space_id,
        },
        secrets,
    )?;
    let host = start(reopened, &settings, service.clone())?;
    assert_eq!(host.root.generation(), space);
    assert!(host.sync_access().is_ok());
    host.start_replication()?;
    assert!(!host.replication_mounted());
    let session = host
        .root
        .record_session("notes", DEVICE, true, true, &Local)?;
    let saved = session.execute("files.read", &encode(&json!({"fileId":file,"revision":1}))?)?;
    assert_eq!(saved["contentBase64"], STANDARD.encode(body));
    let stores = host.root.inner.lock().unwrap();
    assert!(!stores.publication_configured);
    assert!(stores.db[1].prepare("SELECT 1 FROM sync_outbox WHERE epoch=? AND request_id=? AND status='queued' AND body=?")?.exists(params![epoch, request, &queued[0]])?);
    assert!(service.replies.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn browser_storage_owner_rejects_agents_and_cancels_only_before_sealing() -> Result<()> {
    let (host, service, _, _parent) = admission_fixture()?;
    let mut ctx = Context::default();
    ctx.transport = "http".into();
    ctx.browser_session = true;
    ctx.browser_desktop = true;
    ctx.view_client = Some(id()?);
    let args = encode(&json!({"context":host.context}))?;
    let read = "platform.sync.bucket.read";
    ctx.external_agent = true;
    assert_eq!(host.synchronize(&ctx, read, &args), Err(DENIED));
    ctx.external_agent = false;
    let original = host.setting("sync-v1-binding")?.ok_or(MISSING)?;
    let mode = json!({"mode":"bucket","term":9,"memberGen":7,"hub":null,"bucket":{"generation":id()?,"digest":digest("cut")},"pending":null,"candidates":[]});
    service.ok("sync/mode", mode);
    let status = host.synchronize(&ctx, read, &args)?;
    assert_eq!(status["moved"], true);
    assert_eq!(status["active"], false);
    assert!(status.get("protected").is_none());
    let cancel = encode(&json!({"context":host.context,"action":"cancel"}))?;
    let command = "platform.sync.bucket.change";
    host.save("bucket-crossing", None, &json!({"stage":"prepared"}))?;
    host.synchronize(&ctx, command, &cancel)?;
    assert!(host.setting("bucket-crossing")?.is_none());
    host.save("bucket-crossing", None, &json!({"stage":"sealing"}))?;
    assert_eq!(host.synchronize(&ctx, command, &cancel), Err(CONFLICT));
    assert_eq!(host.setting("sync-v1-binding")?, Some(original));
    Ok(())
}
#[test]
fn cloud_fence_recovers_only_its_own_commit() -> Result<()> {
    let (host, service, _, _parent) = admission_fixture()?;
    let ctx = Context::default();
    let generation = id()?;
    let cut = digest("sealed");
    let intent = json!({"expectedMode":"hub","expectedTerm":"7","requestId":id()?,"targetMode":"bucket","generation":generation,"hubId":"","digest":cut,"offline":"false"});
    let mut live = json!({"mode":"bucket","term":9,"memberGen":4,"hub":null,"bucket":{"generation":generation,"digest":cut},"pending":null,"candidates":[]});
    let mut invalid = intent.clone();
    invalid["password"] = json!("private");
    assert_eq!(
        host.cloud_transition(&ctx, "commit", &invalid, 4),
        Err(INVALID)
    );
    let mut pending = intent.clone();
    pending["initiatedBy"] = json!(host.accounts.client.as_ref().unwrap().vault.installation);
    pending["expectedTerm"] = json!(7);
    pending["memberGen"] = json!(4);
    pending["offline"] = json!(false);
    pending["notBefore"] = json!(20);
    pending["expiresAt"] = json!(120020);
    let before = json!({"mode":"hub","term":8,"memberGen":4,"pending":pending,"candidates":[]});
    service.ok("sync/mode", before.clone());
    assert_eq!(
        host.cloud_transition(&ctx, "commit", &intent, 3),
        Err(Error("hub_selection_changed"))
    );
    service.ok("sync/mode", before.clone());
    service.reply("sync/mode/commit", 0, Value::Null);
    service.ok("sync/mode", live.clone());
    assert_eq!(
        host.cloud_transition(&ctx, "commit", &intent, 4)?["term"],
        9
    );
    live["bucket"]["generation"] = json!(id()?);
    let (host, service, _, _other) = admission_fixture()?;
    let mut before = before;
    before["pending"]["initiatedBy"] =
        json!(host.accounts.client.as_ref().unwrap().vault.installation);
    service.ok("sync/mode", before);
    service.ok(
        "sync/mode/commit",
        json!({"mode":"bucket","term":9,"memberGen":4,"pending":null}),
    );
    service.ok("sync/mode", live);
    assert!(host.cloud_transition(&ctx, "commit", &intent, 4).is_err());
    let mut next = intent.clone();
    next["expectedTerm"] = json!("9");
    next["expectedMode"] = json!("bucket");
    next["targetMode"] = json!("hub");
    next["hubId"] = json!(host.accounts.client.as_ref().unwrap().vault.installation);
    service.ok("sync/mode", json!({"mode":"bucket","term":9,"memberGen":4,"hub":null,"bucket":{"generation":generation,"digest":cut},"pending":null,"candidates":[]}));
    service.reply("sync/mode/handover", 401, json!({"error":"device_revoked"}));
    assert_eq!(
        host.cloud_transition(&ctx, "handover", &next, 4),
        Err(Error("device_revoked"))
    );
    assert!(service.replies.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn admission_selection_and_presence_do_not_delay_writers() -> Result<()> {
    for path in [
        "hub/selection",
        "hub/presence",
        "hub/selection/stage",
        "hub/selection/activate",
    ] {
        let (host, service, query, _parent) = admission_fixture()?;
        let (entered, ready) = std::sync::mpsc::channel();
        let (done, wait) = std::sync::mpsc::channel();
        let wait = Mutex::new(wait);
        *service.admission_hook.lock().unwrap() = Some(Arc::new(move |route, _| {
            if route.ends_with(path) {
                entered.send(()).unwrap();
                let _ = wait
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_millis(700));
            }
        }));
        service.ok(path, json!({"selection":null}));
        service.ok(&query, json!({"admitted":true}));
        std::thread::scope(|scope| {
            let pending = scope.spawn(|| {
                host.hub_request(
                    &Context::default(),
                    path,
                    (path != "hub/selection").then(|| json!({})),
                )
            });
            ready.recv_timeout(Duration::from_secs(3)).unwrap();
            let available = host
                .accounts
                .client
                .as_ref()
                .unwrap()
                .state
                .try_lock()
                .is_ok();
            let start = Instant::now();
            let writer = host.hub_request(&Context::default(), &query, None).unwrap();
            let _ = done.send(());
            let elapsed = start.elapsed();
            pending.join().unwrap().unwrap();
            println!(
                "{path} unlocked={available} writer_us={}",
                elapsed.as_micros()
            );
            assert!(available && writer["admitted"] == true);
        });
    }
    Ok(())
}

#[test]
fn admission_parallel_401_refreshes_once_and_rechecks_each_writer() -> Result<()> {
    let (host, service, query, _parent) = admission_fixture()?;
    let (entered, ready) = std::sync::mpsc::channel();
    let (release, waiting) = std::sync::mpsc::channel();
    let waiting = Mutex::new(waiting);
    *service.admission_hook.lock().unwrap() = Some(Arc::new(move |path, status| {
        if path.contains("/hub/devices?writer=") && status == 401 {
            entered.send(()).unwrap();
            waiting
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(4))
                .unwrap();
        }
    }));
    service.reply(&query, 401, json!({"error":"authentication_required"}));
    service.reply(&query, 401, json!({"error":"authentication_required"}));
    let mut renewed = login();
    renewed["accessToken"] = json!("fixture-renewed");
    service.ok("token/refresh", renewed);
    service.ok(&query, json!({"admitted":true}));
    service.ok(&query, json!({"admitted":false}));
    std::thread::scope(|scope| {
        let read = || host.hub_request(&Context::default(), &query, None);
        let first = scope.spawn(read);
        let second = scope.spawn(read);
        for _ in 0..2 {
            ready.recv_timeout(Duration::from_secs(3)).unwrap();
        }
        assert!(
            host.accounts
                .client
                .as_ref()
                .unwrap()
                .state
                .try_lock()
                .is_ok()
        );
        release.send(()).unwrap();
        release.send(()).unwrap();
        let one = first.join().unwrap().unwrap();
        let two = second.join().unwrap().unwrap();
        assert_ne!(one["admitted"], two["admitted"]);
    });
    assert!(service.replies.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn admission_discards_stale_negative_or_positive_answers() -> Result<()> {
    let (host, service, query, _parent) = admission_fixture()?;
    let weak = Arc::downgrade(&host);
    *service.admission_hook.lock().unwrap() = Some(Arc::new(move |path, _| {
        if path.contains("/hub/devices?writer=") {
            call(&weak.upgrade().unwrap(), "login", credentials());
        }
    }));
    service.ok(&query, json!({"admitted":false}));
    service.ok("login", login());
    assert_eq!(
        host.hub_request(&Context::default(), &query, None),
        Err(CONFLICT)
    );
    let weak = Arc::downgrade(&host);
    *service.admission_hook.lock().unwrap() = Some(Arc::new(move |_, _| {
        let host = weak.upgrade().unwrap();
        let mut slot = host.channel.lock().unwrap();
        let old = slot.take().unwrap();
        *slot = Some(Arc::new(sync::Channel {
            fence: old.fence,
            key: old.key.clone(),
            generation: old.generation.clone(),
            term: old.term + 1,
            deadline: old.deadline,
        }));
    }));
    service.ok(&query, json!({"admitted":true}));
    assert_eq!(
        host.hub_request(&Context::default(), &query, None),
        Err(DENIED)
    );
    assert!(service.replies.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn admission_directory_reads_selection_once_per_round() -> Result<()> {
    let (parent, _secrets, root) = create()?;
    let service = Arc::new(Service::default());
    let host = start_on(
        root,
        &parent.path().join("settings"),
        service.clone(),
        "android",
    )?;
    service.ok("login", login());
    call(&host, "login", credentials());
    host.store_key(&sync::SyncKey::derive("directory-round", None)?, SPACE, "")?;
    let binding = json!({"role":"client","accountId":SPACE,"epoch":id()?});
    host.save("sync-v1-binding", None, &binding)?;
    service.ok("hub/selection", json!({"active":null,"selection":null}));
    service.ok("hub/devices", json!({"devices":[]}));
    assert_eq!(
        host.synchronize_once(&Context::default()),
        Err(Error("hub_not_found"))
    );
    assert!(service.replies.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn reversible_replication() -> Result<()> {
    let (parent, _proof, root) = create()?;
    let service = Arc::new(Service::default());
    let host = start(root, &parent.path().join("settings"), service.clone())?;
    host.start_replication()?;
    assert!(!host.replication_mounted());
    let transitions = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = transitions.clone();
    host.on_listener_change(Arc::new(move || {
        observed.fetch_add(1, Ordering::Relaxed);
    }));
    let second = id()?;
    let mut previous = None;
    let mut retired = Vec::new();
    let key = Arc::new(sync::SyncKey::derive("local-channel-test", None)?);
    for cycle in 0..50 {
        let account = if cycle % 2 == 0 { SPACE } else { &second };
        let mut reply = login();
        reply["account"]["accountId"] = json!(account);
        service.ok("login", reply);
        call(&host, "login", credentials());
        host.reconcile_replication()?;
        assert!(!host.replication_mounted());
        let access = host.sync_access().unwrap();
        assert_eq!(access.account_id, account);
        let active =
            json!({"accountId":access.account_id,"role":"client","epoch":id()?,"paused":false});
        host.save("sync-v1-binding", previous.as_ref(), &active)?;
        host.reconcile_replication()?;
        assert!(host.replication_mounted());
        *host.channel.lock().unwrap() = Some(Arc::new(sync::Channel {
            fence: sync::HubFence::default(),
            key: key.clone(),
            generation: id()?,
            term: 1,
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(15),
        }));
        *host.transfer_grant.lock().unwrap() = Some((id()?, std::time::Instant::now()));
        previous = Some(active);
        if cycle % 2 == 0 {
            let mut paused = previous.clone().unwrap();
            paused["paused"] = json!(true);
            host.save("sync-v1-binding", previous.as_ref(), &paused)?;
            previous = Some(paused);
            host.reconcile_replication()?;
            assert!(!host.replication_mounted());
        }
        service.ok("logout", json!({"revoked":true}));
        call(&host, "logout", json!({}));
        assert!(!access.current() && !host.replication_mounted());
        assert!(host.replication.lock().unwrap().is_none());
        assert!(host.channel.lock().unwrap().is_none());
        assert!(host.transfer_grant.lock().unwrap().is_none());
        retired.push(access);
        assert!(retired.iter().all(|session| !session.current()));
        assert_eq!(transitions.load(Ordering::Relaxed), 2 * (cycle + 1));
    }
    println!("accounts=2 cycles=50 transitions=100 retired=50");
    host.save("sync-v1-binding", previous.as_ref(), &Value::Null)?;
    assert!(!host.root.inner.lock().unwrap().publication_configured);
    local(&host.root, parent.path(), "unmounted")?;
    host.close();
    assert_eq!(transitions.load(Ordering::Relaxed), 100);
    Ok(())
}
fn restore_replies(service: &Service, host: &Host, registered: bool) {
    service.ok("devices/restore", json!({"restored":true}));
    service.ok("sync/mode", json!({"memberGen":7,"term":3,"mode":"none"}));
    if registered {
        service.reply(
            "signing-keys/challenge",
            400,
            json!({"error":"invalid_argument"}),
        );
        return;
    }
    let expires = reeflat_contract::now_ms() + 60000;
    let vault = &host.accounts.client.as_ref().unwrap().vault;
    let fields = json!({"accountId":SPACE,"installationId":vault.installation,"purpose":"bind","publicKey":vault.public_key().unwrap(),"memberGen":7,"expiresAt":expires,"nonce":B64.encode([9;32])});
    service.ok(
        "signing-keys/challenge",
        json!({"message":format!("Reeflat signing key v1\n{fields}"),"expiresAt":expires}),
    );
    service.ok("signing-keys/bind", json!({"bound":true}));
}
fn live_hub(service: &Service, active: &Value, term: u64) {
    let mut leader = active.clone();
    leader["head"] = json!(digest("published"));
    service.ok("sync/mode", json!({"mode":"hub","term":term,"memberGen":7,"hub":leader,"bucket":null,"pending":null,"candidates":[]}));
}
fn restored_writer(service: &Service, host: &Host, term: u64, member: u64) {
    let issued = reeflat_contract::now_ms();
    let vault = &host.accounts.client.as_ref().unwrap().vault;
    let claims = json!({"iss":*ORIGIN,"keyId":KEY,"purpose":"reeflat.writer.v1","scope":"self_hosted_sync","accountId":SPACE,"installationId":vault.installation,"deviceId":host.device,"dataSpaceId":host.space,"publicKey":vault.public_key().unwrap(),"mode":"hub","term":term,"memberGen":member,"issuedAt":issued,"expiresAt":issued+30000});
    let payload = B64.encode(encode(&claims).unwrap());
    let signature = signer().sign(format!("Reeflat writer proof v1\n{payload}").as_bytes());
    service.ok(
        "sync/writer-proof",
        json!({"payload":payload,"signature":B64.encode(signature.to_bytes())}),
    );
}
#[test]
#[ignore]
fn local_reference() -> Result<()> {
    idle_and_writes(&["bare"])
}
#[test]
#[ignore]
fn local_idle_and_writes() -> Result<()> {
    idle_and_writes(&["guest", "ineligible", "local"])
}
fn idle_and_writes(kinds: &[&str]) -> Result<()> {
    use std::sync::atomic::AtomicUsize;
    static MEASUREMENT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _measurement = MEASUREMENT.lock().unwrap();
    static QUERIES: AtomicUsize = AtomicUsize::new(0);
    static SYNC: AtomicUsize = AtomicUsize::new(0);
    fn count(sql: &str) {
        QUERIES.fetch_add(1, Ordering::Relaxed);
        if [
            "sync_outbox",
            "sync_entity_clock",
            "hub_sync_checkpoint",
            "sync-v1-binding",
            "s3-relay",
            "bucket-binding",
            "bucket-lan",
            "sync_inbox",
        ]
        .iter()
        .any(|key| sql.contains(key))
        {
            SYNC.fetch_add(1, Ordering::Relaxed);
        }
    }
    let mut spaces = Vec::new();
    for &kind in kinds {
        let (parent, proof, root) = create()?;
        let service = Arc::new(Service::default());
        let (host, root) = if kind == "bare" {
            root.inner.lock().unwrap().publication_configured = false;
            (None, Arc::new(root))
        } else {
            let host = start(root, &parent.path().join("settings"), service.clone())?;
            if kind != "guest" {
                let mut session = login();
                if kind == "ineligible" {
                    session["entitlements"] = json!([]);
                }
                service.ok("login", session);
                call(&host, "login", credentials());
                assert_eq!(host.sync_access().is_ok(), kind == "local");
            }
            (Some(host.clone()), host.root.clone())
        };
        for db in &mut root.inner.lock().unwrap().db {
            use rusqlite::trace::{TraceEvent, TraceEventCodes};
            db.trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(|event| {
                    if let TraceEvent::Stmt(_, sql) = event {
                        count(sql)
                    }
                }),
            );
        }
        if let Some(h) = &host {
            h.start_replication()?;
            assert!(!h.replication_mounted())
        }
        spaces.push((parent, proof, host, root, service, kind));
    }
    let listeners = Arc::new(AtomicUsize::new(0));
    for (_, _, host, _, _, _) in &spaces {
        if let Some(host) = host {
            let count = listeners.clone();
            host.on_listener_change(Arc::new(move || {
                count.fetch_add(1, Ordering::Relaxed);
            }));
        }
    }
    let started = std::time::Instant::now();
    std::thread::sleep(Duration::from_secs(60));
    println!(
        "idle_ms={} sql={} sync={}",
        started.elapsed().as_millis(),
        QUERIES.load(Ordering::Relaxed),
        SYNC.load(Ordering::Relaxed)
    );
    for (_parent, _proof, host, root, service, kind) in spaces {
        let session = root.record_session("notes", DEVICE, true, true, &Local)?;
        let started = std::time::Instant::now();
        for _ in 0..100 {
            let key = id()?;
            let create = id()?;
            let update = id()?;
            session.execute("data.create",&encode(&json!({"requestId":create,"typeKey":"entries","entityId":key,"values":{"title":kind}}))?)?;
            session.execute("data.update",&encode(&json!({"requestId":update,"typeKey":"entries","entityId":key,"expectedRevision":1,"values":{"title":"updated"}}))?)?;
            for request in [create, update] {
                session.execute("data.forget", &encode(&json!({"requestId":request}))?)?;
            }
        }
        if let Some(h) = host {
            assert!(!h.replication_mounted() && h.replication.lock().unwrap().is_none());
            h.close();
        }
        let requests = service.calls.load(Ordering::Relaxed);
        assert_eq!(
            requests,
            usize::from(matches!(kind, "ineligible" | "local"))
        );
        {
            let stores = root.inner.lock().unwrap();
            assert!(!present(
                &stores.g.directory(&stores.path).join("sync.sqlite")
            )?);
        }
        println!(
            "{kind} writes=200 elapsed_ms={} account={} sql={} sync={}",
            started.elapsed().as_millis(),
            requests,
            QUERIES.swap(0, Ordering::Relaxed),
            SYNC.load(Ordering::Relaxed)
        );
    }
    assert_eq!(SYNC.load(Ordering::Relaxed), 0);
    assert_eq!(listeners.load(Ordering::Relaxed), 0);
    println!("listener_changes=0 mounted=0");
    Ok(())
}
#[test]
fn broker_account_lifecycle() -> Result<()> {
    let (parent, _secrets, root) = create()?;
    let s = Arc::new(Service::default());
    let h = start(root, &parent.path().join("settings"), s.clone())?;
    let descriptors = h
        .api()
        .discover(&Context::default())
        .into_iter()
        .filter(|d| d.operation_id.starts_with("platform.account."))
        .map(|d| (d.operation_id.clone(), d))
        .collect::<BTreeMap<_, _>>();
    println!("DESCRIPTORS {}", json!(descriptors));
    assert_eq!(descriptors.len(), 32);
    let mut visited = BTreeSet::new();
    let mut run = |name: &'static str, input| {
        visited.insert(name);
        call(&h, name, input)
    };
    assert_eq!(run("status", json!({}))["signedIn"], false);
    assert_eq!(
        run("portal", json!({"action":"forgot","language":"zh"}))["state"],
        "client-required"
    );
    s.ok("login/methods",json!({"identities":[],"summary":null,"linked":null,"actions":{"passwordSignIn":true,"emailCodeSignIn":true,"register":true,"recover":false,"phoneSignIn":false,"wechatSignIn":false}}));
    assert_eq!(run("methods", json!({}))["email"], true);
    s.ok("login/code", json!({"retryAfter":20}));
    run(
        "code.send",
        json!({"action":"email-login","recipient":"demo"}),
    );
    s.ok("login/verify", login());
    run(
        "code.verify",
        json!({"action":"email-login","recipient":"demo","code":"012345","password":""}),
    );
    let lease = h.sync_access().unwrap();
    let guard = h
        .sync_guard("platform.sync.connection.resume")
        .unwrap()
        .unwrap();
    guard(&Context::default()).unwrap();
    s.ok("logout", json!({"revoked":true}));
    run("logout", json!({}));
    assert!(matches!(guard(&Context::default()), Err(AUTH)));
    assert!(matches!(
        h.sync_guard("platform.sync.connection.resume"),
        Err(AUTH)
    ));
    assert!(h.sync_guard("data.update").unwrap().is_none());
    assert!(!lease.current());
    for wechat in [false, true] {
        let state = "b".repeat(64);
        let uri = if wechat {
            format!(
                "https://open.weixin.qq.com/connect/qrconnect?appid=wx{app_id}&redirect_uri=https%3A%2F%2Fapi.reeflat.cn%2Fapi%2Freeflat%2Fbrowser%2Fwechat%2Fframe-callback&response_type=code&scope=snsapi_login&state={state}&login_type=jssdk&self_redirect=true#wechat_redirect",
                app_id = "0".repeat(16)
            )
        } else {
            format!("{}/api/reeflat/browser?launch={state}", *ORIGIN)
        };
        let code = json!({"code":"1234ABCD"});
        s.ok(if wechat{"browser/wechat/start"}else{"browser/start"},json!({"uri":uri,"deviceCode":"a".repeat(64),"code":code["code"],"expiresAt":date(now()+120)}));
        run(
            if wechat {
                "wechat.start"
            } else {
                "browser.start"
            },
            json!({"action":if wechat{"manage"}else{"signin"},"language":"zh"}),
        );
        assert!(matches!(
            invoke(&h, "browser.poll", json!({"code":"00000000"})),
            Err(STALE)
        ));
        s.ok("browser/poll", json!({"pending":true}));
        assert_eq!(run("browser.poll", code.clone())["pending"], true);
        s.ok(
            "browser/poll",
            if wechat {
                json!({"bound":true})
            } else {
                login()
            },
        );
        run("browser.poll", code);
    }
    s.ok("register", login());
    run("register", credentials());
    s.reply("login", 409, login_limit());
    assert!(invoke(&h, "login", credentials()).is_err());
    assert!(h.sync_access().is_err());
    assert_eq!(run("login.limit.status", json!({}))["limit"], 1);
    run("login.cancel", json!({}));
    assert!(h.sync_access().is_ok());
    s.reply("login", 409, login_limit());
    assert!(invoke(&h, "login", credentials()).is_err());
    let choice = json!({"deviceId":B64.encode([3;32])});
    s.reply("login/replace", 500, json!({}));
    assert!(matches!(
        invoke(&h, "login.replace", choice.clone()),
        Err(UNCERTAIN)
    ));
    assert!(matches!(invoke(&h, "login.cancel", json!({})), Err(STALE)));
    s.ok("login/replace", login());
    run("login.replace", choice);
    {
        let requests = s.requests.lock().unwrap();
        assert_eq!(requests[0], requests[1])
    }
    s.ok("login", login());
    assert_eq!(
        run("login", credentials())["entitlements"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    s.ok(
        "profile",
        json!({"displayName":"Name","accountNo":"1234567890"}),
    );
    run("profile.read", json!({}));
    s.ok(
        "profile",
        json!({"displayName":"新名","accountNo":"1234567890"}),
    );
    run(
        "profile.update",
        json!({"displayName":"新名","expectedDisplayName":"Name"}),
    );
    s.ok(&format!("account/devices?dataSpaceId={}",h.space),json!({"seatLimit":6,"truncated":{"sessions":false,"workspaceDevices":false},"sessions":[],"installations":[],"workspaceDevices":[{"deviceId":h.device,"installationId":null,"displayName":"Computer","platform":"windows","current":true,"lastActiveAt":date(now())}]}));
    assert_eq!(run("devices.read", json!({}))["seatLimit"], 6);
    let target = h
        .accounts
        .client
        .as_ref()
        .unwrap()
        .vault
        .installation
        .clone();
    for (index, mode) in ["auto", "manual", "reset"].iter().enumerate() {
        let mut input = json!({"mode":mode});
        if index != 0 {
            input["installationId"] = json!(target);
            input["expectedRevision"] = json!(index);
        }
        if index == 1 {
            input["displayName"] = json!("书房");
        }
        s.ok("account/installations/name",json!({"installationId":target,"displayName":"书房","revision":index+1,"source":if index==1 {"manual"} else {"auto"}}));
        assert_eq!(run("installation.name", input)["revision"], index + 1);
    }
    s.reply(
        "account/installations/name",
        409,
        json!({"error":"installation_name_conflict"}),
    );
    assert!(
        invoke(
            &h,
            "installation.name",
            json!({"mode":"reset","expectedRevision":0,"installationId":target})
        )
        .is_err()
    );
    s.ok("account/grants",json!({"accountId":SPACE,"grants":[],"redemptions":[],"effectiveAccess":{"selfHostedSync":{"state":"permanent","endsAt":null},"officialCloudHub":{"state":"none","endsAt":null,"purchasable":false}}}));
    run("grants.read", json!({}));
    s.ok("checkout/offer", checkout_offer());
    run("checkout.offer", json!({}));
    s.ok("checkout/start", payment_status());
    run("checkout.start", purchase_input());
    s.ok(
        &format!("checkout/status?checkoutId={DEVICE}"),
        payment_status(),
    );
    run("checkout.status", json!({"checkoutId":DEVICE}));
    s.ok("checkout/confirm", payment_status());
    run("checkout.confirm", json!({"checkoutId":DEVICE}));
    s.ok("account/identities/unlink", json!({"unlinked":true}));
    run("identity.unlink", json!({"identityId":DEVICE}));
    s.ok("account/installations/release", json!({"released":true}));
    run(
        "installation.release",
        json!({"installationId":B64.encode([2;32])}),
    );
    s.ok("account/workspace-devices/revoke", json!({"revoked":true}));
    run("workspace-device.revoke", json!({"deviceId":DEVICE}));
    s.reply("login/claim", 401, json!({}));
    s.ok("token/refresh", login());
    s.ok("login/claim", json!({"claimed":true}));
    s.ok("account", info());
    run("refresh", json!({}));
    let mut redeemed = info();
    redeemed["redemption"] = json!({"id":DEVICE,"membership":"permanent","expiresAtApplied":null,"redeemedAt":date(now()),"replayed":false});
    s.reply(
        "redemption/redeem",
        429,
        json!({"error":"redemption_rate_limited"}),
    );
    let failure = h.api().invoke(
        &Context::default(),
        "platform.account.entitlement.redeem",
        Some(&raw(
            &json!({"context":h.context,"accountId":SPACE,"code":"fixture"}),
        )?),
    );
    assert_eq!(failure.error.unwrap().code(), "redemption_rate_limited");
    assert_eq!(
        argument(failure.value.unwrap().get().as_bytes())?,
        json!({"retryAfter":20})
    );
    s.ok("redemption/redeem", redeemed);
    run(
        "entitlement.redeem",
        json!({"accountId":SPACE,"code":"fixture"}),
    );
    let request = json!({"requestId":id()?});
    assert!(matches!(invoke(&h, "proof", request.clone()), Err(OFFLINE)));
    h.root.prepare_sync_identity()?;
    bind(&s);
    s.ok("entitlement-key", ring(KEY));
    s.ok("entitlements", proof_reply(&h, KEY));
    let outcome = run("proof", request.clone());
    assert_eq!(outcome["claims"]["entitlementId"], "grant+A");
    assert_eq!(outcome, run("proof", request.clone()));
    assert_eq!(outcome, run("proof.status", request));
    assert_eq!(outcome, run("proofs", json!({}))[0]);
    for n in 0..2 {
        bind(&s);
        s.ok("entitlements", proof_reply(&h, "missing"));
        if n == 0 {
            s.ok("entitlement-key", ring(KEY))
        }
        assert!(invoke(&h, "proof", json!({"requestId":id()?})).is_err())
    }
    let lease = h.sync_access().unwrap();
    s.ok("revoke", json!({"revoked":true}));
    run("revoke", json!({}));
    assert!(!lease.current() && h.sync_access().is_err());
    assert_eq!(visited.len(), 32);
    assert!(s.replies.lock().unwrap().is_empty());
    h.close();
    Ok(())
}
#[test]
fn sync_join_rejects_changed_account() -> Result<()> {
    let (parent, proof, original) = create()?;
    drop(original);
    let path = parent.path().join("joining");
    let old = id()?;
    let blank = Root::open(
        &path,
        Intent::Join {
            space: &old,
            device: &id()?,
        },
        proof.clone(),
    )?;
    let before = blank.generation();
    let service = Arc::new(Service::default());
    let settings = parent.path().join("settings");
    let host = start(blank, &settings, service.clone())?;
    service.ok("login", login());
    call(&host, "login", credentials());
    service.ok("devices", json!({"bound":true}));
    host.adopt_empty(&Context::default(), &id()?, json!({"role":"client","address":"https://example.org","serverKey":digest(b"pin"),"epoch":id()?,"accountId":SPACE}))?;
    let vault = &host.accounts.client.as_ref().unwrap().vault;
    let stored = vault.load(SESSION, "")?;
    let mut changed = stored.value.clone();
    changed["account"]["id"] = json!(id()?);
    vault.save(SESSION, "", &stored, changed, None)?;
    host.close();
    drop(host);
    let reopened = Root::open(&path, Intent::Resume { expected: &old }, proof)?;
    let host = start(reopened, &settings, service)?;
    assert_eq!(host.root.generation(), before);
    assert!(host.setting("sync-v1-binding")?.is_none());
    assert!(!present(&path.join(JOURNAL))?);
    Ok(())
}
#[test]
fn empty_bucket_journal_reseals_login_keys_and_device_signer() -> Result<()> {
    let (parent, proof, prior) = create()?;
    drop(prior);
    let path = parent.path().join("blank");
    let settings = parent.path().join("settings");
    let empty = Root::open(&path, Intent::Blank, proof.clone())?;
    let original = empty.generation();
    let service = Arc::new(Service::default());
    let host = start(empty, &settings, service.clone())?;
    service.ok("login", login());
    call(&host, "login", credentials());
    let public = host.root.prepare_sync_identity()?;
    let mut history = KeyHistory::default();
    history.rotate(serde_json::from_value(ring(KEY))?).unwrap();
    let vault = &host.accounts.client.as_ref().unwrap().vault;
    vault.save(KEYS, "", &vault.load(KEYS, "")?, json!(history), None)?;
    let target = id()?;
    let device = id()?;
    let epoch = id()?;
    let binding = json!({"accountId":SPACE,"role":"bucket","phase":"ready","revoked":false,"paused":false,"epoch":epoch,"memberGeneration":epoch,"incarnation":id()?,"slot":digest("test-slot"),"protected":"sealed"});
    service.ok("devices", json!({"bound":true}));
    host.queue_join(&Context::default(), &target, &device, &binding, || Ok(()))?;
    let sealed = read(&path.join(JOURNAL), 16384)?;
    host.close();
    drop(host);
    let opened = Root::open(
        &path,
        Intent::Resume {
            expected: &original.space_id,
        },
        proof,
    )?;
    let joined = start(opened, &settings, service)?;
    assert_eq!(joined.space, target);
    assert_eq!(joined.device, device);
    assert_eq!(joined.root.generation().join_receipt, digest(sealed));
    assert_eq!(joined.setting("bucket-binding")?, Some(binding));
    assert!(joined.setting("sync-v1-binding")?.is_none());
    assert_eq!(joined.root.prepare_sync_identity()?, public);
    assert_eq!(joined.sync_access().unwrap().account_id, SPACE);
    assert!(joined.accounts.signing_history()?.anchor(KEY).is_some());
    assert!(!present(&path.join(JOURNAL))?);
    joined.close();
    Ok(())
}

#[test]
fn sync_empty_join_reopen() -> Result<()> {
    let (parent, proof, root) = create()?;
    drop(root);
    let path = parent.path().join("blank");
    let old = id()?;
    let blank = Root::open(
        &path,
        Intent::Join {
            space: &old,
            device: &id()?,
        },
        proof.clone(),
    )?;
    let service = Arc::new(Service::default());
    let settings = parent.path().join("settings");
    let h = start(blank, &settings, service.clone())?;
    service.ok("login", login());
    call(&h, "login", credentials());
    h.save("sidebar-widths", None, &json!({"left":210}))?;
    let next = id()?;
    let binding = json!({"role":"client","address":"https://example.org","serverKey":digest(b"pin"),"epoch":id()?,"accountId":SPACE});
    service.ok("devices", json!({"bound":true}));
    h.adopt_empty(&Context::default(), &next, binding.clone())?;
    let pending = read(&path.join(JOURNAL), 16384)?;
    let old_device = h.device.clone();
    h.close();
    drop(h);
    let reopened = Root::open(&path, Intent::Resume { expected: &old }, proof.clone())?;
    let h = start(reopened, &settings, service.clone())?;
    assert_ne!(old_device, h.device);
    assert_eq!(h.space, next);
    assert_eq!(h.setting("sidebar-widths")?.unwrap()["left"], 210);
    assert_eq!(h.sync_access().unwrap().account_id, SPACE);
    assert_eq!(h.setting("sync-v1-binding")?, Some(binding.clone()));
    let joined = h.root.generation();
    assert_eq!(joined.join_receipt, digest(&pending));
    let vault = &h.accounts.client.as_ref().unwrap().vault;
    let stored = vault.load(SESSION, "")?;
    assert_eq!(stored.value["account"]["id"], SPACE);
    assert!(stored.value["account"].get("accountId").is_none());
    h.close();
    drop(h);
    write_new(&path.join(JOURNAL), &pending)?;
    let reopened = Root::open(&path, Intent::Resume { expected: &next }, proof.clone())?;
    let h = start(reopened, &settings, service.clone())?;
    assert_eq!(h.root.generation(), joined);
    assert!(!present(&path.join(JOURNAL))?);
    assert_eq!(h.sync_access().unwrap().account_id, SPACE);
    service.ok("devices", json!({"bound":true}));
    h.adopt_empty(&Context::default(), &old, binding)?;
    h.root.inner.lock().unwrap().db[3].execute(
        "INSERT INTO editor_recovery_drafts VALUES(?,?,?,'{}',2,0,0)",
        params![id()?, id()?, id()?],
    )?;
    h.close();
    drop(h);
    let reopened = Root::open(&path, Intent::Resume { expected: &next }, proof)?;
    let h = start(reopened, &settings, service)?;
    assert_eq!(h.space, next);
    assert!(!present(&path.join(JOURNAL))?);
    println!("JOIN empty=adopted session=retained preferences=retained second-check=blocked");
    Ok(())
}
#[test]
fn directory_rejects_space_ids_and_propagates_failures() -> Result<()> {
    let (parent, _proof, root) = create()?;
    let service = Arc::new(Service::default());
    let host = start(root, &parent.path().join("settings"), service.clone())?;
    service.ok("login", login());
    call(&host, "login", credentials());
    let ctx = Context::default();
    let directory = || host.sync_credentials(&ctx, true);
    let mut row = json!({"id":B64.encode([1;32]),"displayName":"Reeflat windows","platform":"windows","lastSeenAt":date(now()),"currentHub":false,"online":true,"location":null});
    service.ok("hub/devices", json!({"devices":[row]}));
    assert_eq!(directory()?, json!([row]));
    row["id"] = json!(SPACE);
    service.ok("hub/devices", json!({"devices":[row]}));
    assert!(directory().is_err());
    service.reply("hub/devices", 503, json!({"error":"unavailable"}));
    assert!(directory().is_err());
    Ok(())
}
#[test]
fn retired_storage_is_inert_and_keeps_disabled_preference() -> Result<()> {
    let (parent, _proof, root) = create()?;
    let service = Arc::new(Service::default());
    let host = start(root, &parent.path().join("settings"), service.clone())?;
    service.ok("login", login());
    call(&host, "login", credentials());
    assert!(host.root.lan_enabled()?);
    let sentinel = json!({"phase":"","epoch":id()?,"noAcceleration":true});
    host.save("s3-relay", None, &sentinel)?;
    assert!(!host.root.lan_enabled()?);
    assert!(!super::super::synchronization::mode::legacy_relay(
        &host.root.inner.lock().unwrap()
    )?);
    let mut prior = sentinel;
    for phase in ["", "join", "ready"] {
        let saved =
            json!({"phase":phase,"epoch":id()?,"credentials":"sealed","noAcceleration":true});
        host.save("s3-relay", Some(&prior), &saved)?;
        {
            let mut stores = host.root.inner.lock().unwrap();
            stores.refresh_publication()?;
            assert!(!stores.publication_configured);
        }
        let status = host.synchronize(
            &Context::default(),
            "platform.sync.bucket.read",
            &encode(&json!({"context":host.context}))?,
        )?;
        assert_eq!(status["legacyRelay"], true);
        assert_eq!(status["local"], "none");
        assert_eq!(status["empty"], false);
        assert_eq!(status["active"], false);
        assert!(status.get("credentials").is_none());
        assert!(host.initialize_hub().is_err());
        assert!(!host.replication_mounted());
        assert_eq!(host.setting("s3-relay")?, Some(saved.clone()));
        prior = saved;
    }
    let ready = host.startup_sync(&Context::default(), |_, _| panic!())?;
    assert_eq!(ready.stage, "ready");
    assert!(!host.root.lan_enabled()?);
    host.save("bucket-lan", None, &json!({"enabled":true}))?;
    assert!(host.root.lan_enabled()?);
    assert_eq!(host.setting("s3-relay")?, Some(prior));
    Ok(())
}
#[test]
fn interrupted_hub_preparation_keeps_original_epoch() -> Result<()> {
    let (parent, _proof, root) = create()?;
    let service = Arc::new(Service::default());
    let host = start(root, &parent.path().join("settings"), service.clone())?;
    service.ok("login", login());
    call(&host, "login", credentials());
    let sentinel = json!({"epoch":id()?,"phase":"","noAcceleration":true});
    host.save("s3-relay", None, &sentinel)?;
    let epoch = id()?;
    let mut review = host.root.inner.lock().unwrap().sync_counts("")?;
    review["mode"] = json!("none");
    review["epoch"] = json!("");
    host.save(
        "sync-mode-switch",
        None,
        &json!({"id":epoch,"target":"hub","stage":"sealed","review":review,"expires":0}),
    )?;
    let binding = host.initialize_hub()?;
    assert_eq!(binding["role"], "hub");
    assert_eq!(binding["epoch"], epoch);
    assert!(host.setting("sync-mode-switch")?.is_none());
    assert_eq!(host.setting("s3-relay")?, Some(sentinel));
    assert!(!host.root.lan_enabled()?);
    Ok(())
}
#[test]
fn sync_directory_and_modes() -> Result<()> {
    let (parent, _proof, root) = create()?;
    let s = Arc::new(Service::default());
    let h = start(root, &parent.path().join("settings"), s.clone())?;
    let api = h.api();
    let descriptors = api
        .discover(&Context::default())
        .into_iter()
        .filter(|d| {
            d.operation_id.starts_with("platform.sync.")
                || d.operation_id.starts_with("platform.settings.shared.")
                || d.operation_id
                    .starts_with("platform.local-api.remote-address.")
                || d.operation_id == "platform.plugins.sync-status"
        })
        .map(|d| (d.operation_id.clone(), d))
        .collect::<BTreeMap<_, _>>();
    println!("DESCRIPTORS {}", json!(descriptors));
    assert_eq!(descriptors.len(), 31);
    let controlled = descriptors
        .keys()
        .filter(|n| sync_account_required(n))
        .count();
    assert_eq!(controlled, 15);
    let run = |op: &str, mut v: Value| -> AccountResult<Value> {
        if !op.starts_with("settings.") {
            v["context"] = json!(h.context)
        }
        let reply = api.invoke(
            &Context::default(),
            &format!("platform.{op}"),
            Some(&raw(&v).unwrap()),
        );
        if let Some(e) = reply.error {
            return Err(e);
        }
        Ok(unpack(reply).unwrap())
    };
    let read = |op: &str| run(op, json!({})).unwrap_or_else(|e| panic!("{op} {e:?}"));
    let ready = h.startup_sync(&Context::default(), |_, _| Err(BAD))?;
    assert_eq!(ready.stage, "ready");
    assert!(
        h.startup_action(&ready.instance, &ready.space_context, "stale", "skip")
            .is_err()
    );
    {
        let mut gate = h.startup.lock().unwrap();
        gate.begin(false, reeflat_contract::now_ms() as i64);
        assert!(
            gate.finish(reeflat_contract::now_ms() as i64, true, false)
                .is_err()
        );
    }
    let retry = h.startup_action(
        &ready.instance,
        &ready.space_context,
        &ready.attempt,
        "retry",
    )?;
    assert_ne!(retry.attempt, ready.attempt);
    {
        let mut gate = h.startup.lock().unwrap();
        gate.begin(false, reeflat_contract::now_ms() as i64);
        assert!(
            gate.finish(reeflat_contract::now_ms() as i64, true, false)
                .is_err()
        );
    }
    assert!(
        h.startup_action(
            &ready.instance,
            &ready.space_context,
            &ready.attempt,
            "local"
        )
        .is_err()
    );
    let local = h.startup_action(
        &retry.instance,
        &retry.space_context,
        &retry.attempt,
        "local",
    )?;
    assert_eq!(
        (local.stage.as_str(), local.upstream.as_str()),
        ("ready", "deferred")
    );
    assert!(h.replication.lock().unwrap().is_none());
    assert!(!h.replication_mounted());
    h.replication_started.store(false, Ordering::Release);
    assert_eq!(read("sync.status.read")["protocol"], 2);
    assert_eq!(read("sync.connection.read")["state"], "saved_local");
    assert!(h.setting("sync-v1-binding")?.is_none());
    assert_eq!(read("sync.conflicts.list")["unresolved"], 0);
    assert_eq!(read("sync.maintenance.read")["stage"], "active");
    assert!(run("sync.identity.prepare", json!({})).is_err());
    let initial = run(
        "settings.shared.read",
        json!({"key":"accent","defaultValue":"blue"}),
    )
    .unwrap();
    let update = json!({"key":"accent","state":initial["state"],"value":"red","requestId":id()?});
    let changed = run("settings.shared.change", update.clone()).unwrap();
    assert_ne!(initial["state"], changed["state"]);
    assert_eq!(
        run("settings.shared.change", update.clone()).unwrap(),
        changed
    );
    let mut stale = update;
    stale["requestId"] = json!(id()?);
    assert!(run("settings.shared.change", stale).is_err());
    let remote = "https://example.org";
    assert_eq!(
        run(
            "local-api.remote-address.write",
            json!({"address":remote,"expected":""})
        )
        .unwrap(),
        remote
    );
    assert_eq!(read("local-api.remote-address.read"), remote);
    assert!(
        run(
            "local-api.remote-address.write",
            json!({"address":"","expected":""})
        )
        .is_err()
    );
    assert_eq!(
        run(
            "local-api.remote-address.write",
            json!({"address":"","expected":remote})
        )
        .unwrap(),
        ""
    );
    assert!(
        run(
            "local-api.remote-address.write",
            json!({"address":"http://example.org","expected":remote})
        )
        .is_err()
    );
    s.ok("login", login());
    call(&h, "login", credentials());
    let identity = read("sync.identity.prepare");
    assert_eq!(identity, read("sync.identity.read"));
    let apply = || h.initialize_hub();
    let draft = id()?;
    let unknown = id()?;
    {
        let stores = h.root.inner.lock().unwrap();
        stores.db[3].execute(
            "INSERT INTO editor_recovery_drafts VALUES(?,?,?,'{}',2,0,0)",
            params![draft, id()?, id()?],
        )?;
    }
    assert!(apply().is_err());
    assert_eq!(h.root.inner.lock().unwrap().sync_counts("")?["drafts"], 1);
    {
        let stores = h.root.inner.lock().unwrap();
        stores.db[3].execute(
            "DELETE FROM editor_recovery_drafts WHERE draft_id=?",
            [draft],
        )?;
        stores.db[3].execute(
            "INSERT INTO platform_command_intents VALUES(?,?,'workspace','{}',?,0)",
            params![unknown, h.device, digest([])],
        )?;
    }
    assert!(apply().is_err());
    assert_eq!(h.root.inner.lock().unwrap().sync_counts("")?["unknown"], 1);
    h.root.inner.lock().unwrap().db[3].execute(
        "DELETE FROM platform_command_intents WHERE request_id=?",
        [unknown],
    )?;
    apply().unwrap();
    assert_eq!(h.setting("sync-v1-binding")?.unwrap()["role"], "hub");
    assert_eq!(read("sync.devices.members").as_array().unwrap().len(), 1);
    assert!(h.setting("s3-relay")?.is_none());
    for suffix in [
        "acceleration",
        "address",
        "approve",
        "check",
        "configure",
        "device-code",
        "initialize",
        "join",
        "members",
        "mode-apply",
        "mode-preflight",
        "mode-review",
        "pause",
        "read",
        "recovery",
        "refresh",
        "resolve-note",
        "revoke",
        "test",
    ] {
        let op = format!("sync.relay.{suffix}");
        let name = format!("platform.{op}");
        assert!(!descriptors.contains_key(&name));
        assert!(!super::super::synchronization::browser_operation(&name));
        assert!(run(&op, json!({})).is_err());
    }
    println!("ADMISSION controlled={controlled} draft=blocked unknown=blocked hub=ok retired=19");
    Ok(())
}
struct Local;
impl Authority for Local {
    fn current(&self) -> bool {
        true
    }
}
fn local(root: &Root, parent: &Path, stage: &str) -> Result<()> {
    let entity = id()?;
    let request = id()?;
    let rows = root.record_session("notes", DEVICE, true, true, &Local)?;
    let exec = |op, v: Value| rows.execute(op, &encode(&v)?);
    let created = exec(
        "data.create",
        json!({"requestId":request,"typeKey":"entries","entityId":entity,"values":{"title":"original"}}),
    )?;
    exec(
        "data.update",
        json!({"requestId":id()?,"typeKey":"entries","entityId":entity,"expectedRevision":1,"values":{"title":stage}}),
    )?;
    let row = exec(
        "data.get",
        json!({"typeKey":"entries","entityId":entity,"withHeads":true}),
    )?;
    assert!(row.to_string().contains(stage));
    assert!(!created.is_null() && !exec("data.outcome", json!({"requestId":request}))?.is_null());
    let mut export = vec![];
    root.export_sparse(&mut export, None)?;
    let lines = String::from_utf8(export).unwrap();
    assert!(
        lines
            .lines()
            .any(|line| line.contains(&entity) && line.contains(stage))
    );
    let file = id()?;
    for (revision, text) in [(0, "original"), (1, stage)] {
        exec(
            "files.write",
            json!({"fileId":file,"requestId":id()?,"expectedRevision":revision,"text":text}),
        )?;
    }
    assert_eq!(
        exec("files.read", json!({"fileId":file,"revision":1}))?["contentBase64"],
        STANDARD.encode("original")
    );
    assert!(!lines.contains("fixture-bearer"));
    root.create_backup(&parent.join(format!("{stage}.zip")))?;
    println!("LOCAL {stage} read write outcome history export backup");
    Ok(())
}
#[test]
fn offline_reopen_expiry_and_corruption() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let settings = parent.path().join("settings");
    let service = Arc::new(Service::default());
    let h = start(root, &settings, service.clone())?;
    assert!(matches!(h.sync_access(), Err(AUTH)));
    h.save(
        "sync-v1-binding",
        None,
        &json!({"role":"hub","accountId":SPACE,"epoch":DEVICE,"serverKey":digest("hub")}),
    )?;
    h.root.inner.lock().unwrap().db[1].execute("INSERT INTO plugin_metadata VALUES('platform',?,?)",params![format!("sync-maintenance:{DEVICE}"),canonical(&json!({"protocol":2,"role":"hub","epoch":DEVICE,"stage":"active","decisionId":id()?,"sealSeq":"0","sealHash":digest("seal"),"imports":[],"members":[]}))?])?;
    local(&h.root, parent.path(), "anonymous")?;
    service.ok("login", login());
    call(&h, "login", credentials());
    let lease = h.sync_access().unwrap();
    let scope = format!("{SESSION}:{}", h.device);
    let ciphertext: String = h.root.inner.lock().unwrap().db[0].query_row(
        "SELECT value_json FROM app_settings WHERE scope=?",
        [&scope],
        |r| r.get(0),
    )?;
    assert!(!ciphertext.contains("fixture-") && !ciphertext.contains(SPACE));
    let reopen = || {
        Root::open(
            &parent.path().join("active"),
            Intent::Resume { expected: "" },
            secrets.clone(),
        )
    };
    h.close();
    drop(h);
    assert!(!lease.current());
    let h = start(reopen()?, &parent.path().join("different"), service.clone())?;
    assert!(h.sync_access().is_err() && invoke(&h, "status", json!({})).is_err());
    h.close();
    drop(h);
    let h = start(reopen()?, &settings, service.clone())?;
    assert!(h.sync_access().unwrap().current());
    assert_eq!(call(&h, "status", json!({}))["account"]["accountId"], SPACE);
    for (stage, code) in [("disconnected", 0), ("server", 500)] {
        service.reply("login/claim", code, json!({}));
        assert!(matches!(invoke(&h, "refresh", json!({})), Err(UNCERTAIN)));
        local(&h.root, parent.path(), stage)?;
    }
    let lease = h.sync_access().unwrap();
    let mut expired = info();
    expired["account"]["membership"] = json!("term");
    expired["account"]["membershipState"] = json!("term_expired");
    expired["account"]["expiresAt"] = json!(date(now() - 10));
    expired["entitlements"] = json!([]);
    service.ok("login/claim", json!({"claimed":true}));
    service.ok("account", expired);
    call(&h, "refresh", json!({}));
    assert!(!lease.current() && matches!(h.sync_access(), Err(ENTITLEMENT)));
    local(&h.root, parent.path(), "expired")?;
    service.ok("login/claim", json!({"claimed":true}));
    service.ok("account", info());
    service.ok("entitlement-key", ring(KEY));
    service.ok("entitlements", proof_reply(&h, KEY));
    assert_eq!(
        call(&h, "refresh", json!({}))["authorizationPending"],
        false
    );
    let lease = h.sync_access().unwrap();
    service.reply("login/claim", 401, json!({}));
    service.reply("token/refresh", 401, json!({}));
    assert!(matches!(invoke(&h, "refresh", json!({})), Err(AUTH)));
    assert!(!lease.current());
    service.ok("login", login());
    call(&h, "login", credentials());
    service.reply("logout", 0, json!({}));
    assert!(matches!(invoke(&h, "logout", json!({})), Err(UNCERTAIN)));
    assert!(matches!(h.sync_access(), Err(AUTH)));
    service.ok("login", login());
    call(&h, "login", credentials());
    let lease = h.sync_access().unwrap();
    h.root.inner.lock().unwrap().db[0].execute(
        "UPDATE app_settings SET value_json='{}' WHERE scope=?",
        [&scope],
    )?;
    assert!(invoke(&h, "status", json!({})).is_err());
    assert!(!lease.current());
    local(&h.root, parent.path(), "damaged")?;
    h.close();
    Ok(())
}
#[test]
fn explicit_hub_resume_preserves_revocation_until_confirmed() -> Result<()> {
    let (parent, _protector, root) = create()?;
    let service = Arc::new(Service::default());
    let host = start(root, &parent.path().join("settings"), service.clone())?;
    service.ok("login", login());
    call(&host, "login", credentials());
    let activate = |v: Value| {
        host.synchronize(
            &Context::default(),
            "platform.sync.hosting.activate",
            &encode(&v).unwrap(),
        )
    };
    host.initialize_hub()?;
    let access = host.sync_access().unwrap();
    let vault = &host.accounts.client.as_ref().unwrap().vault;
    let key = sync::SyncKey::derive("recover-original-install", None)?;
    host.store_key(&key, &access.account_id, "")?;
    host.set_hub_address("https://127.0.0.1:8443".into());
    let old = host.setting("sync-v1-binding")?.unwrap();
    assert_eq!(
        host.root
            .inner
            .lock()
            .unwrap()
            .change_maintenance(string(&old, "epoch"), &json!({"action":"seal"}))?["stage"],
        "active"
    );
    let mut paused = old.clone();
    paused["paused"] = json!(true);
    paused["revoked"] = json!(true);
    host.save("sync-v1-binding", Some(&old), &paused)?;
    service.ok("login", login());
    call(&host, "login", credentials());
    let unchanged = || {
        assert_eq!(
            host.setting("sync-v1-binding").unwrap(),
            Some(paused.clone())
        );
        assert!(host.channel.lock().unwrap().is_none());
    };
    unchanged();
    let resume = || activate(json!({"context":host.context,"action":"resume"}));
    let mut other = paused.clone();
    other["accountId"] = json!(DEVICE);
    host.save("sync-v1-binding", Some(&paused), &other)?;
    assert!(resume().is_err());
    assert_eq!(host.setting("sync-v1-binding")?, Some(other.clone()));
    host.save("sync-v1-binding", Some(&other), &paused)?;
    assert!(service.requests.lock().unwrap().is_empty());
    for (status, expected) in [
        (409, "device_restore_denied"),
        (404, "device_restore_unsupported"),
        (401, "device_restore_login"),
        (403, "entitlement_required"),
        (429, "device_restore_busy"),
        (400, "device_restore_invalid"),
        (503, "device_restore_unavailable"),
        (200, "device_restore_unavailable"),
        (201, "device_restore_unavailable"),
    ] {
        service.reply("devices/restore", status, json!({"error":"conflict"}));
        assert_eq!(resume(), Err(Error(expected)));
        unchanged();
        assert_eq!(
            service.requests.lock().unwrap().pop().unwrap(),
            host.device_registration(vault).to_string()
        );
    }
    restore_replies(&service, &host, false);
    let foreign =
        json!({"hubId":B64.encode([3;32]),"phase":"active","generation":id()?,"epoch":id()?});
    service.ok(
        "hub/selection",
        json!({"active":foreign,"selection":foreign}),
    );
    assert!(resume().is_err());
    unchanged();
    restore_replies(&service, &host, true);
    service.reply("hub/selection", 401, json!({"error":"device_revoked"}));
    assert_eq!(resume(), Err(Error("device_revoked")));
    unchanged();
    restore_replies(&service, &host, true);
    service.ok("hub/selection", json!({"active":null,"selection":null}));
    service.ok("account", info());
    service.reply("devices", 409, json!({"error":"conflict"}));
    assert_eq!(resume(), Err(Error("device_binding_conflict")));
    unchanged();
    for attempt in 0..3 {
        restore_replies(&service, &host, true);
        service.ok("hub/selection", json!({"active":null,"selection":null}));
        bind(&service);
        if attempt == 0 {
            service.ok("entitlement-key", ring(KEY));
        }
        service.ok("entitlements", proof_reply(&host, KEY));
        service.ok("hub/presence", json!({"published":true}));
        if attempt == 0 {
            service.reply(
                "hub/selection",
                409,
                json!({"error":"hub_selection_changed"}),
            );
            assert_eq!(resume(), Err(Error("hub_selection_changed")));
            unchanged();
            continue;
        }
        let identity = digest(encode(&(string(&old, "epoch"), string(&old, "serverKey")))?);
        let active = json!({"hubId":vault.installation,"epoch":old["epoch"],"hubIdentity":identity,"term":4,"generation":"requested-generation","baseline":"","phase":"active","leaseUntil":reeflat_contract::now_ms()+45000});
        service.ok("hub/selection", json!({"selection":active}));
        service.ok("hub/selection/stage", json!({}));
        service.ok("hub/selection/activate", json!({"active":active}));
        live_hub(&service, &active, 4);
        service.ok("hub/selection", json!({"active":active,"selection":active}));
        restored_writer(&service, &host, 4, if attempt == 1 { 6 } else { 7 });
        if attempt == 1 {
            assert!(resume().is_err());
            unchanged();
            continue;
        }
        live_hub(&service, &active, 4);
        let result = resume()?;
        assert_eq!(result["revoked"], false);
        assert_eq!(result["active"], true);
        assert_eq!(
            host.setting("sync-v1-binding")?.unwrap()["epoch"],
            old["epoch"]
        );
    }
    let restored = host.setting("sync-v1-binding")?.unwrap();
    host.save("sync-v1-binding", Some(&restored), &paused)?;
    for is_client in [false, true] {
        if is_client {
            let original = host.setting("sync-v1-binding")?.unwrap();
            assert_eq!(original["role"], "client");
            let mut client = original.clone();
            client["paused"] = json!(true);
            client["revoked"] = json!(true);
            host.save("sync-v1-binding", Some(&original), &client)?;
        }
        host.channel.lock().unwrap().take();
        restore_replies(&service, &host, true);
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let endpoint = format!("http://{}", listener.local_addr()?);
        let remote = B64.encode([8; 32]);
        let pin = digest("next leader");
        let epoch = string(&old, "epoch");
        let fingerprint = digest(encode(&(epoch, &pin))?);
        let generation = id()?;
        let active = json!({"hubId":remote,"epoch":epoch,"hubIdentity":fingerprint,"term":5,"generation":generation,"phase":"active","leaseUntil":reeflat_contract::now_ms()+45000});
        service.ok("hub/selection", json!({"active":active,"selection":active}));
        service.ok("hub/devices", json!({"devices":[{"id":remote,"displayName":"Next","platform":"windows","lastSeenAt":date(now()),"currentHub":false,"online":true,"location":{"format":"2","capability":"hub","epoch":epoch,"identity":fingerprint,"serverKey":pin,"address":endpoint,"remoteAddress":""}}]}));
        live_hub(&service, &active, 9);
        bind(&service);
        service.ok("entitlements", proof_reply(&host, KEY));
        service.ok("hub/selection", json!({"active":active,"selection":active}));
        let binding = host.setting("sync-v1-binding")?.unwrap();
        let mut maintenance = host
            .root
            .inner
            .lock()
            .unwrap()
            .maintenance_review(&binding, false)?;
        maintenance["directory"] = host.root.fixture_directory(epoch)?;
        let welcome = json!({"protocol":2,"requiredFeatures":sync::required_features(),"spaceId":host.space,"epoch":epoch,"summary":{},"lease":"verified","maintenance":maintenance});
        restored_writer(&service, &host, 9, 7);
        live_hub(&service, &active, 9);
        let owner = access.account_id.clone();
        let key = sync::SyncKey::import(&key.export())?;
        let peer = std::thread::spawn(move || -> Result<()> {
            use std::io::{BufRead, BufReader, Read, Write};
            let channel = sync::Channel {
                fence: sync::HubFence {
                    mode_term: 9,
                    member_gen: 7,
                },
                generation,
                key: Arc::new(key),
                term: 5,
                deadline: std::time::Instant::now() + Duration::from_secs(30),
            };
            for name in ["header", "sealed"] {
                let (mut socket, _) = listener.accept()?;
                socket.set_read_timeout(Some(Duration::from_secs(3)))?;
                let mut input = BufReader::new(&mut socket);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert!(input.read_line(&mut headers)? > 0);
                }
                assert!(headers.starts_with(&format!("POST /api/sync/{name} ")));
                let size = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                let mut bytes = vec![0; size];
                input.read_exact(&mut bytes)?;
                let response = if name == "header" {
                    channel.key.seal(
                        &encode(&("header", &owner, &remote, &fingerprint, &bytes))?,
                        &encode(&welcome)?,
                    )?
                } else {
                    let mut reply = 200u16.to_be_bytes().to_vec();
                    reply.extend(encode(&welcome)?);
                    channel.key.seal_frames(
                        sync::RESPONSE,
                        &channel.scope(&digest(&bytes))?,
                        &reply,
                    )?
                };
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
                    response.len()
                )?;
                socket.write_all(&response)?;
            }
            Ok(())
        });
        let result = resume().unwrap_or_else(|error| panic!("client={is_client}: {error:?}"));
        peer.join().unwrap()?;
        assert_eq!(result["role"], "client");
        assert_eq!(result["revoked"], false);
        assert_eq!(host.setting("sync-v1-binding")?.unwrap()["serverKey"], pin);
    }
    assert!(service.replies.lock().unwrap().is_empty());
    Ok(())
}
#[test]
fn revoked_client_keeps_local_space_and_stops_network() -> Result<()> {
    let (parent, _secrets, root) = create()?;
    let service = Arc::new(Service::default());
    let host = start(root, &parent.path().join("settings"), service.clone())?;
    let generation = host.root.generation();
    let key = sync::SyncKey::derive("valid-local-passphrase", None)?;
    service.ok("login", login());
    call(&host, "login", credentials());
    let account = host.sync_access().unwrap().account_id;
    host.store_key(&key, &account, "https://sync.example.test:8443")?;
    assert!(host.matches_hub_address("sync.example.test:8443"));
    assert!(!host.matches_hub_address("sync.example.test"));
    assert!(!host.matches_hub_address("sync.example.test:8443.invalid"));
    host.root.prepare_sync_identity()?;
    let binding = json!({"role":"client","accountId":account,"spaceId":host.space,"epoch":id()?});
    host.save("sync-v1-binding", None, &binding)?;
    service.reply("hub/selection", 401, json!({"error":"device_revoked"}));
    let ctx = Context::default();
    for _ in 0..2 {
        assert_eq!(host.synchronize_once(&ctx), Err(Error("device_revoked")));
    }
    assert!(service.replies.lock().unwrap().is_empty());
    let persisted = host.setting("sync-v1-binding")?.unwrap();
    assert_eq!(persisted["paused"], true);
    assert_eq!(persisted["revoked"], true);
    restore_replies(&service, &host, false);
    service.reply("hub/selection", 401, json!({"error":"device_revoked"}));
    assert_eq!(
        host.synchronize(
            &ctx,
            "platform.sync.hosting.activate",
            &encode(&json!({"context":host.context,"action":"resume"}))?
        ),
        Err(Error("device_revoked"))
    );
    assert_eq!(host.setting("sync-v1-binding")?, Some(persisted));
    assert_eq!(host.root.generation(), generation);
    assert_eq!(
        host.synchronize(
            &ctx,
            "platform.sync.connection.pause",
            &encode(&json!({"context":host.context,"paused":false}))?
        ),
        Err(Error("device_revoked"))
    );
    Ok(())
}
#[test]
fn binding_fences_and_gate() -> Result<()> {
    for suffix in [
        "maintenance.read",
        "maintenance.change",
        "status.read",
        "connection.read",
        "connection.pause",
        "connection.check",
        "identity.read",
        "conflicts.list",
        "conflicts.version",
        "conflicts.outcome",
    ] {
        assert!(!sync_account_required(&format!("platform.sync.{suffix}")))
    }
    assert!(sync_account_required("platform.sync.connection.resume"));
    assert!(!sync_account_required("platform.account.status"));
    let (parent, secrets, root) = create()?;
    let s = Arc::new(Service::default());
    let settings = parent.path().join("settings");
    let h = start(root, &settings, s.clone())?;
    s.ok("login", login());
    call(&h, "login", credentials());
    fs::create_dir(parent.path().join("second"))?;
    let second = Root::open(
        &parent.path().join("second/active"),
        Intent::Join {
            space: &id()?,
            device: &h.device,
        },
        secrets,
    )?;
    let other = start(second, &settings, s.clone())?;
    assert_eq!(other.device, h.device);
    assert_ne!(other.space, h.space);
    h.root.prepare_sync_identity()?;
    let copy = |kind: &str, key: &str| {
        let (k, v): (String, String) = h.root.inner.lock().unwrap().db[0].query_row(
            "SELECT setting_key,value_json FROM app_settings WHERE scope=?",
            [format!("{kind}:{}", h.device)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        other.root.inner.lock().unwrap().db[0].execute(
            "INSERT INTO app_settings(scope,setting_key,value_json,updated_at) VALUES(?,?,?,?)",
            params![format!("{kind}:{}", other.device), k, v, now()],
        )?;
        assert!(
            other
                .accounts
                .client
                .as_ref()
                .unwrap()
                .vault
                .load(kind, key)
                .is_err()
        );
        Ok::<_, Error>(())
    };
    copy(SESSION, "")?;
    assert!(other.sync_access().is_err());
    let request = id()?;
    bind(&s);
    s.ok("entitlement-key", ring(KEY));
    s.ok("entitlements", proof_reply(&h, KEY));
    call(&h, "proof", json!({"requestId":request}));
    copy(PROOF, &request)?;
    copy(KEYS, "")?;
    h.root.inner.lock().unwrap().db[0].execute(
        "UPDATE app_settings SET value_json='{}' WHERE scope=?",
        [format!("{KEYS}:{}", h.device)],
    )?;
    bind(&s);
    s.ok("entitlements", proof_reply(&h, KEY));
    assert!(invoke(&h, "proof", json!({"requestId":id()?})).is_err());
    assert!(s.replies.lock().unwrap().is_empty());
    h.close();
    other.close();
    Ok(())
}
#[test]
fn directory_and_transport_boundaries() -> Result<()> {
    for (backend, frontend) in [
        ("windows", "desktop"),
        ("android", "mobile"),
        ("docker", "browser-desktop"),
        ("docker", "browser-mobile"),
    ] {
        let (parent, _secrets, root) = create()?;
        let settings = parent.path().join("settings");
        fs::create_dir(&settings)?;
        let server = Arc::new(Service::default());
        let options = Options {
            settings,
            installation: id()?,
            backend: backend.into(),
            frontend: frontend.into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        };
        let h = Host::with_account(Arc::new(root), options, vec![], Some(server.clone()))?;
        let api = h.api();
        let count = api
            .discover(&Context::default())
            .into_iter()
            .filter(|v| v.operation_id.starts_with("platform.account."))
            .count();
        assert_eq!(count, 32);
        let mut browser = Context::default();
        browser.transport = "http".into();
        browser.browser_session = true;
        browser.view_client = Some("view".into());
        assert!(!h.checkout_allowed(&browser, true));
        assert_eq!(h.checkout_allowed(&browser, false), backend == "docker");
        browser.secure_browser = true;
        assert_eq!(h.checkout_allowed(&browser, true), backend == "docker");
        browser.external_agent = true;
        assert!(!h.checkout_allowed(&browser, false));
        assert_eq!(call(&h, "status", json!({}))["supported"], true);
        let mut ctx = Context::default();
        ctx.transport = "http".into();
        let failure = |op: &str, v: Value| {
            api.invoke(&ctx, op, Some(&raw(&v).unwrap()))
                .error
                .unwrap()
                .code()
                .to_owned()
        };
        assert_eq!(
            failure(
                "platform.account.entitlement.redeem",
                json!({"context":h.context,"accountId":SPACE,"code":"fixture"})
            ),
            if backend == "docker" {
                "authentication_required"
            } else {
                "forbidden"
            }
        );
        for (op, key, value) in [
            ("identity.unlink", "identityId", DEVICE.into()),
            (
                "installation.release",
                "installationId",
                B64.encode([1; 32]),
            ),
            ("workspace-device.revoke", "deviceId", SPACE.into()),
        ] {
            assert_eq!(
                failure(
                    &format!("platform.account.{op}"),
                    json!({"context":h.context,(key):value})
                ),
                if backend == "docker" {
                    "forbidden"
                } else {
                    "authentication_required"
                }
            )
        }
        assert_eq!(
            failure("platform.account.status", json!({"context":id()?})),
            "conflict"
        );
        println!("EXPOSURE {backend} {frontend} {count}");
        h.close();
    }
    Ok(())
}
#[test]
fn proof_reservation_and_renewal_fences() -> Result<()> {
    let (parent, _secrets, root) = create()?;
    let s = Arc::new(Service::default());
    let h = start(root, &parent.path().join("settings"), s.clone())?;
    h.root.prepare_sync_identity()?;
    s.ok("login", login());
    call(&h, "login", credentials());
    let request = json!({"requestId":id()?});
    s.ok("account", info());
    s.reply("devices", 500, json!({}));
    for _ in 0..2 {
        assert!(matches!(
            invoke(&h, "proof", request.clone()),
            Err(UNCERTAIN)
        ))
    }
    assert_eq!(call(&h, "proof.status", request)["outcome"], "unknown");
    let wrong = json!({"accountId":DEVICE,"role":"hub","serverKey":digest("hub"),"epoch":id()?});
    h.save("sync-v1-binding", None, &wrong)?;
    assert!(matches!(
        invoke(&h, "proof", json!({"requestId":id()?})),
        Err(STALE)
    ));
    s.reply("login/claim", 409, login_limit());
    assert!(invoke(&h, "refresh", json!({})).is_err());
    assert_eq!(call(&h, "login.cancel", json!({}))["signedIn"], false);
    let mut expired = login();
    expired["accessExpiresAt"] = json!(date(now() - 1));
    s.ok("login", expired);
    call(&h, "login", credentials());
    s.ok("token/refresh", login());
    s.ok("logout", json!({"revoked":true}));
    assert_eq!(call(&h, "logout", json!({}))["signedIn"], false);
    assert!(h.sync_access().is_err());
    assert!(s.replies.lock().unwrap().is_empty());
    h.close();
    Ok(())
}

#[test]
fn online_handover_does_not_select_an_unreachable_candidate() -> Result<()> {
    let (parent, _proof, root) = create()?;
    let service = Arc::new(Service::default());
    let host = start(root, &parent.path().join("settings"), service.clone())?;
    service.ok("login", login());
    call(&host, "login", credentials());
    let own = host
        .accounts
        .client
        .as_ref()
        .ok_or(BAD)?
        .vault
        .installation
        .clone();
    let epoch = id()?;
    let target = B64.encode([29; 32]);
    let server_key = digest("candidate-test-pin");
    let generation = id()?;
    let current =
        json!({"accountId":SPACE,"epoch":epoch,"role":"hub","serverKey":digest("source-test-pin")});
    host.save("sync-v1-binding", None, &current)?;
    host.store_key(&sync::SyncKey::derive("fixture-route", None)?, SPACE, "")?;
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let active = json!({"hubId":own,"epoch":epoch,"generation":generation,"term":1,"phase":"active","leaseUntil":reeflat_contract::now_ms()+30000});
    service.ok("hub/selection", json!({"active":active,"selection":active}));
    service.ok("hub/devices", json!({"devices":[{
        "id":target,"platform":"windows","displayName":"Candidate","lastSeenAt":date(now()),"currentHub":false,"online":true,
        "location":{"format":"2","capability":"hub","epoch":epoch,"identity":digest(encode(&(epoch.as_str(),server_key.as_str()))?),"serverKey":server_key,"address":format!("https://127.0.0.1:{port}"),"remoteAddress":""}
    }]}));
    let before = service.calls.load(Ordering::Relaxed);
    let result = host.handover(
        &Context::default(),
        &json!({"action":"switch","generation":generation,"target":target,"offline":false}),
    );
    assert_eq!(result, Err(Error("peer_unreachable")));
    assert_eq!(service.calls.load(Ordering::Relaxed) - before, 2);
    for winner in [
        json!({"phase":"proposed","hubId":target,"generation":id()?}),
        json!({"phase":"active","hubId":target,"generation":id()?}),
    ] {
        let leader = if winner["phase"] == "active" {
            &winner
        } else {
            &active
        };
        service.ok("hub/selection", json!({"active":leader,"selection":winner}));
        assert_eq!(
            host.handover(
                &Context::default(),
                &json!({"action":"switch","generation":generation,"target":target,"offline":false})
            ),
            Err(Error("hub_selection_changed"))
        );
    }
    assert!(service.replies.lock().unwrap().is_empty());
    assert_eq!(host.setting("sync-v1-binding")?, Some(current));
    host.close();
    Ok(())
}
