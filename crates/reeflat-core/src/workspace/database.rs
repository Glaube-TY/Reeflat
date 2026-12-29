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
pub(super) mod locations;
const SQL: [&str; 4] = [
    include_str!("core.sql"),
    include_str!("state.sql"),
    include_str!("index.sql"),
    include_str!("runtime.sql"),
];
const HASHES: [&str; 4] = [
    "d11fd5480aefcef46f6742427819a4843db0e7f83f4c610068ca0f4a8ea778ec",
    "ab3c30b6f3d88dbb03e8223cf3b762ed22de2fc187fc8246425f1eba6d19005c",
    "3e1c1fde3aa6e6b0c989cc606b622bf4a9c228ae6eb325af7dcd69b2a9f77e6b",
    "59bfcd620df27af5989727f2fce887e507f44f9b4207bf26bfdc889657a167a4",
];
pub(super) const STATE: &str = "ab3c30b6f3d88dbb03e8223cf3b762ed22de2fc187fc8246425f1eba6d19005c";
pub(super) const PREVIOUS_STATE: &str =
    "7f05887bb4d2cc278565ee8e88d4b89c7404a53fb46b1493914c9136d60249f0";
const BOUNDED_STATE: &str = "80b8f4a0adb62cff99883d28de3db23bda4e109c9452cad74ef92a9c03a390df";
const PREVIOUS_RUNTIME: &str = "d5613596dc8122dd922d0bdbfa71d7c0d0e43d7d7375131add9972209f3e4df1";
const BOUNDED_RUNTIME: &str = "d7bddc085565951f45314f0624251bf576016b0a0d8aa5f6f0138cf88583697d";
const BLOCK_RUNTIME: &str = "879698a60d1d74dcd6b7d5be4c31446e045ab88d42ece89b2bcfc4200b443584";
const HISTORY_START: &str = "CREATE TABLE local_commits (";
const PREVIOUS_INDEX: &str = "234a7214aea1cd6a5828d132fb5ed40e730730a10a565f59e5b72ebb866dd512";
pub(super) fn previous_index_sql() -> &'static str {
    &SQL[2][..SQL[2]
        .find("CREATE TABLE record_index_heads(")
        .expect("record index schema")]
}
pub(super) fn rows(db: &Connection, query: &str) -> Result<Vec<Value>> {
    let mut output = Vec::new();
    visit_rows(db, query, |row| {
        output.push(row);
        Ok(())
    })?;
    Ok(output)
}
pub(super) fn visit_rows(
    db: &Connection,
    query: &str,
    mut visit: impl FnMut(Value) -> Result<()>,
) -> Result<()> {
    use rusqlite::types::ValueRef;
    let mut stmt = db.prepare(query)?;
    let keys: Vec<String> = stmt.column_names().into_iter().map(String::from).collect();
    let mut cursor = stmt.query([])?;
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
        visit(Value::Object(fields))?;
    }
    Ok(())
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
    let stores = [
        connect(dir, 0, create)?,
        connect(dir, 1, create)?,
        connect(dir, 2, create)?,
        connect(dir, 3, create)?,
    ];
    if !create {
        let writer = &stores[1];
        writer.execute_batch("CREATE TEMP TABLE record_heads(collection TEXT PRIMARY KEY,revision INTEGER NOT NULL,receipt TEXT, published INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
          CREATE TEMP TABLE record_changes(collection TEXT NOT NULL,entity_id TEXT NOT NULL,PRIMARY KEY(collection,entity_id)) WITHOUT ROWID;")?;
        for (event, version) in [("INSERT", "NEW"), ("UPDATE", "NEW"), ("DELETE", "OLD")] {
            writer.execute_batch(&format!("CREATE TEMP TRIGGER record_{event} AFTER {event} ON main.sparse_records BEGIN
                UPDATE record_heads SET revision=revision+1, receipt=CASE WHEN revision-published>=512 THEN NULL ELSE receipt END WHERE collection={version}.collection;
                INSERT INTO record_changes SELECT collection,{version}.entity_id FROM record_heads
                    WHERE collection={version}.collection AND receipt IS NOT NULL ON CONFLICT DO NOTHING;
            END;"))?;
        }
    }
    Ok(stores)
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
pub(super) fn read_state(base: &Path, g: &Generation) -> Result<Connection> {
    read_role(base, g, 1)
}

pub(super) fn read_role(base: &Path, g: &Generation, role: usize) -> Result<Connection> {
    let path = g.directory(base).join(format!("{}.sqlite", ROLES[role]));
    open_file(&path)?;
    let db = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
            | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA query_only=ON;PRAGMA busy_timeout=250;")?;
    Ok(db)
}
pub(super) fn verify_generation(db: &Connection, i: usize, g: &Generation) -> Result<()> {
    let ok:bool=db.query_row("SELECT count(*)=1 AND count(*) FILTER(WHERE role=? AND space_id=? AND device_id=? AND generation=? AND store_group_id=? AND core_id=? AND state_id=? AND committed=1)=1 FROM store_generation",params![ROLES[i],g.space_id,g.device_id,g.generation,g.store_group_id,g.core_id,g.state_id],|r|r.get(0))?;
    require(ok, GROUP)
}
pub(super) fn previous_state_sql() -> &'static str {
    let boundary = SQL[1].find(HISTORY_START).expect("local history schema");
    &SQL[1][..boundary]
}

pub(super) fn verify(db: &Connection, i: usize, g: &Generation) -> Result<()> {
    verify_schema(db, i, g, false).map(drop)
}

pub(super) fn verify_known(db: &Connection, i: usize, g: &Generation) -> Result<()> {
    verify_schema(db, i, g, true).map(drop)
}

fn verify_schema(db: &Connection, i: usize, g: &Generation, previous: bool) -> Result<bool> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let fingerprint = digest(canonical(&shape(db)?)?);
    let state = match (i, previous, fingerprint.as_str()) {
        (1, true, PREVIOUS_STATE) => PREVIOUS_STATE,
        (1, true, BOUNDED_STATE) => BOUNDED_STATE,
        _ => STATE,
    };
    let previous_runtime =
        previous && i == 3 && matches!(fingerprint.as_str(), PREVIOUS_RUNTIME | BOUNDED_RUNTIME);
    require(
        version == 1
            && (previous_runtime
                || previous && i == 3 && fingerprint == BLOCK_RUNTIME
                || previous && i == 2 && fingerprint == PREVIOUS_INDEX
                || fingerprint == if i == 1 { state } else { HASHES[i] }),
        BAD,
    )?;
    let index_state = if previous && i == 2 {
        let stored: String = db.query_row(
            "SELECT source_shape_fingerprint FROM index_metadata",
            [],
            |r| r.get(0),
        )?;
        match stored.as_str() {
            PREVIOUS_STATE => PREVIOUS_STATE,
            BOUNDED_STATE => BOUNDED_STATE,
            _ => STATE,
        }
    } else {
        STATE
    };
    require(
        db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? == "ok"
            && rows(db, "PRAGMA foreign_key_check")?.is_empty(),
        BAD,
    )?;
    verify_generation(db, i, g)?;
    let valid:bool=match i{
 0=>db.query_row("SELECT count(*)=1 AND database_id=? AND metadata_key='core' AND (SELECT count(*)=1 AND data_space_id=? AND device_id=? AND singleton_key='local' AND created_at BETWEEN 0 AND 253402300799 AND ((signing_public_key IS NULL AND signing_protector IS NULL AND signing_secret IS NULL) OR (typeof(signing_public_key)='blob' AND length(signing_public_key)=32 AND signing_protector IN ('windows-dpapi','aes256-gcm','android-keystore') AND typeof(signing_secret)='blob' AND length(signing_secret) BETWEEN 60 AND 16384)) FROM local_device_identity) FROM core_metadata",params![g.core_id,g.space_id,g.device_id],|r|r.get(0))?,
 1=>db.query_row("SELECT count(*)=1 AND database_id=? AND metadata_key='state' AND shared_state_schema_version=1 AND (SELECT count(*)=1 AND singleton_key='shared-state' AND schema_shape_fingerprint=? AND module_descriptions_json='{}' FROM shared_state_schema_identity) FROM state_metadata",params![g.state_id,state],|r|r.get(0))?,
 2=>db.query_row("SELECT count(*)=1 AND metadata_key='index' AND source_state_database_id=? AND source_shape_fingerprint=? AND index_schema_version=1 AND status='bound' FROM index_metadata",params![g.state_id,index_state],|r|r.get(0))?,
 _=>db.query_row("SELECT count(*)=1 AND metadata_key='runtime' AND source_state_database_id=? AND runtime_schema_version=1 AND status='ready' FROM runtime_metadata",[&g.state_id],|r|r.get(0))?
 };
    require(valid, BAD)?;
    if i == 0 {
        preferences::validate_layouts(db, g)?
    }
    if i == 1 && state != PREVIOUS_STATE {
        require(
            !db.prepare("SELECT 1 FROM local_commits c LEFT JOIN local_command_receipts r ON r.device_id=c.device_id AND r.request_id=c.request_id AND r.owner_domain_key=c.owner_domain_key WHERE c.finished<>1 OR c.device_id<>? OR r.request_id IS NULL OR json_extract(r.result_json,'$.outcome') IS NOT 'confirmed'")?
                .exists([&g.device_id])?,
            BAD,
        )?;
    }
    if i == 3 {
        verify_uploads(db, previous_runtime)?;
    }
    Ok(state != STATE || index_state != STATE || previous_runtime || fingerprint == BLOCK_RUNTIME)
}

pub(super) fn verify_merge_projection(db: &Connection) -> Result<()> {
    require(!db.prepare("SELECT 1 FROM (SELECT type,entity_id,json_array_length(CAST(conflicts AS TEXT)) FROM sync_entity_clock WHERE domain='platform' AND type IN ('workspace','user-preferences') EXCEPT SELECT entity_kind,entity_id,conflict_count FROM workbench_merge_status) UNION ALL SELECT 1 FROM (SELECT entity_kind,entity_id,conflict_count FROM workbench_merge_status EXCEPT SELECT type,entity_id,json_array_length(CAST(conflicts AS TEXT)) FROM sync_entity_clock WHERE domain='platform' AND type IN ('workspace','user-preferences'))")?.exists([])?,BAD)?;
    Ok(())
}

pub(super) fn bounded_schema(sql: &str) -> String {
    sql.replace("CHECK(bytes>=0)", "CHECK(bytes BETWEEN 0 AND 67108864)")
}

fn upload_schema(sql: &str) -> &str {
    let start = sql
        .find("CREATE TABLE plugin_file_uploads (")
        .expect("uploads");
    let end = sql
        .find("CREATE TABLE plugin_file_projections (")
        .expect("projections");
    &sql[start..end]
}

pub(super) fn block_runtime_sql() -> &'static str {
    SQL[3]
        .split_once("CREATE TABLE document_stages (")
        .expect("document storage")
        .0
}
pub(super) fn previous_runtime_sql() -> String {
    let schema = upload_schema(SQL[3]);
    let (parent, _) = schema
        .split_once("CREATE TABLE plugin_file_buffers (")
        .expect("buffers");
    let previous = parent.replace(
        "  created_at INTEGER NOT NULL",
        "  body BLOB NOT NULL CHECK (typeof(body) = 'blob' AND length(body) = received_bytes),\n  created_at INTEGER NOT NULL",
    );
    block_runtime_sql().replace(schema, &previous)
}

pub(super) const UPLOAD_BLOCK: usize = 65536;

fn upload_blocks(total: usize, received: usize) -> Result<impl Iterator<Item = (usize, usize)>> {
    require(received <= total && total <= 4 << 20, BAD)?;
    Ok((0..total.div_ceil(UPLOAD_BLOCK).max(1))
        .map(move |index| (index, (total - index * UPLOAD_BLOCK).min(UPLOAD_BLOCK))))
}

pub(super) fn allocate_upload(
    db: &Connection,
    request: &str,
    total: usize,
    bytes: &[u8],
) -> Result<()> {
    let mut insert = db.prepare(
        "INSERT INTO plugin_file_buffers(request_id,block_index,body) VALUES(?1,?2,coalesce(?3,zeroblob(?4)))",
    )?;
    let mut chunks = bytes.chunks(UPLOAD_BLOCK);
    for (index, size) in upload_blocks(total, bytes.len())? {
        let initial = chunks.next().map(|chunk| {
            let mut block = vec![0; size];
            block[..chunk.len()].copy_from_slice(chunk);
            block
        });
        require(
            insert.execute(params![request, index, initial, size])? == 1,
            BAD,
        )?;
    }
    Ok(())
}

pub(super) fn upload_prefix(
    db: &Connection,
    request: &str,
    total: usize,
    received: usize,
) -> Result<Vec<u8>> {
    let blocks = upload_blocks(total, received)?;
    let mut query = db.prepare(
        "SELECT block_index,body FROM plugin_file_buffers WHERE request_id=? ORDER BY block_index",
    )?;
    let mut rows = query.query([request])?;
    let mut prefix = Vec::with_capacity(received);
    for (index, size) in blocks {
        let row = rows.next()?.ok_or(BAD)?;
        let rusqlite::types::ValueRef::Blob(body) = row.get_ref(1)? else {
            return Err(BAD);
        };
        require(row.get::<_, usize>(0)? == index && body.len() == size, BAD)?;
        let count = size.min(received - prefix.len());
        prefix.extend_from_slice(&body[..count]);
    }
    require(rows.next()?.is_none() && prefix.len() == received, BAD)?;
    Ok(prefix)
}

fn verify_uploads(db: &Connection, previous: bool) -> Result<()> {
    require(db.query_row("SELECT count(*)<=4096 AND coalesce(sum(total_bytes),0)<=41943040 FROM plugin_file_uploads", [], |row| row.get(0))?, BAD)?;
    require(!db.prepare("SELECT 1 FROM plugin_file_uploads GROUP BY installation_id,module_key HAVING count(*)>128")?.exists([])?, BAD)?;
    let body = if previous { "body" } else { "NULL" };
    let mut query = db.prepare(&format!(
        "SELECT request_id,installation_id,file_id,version_id,object_id,module_key,total_bytes,received_bytes,content_hash,{body} FROM plugin_file_uploads"
    ))?;
    let mut uploads = query.query([])?;
    while let Some(row) = uploads.next()? {
        for column in 0..5 {
            require(is_id(&row.get::<_, String>(column)?), BAD)?;
        }
        let total: usize = row.get(6)?;
        let received: usize = row.get(7)?;
        let prefix = if previous {
            row.get::<_, Vec<u8>>(9)?
        } else {
            upload_prefix(db, &row.get::<_, String>(0)?, total, received)?
        };
        require(
            reeflat_contract::schema::plugin_key(&row.get::<_, String>(5)?)
                && prefix.len() == received
                && digest(&prefix) == row.get::<_, String>(8)?,
            BAD,
        )?;
    }
    Ok(())
}

fn migrate_uploads(db: &Connection) -> Result<()> {
    let columns = "rowid,request_id,installation_id,module_key,file_id,version_id,object_id,expected_revision,total_bytes,revision,received_bytes,content_hash,file_extension,logical_path,mime,expected_state,created_at";
    db.execute_batch(&format!(
        "ALTER TABLE plugin_file_uploads RENAME TO previous_uploads;
         {}
         INSERT INTO plugin_file_uploads({columns}) SELECT {columns} FROM previous_uploads;",
        upload_schema(SQL[3])
    ))?;
    {
        let mut query = db.prepare("SELECT request_id,total_bytes,body FROM previous_uploads")?;
        let mut previous = query.query([])?;
        while let Some(row) = previous.next()? {
            let rusqlite::types::ValueRef::Blob(body) = row.get_ref(2)? else {
                return Err(BAD);
            };
            allocate_upload(db, &row.get::<_, String>(0)?, row.get(1)?, body)?;
        }
    }
    db.execute_batch("DROP TABLE previous_uploads;")?;
    Ok(())
}

#[cfg(test)]
pub(super) fn create_previous_upload_table(db: &Connection) -> Result<()> {
    require(
        !db.prepare("SELECT 1 FROM plugin_file_uploads")?
            .exists([])?,
        BAD,
    )?;
    db.execute_batch("DROP TABLE document_seals; DROP TABLE document_stages; DROP TABLE plugin_file_buffers; DROP TABLE plugin_file_uploads;")?;
    db.execute_batch(upload_schema(&previous_runtime_sql()))?;
    Ok(())
}

fn replace_attachment_table(db: &Connection, role: usize, sql: &str) -> Result<()> {
    let table = match role {
        1 => "sparse_objects",
        3 => "sparse_uploads",
        _ => return Err(BAD),
    };
    let prefix = format!("CREATE TABLE {table}(");
    let definition = sql
        .lines()
        .find(|line| line.starts_with(&prefix))
        .ok_or(BAD)?;
    db.execute_batch(&format!(
        "CREATE TEMP TABLE capacity_source AS SELECT rowid AS original_row,* FROM {table};
         DROP TABLE {table};
         {definition}
         INSERT INTO {table}(rowid,{}) SELECT * FROM capacity_source;
         DROP TABLE capacity_source;",
         if role == 1 {"object_id,sha256,bytes,layout"} else {"request,subject,dataset,attachment,version_id,object_id,sha256,bytes,received,prefix_hash,stage,lease"}
    ))?;
    Ok(())
}

#[cfg(test)]
pub(super) fn create_bounded_table(db: &Connection, role: usize) -> Result<()> {
    db.execute_batch("PRAGMA foreign_keys=OFF;BEGIN IMMEDIATE")?;
    replace_attachment_table(db, role, &bounded_schema(SQL[role]))?;
    if role == 3 {
        create_previous_upload_table(db)?;
    }
    db.execute_batch("COMMIT;PRAGMA foreign_keys=ON")?;
    Ok(())
}

pub(super) fn publish_index(
    dir: &Path,
    g: &Generation,
    source: Connection,
    previous: bool,
) -> Result<()> {
    let pin = Pin::new(dir)?;
    let target = dir.join("index.sqlite");
    let identity = file_id(&target)?;
    if previous {
        verify(&source, 2, g)?
    } else {
        verify_known(&source, 2, g)?
    }
    require(
        digest(canonical(&shape(&source)?)?) == if previous { HASHES[2] } else { PREVIOUS_INDEX },
        BAD,
    )?;
    require(
        source.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            row.get::<_, i64>(0)
        })? == 0,
        CONFLICT,
    )?;
    let version: i64 = source.query_row("PRAGMA data_version", [], |row| row.get(0))?;
    let stage = Staging::new(dir.parent().ok_or(UNSAFE)?)?;
    let candidate = stage.path.join("index.sqlite");
    source.backup("main", &candidate, None)?;
    {
        let mut copy = connect(&stage.path, 2, false)?;
        let tx = copy.transaction()?;
        if previous {
            tx.execute_batch("DROP TABLE record_search_fts; DROP TABLE record_index_rows; DROP TABLE record_index_heads;")?;
        } else {
            tx.execute_batch(&SQL[2][previous_index_sql().len()..])?;
        }

        verify_known(&tx, 2, g)?;
        require(
            digest(canonical(&shape(&tx)?)?) == if previous { PREVIOUS_INDEX } else { HASHES[2] },
            BAD,
        )?;
        tx.commit()?;
        if previous {
            copy.execute_batch("VACUUM")?;
        }
        require(
            copy.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                row.get::<_, i64>(0)
            })? == 0,
            CONFLICT,
        )?;
    }
    require(
        source.query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))? == version,
        CHANGED,
    )?;
    drop(source);
    for base in [dir, &stage.path] {
        for suffix in ["-wal", "-shm", "-journal"] {
            require(
                !present(&base.join(format!("index.sqlite{suffix}")))?,
                CONFLICT,
            )?;
        }
    }
    open_file(&candidate)?;
    File::options().write(true).open(&candidate)?.sync_all()?;
    pin.verify()?;
    require(file_id(&target)? == identity, CHANGED)?;
    fs::rename(&candidate, &target)?;
    pin.sync()
}
pub(super) fn upgrade_history(dir: &Path, g: &Generation) -> Result<()> {
    let index = connect(dir, 2, false)?;
    if digest(canonical(&shape(&index)?)?) == PREVIOUS_INDEX {
        publish_index(dir, g, index, false)?;
    } else {
        drop(index)
    }
    upgrade_connections(
        connect(dir, 1, false)?,
        connect(dir, 2, false)?,
        connect(dir, 3, false)?,
        g,
    )
}

pub(super) fn upgrade_connections(
    mut state: Connection,
    mut index: Connection,
    mut runtime: Connection,
    g: &Generation,
) -> Result<()> {
    let upgrade_state = verify_schema(&state, 1, g, true)?;
    let upgrade_index = verify_schema(&index, 2, g, true)?;
    let upgrade_runtime = verify_schema(&runtime, 3, g, true)?;
    if upgrade_state {
        state.execute_batch("PRAGMA foreign_keys=OFF")?;
        let tx = state.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        verify_known(&tx, 1, g)?;
        let prior: String = tx.query_row(
            "SELECT schema_shape_fingerprint FROM shared_state_schema_identity",
            [],
            |r| r.get(0),
        )?;
        replace_attachment_table(&tx, 1, SQL[1])?;
        if prior == PREVIOUS_STATE {
            tx.execute_batch(&SQL[1][previous_state_sql().len()..])?;
            tx.execute("INSERT INTO workbench_merge_status SELECT type,entity_id,json_array_length(CAST(conflicts AS TEXT)) FROM sync_entity_clock WHERE domain='platform' AND type IN ('workspace','user-preferences')",[])?;
            verify_merge_projection(&tx)?;
        }
        require(tx.execute("UPDATE shared_state_schema_identity SET schema_shape_fingerprint=? WHERE schema_shape_fingerprint=?", [STATE,&prior])? == 1, BAD)?;
        verify(&tx, 1, g)?;
        tx.commit()?;
        state.execute_batch("PRAGMA foreign_keys=ON")?;
    }
    if upgrade_runtime {
        let tx = runtime.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        verify_known(&tx, 3, g)?;
        if digest(canonical(&shape(&tx)?)?) == BOUNDED_RUNTIME {
            replace_attachment_table(&tx, 3, SQL[3])?;
        }
        if digest(canonical(&shape(&tx)?)?) != BLOCK_RUNTIME {
            migrate_uploads(&tx)?;
        }
        tx.execute_batch(&SQL[3][block_runtime_sql().len()..])?;
        verify(&tx, 3, g)?;
        tx.commit()?;
    }
    if upgrade_index {
        let tx = index.transaction()?;
        require(tx.execute("UPDATE index_metadata SET source_shape_fingerprint=? WHERE source_shape_fingerprint IN (?,?)", [STATE, PREVIOUS_STATE,BOUNDED_STATE])? == 1, BAD)?;
        tx.execute("UPDATE domain_search_metadata SET source_shape_fingerprint=? WHERE source_state_database_id=? AND source_shape_fingerprint IN (?,?)", params![STATE,g.state_id,PREVIOUS_STATE,BOUNDED_STATE])?;
        verify(&tx, 2, g)?;
        tx.commit()?;
    }
    Ok(())
}
