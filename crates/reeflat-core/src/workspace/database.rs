pub(super) fn payload(db: &Connection, object: &str) -> Result<Option<Vec<u8>>> {
    Ok(db
        .query_row(
            "SELECT content FROM file_payloads WHERE object_id=?",
            [object],
            |r| r.get(0),
        )
        .optional()?)
}
use super::*;
const SQL: [&str; 4] = [
    include_str!("core.sql"),
    include_str!("state.sql"),
    include_str!("index.sql"),
    include_str!("runtime.sql"),
];
const HASHES: [&str; 4] = [
    "d11fd5480aefcef46f6742427819a4843db0e7f83f4c610068ca0f4a8ea778ec",
    "7f05887bb4d2cc278565ee8e88d4b89c7404a53fb46b1493914c9136d60249f0",
    "234a7214aea1cd6a5828d132fb5ed40e730730a10a565f59e5b72ebb866dd512",
    "d7bddc085565951f45314f0624251bf576016b0a0d8aa5f6f0138cf88583697d",
];
pub(super) const STATE: &str = "7f05887bb4d2cc278565ee8e88d4b89c7404a53fb46b1493914c9136d60249f0";
pub(super) fn rows(db: &Connection, query: &str) -> Result<Vec<Value>> {
    use rusqlite::types::ValueRef;
    let mut stmt = db.prepare(query)?;
    let keys: Vec<String> = stmt.column_names().into_iter().map(String::from).collect();
    let mut cursor = stmt.query([])?;
    let mut result = vec![];
    while let Some(row) = cursor.next()? {
        let mut fields = serde_json::Map::new();
        for (index, key) in keys.iter().enumerate() {
            let v = match row.get_ref(index)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Text(s) => json!(std::str::from_utf8(s).map_err(|_| BAD)?),
                _ => return Err(BAD),
            };
            fields.insert(key.clone(), v);
        }
        result.push(Value::Object(fields))
    }
    Ok(result)
}
fn identifier(v: &Value) -> Result<&str> {
    let name = v.as_str().ok_or(BAD)?;
    require(
        name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        BAD,
    )?;
    Ok(name)
}
pub(super) fn shape(db: &Connection) -> Result<Value> {
    let master = rows(
        db,
        "SELECT type,name,tbl_name,sql FROM sqlite_master WHERE name NOT GLOB 'sqlite_*' ORDER BY type,name",
    )?;
    let mut tables = json!({});
    for object in &master {
        if object["type"] != "table" {
            continue;
        }
        let name = identifier(&object["name"])?;
        let mut indexes = rows(db, &format!("PRAGMA index_list('{name}')"))?;
        for entry in &mut indexes {
            let columns = rows(
                db,
                &format!("PRAGMA index_xinfo('{}')", identifier(&entry["name"])?),
            )?;
            entry["columns"] = json!(columns)
        }
        tables[name] = json!({"columns":rows(db,&format!("PRAGMA table_info('{name}')"))?,"foreignKeys":rows(db,&format!("PRAGMA foreign_key_list('{name}')"))?,"indexes":indexes});
    }
    Ok(json!({"master":master,"tables":tables}))
}
pub(super) fn connect(dir: &Path, i: usize, create: bool) -> Result<Connection> {
    let path = dir.join(format!("{}.sqlite", ROLES[i]));
    if create {
        File::create_new(&path)?;
    } else {
        open_file(&path)?;
    }
    let mut db = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
            | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA foreign_keys=ON;PRAGMA recursive_triggers=ON;PRAGMA journal_mode=WAL;PRAGMA synchronous=FULL;PRAGMA busy_timeout=1000;")?;
    if create {
        let tx = db.transaction()?;
        tx.execute_batch(SQL[i])?;
        tx.pragma_update(None, "user_version", 1)?;
        tx.commit()?;
    }
    Ok(db)
}
pub(super) fn connections(dir: &Path, create: bool) -> Result<[Connection; 4]> {
    Ok([
        connect(dir, 0, create)?,
        connect(dir, 1, create)?,
        connect(dir, 2, create)?,
        connect(dir, 3, create)?,
    ])
}
fn bind(db: &Connection, g: &Generation, role: &str) -> Result<()> {
    db.execute(
        "INSERT INTO store_generation VALUES(?,?,?,?,?,?,?,1)",
        params![
            role,
            g.space_id,
            g.device_id,
            g.generation,
            g.store_group_id,
            g.core_id,
            g.state_id
        ],
    )?;
    Ok(())
}
pub(super) fn index(db: &Connection, g: &Generation, seconds: i64) -> Result<()> {
    db.execute(
        "INSERT INTO index_metadata VALUES('index',1,?,?,'bound',?)",
        params![g.state_id, STATE, seconds],
    )?;
    bind(db, g, "index")
}
pub(super) fn initialize(path: &Path, g: &Generation, welcome: bool) -> Result<()> {
    let dir = g.directory(path);
    let [core, mut state, search, runtime] = connections(&dir, true)?;
    let seconds = now();
    core.execute(
        "INSERT INTO core_metadata VALUES('core',?,?)",
        params![g.core_id, seconds],
    )?;
    core.execute("INSERT INTO local_device_identity(singleton_key,data_space_id,device_id,created_at) VALUES('local',?,?,?)",params![g.space_id,g.device_id,seconds])?;
    let tx = state.transaction()?;
    tx.execute(
        "INSERT INTO state_metadata VALUES('state',?,1,?,?)",
        params![g.state_id, seconds, seconds],
    )?;
    tx.execute(
        "INSERT INTO shared_state_schema_identity VALUES('shared-state',?,'{}')",
        [STATE],
    )?;
    tx.execute(
        "INSERT INTO domain_query_states VALUES('platform',?,0)",
        [id()?],
    )?;
    if welcome {
        let workspace = id()?;
        let panel = id()?;
        reserve(&tx, &workspace, "workspace")?;
        reserve(&tx, &panel, "workspace-panel")?;
        tx.execute(
            "INSERT INTO workspaces VALUES(?,'开始使用',NULL,'8',?,?,NULL)",
            params![workspace, seconds, seconds],
        )?;
        tx.execute(
            "INSERT INTO workspace_panels VALUES(?,?,'welcome','main',?,?,NULL)",
            params![panel, workspace, seconds, seconds],
        )?;
        install_mobile(path, g, &tx, &runtime, seconds)?;
    }
    tx.execute(
        "INSERT INTO plugin_metadata VALUES('accounting','ledgerPolicy','offline')",
        [],
    )?;
    tx.commit()?;
    runtime.execute(
        "INSERT INTO runtime_metadata VALUES('runtime',1,?,0,'ready',NULL,?)",
        params![g.state_id, seconds],
    )?;
    bind(&core, g, "core")?;
    bind(&state, g, "state")?;
    index(&search, g, seconds)?;
    bind(&runtime, g, "runtime")?;
    Pin::new(&dir)?.sync()
}
pub(super) fn reserve(db: &Connection, key: &str, kind: &str) -> Result<()> {
    db.execute(
        "INSERT INTO entity_ownerships VALUES(?,'platform','platform',?,NULL,NULL)",
        [key, kind],
    )?;
    Ok(())
}
pub(super) fn fingerprint(installation: &str, module: &str, body: &str) -> Result<String> {
    Ok(digest(encode(&[installation, module, body])?))
}
fn install_mobile(
    path: &Path,
    g: &Generation,
    state: &Connection,
    runtime: &Connection,
    stamp: i64,
) -> Result<()> {
    let file = id()?;
    let request = id()?;
    let version = id()?;
    let object = id()?;
    let logical = "settings/k-mobile-home.json";
    let home = json!({"cards":[{"id":id()?,"size":"W","view":"notes/recent"},{"id":id()?,"size":"S","view":"tasks/today"},{"id":id()?,"size":"S","view":"notes/favorites"}],"icons":["notes/main","tasks/main","calendar/main","journal/main","accounting/main","capsules/main","launcher/main","assistant/main","welcome/main"],"schema":1,"tabs":["notes/main","tasks/main","calendar/main"]});
    let body = format!(
        r#"{{"value":{},"priorState":"{}"}}"#,
        canonical(&home)?,
        digest(format!("{logical}\0"))
    );
    let hash = digest(&body);
    let bytes = body.len() as i64;
    let relative = format!("platform/.reeflat/versions/{object}");
    for dir in [
        "platform",
        "platform/.reeflat",
        "platform/.reeflat/versions",
        "platform/settings",
    ] {
        fs::create_dir(path.join("files").join(dir))?
    }
    write_new(&path.join("files").join(&relative), body.as_bytes())?;
    write_new(&path.join("files/platform").join(logical), body.as_bytes())?;
    for (key, kind) in [
        (&object, "file-object"),
        (&file, "managed-file"),
        (&version, "managed-file-version"),
    ] {
        reserve(state, key, kind)?
    }
    let baseline = json!({"contentDeleted":false,"contentHash":hash,"expectedRevision":0,"expectedState":null,"fileExtension":"json","fileId":file,"mime":null,"moduleKey":"platform","objectId":object,"path":logical,"requestId":request,"size":bytes,"versionId":version});
    let control = canonical(&baseline)?;
    let descriptor = canonical(
        &json!({"backupId":null,"baseline":baseline,"location":logical,"nextLocation":"","stagingId":null,"target":null}),
    )?;
    runtime.execute(
        "INSERT INTO plugin_file_projections VALUES(?,'platform',?,3,'ready',?,?,?)",
        params![
            g.core_id,
            file,
            descriptor,
            digest(&descriptor),
            descriptor.len() as i64
        ],
    )?;
    state.execute(
        "INSERT INTO file_objects VALUES(?,?,?,?,NULL,?,?,NULL)",
        params![object, hash, relative, bytes, stamp, stamp],
    )?;
    state.execute(
        "INSERT INTO managed_files VALUES(1,?,?,NULL,?,'platform','json',?)",
        params![stamp, stamp, file, logical],
    )?;
    state.execute(
        "INSERT INTO managed_file_versions VALUES(1,?,?,NULL,?,?,?,NULL,?,?,NULL,0)",
        params![
            stamp,
            stamp,
            version,
            file,
            object,
            request,
            digest(&control)
        ],
    )?;
    let result = canonical(
        &json!({"error":null,"fileVersion":{"control":{"ContentDeleted":false,"ContentHash":hash,"ExpectedRevision":0,"ExpectedState":null,"Extension":"json","FileID":file,"MIME":null,"ModuleKey":"platform","ObjectID":object,"RelativePath":logical,"RequestID":request,"Size":bytes,"VersionID":version},"created":stamp,"previous":null},"outcome":"confirmed","preferences":null,"revisions":null,"workspace":null}),
    )?;
    state.execute(
        "INSERT INTO local_command_receipts VALUES(?,?,'platform',?,?,?)",
        params![
            g.device_id,
            request,
            fingerprint(&g.core_id, "platform", &control)?,
            result,
            stamp
        ],
    )?;
    state.execute(
        "UPDATE domain_query_states SET revision=1 WHERE domain_key='platform'",
        [],
    )?;
    Ok(())
}
pub(super) fn verify(db: &Connection, i: usize, g: &Generation) -> Result<()> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    require(
        version == 1 && digest(canonical(&shape(db)?)?) == HASHES[i],
        BAD,
    )?;
    require(
        db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? == "ok"
            && rows(db, "PRAGMA foreign_key_check")?.is_empty(),
        BAD,
    )?;
    let ok:bool=db.query_row("SELECT count(*)=1 AND count(*) FILTER(WHERE role=? AND space_id=? AND device_id=? AND generation=? AND store_group_id=? AND core_id=? AND state_id=? AND committed=1)=1 FROM store_generation",params![ROLES[i],g.space_id,g.device_id,g.generation,g.store_group_id,g.core_id,g.state_id],|r|r.get(0))?;
    require(ok, GROUP)?;
    let valid:bool=match i{
 0=>db.query_row("SELECT count(*)=1 AND database_id=? AND metadata_key='core' AND (SELECT count(*)=1 AND data_space_id=? AND device_id=? AND singleton_key='local' AND created_at BETWEEN 0 AND 253402300799 AND ((signing_public_key IS NULL AND signing_protector IS NULL AND signing_secret IS NULL) OR (typeof(signing_public_key)='blob' AND length(signing_public_key)=32 AND signing_protector IN ('windows-dpapi','aes256-gcm','android-keystore') AND typeof(signing_secret)='blob' AND length(signing_secret) BETWEEN 60 AND 16384)) FROM local_device_identity) FROM core_metadata",params![g.core_id,g.space_id,g.device_id],|r|r.get(0))?,
 1=>db.query_row("SELECT count(*)=1 AND database_id=? AND metadata_key='state' AND shared_state_schema_version=1 AND (SELECT count(*)=1 AND singleton_key='shared-state' AND schema_shape_fingerprint=? AND module_descriptions_json='{}' FROM shared_state_schema_identity) FROM state_metadata",params![g.state_id,STATE],|r|r.get(0))?,
 2=>db.query_row("SELECT count(*)=1 AND metadata_key='index' AND source_state_database_id=? AND source_shape_fingerprint=? AND index_schema_version=1 AND status='bound' FROM index_metadata",params![g.state_id,STATE],|r|r.get(0))?,
 _=>db.query_row("SELECT count(*)=1 AND metadata_key='runtime' AND source_state_database_id=? AND runtime_schema_version=1 AND status='ready' FROM runtime_metadata",[&g.state_id],|r|r.get(0))?
 };
    require(valid, BAD)?;
    if i == 0 {
        preferences::validate_layouts(db, g)?
    }
    Ok(())
}
