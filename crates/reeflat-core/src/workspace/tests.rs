use super::*;
use reeflat_contract::broker::{Context, UpdateGate as Admission};
pub(in crate::workspace) mod save_timing {
    use super::Result;
    use std::cell::Cell;
    use std::time::Instant;
    thread_local! {static SPANS: Cell<Option<[u128;3]>> = const { Cell::new(None) };}
    pub(in crate::workspace) fn measure<T>(
        work: impl FnOnce() -> Result<T>,
    ) -> Result<(T, [u128; 3])> {
        SPANS.set(Some([0; 3]));
        let value = work();
        let spans = SPANS.take().unwrap();
        Ok((value?, spans))
    }
    pub(in crate::workspace) fn record(index: usize, elapsed: std::time::Duration) {
        if let Some(mut s) = SPANS.get() {
            s[index] += elapsed.as_micros();
            SPANS.set(Some(s));
        }
    }
    pub(in crate::workspace) struct Held(pub(in crate::workspace) Instant);
    impl Drop for Held {
        fn drop(&mut self) {
            record(1, self.0.elapsed());
        }
    }
}

pub(super) static SERVICE_FIXTURES: [Mutex<()>; 2] = [Mutex::new(()), Mutex::new(())];
#[derive(Default)]
pub(super) struct Proof(Mutex<BTreeMap<Vec<u8>, Vec<u8>>>);
impl SecretProtector for Proof {
    fn kind(&self) -> &str {
        "aes256-gcm"
    }
    fn protect(&self, scope: &str, plain: &[u8]) -> Result<Vec<u8>> {
        let hash = digest([scope.as_bytes(), plain].concat()).into_bytes();
        self.0.lock().unwrap().insert(hash.clone(), plain.to_vec());
        Ok(hash)
    }
    fn unprotect(&self, scope: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        let plain = self.0.lock().unwrap().get(sealed).cloned().ok_or(GROUP)?;
        require(
            digest([scope.as_bytes(), &plain].concat()).as_bytes() == sealed,
            GROUP,
        )?;
        Ok(plain)
    }
}
macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("../../tests/workspace/", $name)).as_slice()
    };
}
pub(super) fn create() -> Result<(tempfile::TempDir, Arc<Proof>, Root)> {
    let parent = tempfile::tempdir()?;
    let secrets = Arc::new(Proof::default());
    let root = Root::open(
        &parent.path().join("active"),
        Intent::Create,
        secrets.clone(),
    )?;
    Ok((parent, secrets, root))
}
fn capacity_space(size: u64) -> Result<(tempfile::TempDir, Arc<Proof>, Root)> {
    if size < 1 << 30 {
        return create();
    }
    let folder = std::env::var_os("REEFLAT_LARGE_TEST_ROOT").ok_or(DENIED)?;
    let parent = tempfile::tempdir_in(folder)?;
    require(
        snapshots::available(parent.path())?.1 >= size * 4 + (20 << 30),
        Error("insufficient_storage"),
    )?;
    let secrets = Arc::new(Proof::default());
    let root = Root::open(
        &parent.path().join("active"),
        Intent::Create,
        secrets.clone(),
    )?;
    Ok((parent, secrets, root))
}
fn repeated_hash(mut size: u64) -> String {
    let buffer = vec![65; 256 << 10];
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    while size > 0 {
        let count = size.min(buffer.len() as u64) as usize;
        hash.update(&buffer[..count]);
        size -= count as u64;
    }
    attachments::hex_digest(hash)
}
#[test]
fn database_schema_and_pragmas() -> Result<()> {
    let parent = tempfile::tempdir()?;
    let db = database::connections(parent.path(), true)?;
    let mut tables = 0;
    let mut objects = 0;
    for (i, (shape, all)) in [
        (fixture!("core.json"), fixture!("core-all.json")),
        (fixture!("state.json"), fixture!("state-all.json")),
        (
            fixture!("index-records.json"),
            fixture!("index-records-all.json"),
        ),
        (fixture!("runtime.json"), fixture!("runtime-all.json")),
    ]
    .into_iter()
    .enumerate()
    {
        let actual = canonical(&database::shape(&db[i])?)?;
        assert_eq!(digest(&actual), digest(shape), "{}", ROLES[i]);
        assert_eq!(actual.as_bytes(), shape);
        let master = database::rows(
            &db[i],
            "SELECT type,name,tbl_name,sql FROM sqlite_master ORDER BY type,name",
        )?;
        let expected: Value = serde_json::from_slice(all)?;
        assert_eq!(master.len(), expected[0].as_array().unwrap().len());
        let mut count = 0;
        for (num, entry) in master.iter().enumerate() {
            assert_eq!(entry, &expected[0][num]);
            count += usize::from(entry["type"] == "table")
        }
        for (key, value) in expected[1].as_object().unwrap() {
            assert_eq!(
                json!(database::rows(&db[i], &format!("PRAGMA {key}"))?),
                *value
            )
        }
        println!(
            "{} tables={count} sqlite_master={} shape={}",
            ROLES[i],
            master.len(),
            digest(shape)
        );
        tables += count;
        objects += master.len();
    }
    assert_eq!((tables, objects), (101, 281));
    Ok(())
}
#[test]
fn envelopes_and_classification() -> Result<()> {
    let secrets = Arc::new(Proof::default());
    let g: Generation = serde_json::from_slice(fixture!("generation.json"))?;
    assert_eq!(encode(&g)?, fixture!("generation.json"));
    assert_eq!(g.sealed(secrets.as_ref())?, fixture!("sealed.json"));
    assert_eq!(
        Generation::decode(fixture!("sealed.json"), secrets.as_ref())?,
        g
    );
    for (source, code) in
        serde_json::from_slice::<BTreeMap<String, String>>(fixture!("manifest-errors.json"))?
    {
        assert_eq!(
            validate_manifest(source.as_bytes())
                .unwrap_err()
                .workspace_code(),
            code
        )
    }
    let parent = tempfile::tempdir()?;
    for (name, code) in serde_json::from_slice::<BTreeMap<String, String>>(fixture!("dirs.json"))? {
        let path = parent.path().join(id()?);
        fs::create_dir(&path)?;
        fs::write(path.join(&name), b"")?;
        assert_eq!(
            Root::open(
                &path,
                Intent::Select {
                    expected: "",
                    confirm: &|_| false
                },
                secrets.clone()
            )
            .err()
            .unwrap()
            .workspace_code(),
            code,
            "{name}"
        );
    }
    let m: BackupMetadata = serde_json::from_slice(fixture!("backup_metadata.json"))?;
    let mut raw = encode(&m)?;
    raw.push(10);
    assert_eq!(raw, fixture!("backup_metadata.json"));
    let index = fixture!("backup_members.ndjson");
    let list = backup::read_index(&index[..], &m, parent.path())?;
    let mut encoded = vec![];
    list.visit(false, |path, bytes, hash| {
        encoded.extend(encode(&Member {
            path: path.into(),
            bytes,
            sha256: hash.into(),
        })?);
        encoded.push(10);
        Ok(())
    })?;
    assert_eq!(encoded, index);
    assert_eq!(backup::metadata(&encode(&m)?, 10, index.len() as u64)?, m);
    let mut future = backup::release(APP_VERSION)?;
    future.patch += 1;
    let mut newer = m;
    newer.min_app_version = future.to_string();
    assert_eq!(
        backup::metadata(&encode(&newer)?, 10, index.len() as u64),
        Err(Error("upgrade_required"))
    );
    Ok(())
}
#[test]
fn welcome_backup_reopen() -> Result<()> {
    let (parent, key, root) = create()?;
    let path = parent.path().join("active");
    assert_eq!(
        root.initial_workspace()?,
        ("开始使用".into(), "welcome".into(), "main".into())
    );
    let g = root.generation();
    let intent = || Intent::Resume {
        expected: &g.space_id,
    };
    assert_eq!(Root::open(&path, intent(), key.clone()).err(), Some(IN_USE));
    let output = parent.path().join("full.zip");
    let meta = root.create_backup(&output)?;
    let target = parent.path().join("copy");
    assert_eq!(root.prepare_restore(&output, &target)?, meta);
    assert_eq!(root.prepare_restore(&output, &target), Err(CONFLICT));
    assert_eq!(
        Root::open(&target, intent(), key.clone()).err(),
        Some(IN_USE)
    );
    drop(root);
    assert_eq!(Root::open(&target, intent(), key.clone())?.generation(), g);
    assert_eq!(Root::open(&path, intent(), key)?.generation(), g);
    Ok(())
}
#[test]
fn intents_admission_and_index() -> Result<()> {
    let (parent, key, root) = create()?;
    let dir = parent.path();
    let path = dir.join("active");
    let g = root.generation();
    let index = WorkspaceIndex::open(&dir.join("application"))?;
    index.remember(&path, &g.space_id)?;
    index.saved(&path, &g.space_id, "45")?;
    index.saved(&path, &g.space_id, "12")?;
    assert_eq!(index.expected_id(&path)?.unwrap(), g.space_id);
    assert_eq!(
        Root::open(&path.join("sub"), Intent::Create, key.clone()).err(),
        Some(UNSAFE)
    );
    assert_eq!(
        Root::open(&path, Intent::Resume { expected: &id()? }, key.clone()).err(),
        Some(LOST)
    );
    let other = dir.join("other");
    fs::create_dir(&other)?;
    fs::write(other.join("mine"), b"text")?;
    assert!(Root::open(&other, Intent::Create, key.clone()).is_err());
    let second = Root::open(
        &other,
        Intent::Select {
            expected: "",
            confirm: &|kind| kind == "initialize",
        },
        key.clone(),
    )?;
    assert_eq!(fs::read(other.join("mine"))?, b"text");
    let other_id = second.generation().space_id;
    index.remember(&other, &other_id)?;
    assert_eq!(index.list()?[0].saved_at, "45");
    index.forget(&other)?;
    assert_eq!(index.list()?.len(), 1);
    let join = Root::open(
        &dir.join("join"),
        Intent::Join {
            space: &g.space_id,
            device: &id()?,
        },
        key.clone(),
    )?;
    assert_eq!(join.generation().space_id, g.space_id);
    assert!(join.initial_workspace().is_err());
    let empty = dir.join("empty");
    fs::create_dir(&empty)?;
    assert!(Root::open(&empty, Intent::Resume { expected: "" }, key.clone()).is_err());
    assert!(entries(&empty)?.is_empty());
    let _guard = root.gate.enter(&Context::default(), false).unwrap();
    assert_eq!(second.gate.inspect().wait_only, 0);
    let active = path.join("reeflat.json");
    let original = fs::read(&active)?;
    drop(root);
    assert_eq!(
        Root::open(
            &path,
            Intent::Resume { expected: "" },
            Arc::new(Proof::default())
        )
        .err(),
        Some(GROUP)
    );
    fs::remove_file(&active)?;
    assert_eq!(
        Root::open(
            &path,
            Intent::Select {
                expected: "",
                confirm: &|_| false
            },
            key.clone()
        )
        .err(),
        Some(CONFIRM)
    );
    let restored = Root::open(
        &path,
        Intent::Select {
            expected: &g.space_id,
            confirm: &|kind| kind == "restore_manifest",
        },
        key,
    )?;
    assert_eq!(restored.generation(), g);
    assert_eq!(fs::read(active)?, original);
    Ok(())
}
#[test]
fn isolation_and_only_missing_index_rebuild() -> Result<()> {
    let (parent, key, root) = create()?;
    let path = parent.path().join("active");
    let dir = root.generation().directory(&path);
    drop(root);
    let resume = || Root::open(&path, Intent::Resume { expected: "" }, key.clone());
    let index = dir.join("index.sqlite");
    fs::remove_file(&index)?;
    drop(resume()?);
    assert!(index.is_file());
    let core = dir.join("core.sqlite");
    let link = dir.join("alias");
    fs::hard_link(&core, &link)?;
    assert_eq!(resume().err(), Some(UNSAFE));
    fs::remove_file(link)?;
    let manifest = path.join("reeflat.json");
    let original = fs::read(&manifest)?;
    let mut v: Value = serde_json::from_slice(&original)?;
    v["spaceId"] = json!(id()?);
    fs::write(&manifest, encode(&v)?)?;
    assert_eq!(resume().err(), Some(GROUP));
    fs::write(manifest, original)?;
    let state = dir.join("state.sqlite");
    let db = Connection::open(dir.join("runtime.sqlite"))?;
    db.execute(
        "INSERT INTO editor_recovery_drafts VALUES(?,?,?,'{}',2,0,0)",
        params![id()?, id()?, id()?],
    )?;
    drop(db);
    let draft = recovery::hash_file(&dir.join("runtime.sqlite"))?;
    let initial_recovery = entries(&path.join("files/.platform/recovery"))?;
    let versions = entries(&path.join("files/platform/.reeflat/versions"))?;
    let body = fs::read(&versions[0])?;
    fs::remove_file(&versions[0])?;
    assert!(resume().is_err());
    fs::write(&versions[0], body)?;
    let bytes = fs::read(&state)?;
    fs::write(&state, b"broken")?;
    assert!(resume().is_err());
    assert_eq!(fs::read(&state)?, b"broken");
    assert_eq!(draft, recovery::hash_file(&dir.join("runtime.sqlite"))?);
    assert_eq!(
        entries(&path.join("files/.platform/recovery"))?,
        initial_recovery
    );
    fs::write(&state, bytes)?;
    let db = Connection::open(&state)?;
    db.execute("CREATE TABLE unexpected(id)", [])?;
    drop(db);
    assert!(resume().is_err());
    fs::remove_file(&core)?;
    assert!(resume().is_err());
    assert!(!core.exists());
    Ok(())
}
#[test]
fn protected_paths_and_old_artifacts() -> Result<()> {
    let parent = tempfile::tempdir()?;
    let path = parent.path().join("old");
    fs::create_dir(&path)?;
    let key = Arc::new(Proof::default());
    fs::write(path.join("manifest.json"), b"{}")?;
    assert!(
        Root::open(
            &path,
            Intent::Select {
                expected: "",
                confirm: &|_| true
            },
            key.clone()
        )
        .is_err()
    );
    assert!(!path.join("reeflat.json").exists());
    #[cfg(windows)]
    assert_eq!(
        destination(&PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("protected")),
        Err(UNSAFE)
    );
    #[cfg(unix)]
    assert_eq!(destination(Path::new("/etc/protected")), Err(UNSAFE));
    let alias = parent.path().join("link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&path, &alias)?;
    #[cfg(windows)]
    {
        let status = std::process::Command::new("pwsh.exe")
            .args([
                "-NoLogo",
                "-NoProfile",
                "-Command",
                "New-Item -ItemType Junction -Path $env:LINK_DEST -Target $env:LINK_SRC | Out-Null",
            ])
            .env("LINK_DEST", &alias)
            .env("LINK_SRC", &path)
            .status()?;
        assert!(status.success());
    }
    assert_eq!(Root::open(&alias, Intent::Create, key).err(), Some(UNSAFE));
    Ok(())
}
#[test]
fn power_loss_wal_salts_and_commit() -> Result<()> {
    let (parent, key, root) = create()?;
    let path = parent.path().join("active");
    let dir = root.generation().directory(&path);
    drop(root);
    let base = dir.join("core.sqlite");
    let wal = dir.join("core.sqlite-wal");
    let shm = dir.join("core.sqlite-shm");
    let db = Connection::open(&base)?;
    db.execute_batch(
        "PRAGMA wal_autocheckpoint=0;INSERT INTO app_settings VALUES('test','survive','{}',0)",
    )?;
    let wal_bytes = fs::read(&wal)?;
    let original = fs::read(&base)?;
    let index = fs::read(&shm)?;
    drop(db);
    let validate = |bytes: &[u8]| recovery::validate_wal(bytes, bytes.len() as u64, &index[..96]);
    validate(&wal_bytes)?;
    assert!(validate(&wal_bytes[..wal_bytes.len() - 1]).is_err());
    let frame_bytes = 24 + u32::from_be_bytes(wal_bytes[8..12].try_into().unwrap()) as usize;
    let truncated = &wal_bytes[..wal_bytes.len() - frame_bytes];
    assert_eq!(validate(truncated), Err(BAD));
    let mut bad = wal_bytes.clone();
    bad[40] ^= 1;
    assert!(validate(&bad).is_err());
    let mut extra = wal_bytes.clone();
    let mut page = wal_bytes[32..32 + 24 + 4096].to_vec();
    page[4..8].fill(0);
    extra.extend(page);
    validate(&extra)?;
    let resume = || Root::open(&path, Intent::Resume { expected: "" }, key.clone());
    fs::write(&base, &original)?;
    fs::write(&shm, &index)?;
    fs::write(&wal, truncated)?;
    assert!(resume().is_err());
    assert_eq!(fs::read(&wal)?, truncated);
    assert_eq!(fs::read(&base)?, original);
    fs::write(&wal, &bad)?;
    assert!(resume().is_err());
    assert_eq!(fs::read(&wal)?, bad);
    fs::write(&wal, &extra)?;
    let opened = resume()?;
    assert!(
        opened.inner.lock().unwrap().db[0]
            .prepare("SELECT 1 FROM app_settings WHERE setting_key='survive'")?
            .exists([])?
    );
    Ok(())
}
#[test]
fn update_admission_and_preferences() -> Result<()> {
    let gate = UpdateGate::default();
    let ctx = Context::default();
    let (child, guard) = gate.enter(&ctx, true).unwrap();
    let gate2 = gate.clone();
    let worker = std::thread::spawn(move || gate2.drain(&Context::default()));
    while !child.cancelled() {
        std::thread::yield_now()
    }
    assert!(!ctx.cancelled());
    assert!(gate.enter(&ctx, false).is_none());
    drop(guard);
    worker.join().unwrap()?;
    assert_eq!(gate.drain(&ctx), Err(CONFLICT));
    gate.release();
    assert!(gate.await_admission(&ctx).is_some());
    let dir = tempfile::tempdir()?;
    let action = |op, body: &Value| installation_updates(dir.path(), op, &encode(body)?);
    let prefs = action("read", &json!({}))?;
    let change =
        json!({"channel":"stable","frequency":"weekly","skippedVersion":"","state":prefs["state"]});
    assert_eq!(action("configure", &change)?["frequency"], "weekly");
    assert_eq!(action("configure", &change), Err(CONFLICT));
    assert!(
        action("record", &json!({"channel":"preview","failures":2}))?["backoffUntil"]["preview"]
            .as_i64()
            .unwrap()
            > 0
    );
    Ok(())
}
#[test]
fn hot_rotation_safe_boot_and_offline_copy() -> Result<()> {
    let (parent, key, root) = create()?;
    root.rotate_snapshots()?;
    let first = root.snapshots()?.0;
    assert_eq!(first.len(), 1);
    root.rotate_snapshots()?;
    assert_eq!(root.snapshots()?.0, first);
    let pinned = root.ensure_pre_update(APP_VERSION).expect("pin");
    assert_eq!(root.ensure_pre_update(APP_VERSION).expect("pin"), pinned);
    assert_eq!(root.release_pre_update(true, true), Err(DENIED));
    for _ in 0..4 {
        root.inner.lock().unwrap().changed();
        root.rotate_snapshots().expect("tick")
    }
    let (list, _, pin) = root.snapshots()?;
    assert_eq!(pin, pinned.id);
    assert_eq!(list.len(), 4);
    let target = root
        .restore_snapshot(&pin, pinned.created_at)
        .expect("snapshot restore");
    assert_eq!(target.parent(), Some(parent.path()));
    assert_eq!(root.release_pre_update(false, false), Err(DENIED));
    if root.release_pre_update(true, false) == Err(CONFLICT) {
        std::thread::sleep(Duration::from_secs(1));
        root.inner.lock().unwrap().changed();
        root.rotate_snapshots().expect("tick")
    }
    let (list, _, pin) = root.snapshots()?;
    assert_eq!(list.len(), 3);
    assert!(pin.is_empty());
    drop(root);
    assert!(Root::open(&target, Intent::Resume { expected: "" }, key)?.offline());
    Ok(())
}
fn services(root: &Root) -> Services<'_> {
    Services {
        root,
        device: "desktop",
        catalog_context: "catalog",
        backend: "windows",
        frontend: "desktop",
        capabilities: &["system.resources.select"],
        agent_request: "",
        external_transport: false,
        resources: None,
    }
}
fn call(services: &Services<'_>, operation: &str, input: Value) -> Result<Value> {
    let result = services.call(&Context::default(), operation, &encode(&input)?)?;
    require(result.error.is_none(), DENIED)?;
    result
        .value
        .map_or(Ok(Value::Null), |v| Ok(serde_json::from_str(v.get())?))
}
#[test]
fn system_and_local_service() -> Result<()> {
    let (_parent, _, root) = create()?;
    let svc = services(&root);
    let invoke = |op| call(&svc, op, json!({}));
    assert_eq!(invoke("system.status")?["workspaceReady"], true);
    assert_eq!(invoke("system.environment")?["backend"], "windows");
    assert_eq!(
        invoke("platform.storage.describe")?["spaceId"],
        root.generation().space_id
    );
    assert_eq!(
        svc.call(&Context::default(), "system.status", b"{ }").err(),
        Some(INVALID)
    );
    let before = invoke("platform.local-api.read")?;
    assert_eq!(before["port"], 53880);
    let configure = |v| call(&svc, "platform.local-api.configure", v);
    let enabled = configure(
        json!({"state":before["state"],"enabled":true,"port":55000,"remoteEnabled":true}),
    )?;
    assert_eq!(enabled["token"].as_str().unwrap().len(), 64);
    assert_eq!(enabled, invoke("platform.local-api.read")?);
    assert_eq!(configure(json!({"state":before["state"]})), Err(CONFLICT));
    assert_eq!(configure(json!({"port":22})), Err(DENIED));
    let rotated = configure(json!({"state":enabled["state"],"rotate":true}))?;
    assert_ne!(rotated["token"], enabled["token"]);
    assert_eq!(rotated["remoteEnabled"], true);
    Ok(())
}
#[test]
fn managed_archives_and_original_request_from_wal() -> Result<()> {
    let (_parent, key, root) = create()?;
    let svc = services(&root);
    let invoke = |op: &str, input| call(&svc, &format!("platform.backup.{op}"), input);
    let request = id()?;
    let expected = {
        let mut stores = root.inner.lock().unwrap();
        let path = stores.path.clone();
        fs::write(path.join("files/.platform/server.key"), [3; 32])?;
        fs::write(path.join("plugins/proof"), b"original")?;
        stores.db[1]
            .execute_batch("PRAGMA wal_autocheckpoint=0;UPDATE workspaces SET name='committed'")?;
        assert!(
            stores
                .g
                .directory(&path)
                .join("state.sqlite-wal")
                .metadata()?
                .len()
                > 32
        );
        stores.changed();
        database::rows(&stores.db[1], "SELECT * FROM local_command_receipts")?
    };
    let created = invoke("create", json!({"requestId":request}))?;
    let listed = invoke("list", json!({}))?;
    let name = format!("backup-{request}.zip");
    assert_eq!(listed["items"][0]["name"], name);
    assert_eq!(created["destination"], listed["items"][0]["path"]);
    let restored = invoke("restore", json!({"requestId":request,"backupName":name}))?;
    let path = PathBuf::from(restored["targetDir"].as_str().unwrap());
    assert_eq!(fs::read(path.join("plugins/proof"))?, b"original");
    assert_eq!(fs::read(path.join("files/.platform/server.key"))?, [3; 32]);
    assert_eq!(
        invoke("restore", json!({"requestId":request,"backupName":name})),
        Err(CONFLICT)
    );
    assert_eq!(invoke("snapshots", json!({"context":"stale"})), Err(DENIED));
    root.rotate_snapshots()?;
    let list = invoke("snapshots", json!({"context":"catalog"}))?;
    let s = &list["items"][0];
    let copy = invoke(
        "recover",
        json!({"context":"catalog","id":s["id"],"createdAt":s["createdAt"]}),
    )?;
    assert!(
        Path::new(copy["targetDir"].as_str().unwrap())
            .join(RECOVERY)
            .is_file()
    );
    drop(root);
    let opened = Root::open(&path, Intent::Resume { expected: "" }, key)?;
    assert_eq!(opened.initial_workspace()?.0, "committed");
    assert_eq!(
        database::rows(
            &opened.inner.lock().unwrap().db[1],
            "SELECT * FROM local_command_receipts"
        )?,
        expected
    );
    Ok(())
}
#[test]
fn pending_unknown_confirmed_and_forget() -> Result<()> {
    let (_parent, _, root) = create()?;
    let request = id()?;
    let g = root.generation();
    let body = canonical(
        &json!({"requestId":request,"action":"create","state":digest("source"),"workspaceId":id()?,"name":"new"}),
    )?;
    let fingerprint = database::fingerprint("platform/desktop", "workspace", &body)?;
    root.inner.lock().unwrap().db[3].execute(
        "INSERT INTO platform_command_intents VALUES(?,'desktop','workspace',?,?,?)",
        params![request, body, fingerprint, now()],
    )?;
    let svc = services(&root);
    let invoke = |op: &str, input| call(&svc, &format!("platform.workspaces.{op}"), input);
    let args = json!({"context":"catalog","requestId":request});
    assert_eq!(invoke("pending", json!({"context":"stale"})), Err(CONFLICT));
    assert_eq!(
        invoke("pending", json!({"context":"catalog"}))?[0]["outcome"],
        "unknown"
    );
    assert_eq!(invoke("forget", args.clone()), Err(CONFLICT));
    let receipt = canonical(
        &json!({"outcome":"confirmed","workspace":{"workspaceId":id()?,"panelId":"","state":digest("accepted")},"error":null,"preferences":null,"revisions":null}),
    )?;
    root.inner.lock().unwrap().db[1].execute(
        "INSERT INTO local_command_receipts VALUES(?,?,'platform',?,?,?)",
        params![g.device_id, request, fingerprint, receipt, now()],
    )?;
    assert_eq!(invoke("outcome", args.clone())?["outcome"], "confirmed");
    assert_eq!(invoke("forget", args.clone())?, Value::Null);
    assert_eq!(invoke("outcome", args)?, Value::Null);
    Ok(())
}
struct ResourceSession(String, Mutex<bool>);
impl reeflat_contract::broker::Session for ResourceSession {
    fn current(&self) -> std::result::Result<(), reeflat_contract::broker::Failure> {
        Ok(())
    }
    fn jobs_allowed(&self) -> bool {
        false
    }
    fn configuration_allowed(&self) -> bool {
        true
    }
    fn can_read(&self) -> bool {
        true
    }
    fn can_write(&self) -> bool {
        true
    }
}
impl Resources for ResourceSession {
    fn binding(&self, plugin: &str) -> Option<StorageBinding> {
        (matches!(plugin, "notes" | "welcome")).then(|| StorageBinding {
            installation_id: self.0.clone(),
            revision: 2,
            current: Arc::new(|_| Ok(())),
            session: Arc::new(ResourceSession(self.0.clone(), Mutex::new(false))),
        })
    }
    fn select(&self, _: &Context, _: &str, _: &str) -> Result<Option<PathBuf>> {
        Ok(Some(std::env::temp_dir()))
    }
    fn grant(&self, _: &StorageBinding, _: &Path, export: bool, _: &str) -> Result<Value> {
        *self.1.lock().unwrap() = export;
        Ok(json!({"id":self.0}))
    }
    fn revoke(&self, _: &StorageBinding, key: &str) -> Result<()> {
        require(key == self.0, DENIED)?;
        *self.1.lock().unwrap() = false;
        Ok(())
    }
}
#[test]
fn resource_scope_filter_and_current() -> Result<()> {
    use reeflat_contract::broker::{CallEffect, Definition, Descriptor, Directory};
    let (_parent, _, root) = create()?;
    let directory = Directory::default();
    let resource = ResourceSession(id()?, Mutex::new(false));
    let mut svc = services(&root);
    svc.resources = Some((&directory, &resource));
    let registration = directory
        .register(
            ["files.list", "system.status"]
                .map(|op| Definition {
                    descriptor: Descriptor {
                        operation_id: op.into(),
                        domain_operation_key: "read".into(),
                        ..Default::default()
                    },
                    call: Arc::new(|_, _| CallEffect::result(&true)),
                })
                .into(),
            None,
        )
        .unwrap();
    let invoke = |op: &str, input| call(&svc, &format!("platform.storage.{op}"), input);
    let mut choice =
        json!({"pluginKey":"notes","installationId":resource.0,"revision":1,"purpose":"export"});
    assert_eq!(invoke("choose", choice.clone()), Err(DENIED));
    choice["revision"] = json!(2);
    invoke("choose", choice)?;
    assert!(*resource.1.lock().unwrap());
    invoke("revoke", json!({"pluginKey":"notes","id":resource.0}))?;
    assert!(!*resource.1.lock().unwrap());
    let list = invoke("discover", json!({"pluginKey":"notes"}))?;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let input = json!({"pluginKey":"notes","operationId":"files.list","input":{}});
    assert_eq!(invoke("invoke", input.clone())?, true);
    assert_eq!(
        invoke(
            "invoke",
            json!({"pluginKey":"notes","operationId":"system.status","input":{}})
        ),
        Err(DENIED)
    );
    registration.close();
    assert_eq!(invoke("invoke", input), Err(DENIED));
    Ok(())
}
#[test]
fn independent_backup_limits_and_tamper() -> Result<()> {
    for (count, meta, index, ok) in [
        (262144, 1, 1, true),
        (262145, 1, 1, true),
        (1, 65536, 1, true),
        (1, 65537, 1, false),
        (1, 1, 64 << 20, true),
        (1, 1, (64 << 20) + 1, true),
    ] {
        assert_eq!(backup::limits(count, meta, index).is_ok(), ok)
    }
    let mut m: Value = serde_json::from_slice(fixture!("backup_metadata.json"))?;
    m["minAppVersion"] = json!(APP_VERSION);
    let mut body = encode(&m)?;
    body.resize(65536, b' ');
    let parsed = backup::metadata(&body, 10, 1498)?;
    body.push(32);
    assert!(backup::metadata(&body, 10, 1498).is_err());
    m["requiredFeatures"] = json!(["other@1"]);
    assert_eq!(
        backup::metadata(&encode(&m)?, 10, 1498),
        Err(Error("upgrade_required"))
    );
    let mut raw = fixture!("backup_members.ndjson").to_vec();
    raw[10] ^= 1;
    let (parent, key, root) = create()?;
    assert!(backup::read_index(&raw[..], &parsed, parent.path()).is_err());
    let output = parent.path().join("full.zip");
    root.create_backup(&output)?;
    let mut bytes = fs::read(&output)?;
    bytes.pop();
    let truncated = parent.path().join("cut.zip");
    fs::write(&truncated, bytes)?;
    let target = parent.path().join("failed");
    assert!(restore_backup(&truncated, &target, key.as_ref()).is_err());
    assert!(!target.exists());
    let mut zip = zip::ZipArchive::new(File::open(output)?)?;
    let tampered = parent.path().join("altered.zip");
    let mut writer = zip::ZipWriter::new(File::create_new(&tampered)?);
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let mut bytes = vec![];
        entry.read_to_end(&mut bytes)?;
        if entry.name() == "backup_payload.bin" {
            bytes[0] ^= 1
        }
        writer.start_file(entry.name(), zip::write::SimpleFileOptions::default())?;
        std::io::Write::write_all(&mut writer, &bytes)?;
    }
    writer.finish()?;
    assert_eq!(restore_backup(&tampered, &target, key.as_ref()), Err(BAD));
    assert!(!target.exists());
    Ok(())
}
#[test]
fn layout_sidebar_and_application_settings() -> Result<()> {
    let (parent, key, root) = create()?;
    let settings = ApplicationSettings::open(&parent.path().join("configuration"))?;
    let installation = settings.installation()?;
    assert!(is_id(&installation));
    assert_eq!(
        ApplicationSettings::open(&parent.path().join("configuration"))?.installation()?,
        installation
    );
    assert_eq!(settings.language(None)?, "system");
    assert_eq!(settings.language(Some(("zh", false)))?, "zh");
    assert_eq!(settings.language(Some(("en", true)))?, "zh");
    let zoom = settings.ui_zoom(None)?;
    assert_eq!(zoom["value"], 100);
    let original = zoom["state"].as_str().unwrap();
    assert!(settings.ui_zoom(Some((original, 79))).is_err());
    assert_eq!(settings.ui_zoom(Some((original, 150)))?["value"], 150);
    assert_eq!(settings.ui_zoom(Some((original, 80))), Err(CONFLICT));
    assert_eq!(settings.network_proxy(None)?, "auto");
    assert!(settings.network_proxy(Some("invalid")).is_err());
    settings.network_proxy(Some("direct"))?;
    assert_eq!(settings.network_proxy(None)?, "direct");
    assert_eq!(settings.ui_zoom(None)?["value"], 150);
    let window = settings.window(None)?;
    let old = window["state"].as_str().unwrap();
    settings.window(Some((old, true, "choose-space")))?;
    assert_eq!(
        settings.window(Some((old, false, "restore-last"))),
        Err(CONFLICT)
    );
    let bounds = Rectangle {
        x: -1,
        y: 0,
        width: 800,
        height: 600,
    };
    settings.geometry(Some(WindowGeometry {
        format: 1,
        bounds,
        work_area: bounds,
        maximized: false,
    }))?;
    assert_eq!(settings.geometry(None)?.unwrap().bounds.x, -1);
    assert_eq!(settings.appearance_mode(None)?, "system");
    assert_eq!(settings.appearance_mode(Some("dark"))?, "dark");
    assert_eq!(settings.appearance_mode(Some("invalid")), Err(INVALID));
    assert_eq!(
        ApplicationSettings::open(&parent.path().join("configuration"))?.appearance_mode(None)?,
        "dark"
    );
    let sidebar = root.sidebar("desktop", None)?;
    let hash = sidebar["state"].as_str().unwrap();
    assert_eq!(
        root.sidebar("desktop", Some((hash, "notes-nav", 320)))?["widths"]["notes-nav"],
        320
    );
    assert_eq!(
        root.sidebar("desktop", Some((hash, "notes-nav", 340))),
        Err(CONFLICT)
    );
    let (w, p): (String, String) = root.inner.lock().unwrap().db[1].query_row(
        "SELECT workspace_id,panel_id FROM workspace_panels",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        root.check_panel_capacity(&w, "welcome", "main", None, Some(1)),
        Err(CONFLICT)
    );
    let bench = root.read_workbench()?;
    assert_eq!(bench["workspaces"][0]["id"], w);
    assert_eq!(bench["panels"][0]["moduleKey"], "welcome");
    let initial = root.workspace_selection("desktop", None)?;
    let selected = root.workspace_selection(
        "desktop",
        Some((initial["selectionState"].as_str().unwrap(), &w)),
    )?;
    assert_eq!(selected["activeWorkspaceId"], w);
    assert_eq!(selected["workbenchState"], bench["state"]);
    let original = root.panel_layout("desktop", &w, &p, None)?;
    let mut update = GeometryUpdate {
        panel_id: p.clone(),
        layout_state: original.layout_state,
        x: 0.,
        y: 0.,
        width: 40. / 3840.,
        height: 40. / 2160.,
    };
    let states = root.set_geometries("desktop", &w, true, std::slice::from_ref(&update))?;
    assert_eq!(
        root.set_geometries("desktop", &w, true, std::slice::from_ref(&update)),
        Err(CONFLICT)
    );
    let mut layout = root.panel_layout("desktop", &w, &p, None)?.layout.unwrap();
    assert_eq!(layout.z_index, 0);
    for width in [0., -1., 1.1, f64::NAN, f64::INFINITY] {
        let invalid = PanelLayout {
            width,
            ..layout.clone()
        };
        assert_eq!(
            root.panel_layout("desktop", &w, &p, Some((&states[&p], &invalid)))
                .unwrap_err(),
            INVALID
        );
    }
    layout.z_index = 1;
    assert!(
        root.panel_layout("desktop", &w, &p, Some((&states[&p], &layout)))
            .is_err()
    );
    layout.z_index = 0;
    layout.locked = true;
    update.layout_state = root
        .panel_layout("desktop", &w, &p, Some((&states[&p], &layout)))?
        .layout_state;
    assert_eq!(
        root.set_geometries("desktop", &w, true, &[update]),
        Err(CONFLICT)
    );
    assert!(root.panel_layout("other", &w, &p, None)?.layout.is_none());
    let mut svc = services(&root);
    let directory = reeflat_contract::broker::Directory::default();
    let binding = ResourceSession(id()?, Mutex::new(false));
    svc.resources = Some((&directory, &binding));
    let prefs = |change| {
        svc.panel_preferences(
            &Context::default(),
            "welcome",
            "main",
            PanelMount::Desktop {
                workspace: &w,
                panel: &p,
            },
            change,
        )
    };
    let result = prefs(None)?;
    let next = prefs(Some((result["state"].as_str().unwrap(), br#"{"size":2}"#)))?;
    assert_eq!(next["value"]["size"], 2);
    drop(root);
    let opened = Root::open(
        &parent.path().join("active"),
        Intent::Resume { expected: "" },
        key,
    )?;
    let restored = opened
        .panel_layout("desktop", &w, &p, None)?
        .layout
        .unwrap();
    assert!(restored.locked);
    assert_eq!(restored.width * 3840., 40.);
    assert_eq!(restored.height * 2160., 40.);
    Ok(())
}
#[test]
fn mixed_layout_is_rejected_before_creating_any_file() -> Result<()> {
    let parent = tempfile::tempdir()?;
    let path = parent.path();
    for name in ["reeflat.json", "manifest.json"] {
        fs::write(path.join(name), b"opaque")?;
    }
    for intent in [Intent::Resume { expected: "" }, Intent::Create] {
        assert_eq!(
            Root::open(path, intent, Arc::new(Proof::default())).err(),
            Some(BAD)
        );
        assert_eq!(fs::read_dir(path)?.count(), 2);
        for name in ["reeflat.json", "manifest.json"] {
            assert_eq!(fs::read(path.join(name))?, b"opaque");
        }
    }
    Ok(())
}
mod managed;
mod replay;
