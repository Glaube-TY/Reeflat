use super::*;
use crate::workspace::{records::Authority, tests::create};
use ed25519_dalek::{Signer, SigningKey};
use std::collections::VecDeque;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
const DEVICE: &str = "01812345-0000-7000-8000-000000000001";
const SPACE: &str = "01812345-0000-7000-8000-000000000002";
const KEY: &str = "edge@+._:-1";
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
#[derive(Default)]
struct Service {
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
        let (path, status, reply) = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected {}", r.path));
        assert_eq!(r.path, path);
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
    json!({"error":"device_limit_reached","ticket":"fixture","devices":[{"id":B64.encode([3;32]),"displayName":"Device","platform":"windows","lastSeenAt":date(now())}],"limit":1})
}
fn proof_reply(h: &Host, kid: &str) -> Value {
    let issued = now();
    let mut v = claims(&proof::binding(h, SPACE), issued);
    v["keyId"] = json!(kid);
    json!({"token":sign(&v),"capability":SYNC_CAPABILITY,"issuedAt":date(issued)})
}
fn bind(service: &Service) {
    service.ok("account", info());
    service.ok("devices", json!({"bound":true}))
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
    assert_eq!(descriptors.len(), 27);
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
    s.ok("profile", json!({"displayName":"Name"}));
    run("profile.read", json!({}));
    s.ok("profile", json!({"displayName":"新名"}));
    run(
        "profile.update",
        json!({"displayName":"新名","expectedDisplayName":"Name"}),
    );
    s.ok(&format!("account/devices?dataSpaceId={}",h.space),json!({"sessions":[],"installations":[],"workspaceDevices":[{"deviceId":h.device,"label":"•••0001","platform":"windows","current":true,"lastActiveAt":date(now())}]}));
    run("devices.read", json!({}));
    s.ok("account/grants",json!({"accountId":SPACE,"grants":[],"redemptions":[],"effectiveAccess":{"selfHostedSync":{"state":"permanent","endsAt":null},"officialCloudHub":{"state":"none","endsAt":null,"purchasable":false}}}));
    run("grants.read", json!({}));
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
    assert_eq!(visited.len(), 27);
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
    let mut row = json!({"id":B64.encode([1;32]),"displayName":"Reeflat windows","platform":"windows","lastSeenAt":date(now()),"location":null});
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
    assert_eq!(descriptors.len(), 48);
    let controlled = descriptors
        .keys()
        .filter(|n| sync_account_required(n))
        .count();
    assert_eq!(controlled, 13);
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
    assert_eq!(read("sync.status.read")["protocol"], 2);
    assert_eq!(read("sync.connection.read")["state"], "saved_local");
    assert_eq!(read("sync.relay.mode-review")["mode"], "none");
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
    let plan = run("sync.relay.mode-preflight", json!({"mode":"hub"})).unwrap();
    let apply = || {
        run(
            "sync.relay.mode-apply",
            json!({"mode":"hub","planId":plan["planId"]}),
        )
    };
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
    assert_eq!(read("sync.relay.mode-review")["drafts"], 1);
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
    assert_eq!(read("sync.relay.mode-review")["unknown"], 1);
    h.root.inner.lock().unwrap().db[3].execute(
        "DELETE FROM platform_command_intents WHERE request_id=?",
        [unknown],
    )?;
    apply().unwrap();
    assert_eq!(read("sync.relay.mode-review")["mode"], "hub");
    assert_eq!(read("sync.devices.members").as_array().unwrap().len(), 1);
    let plan = run("sync.relay.mode-preflight", json!({"mode":"none"})).unwrap();
    run("sync.relay.mode-apply", json!({"planId":plan["planId"]})).unwrap();
    assert_eq!(read("sync.relay.mode-review")["mode"], "none");
    let bucket = crate::workspace::sync::tests::Loopback::start(None)?;
    let location =
        json!({"endpoint":bucket.endpoint,"bucket":"bucket","prefix":"notes","region":"us-east-1"});
    let cfg =
        json!({"location":location,"credentials":{"accessKeyId":"demo","secretAccessKey":"test"}});
    run("sync.relay.test", cfg.clone()).unwrap();
    run("sync.relay.configure", cfg).unwrap();
    bind(&s);
    s.ok("entitlement-key", ring(KEY));
    s.ok("entitlements", proof_reply(&h, KEY));
    let relay = read("sync.relay.initialize");
    assert_eq!(relay["mode"], "s3");
    assert_eq!(read("sync.relay.mode-review")["mode"], "s3");
    assert_eq!(
        run("sync.relay.pause", json!({"paused":true})).unwrap()["state"],
        "saved_local"
    );
    assert_eq!(
        run("sync.relay.pause", json!({"paused":false})).unwrap()["state"],
        "relayed"
    );
    let send_setting = |name: &str| {
        let previous = run(
            "settings.shared.read",
            json!({"key":name,"defaultValue":false}),
        )
        .unwrap();
        run(
            "settings.shared.change",
            json!({"key":name,"state":previous["state"],"value":true,"requestId":id().unwrap()}),
        )
        .unwrap();
        let progress = read("sync.relay.mode-review");
        assert_eq!(progress["pending"], 1);
        assert_eq!(progress["unprepared"], 1);
        {
            let stores = h.root.inner.lock().unwrap();
            let frozen: i64 = stores.db[1].query_row(
                "SELECT count(*) FROM sync_outbox WHERE epoch=? AND status IN ('queued','sent')",
                [string(&progress, "epoch")],
                |row| row.get(0),
            ).unwrap();
            assert_eq!(frozen, 0);
        }
        read("sync.relay.check");
        let progress = read("sync.relay.mode-review");
        assert_eq!(progress["pending"], 0);
        assert_eq!(progress["unprepared"], 0);
        assert_eq!(read("sync.relay.mode-review")["unknown"], 0);
    };
    send_setting("first-relay");
    for target in ["hub", "s3", "none"] {
        let plan = run("sync.relay.mode-preflight", json!({"mode":target})).unwrap();
        run("sync.relay.mode-apply", json!({"planId":plan["planId"]})).unwrap();
        assert_eq!(read("sync.relay.mode-review")["mode"], target);
        if target == "hub" {
            let binding = h.setting("sync-v1-binding")?.ok_or(BAD)?;
            let epoch = string(&binding, "epoch");
            let s = h.root.inner.lock().unwrap();
            assert_eq!(s.check_sync_write(epoch), Err(Error("sync_switch_pending")));
            assert_eq!(
                s.change_maintenance(epoch, &json!({"action":"seal"}))?["stage"],
                "active"
            );
        }
        if target == "s3" {
            send_setting("renewed-relay")
        }
    }
    println!(
        "ADMISSION controlled={controlled} exempt=29 draft=blocked unknown=blocked hub=ok none=ok s3=ok"
    );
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
    let binding = json!({"role":"client","accountId":account,"epoch":id()?});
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
        "relay.any",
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
        assert_eq!(count, 27);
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
        "id":target,"platform":"windows","displayName":"Candidate","lastSeenAt":date(now()),"online":true,
        "location":{"format":"2","capability":"hub","epoch":epoch,"identity":digest(encode(&(epoch.as_str(),server_key.as_str()))?),"serverKey":server_key,"address":format!("https://127.0.0.1:{port}"),"remoteAddress":""}
    }]}));
    let before = service.calls.load(Ordering::Relaxed);
    let result = host.handover(
        &Context::default(),
        &json!({"action":"switch","generation":generation,"target":target,"offline":false}),
    );
    assert_eq!(result, Err(Error("peer_unreachable")));
    assert_eq!(service.calls.load(Ordering::Relaxed) - before, 2);
    assert!(service.replies.lock().unwrap().is_empty());
    assert_eq!(host.setting("sync-v1-binding")?, Some(current));
    host.close();
    Ok(())
}
