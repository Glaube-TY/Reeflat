use super::*;
#[cfg(test)]
use database::rows;
use database::verify_known as verify;
const HEADER: &[u8] = b"reeflat-workspace\0";
pub(super) fn state_admission(
    path: &Path,
    g: &Generation,
    secrets: &dyn SecretProtector,
) -> Result<()> {
    let dir = g.directory(path);
    let scope = format!(
        "reeflat-workspace-state-admission:1:{}:{}:{}:{}",
        database::STATE,
        g.core_id,
        g.state_id,
        g.device_id
    );
    let mut images = String::new();
    for role in ["core", "state"] {
        let wal = dir.join(format!("{role}.sqlite-wal"));
        if present(&wal)? && wal.metadata()?.len() > 0 {
            return Ok(());
        }
        images.push_str(&hash_file(&dir.join(format!("{role}.sqlite")))?.1)
    }
    let seal = secrets.protect(&scope, images.as_bytes())?;
    require(!seal.is_empty() && seal.len() <= 4096, GROUP)?;
    replace(
        &path.join("files/.platform/state-admission.seal"),
        &[HEADER, &seal].concat(),
    )
}
pub(super) const CLEAN: &str = "files/.platform/clean-admission.seal";
pub(super) fn layout(path: &Path, g: &Generation) -> Result<()> {
    let marker = read(&path.join(FLOOR), 256).map_err(|_| GROUP)?;
    require(marker.is_empty() || marker == FORMAT.as_bytes(), GROUP)?;
    for name in [
        "database/format-3",
        ".reeflat-creating",
        "files/.platform/transfers/space-join-previous",
    ] {
        require(!present(&path.join(name))?, GROUP)?
    }
    for role in ROLES {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            require(
                !present(&path.join(format!("database/{role}.sqlite{suffix}")))?,
                GROUP,
            )?
        }
    }
    for dir in REQUIRED_DIRS {
        let folder = path.join(dir);
        if matches!(dir, "plugins" | "themes") && !present(&folder)? {
            continue;
        }
        Pin::new(&folder)?;
    }
    Pin::new(&g.directory(path))?;
    for name in [CLEAN, "files/.platform/state-admission.seal"] {
        if present(&path.join(name))? {
            let encoded = read(&path.join(name), 4096 + HEADER.len() as u64)?;
            require(
                encoded.starts_with(HEADER) && encoded.len() > HEADER.len(),
                GROUP,
            )?;
        }
    }
    Ok(())
}
fn checksum(bytes: &[u8], big: bool, mut sum: [u32; 2]) -> [u32; 2] {
    for pair in bytes.as_chunks::<8>().0 {
        for i in 0..2 {
            let word = pair[i * 4..i * 4 + 4].try_into().unwrap();
            let n = if big {
                u32::from_be_bytes(word)
            } else {
                u32::from_le_bytes(word)
            };
            sum[i] = sum[i].wrapping_add(n).wrapping_add(sum[1 - i])
        }
    }
    sum
}
fn be(bytes: &[u8], i: usize) -> u32 {
    u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap())
}
fn native(bytes: &[u8], i: usize) -> u32 {
    u32::from_ne_bytes(bytes[i..i + 4].try_into().unwrap())
}
fn wal_index(index: &[u8], header: &[u8], page: u32) -> bool {
    if index.len() != 96 || index[..48] != index[48..] {
        return false;
    }
    let size = u16::from_ne_bytes(index[14..16].try_into().unwrap());
    native(index, 0) == 3007000
        && index[12] == 1
        && index[13] == header[3] & 1
        && page == if size == 1 { 65536 } else { u32::from(size) }
        && index[32..40] == header[16..24]
        && checksum(&index[..40], cfg!(target_endian = "big"), [0, 0])
            == [native(index, 40), native(index, 44)]
}
pub(super) fn validate_wal(mut input: impl Read, size: u64, index: &[u8]) -> Result<()> {
    if size == 0 {
        return Ok(());
    }
    require(size >= 32, BAD)?;
    let mut header = [0; 32];
    input.read_exact(&mut header)?;
    let magic = be(&header, 0);
    let page = be(&header, 8);
    let stride = page as u64 + 24;
    require(
        matches!(magic, 0x377f0682 | 0x377f0683)
            && be(&header, 4) == 3007000
            && (512..=65536).contains(&page)
            && page.is_power_of_two()
            && (size - 32).is_multiple_of(stride),
        BAD,
    )?;
    let big = magic & 1 != 0;
    let mut sum = checksum(&header[..24], big, [0, 0]);
    require(sum == [be(&header, 24), be(&header, 28)], BAD)?;
    let valid = wal_index(index, &header, page);
    let empty = valid && native(index, 16) == 0 && native(index, 20) > 0;
    let mut index_commit_seen = !valid || native(index, 16) == 0;
    let (mut committed, mut checked, mut damaged, mut unsealed) = (false, false, false, false);
    let mut stale: Option<[u8; 8]> = None;
    let mut frame = vec![0; stride as usize];
    for pos in 1..=(size - 32) / stride {
        input.read_exact(&mut frame)?;
        let number = be(&frame, 0);
        let pages = be(&frame, 4);
        require(number != 0, BAD)?;
        if frame[8..16] != header[16..24] {
            require(committed || checked || empty, BAD)?;
            if empty && stale.is_none() && number > 1 && frame[4..24] == [0; 20] {
                unsealed = true;
                continue;
            }
            let recent = stale.as_ref().map_or(&header[16..24], |v| v.as_slice());
            if recent != &frame[8..16] {
                let age = be(recent, 0).wrapping_sub(be(&frame, 8));
                require(
                    age > 0 && age < 1 << 31 && recent[4..] != frame[12..16],
                    BAD,
                )?;
                stale = Some(frame[8..16].try_into().unwrap())
            }
            continue;
        }
        require(
            stale.is_none() && !unsealed && (!empty || pages == 0 && number != 1),
            BAD,
        )?;
        if !damaged {
            sum = checksum(&frame[24..], big, checksum(&frame[..8], big, sum));
            damaged = sum != [be(&frame, 16), be(&frame, 20)]
        }
        if damaged {
            require((checked || empty) && pages == 0, BAD)?;
            continue;
        }
        committed = pages != 0;
        if committed {
            checked = valid
                && pos == native(index, 16) as u64
                && pages == native(index, 20)
                && sum == [native(index, 24), native(index, 28)];
            index_commit_seen |= checked;
        }
    }
    require(index_commit_seen, BAD)
}
pub(super) fn hash_file(path: &Path) -> Result<(u64, String)> {
    hash_input(&mut open_file(path)?)
}
pub(super) fn hash_input(file: &mut File) -> Result<(u64, String)> {
    let before = file.metadata()?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = vec![0; before.len().clamp(1, 256 << 10) as usize];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let sum = attachments::hex_digest(hash);
    let size = std::io::Seek::stream_position(file)?;
    require(
        size == before.len() && before.modified()? == file.metadata()?.modified()?,
        CHANGED,
    )?;
    Ok((size, sum))
}
fn valid_relative(name: &str) -> bool {
    name.split('/').all(leaf)
}
pub(super) fn references(path: &Path, state: &Connection) -> Result<()> {
    use rusqlite::types::ValueRef;
    let mut objects = state.prepare(
        "SELECT f.relative_path,f.content_hash,f.size,p.content FROM file_objects f LEFT JOIN file_payloads p USING(object_id) UNION ALL SELECT '.platform/attachments/'||sha256,sha256,bytes,NULL FROM sparse_objects",
    )?;
    let mut entries = objects.query([])?;
    while let Some(entry) = entries.next()? {
        let relative = entry.get_ref(0)?.as_str().map_err(|_| BAD)?;
        require(valid_relative(relative), UNSAFE)?;
        let (bytes, hash) = match entry.get_ref(3)? {
            ValueRef::Blob(content) => (content.len() as u64, digest(content)),
            ValueRef::Null => hash_file(&path.join("files").join(relative))?,
            _ => return Err(BAD),
        };
        require(
            entry.get::<_, u64>(2)? == bytes
                && entry.get_ref(1)?.as_str().map_err(|_| BAD)? == hash,
            BAD,
        )?;
    }
    Ok(())
}
pub(super) fn receipt(source: &str) -> Result<Value> {
    require(source.len() <= 8192, BAD)?;
    let v = wire::decode_value(source.as_bytes()).map_err(|_| BAD)?;
    let keys = ["outcome", "revisions", "workspace", "preferences", "error"];
    require(
        keys.iter().all(|k| v.get(k).is_some())
            && v.as_object()
                .is_some_and(|m| m.len() == 5 + usize::from(!v["fileVersion"].is_null()))
            && canonical(&v)? == source,
        BAD,
    )?;
    let count = ["workspace", "revisions", "preferences", "fileVersion"]
        .iter()
        .filter(|k| !v[**k].is_null())
        .count();
    if v["outcome"] == "confirmed" {
        require(count == 1 && v["error"].is_null(), BAD)?;
        if !v["revisions"].is_null() {
            require(
                v["revisions"].as_array().is_some_and(|a| {
                    (1..=32).contains(&a.len())
                        && a.iter()
                            .all(|n| n.as_i64().is_some_and(|x| (1..=wire::SAFE).contains(&x)))
                }),
                BAD,
            )?
        }
        if !v["workspace"].is_null() {
            let w = &v["workspace"];
            let ws = w["workspaceId"].as_str().ok_or(BAD)?;
            let panel = w["panelId"].as_str().ok_or(BAD)?;
            require(
                w.as_object().is_some_and(|m| m.len() == 3)
                    && w["state"].as_str().is_some_and(valid_digest)
                    && (ws.is_empty() || is_id(ws))
                    && (panel.is_empty() || is_id(panel) && !ws.is_empty()),
                BAD,
            )?
        }
        if !v["preferences"].is_null() {
            require(
                service::valid_preferences(&v["preferences"]) && v["preferences"]["revision"] != 0,
                BAD,
            )?
        }
        if !v["fileVersion"].is_null() {
            let file = &v["fileVersion"];
            let control = &file["control"];
            require(
                file["created"]
                    .as_i64()
                    .is_some_and(|n| (0..=253402300799).contains(&n))
                    && (file["previous"].is_null() || file["previous"].as_str().is_some_and(is_id))
                    && ["RequestID", "VersionID", "FileID"]
                        .iter()
                        .all(|k| control[*k].as_str().is_some_and(is_id)),
                BAD,
            )?
        }
    } else {
        require(
            count == 0
                && v["outcome"] == "rejected"
                && matches!(
                    v["error"].as_str(),
                    Some(
                        "invalid_argument"
                            | "not_found"
                            | "conflict"
                            | "forbidden"
                            | "capability_unavailable"
                            | "body_too_large"
                    )
                ),
            BAD,
        )?
    }
    Ok(v)
}
fn validate_domains(db: &Connection) -> Result<()> {
    let mut expected = BTreeSet::from(["platform".to_owned()]);
    let mut declarations =
        db.prepare("SELECT plugin_key,type_key,declaration FROM record_collections")?;
    let mut records = declarations.query([])?;
    while let Some(record) = records.next()? {
        let module: String = record.get(0)?;
        if Root::typed_declaration(
            &module,
            &record.get::<_, String>(1)?,
            &record.get::<_, String>(2)?,
        )? {
            expected.insert(module);
        }
    }
    let mut states =
        db.prepare("SELECT domain_key,context_epoch,revision FROM domain_query_states")?;
    let mut domains = states.query([])?;
    while let Some(domain) = domains.next()? {
        require(
            expected.remove(&domain.get::<_, String>(0)?)
                && is_id(&domain.get::<_, String>(1)?)
                && (0..=wire::SAFE).contains(&domain.get::<_, i64>(2)?),
            BAD,
        )?;
    }
    require(expected.is_empty(), BAD)
}

#[test]
fn query_domains_match_typed_declarations() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE record_collections(plugin_key,type_key,declaration);
        CREATE TABLE domain_query_states(domain_key,context_epoch,revision);",
    )?;
    let epoch = id()?;
    db.execute(
        "INSERT INTO domain_query_states VALUES('platform',?1,0),('organizer',?1,?2)",
        params![epoch, wire::SAFE],
    )?;
    let declaration = json!({"key":"item","idKey":"itemId","fields":{"title":{"type":"text","nullable":false,"minLength":1,"maxLength":64}}});
    db.execute(
        "INSERT INTO record_collections VALUES('organizer','item',?1),('extra','item',?2)",
        params![
            declaration.to_string(),
            json!({"key":"item","open":true}).to_string()
        ],
    )?;
    validate_domains(&db)?;
    for change in [
        "DELETE FROM domain_query_states WHERE domain_key='platform'",
        "DELETE FROM domain_query_states WHERE domain_key='organizer'",
        "INSERT INTO domain_query_states SELECT 'unknown',context_epoch,0 FROM domain_query_states WHERE domain_key='platform'",
        "INSERT INTO domain_query_states SELECT 'extra',context_epoch,0 FROM domain_query_states WHERE domain_key='platform'",
        "UPDATE domain_query_states SET context_epoch='bad' WHERE domain_key='organizer'",
        "UPDATE domain_query_states SET revision=9007199254740992",
        "UPDATE domain_query_states SET revision=-1",
        "UPDATE record_collections SET declaration='{}' WHERE plugin_key='organizer'",
        "UPDATE record_collections SET plugin_key='replication'; UPDATE domain_query_states SET domain_key='replication' WHERE domain_key='organizer'",
        "UPDATE record_collections SET plugin_key='!'; UPDATE domain_query_states SET domain_key='!' WHERE domain_key='organizer'",
    ] {
        let transaction = db.unchecked_transaction()?;
        transaction.execute_batch(change)?;
        assert_eq!(validate_domains(&transaction), Err(BAD), "{change}");
        transaction.rollback()?;
    }
    validate_domains(&db)
}

pub(super) fn closure(path: &Path, db: &Connection, g: &Generation) -> Result<()> {
    validate_domains(db)?;
    let branches = db
        .prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='managed_file_branches'")?
        .exists([])?;
    if branches {
        require(!db.prepare("SELECT 1 FROM managed_file_branches b LEFT JOIN entity_ownerships v ON v.entity_id=b.version_id LEFT JOIN entity_ownerships o ON o.entity_id=b.object_id WHERE v.entity_type_key IS NOT 'managed-file-version' OR v.purged_at IS NOT NULL OR o.entity_type_key IS NOT 'file-object' OR o.purged_at IS NOT NULL OR EXISTS(SELECT 1 FROM managed_file_versions WHERE version_id=b.version_id) OR NOT EXISTS(SELECT 1 FROM managed_file_versions WHERE file_id=b.file_id AND revision=b.revision-1 AND version_id=b.previous_version_id UNION ALL SELECT 1 FROM managed_file_branches WHERE file_id=b.file_id AND revision=b.revision-1 AND version_id=b.previous_version_id) OR NOT EXISTS(SELECT 1 FROM managed_file_versions WHERE file_id=b.file_id AND revision=b.revision AND version_id=b.replaced_by_version_id UNION ALL SELECT 1 FROM managed_file_branches WHERE file_id=b.file_id AND revision=b.revision AND version_id=b.replaced_by_version_id)")?.exists([])?,BAD)?;
    }
    for query in [
        "SELECT 1 FROM managed_files f WHERE f.revision<1 OR NOT EXISTS(SELECT 1 FROM managed_file_versions v WHERE v.file_id=f.file_id AND v.revision=f.revision AND v.created_at=f.updated_at AND f.deleted_at IS CASE WHEN v.content_deleted THEN v.created_at ELSE NULL END) OR EXISTS(SELECT 1 FROM managed_file_versions v WHERE v.file_id=f.file_id AND v.revision>f.revision)",
        "SELECT 1 FROM managed_file_versions v LEFT JOIN managed_file_versions p ON v.previous_version_id=p.version_id WHERE (v.revision=1 AND v.previous_version_id IS NOT NULL) OR (v.revision>1 AND ((p.version_id IS NULL AND NOT EXISTS(SELECT 1 FROM entity_ownerships WHERE entity_id=v.previous_version_id AND entity_type_key='managed-file-version' AND purged_at IS NOT NULL)) OR (p.version_id IS NOT NULL AND (p.file_id!=v.file_id OR p.revision!=v.revision-1 OR p.created_at>v.created_at))))",
        "SELECT 1 FROM workspace_panels p LEFT JOIN workspaces w USING(workspace_id) WHERE w.workspace_id IS NULL OR (w.deleted_at IS NOT NULL AND p.deleted_at IS NULL)",
        "SELECT 1 FROM managed_file_versions v LEFT JOIN file_objects o USING(object_id) WHERE v.content_deleted=0 AND (o.object_id IS NULL OR length(v.request_digest)!=64)",
        "SELECT 1 FROM sparse_receipts r LEFT JOIN sparse_records s ON s.entity_id=r.entity WHERE r.revision<1 OR length(r.digest)!=64 OR (NOT EXISTS (SELECT 1 FROM sparse_journal j WHERE j.request=r.request AND j.id=r.digest AND j.pending=0 AND j.isolation='') AND (s.entity_id IS NULL OR r.revision>s.revision))",
        "SELECT 1 FROM sparse_history h JOIN sparse_records s ON s.entity_id=h.entity WHERE h.revision>s.revision OR h.revision<1",
        "SELECT 1 FROM sparse_journal WHERE NOT json_valid(envelope) OR (pending=0 AND isolation='' AND NOT EXISTS (SELECT 1 FROM sparse_receipts r WHERE r.request=sparse_journal.request AND r.digest=sparse_journal.id))",
    ] {
        require(!db.prepare(query)?.exists([])?, BAD)?
    }
    for (table, column, kind) in [
        ("managed_files", "file_id", "managed-file"),
        (
            "managed_file_versions",
            "version_id",
            "managed-file-version",
        ),
        ("file_objects", "object_id", "file-object"),
        ("workspace_panels", "panel_id", "workspace-panel"),
        ("workspaces", "workspace_id", "workspace"),
    ] {
        database::visit_rows(
            db,
            &format!(
                "SELECT a.{column} AS id,b.entity_type_key AS kind FROM {table} a LEFT JOIN entity_ownerships b ON a.{column}=b.entity_id"
            ),
            |row| {
                require(
                    row["id"].as_str().is_some_and(is_id) && row["kind"] == kind,
                    BAD,
                )
            },
        )?;
    }
    database::visit_rows(db, "SELECT * FROM local_command_receipts", |row| {
        let result = receipt(row["result_json"].as_str().ok_or(BAD)?)?;
        require(
            row["device_id"] == g.device_id
                && row["request_id"].as_str().is_some_and(is_id)
                && row["owner_domain_key"]
                    .as_str()
                    .is_some_and(reeflat_contract::schema::plugin_key)
                && row["request_fingerprint"]
                    .as_str()
                    .is_some_and(valid_digest)
                && row["created_at"]
                    .as_i64()
                    .is_some_and(|t| (0..=253402300799).contains(&t))
                && matches!(result["outcome"].as_str(), Some("confirmed" | "rejected")),
            BAD,
        )?;
        if let Some(control) = result["fileVersion"]["control"].as_object() {
            let request = row["request_id"].as_str().ok_or(BAD)?;
            let file = control.get("FileID").and_then(Value::as_str).ok_or(BAD)?;
            let version = control
                .get("VersionID")
                .and_then(Value::as_str)
                .ok_or(BAD)?;
            let object = control.get("ObjectID").and_then(Value::as_str).ok_or(BAD)?;
            require(control.get("RequestID") == Some(&row["request_id"]), BAD)?;
            let archived=branches && db.prepare("SELECT 1 FROM managed_file_branches WHERE request_id=? AND file_id=? AND version_id=? AND object_id=?")?.exists(params![request,file,version,object])?;
            if !archived && !db.prepare("SELECT 1 FROM managed_file_versions WHERE request_id=?1 AND file_id=?2 AND version_id=?3 AND object_id=?4 UNION ALL SELECT 1 FROM entity_ownerships v JOIN entity_ownerships o ON o.entity_id=?4 WHERE v.entity_id=?3 AND v.entity_type_key='managed-file-version' AND o.entity_type_key='file-object' AND v.purged_at IS NOT NULL AND o.purged_at IS NOT NULL AND EXISTS(SELECT 1 FROM managed_files WHERE file_id=?2)")?.exists(params![request,file,version,object])? {
                let sha = control.get("ContentHash").and_then(Value::as_str).ok_or(BAD)?;
                let size = control.get("Size").and_then(Value::as_u64).ok_or(BAD)?;
                require(valid_digest(sha) && db.prepare(
                    "SELECT 1 FROM sync_outbox q JOIN hub_sync_receipts r USING(request_id,server_seq,body_sha256)
                     JOIN sync_entity_clock v ON v.domain='platform' AND v.type='managed-file-version' AND v.entity_id=?3
                     JOIN sync_entity_clock o ON o.domain='platform' AND o.type='file-object' AND o.entity_id=?4
                     WHERE q.request_id=?1 AND q.status='terminal' AND r.writer_id=?5
                       AND json_extract(CAST(r.result AS TEXT),'$.results[0].state')='conflict'
                       AND json_extract(CAST(v.fields AS TEXT),'$.requestId.value')=?1
                       AND json_extract(CAST(v.fields AS TEXT),'$.fileId.value')=?2
                       AND json_extract(CAST(v.fields AS TEXT),'$.objectId.value')=?4
                       AND json_extract(CAST(o.fields AS TEXT),'$.contentHash.value')=?6
                       AND EXISTS(SELECT 1 FROM managed_files WHERE file_id=?2)"
                )?.exists(params![request,file,version,object,g.device_id,sha])? && hash_file(&resolve_object(path,path.join("files/.platform/transfers").join(sha),sha)?)?==(size,sha.to_owned()),BAD)?;
            }
        }
        Ok(())
    })?;
    references(path, db)
}
fn runtime(db: &Connection) -> Result<()> {
    require(!db.prepare("SELECT 1 FROM editor_recovery_drafts WHERE NOT json_valid(payload_json) OR length(CAST(payload_json AS BLOB))!=payload_bytes")?.exists([])?,BAD)?;
    require(
        !db.prepare("SELECT 1 FROM scheduled_jobs")?.exists([])?,
        BAD,
    )?;
    database::visit_rows(
        db,
        "SELECT descriptor,descriptor_hash,byte_count FROM plugin_file_projections",
        |row| {
            let body = row["descriptor"].as_str().ok_or(BAD)?;
            require(
                row["descriptor_hash"] == digest(body)
                    && row["byte_count"] == body.len()
                    && wire::decode_value(body.as_bytes()).is_ok(),
                BAD,
            )
        },
    )?;
    let mut stmt=db.prepare("SELECT installation_id,module_key,content_hash,body FROM plugin_file_write_intents LIMIT 4097")?;
    let mut inputs = stmt.query([])?;
    let mut count = 0;
    let mut size = 0;
    let mut owners = BTreeMap::new();
    while let Some(row) = inputs.next()? {
        let owner: String = row.get(0)?;
        let module: String = row.get(1)?;
        let body = row.get_ref(3)?.as_blob().map_err(|_| BAD)?;
        require(
            is_id(&owner)
                && reeflat_contract::schema::plugin_key(&module)
                && row.get::<_, String>(2)? == digest(body),
            BAD,
        )?;
        let items = owners.entry((owner, module)).or_insert(0);
        *items += 1;
        count += 1;
        size += body.len();
        require(count <= 4096 && *items <= 128 && size <= 40 << 20, BAD)?
    }
    records::validate_scoped_inputs(db)?;
    service::validate_intents(db)
}
struct InspectionFile {
    source: PathBuf,
    name: String,
    key: Identity,
    size: u64,
    modified: SystemTime,
}

impl InspectionFile {
    fn check(&self, file: &File) -> Result<()> {
        let metadata = file.metadata()?;
        require(
            identity(file)? == self.key
                && file_id(&self.source)? == self.key
                && metadata.len() == self.size
                && metadata.modified()? == self.modified,
            CHANGED,
        )
    }
}

struct Inspection {
    bytes: u64,
    images: Vec<InspectionFile>,
    absent: Vec<PathBuf>,
    missing: bool,
}

const NO_SPACE: Error = Error("insufficient_storage");
const NO_CHECKPOINT: rusqlite::config::DbConfig =
    rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE;

fn wal_index_bytes(mut file: File, size: u64) -> Result<u64> {
    const HEADER_SLOTS: u64 = 136 / 4;
    const FRAMES_PER_BLOCK: u64 = 4096;
    const BLOCK_BYTES: u64 = 32768;
    require(size >= 32, BAD)?;
    let mut header = [0; 12];
    file.read_exact(&mut header)?;
    let page = be(&header, 8);
    require((512..=65536).contains(&page) && page.is_power_of_two(), BAD)?;
    let frames = (size - 32) / (u64::from(page) + 24);
    Ok((frames + HEADER_SLOTS).div_ceil(FRAMES_PER_BLOCK) * BLOCK_BYTES)
}

impl Inspection {
    fn capture(dir: &Path, rebuild: bool) -> Result<Self> {
        let missing = !present(&dir.join("index.sqlite"))?;
        require(!missing || rebuild, BAD)?;
        let mut bytes: u64 = if missing { 4 << 20 } else { 1 << 20 };
        let mut images = vec![];
        let mut absent = vec![];
        for role in ROLES {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let name = format!("{role}.sqlite{suffix}");
                let source = dir.join(&name);
                if !present(&source)? {
                    require(!suffix.is_empty() || role == "index" && missing, BAD)?;
                    absent.push(source);
                    continue;
                }
                require(
                    suffix != "-journal"
                        && (suffix.is_empty() || rebuild && !missing)
                        && !(missing && role == "index"),
                    BAD,
                )?;
                let file = open_file(&source)?;
                let key = identity(&file)?;
                let metadata = file.metadata()?;
                let size = metadata.len();
                bytes = bytes.checked_add(size).ok_or(NO_SPACE)?;
                if suffix == "-wal" && size != 0 {
                    bytes = bytes
                        .checked_add(wal_index_bytes(file, size)?)
                        .ok_or(NO_SPACE)?;
                }
                images.push(InspectionFile {
                    source,
                    name: if suffix == "-shm" {
                        format!("{role}.index")
                    } else {
                        name
                    },
                    key,
                    size,
                    modified: metadata.modified()?,
                });
            }
        }
        Ok(Self {
            bytes,
            images,
            absent,
            missing,
        })
    }
}

pub(super) fn inspection_bytes(dir: &Path) -> Result<u64> {
    Ok(Inspection::capture(dir, true)?.bytes)
}

pub(super) fn inspect(path: &Path, g: &Generation, rebuild: bool) -> Result<()> {
    let scratch = path.join("files/.platform/recovery");
    let available = snapshots::available(&scratch)?.1;
    inspect_with_space(path, g, rebuild, &scratch, available)
}

fn inspect_with_space(
    path: &Path,
    g: &Generation,
    rebuild: bool,
    scratch: &Path,
    available: u64,
) -> Result<()> {
    let dir = g.directory(path);
    let pin = Pin::new(&dir)?;
    let plan = Inspection::capture(&dir, rebuild)?;
    require(available >= plan.bytes, NO_SPACE)?;
    let stage = Staging::new(scratch)?;
    let copy = &stage.path;
    let copy_pin = Pin::new(copy)?;
    let mut proofs = vec![];
    for image in &plan.images {
        let mut input = open_file(&image.source)?;
        image.check(&input)?;
        let target = copy.join(&image.name);
        let mut dest = File::create_new(&target)?;
        require(
            std::io::copy(&mut (&mut input).take(image.size + 1), &mut dest)? == image.size,
            CHANGED,
        )?;
        dest.sync_all()?;
        image.check(&input)?;
        proofs.push((image, hash_file(&target)?));
    }
    let recheck = || -> Result<()> {
        copy_pin.verify()?;
        pin.verify()?;
        for (image, hash) in &proofs {
            let mut file = open_file(&image.source)?;
            image.check(&file)?;
            require(hash_input(&mut file)? == *hash, CHANGED)?;
            image.check(&file)?;
        }
        for source in &plan.absent {
            require(!present(source)?, CHANGED)?
        }
        pin.verify()
    };
    recheck()?;
    for i in [0, 1, 3, 2] {
        let role = ROLES[i];
        let wal = copy.join(format!("{role}.sqlite-wal"));
        if present(&wal)? {
            let mut header = vec![];
            let shm = copy.join(format!("{role}.index"));
            if present(&shm)? {
                open_file(&shm)?.take(96).read_to_end(&mut header)?;
            }
            let input = open_file(&wal)?;
            let size = input.metadata()?.len();
            validate_wal(
                std::io::BufReader::with_capacity(256 << 10, input),
                size,
                &header,
            )?;
        }
        let build = plan.missing && i == 2;
        let db = database::connect(copy, i, build)?;
        if build {
            database::index(&db, g, now())?;
            db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
            require(!present(&wal)? || wal.metadata()?.len() == 0, BAD)?;
        } else {
            require(db.set_db_config(NO_CHECKPOINT, true)?, BAD)?;
        }
        verify_store(path, &db, i, g)?;
    }
    recheck()?;
    if plan.missing {
        move_private(&copy.join("index.sqlite"), &dir.join("index.sqlite"))?;
        pin.sync()?
    }
    Ok(())
}

pub(super) fn verify_store(path: &Path, db: &Connection, i: usize, g: &Generation) -> Result<()> {
    verify(db, i, g)?;
    if i == 1 {
        closure(path, db, g)?
    }
    if i == 3 {
        runtime(db)?;
        document_stages(path, db, g, false)?;
    }
    Ok(())
}
pub(super) fn document_stages(
    path: &Path,
    db: &Connection,
    g: &Generation,
    verify_bytes: bool,
) -> Result<()> {
    if db
        .prepare("SELECT 1 FROM sqlite_schema WHERE name='document_stages'")?
        .exists([])?
    {
        let mut pending=db.prepare("SELECT request_id,installation_id,module_key,file_id,object_id,state,state_hash FROM document_stages")?;
        let mut cursor = pending.query([])?;
        while let Some(row) = cursor.next()? {
            let text = row.get::<_, String>(5)?;
            require(digest(&text) == row.get::<_, String>(6)?, BAD)?;
            let state: Value = serde_json::from_str(&text)?;
            let object = row.get::<_, String>(4)?;
            let owner = row.get::<_, String>(2)?;
            let control = &state["control"];
            require(
                is_id(&object)
                    && leaf(&owner)
                    && is_id(&row.get::<_, String>(1)?)
                    && control["ObjectID"] == object
                    && control["ModuleKey"] == owner
                    && control["RequestID"] == row.get::<_, String>(0)?
                    && control["FileID"] == row.get::<_, String>(3)?
                    && state["generation"] == g.generation,
                BAD,
            )?;
            let mut source = path.join("files/.platform/document-staging").join(&object);
            if state["intent"] == true && !present(&source)? {
                source = path
                    .join("files")
                    .join(owner)
                    .join(".reeflat/versions")
                    .join(object);
            }
            let confirmed = state["received"].as_u64().ok_or(BAD)?;
            require(
                open_file(&source)?.metadata()?.len() >= confirmed
                    && confirmed <= i64::MAX as u64
                    && control["Size"] == confirmed
                    && control["ContentHash"].as_str().is_some_and(valid_digest),
                BAD,
            )?;
            if verify_bytes {
                let mut original = open_file(&source)?;
                let mut limited = (&mut original).take(confirmed);
                let hash = reeflat_contract::sha256(&mut limited).map_err(|_| BAD)?;
                require(
                    limited.limit() == 0
                        && hash == control["ContentHash"]
                        && file_id(&source)? == identity(&original)?,
                    BAD,
                )?;
            }
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Clean {
    #[serde(rename = "CoreID")]
    core_id: String,
    #[serde(rename = "StateID")]
    state_id: String,
    #[serde(rename = "SpaceID")]
    space_id: String,
    #[serde(rename = "DeviceID")]
    device_id: String,
    digests: Vec<String>,
    modified: Vec<i64>,
    manifest: String,
    original: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    snapshot_pending: bool,
}
fn scope_with_state(
    path: &Path,
    state_schema: &str,
    index_schema: &str,
    runtime_schema: &str,
) -> String {
    format!(
        "reeflat-workspace-clean-admission:1:{}:{}",
        digest(path.to_string_lossy().as_bytes()),
        digest(
            [
                env!("CARGO_PKG_VERSION"),
                include_str!("core.sql"),
                state_schema,
                index_schema,
                runtime_schema
            ]
            .concat()
        )
    )
}

fn scope(path: &Path, previous: bool) -> String {
    scope_with_state(
        path,
        include_str!("state.sql"),
        if previous {
            database::previous_index_sql()
        } else {
            include_str!("index.sql")
        },
        include_str!("runtime.sql"),
    )
}

#[cfg(test)]
mod capacity;
#[cfg(test)]
mod scale;

fn clean_proof(path: &Path, secrets: &dyn SecretProtector, sealed: &[u8]) -> Result<Clean> {
    let raw = secrets
        .unprotect(&scope(path, false), sealed)
        .or_else(|_| secrets.unprotect(&scope(path, true), sealed))
        .or_else(|_| {
            secrets.unprotect(
                &scope_with_state(
                    path,
                    include_str!("state.sql"),
                    include_str!("index.sql"),
                    database::block_runtime_sql(),
                ),
                sealed,
            )
        })
        .or_else(|_| {
            let runtime = database::previous_runtime_sql();
            let previous = |index: &str| {
                secrets.unprotect(
                    &scope_with_state(path, include_str!("state.sql"), index, &runtime),
                    sealed,
                )
            };
            previous(include_str!("index.sql"))
                .or_else(|_| previous(database::previous_index_sql()))
        })
        .or_else(|_| {
            let runtime = database::bounded_schema(&database::previous_runtime_sql());
            let legacy = |state: &str| {
                secrets.unprotect(
                    &scope_with_state(
                        path,
                        &database::bounded_schema(state),
                        database::previous_index_sql(),
                        &runtime,
                    ),
                    sealed,
                )
            };
            legacy(include_str!("state.sql")).or_else(|_| legacy(database::previous_state_sql()))
        })?;
    wire::decode(&raw).map_err(|_| GROUP)
}
fn clean(path: &Path, g: &Generation, raw: &[u8]) -> Result<Clean> {
    let mut proof = Clean {
        core_id: g.core_id.clone(),
        state_id: g.state_id.clone(),
        space_id: g.space_id.clone(),
        device_id: g.device_id.clone(),
        digests: vec![],
        modified: vec![],
        manifest: digest(raw),
        original: STANDARD.encode(raw),
        snapshot_pending: false,
    };
    for role in ROLES {
        let file = g.directory(path).join(format!("{role}.sqlite"));
        proof.digests.push(hash_file(&file)?.1);
        proof.modified.push(
            file.metadata()?
                .modified()?
                .duration_since(UNIX_EPOCH)
                .map_err(|_| BAD)?
                .as_nanos() as i64,
        )
    }
    Ok(proof)
}
impl Stores {
    pub(super) fn save_clean(&mut self) -> Result<()> {
        self.check()?;
        for db in &self.db {
            let busy: i64 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
            require(busy == 0, CONFLICT)?
        }
        save_proof(
            &self.path,
            &self.g,
            self.secrets.as_ref(),
            self.rotation.saved != self.rotation.writes,
            false,
        )
    }
}
fn save_proof(
    path: &Path,
    g: &Generation,
    secrets: &dyn SecretProtector,
    pending: bool,
    previous: bool,
) -> Result<()> {
    let mut proof = clean(path, g, &read(&path.join("reeflat.json"), 4096)?)?;
    proof.snapshot_pending = pending;
    let seal = secrets.protect(&scope(path, previous), &encode(&proof)?)?;
    require(!seal.is_empty() && seal.len() <= 4096, GROUP)?;
    replace(&path.join(CLEAN), &[HEADER, &seal].concat())
}
pub fn prepare_previous_index(
    path: &Path,
    expected: &Generation,
    secrets: &dyn SecretProtector,
) -> Result<()> {
    destination(path)?;
    let pin = Pin::new(path)?;
    let _lease = lock(&path.join(".kernel.lock"), false)?;
    let g = Generation::decode(&read(&path.join("reeflat.json"), 4096)?, secrets)?;
    require(g == *expected, GROUP)?;
    let _device = device_lock(&digest(format!("{}\n{}", g.space_id, g.device_id)))?;
    layout(path, &g)?;
    inspect(path, &g, false)?;
    let pending = snapshot_pending(path, &g, secrets);
    let dir = g.directory(path);
    for role in [0, 1, 3] {
        let db = database::connect(&dir, role, false)?;
        database::verify(&db, role, &g)?;
        require(
            db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                r.get::<_, i64>(0)
            })? == 0,
            CONFLICT,
        )?;
    }
    pin.verify()?;
    database::publish_index(&dir, &g, database::connect(&dir, 2, false)?, true)?;
    save_proof(path, &g, secrets, pending, true)
}
pub(super) fn snapshot_pending(path: &Path, g: &Generation, secrets: &dyn SecretProtector) -> bool {
    let check = || -> Result<bool> {
        let encoded = read(&path.join(CLEAN), 4096 + HEADER.len() as u64)?;
        let sealed = encoded.strip_prefix(HEADER).ok_or(GROUP)?;
        let proof = clean_proof(path, secrets, sealed)?;
        if proof.snapshot_pending
            || proof.space_id != g.space_id
            || proof.device_id != g.device_id
            || ROLES.iter().any(|role| {
                g.directory(path)
                    .join(format!("{role}.sqlite-wal"))
                    .exists()
            })
        {
            return Ok(true);
        }
        let actual = clean(path, g, &read(&path.join("reeflat.json"), 4096)?)?;
        Ok(proof.manifest != actual.manifest
            || proof.digests != actual.digests
            || proof.modified != actual.modified)
    };
    check().unwrap_or(true)
}
pub(super) fn recover_manifest(
    path: &Path,
    intent: &Intent<'_>,
    secrets: &dyn SecretProtector,
) -> Result<Vec<u8>> {
    let Intent::Select { confirm, expected } = intent else {
        return Err(GROUP);
    };
    let _lease = lock(&path.join(".kernel.lock"), false)?;
    for name in [
        "space-join.pending",
        "space-join-stage",
        "space-join-previous",
    ] {
        require(
            !present(&path.join("files/.platform/transfers").join(name))?,
            GROUP,
        )?
    }
    let encoded = read(&path.join(CLEAN), 4096 + HEADER.len() as u64).map_err(|_| GROUP)?;
    let sealed = encoded.strip_prefix(HEADER).ok_or(GROUP)?;
    let proof = clean_proof(path, secrets, sealed).map_err(|_| GROUP)?;
    let raw = STANDARD.decode(&proof.original).map_err(|_| GROUP)?;
    let g = Generation::decode(&raw, secrets)?;
    layout(path, &g)?;
    let verified = || -> Result<()> {
        let actual = clean(path, &g, &raw)?;
        require(
            proof.digests == actual.digests
                && proof.modified == actual.modified
                && proof.manifest == actual.manifest
                && proof.space_id == g.space_id
                && proof.core_id == g.core_id
                && proof.device_id == g.device_id
                && proof.state_id == g.state_id
                && (expected.is_empty() || *expected == g.space_id),
            GROUP,
        )
    };
    verified()?;
    inspect(path, &g, false)?;
    require(confirm("restore_manifest"), CONFIRM)?;
    verified()?;
    write_new(&path.join("reeflat.json"), &raw)?;
    Ok(raw)
}
