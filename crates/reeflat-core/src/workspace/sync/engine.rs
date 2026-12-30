use super::*;
use std::time::Instant;
mod difference;
mod gaps;
mod history;
pub(in crate::workspace) use history::{HistoryRecord, accept_bucket_batch, accept_history};
mod windows;
pub(in crate::workspace) use windows::{FileProof, proof};
pub(crate) use windows::{part_size, read_part, relocate_object};
mod hub;
mod maintenance;
use maintenance::*;
mod generation;
mod local_commit;
pub(super) mod managed;
pub use generation::Anchor;
pub(in crate::workspace) use generation::checkpoint;
pub(crate) use generation::fence;
pub use hub::*;
use reeflat_contract::schema::plugin_key;
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Dependency {
    pub key: String,
    pub write: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub head: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readers: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Transaction {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub member_generation: String,
    pub id: String,
    pub space_id: String,
    pub epoch: String,
    pub writer_id: String,
    pub request_id: String,
    pub dependencies: Vec<Dependency>,
    pub public_key: String,
    pub signature: Option<String>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Blob {
    pub sha256: String,
    pub bytes: Sequence,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldChange {
    pub value: Value,
    pub base: Option<(Sequence, u16, String)>,
    pub clock: (Sequence, u16),
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Change {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch: Option<Value>,
    pub domain: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub entity_id: String,
    pub op: String,
    pub base_revision: Option<Sequence>,
    pub fields: BTreeMap<String, FieldChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock: Option<(Sequence, u16)>,
    pub blobs: Vec<Blob>,
}
#[test]
fn managed_delta_uses_projected_owner() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE managed_files(file_id TEXT PRIMARY KEY,module_key TEXT);INSERT INTO managed_files VALUES('file','notes');")?;
    let change: Change = serde_json::from_value(
        json!({"domain":"platform","type":"managed-file","entityId":"file","op":"update","fields":{},"blobs":[]}),
    )?;
    assert_eq!(change.invalidation(&db, "request", 1)?["domain"], "notes");
    Ok(())
}
impl Change {
    pub(super) fn invalidation(
        &self,
        db: &Connection,
        request: &str,
        sequence: i64,
    ) -> Result<Value> {
        let owner = if self.domain == "platform" && self.kind == "managed-file" {
            match self
                .fields
                .get("moduleKey")
                .and_then(|field| field.value.as_str())
            {
                Some(key) => Some(key.to_owned()),
                None => db
                    .query_row(
                        "SELECT module_key FROM managed_files WHERE file_id=?",
                        [&self.entity_id],
                        |row| row.get(0),
                    )
                    .optional()?,
            }
        } else {
            None
        };
        let domain = owner
            .as_deref()
            .filter(|key| plugin_key(key))
            .unwrap_or(&self.domain);
        Ok(
            json!({"type":self.kind,"domain":domain,"entityId":self.entity_id,"requestId":request,"serverSeq":sequence}),
        )
    }
    fn key(&self) -> String {
        format!("{}:{}/{}", self.domain, self.kind, self.entity_id)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Unit {
    pub transaction: Transaction,
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rule: String,
    pub changes: Vec<Change>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_resolution: Option<Value>,
}
impl Unit {
    fn pending_check(&self, change: &Change) -> bool {
        change.domain != "platform"
            && change.domain == self.rule
            && change.op == "upsert"
            && change.base_revision.is_none()
            && change.fields.is_empty()
            && change.patch.is_none()
            && change.blobs.is_empty()
            && self.changes.iter().any(|row| {
                row.domain == change.domain
                    && row
                        .fields
                        .get("reeflatCollectionSchema")
                        .is_some_and(|field| field.value.is_string())
                    && row
                        .fields
                        .values()
                        .any(|field| field.value == change.entity_id)
            })
    }
    fn signed_records(&self) -> bool {
        if self.file_resolution.is_some() && self.changes.iter().any(|c| c.kind == "managed-file") {
            return false;
        }
        let Some(owner) = self
            .changes
            .iter()
            .find(|c| c.domain != "platform")
            .map(|c| c.domain.as_str())
        else {
            return false;
        };
        self.changes.iter().all(|c| {
            if !c.blobs.is_empty() && c.kind != "reeflat-attachments" {
                return false;
            }
            if c.domain == owner {
                return c.base_revision.is_some()
                    || self.pending_check(c)
                    || c.fields
                        .get("reeflatCollectionSchema")
                        .is_some_and(|f| f.value.is_string());
            }
            c.domain == "platform"
                && c.kind == "entity-ownership"
                && c.base_revision.is_none()
                && c.op == "upsert"
                && self
                    .changes
                    .iter()
                    .any(|record| record.domain == owner && record.entity_id == c.entity_id)
        })
    }
    pub fn fingerprint(&self) -> Result<String> {
        let mut u = self.clone();
        u.transaction.id.clear();
        u.transaction.signature = None;
        Ok(digest(
            [b"reeflat-workspace-tx:2\0".as_slice(), &encode(&u)?].concat(),
        ))
    }
    pub(in crate::workspace) fn verify(
        &self,
        space: &str,
        epoch: &str,
        public: &[u8],
    ) -> Result<()> {
        let t = &self.transaction;
        require(
            t.space_id == space
                && t.epoch == epoch
                && is_id(&t.request_id)
                && is_id(&t.writer_id)
                && decode(&t.public_key)? == public
                && t.id == self.fingerprint()?,
            DENY,
        )?;
        verify_signature(
            public,
            t.id.as_bytes(),
            &decode(t.signature.as_deref().ok_or(DENY)?)?,
        )?;
        require(
            (1..=128).contains(&self.changes.len())
                && (self.kind == "entity" && self.changes.len() == 1 && self.rule.is_empty()
                    || self.kind == "transaction" && plugin_key(&self.rule))
                && self.file_resolution.as_ref().is_none_or(|v| {
                    is_id(text(v, "transactionId"))
                        && self.changes.iter().any(|c| {
                            c.entity_id == v["fileId"]
                                && (c.domain == "platform" && c.kind == "managed-file"
                                    || self.changes.len() == 1 && c.kind != "managed-file")
                        })
                }),
            INVALID,
        )?;
        let mut keys = BTreeSet::new();
        for change in &self.changes {
            require(
                plugin_key(&change.domain)
                    && plugin_key(&change.kind)
                    && is_id(&change.entity_id)
                    && keys.insert(change.key())
                    && matches!(change.op.as_str(), "upsert" | "delete" | "restore")
                    && (change.op == "delete") == change.clock.is_some()
                    && (change.op != "delete" || change.fields.is_empty())
                    && change.blobs.len() <= 128
                    && change
                        .blobs
                        .iter()
                        .all(|b| hash_valid(&b.sha256) && b.bytes.0 >= 0),
                INVALID,
            )?;
            for k in change.fields.keys() {
                require(
                    k.len() <= 64
                        && k.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                        && k.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
                    INVALID,
                )?
            }
        }
        let mut previous = "";
        for dep in &t.dependencies {
            require(
                previous < dep.key.as_str()
                    && dep.key.len() <= 512
                    && (dep.head.is_empty() || hash_valid(&dep.head))
                    && (dep.write || dep.readers.is_empty())
                    && dep.readers.windows(2).all(|w| w[0] < w[1])
                    && dep.readers.iter().all(|h| hash_valid(h)),
                INVALID,
            )?;
            previous = &dep.key;
            if dep.write {
                keys.remove(&dep.key);
            }
        }
        require(keys.is_empty(), DENY)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Batch {
    pub epoch: String,
    pub request_id: String,
    pub units: Vec<Unit>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    seq: Sequence,
    writer_id: String,
    request_id: String,
    units: Vec<Committed>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Committed {
    original: Unit,
    kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    rule: String,
    changes: Vec<Value>,
}
#[derive(Default, Clone, Serialize)]
pub struct Measurement {
    pub group: usize,
    pub held_us: u128,
    pub sync_us: u128,
    pub total_us: u128,
    pub next: usize,
}
fn cursor(db: &Connection, space: &str, epoch: &str) -> Result<(i64, i64, i64)> {
    Ok(db.query_row("SELECT visible_seq,floor_seq,last_applied_seq FROM sync_cursor WHERE space_id=? AND epoch=?",[space,epoch],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.unwrap_or_default())
}
fn pull_position(db: &Connection, space: &str, epoch: &str) -> Result<(i64, i64, i64)> {
    Ok(db.query_row(
        "SELECT last_applied_seq,latest_seq,floor_seq FROM sync_cursor WHERE space_id=? AND epoch=?",
        [space, epoch],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).optional()?.unwrap_or_default())
}
fn validate_page(
    db: &Connection,
    space: &str,
    epoch: &str,
    page: &Value,
    retained: Option<i64>,
) -> Result<(i64, Sequence, Sequence)> {
    let latest: Sequence = serde_json::from_value(page["latestSeq"].clone())?;
    let floor: Sequence = serde_json::from_value(page["floorSeq"].clone())?;
    let (after, known, prior_floor) = pull_position(db, space, epoch)?;
    require(
        latest.0 >= known.max(after) && floor.0 >= prior_floor,
        CONFLICT,
    )?;
    require(
        retained.unwrap_or(after) >= floor.0 && floor <= latest,
        MISSING,
    )?;
    Ok((after, latest, floor))
}
fn graph_value(db: &Connection, key: &str) -> Result<Option<Value>> {
    let raw: Option<String> = db
        .prepare_cached(
            "SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?",
        )?
        .query_row([key], |r| r.get(0))
        .optional()?;
    raw.map(|v| serde_json::from_str(&v).map_err(Error::from))
        .transpose()
}
fn save_graph(db: &Connection, key: &str, v: &Value) -> Result<()> {
    db.prepare_cached("INSERT OR REPLACE INTO plugin_metadata VALUES('platform',?,?)")?
        .execute(params![key, serde_json::to_string(v)?])?;
    Ok(())
}
fn transaction(db: &Connection, key: &str) -> Result<Option<Value>> {
    graph_value(db, &format!("v2tx:{key}"))
}
fn head_name(epoch: &str, key: &str) -> String {
    format!("v2head:{epoch}:{key}")
}
fn derived(change: &Change, name: &str) -> bool {
    matches!(name, "updatedAt" | "revision")
        || change.domain == "platform"
            && (name == "updated"
                || change.kind == "workspace" && name == "placement"
                || change.kind == "managed-file" && name == "assetReferences")
}
fn previous(db: &Connection, epoch: &str, key: &str) -> Result<Value> {
    let local=db.prepare_cached("SELECT tx_id,local_order FROM sync_pending WHERE epoch=? AND entity_key=? AND visible IS NOT 'reader' ORDER BY local_order DESC LIMIT 1")?.query_row(params![epoch,key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))).optional()?;
    let (mut head, after) = match local {
        Some((writer, index)) => (json!({"Writer":writer,"Readers":[]}), index),
        None => (
            graph_value(db, &head_name(epoch, key))?.unwrap_or(json!({"Writer":"","Readers":[]})),
            0,
        ),
    };
    let mut readers = serde_json::from_value::<BTreeSet<String>>(head["Readers"].clone())?;
    let mut pending=db.prepare_cached("SELECT tx_id FROM sync_pending WHERE epoch=? AND entity_key=? AND local_order>? AND visible='reader'")?;
    for reader in pending.query_map(params![epoch, key, after], |row| row.get::<_, String>(0))? {
        readers.insert(reader?);
    }
    head["Readers"] = json!(readers);
    Ok(head)
}
fn visible_entity(
    db: &Connection,
    epoch: &str,
    domain: &str,
    kind: &str,
    id: &str,
) -> Result<Value> {
    let key = format!("{domain}:{kind}/{id}");
    if let Some(body)=db.prepare_cached("SELECT visible FROM sync_pending WHERE epoch=? AND entity_key=? AND visible<>'reader' ORDER BY local_order DESC LIMIT 1")?.query_row(params![epoch,key],|r|r.get::<_,String>(0)).optional()? {
        return Ok(serde_json::from_str(&body)?)
    }
    read_entity(db, domain, kind, id)
}
#[cfg(test)]
#[test]
fn pending_projection_uses_the_requested_epoch() -> Result<()> {
    let (_space, _proof, root) = crate::workspace::tests::create()?;
    let stores = root.inner.lock().unwrap();
    let db = &stores.db[1];
    for (epoch, order, revision) in [("first", 1, "2"), ("second", 2, "7")] {
        db.execute(
            "INSERT INTO sync_pending VALUES(?, 'notes:page/sample', 'pending', ?, ?)",
            params![epoch, order, json!({"revision":revision}).to_string()],
        )?;
    }
    for (epoch, revision) in [("first", "2"), ("second", "7"), ("third", "0")] {
        assert_eq!(
            visible_entity(db, epoch, "notes", "page", "sample")?["revision"],
            revision
        );
    }
    Ok(())
}
fn stage_projection(
    db: &Connection,
    unit: &Unit,
    visible: &[Value],
    local: bool,
    pages: &[Dependency],
) -> Result<()> {
    require(visible.len() == unit.changes.len(), BAD)?;
    let t = &unit.transaction;
    let order = db.last_insert_rowid();
    for dependency in t.dependencies.iter().chain(pages).filter(|dep| !dep.write) {
        db.execute(
            "INSERT INTO sync_pending VALUES(?,?,?,?,'reader')",
            params![t.epoch, dependency.key, t.id, order],
        )?;
    }
    for (change, prior) in unit.changes.iter().zip(visible) {
        let body = if local {
            let mut entity = prior.clone();
            let revision: Sequence = serde_json::from_value(entity["revision"].clone())?;
            entity["revision"] = json!(Sequence(revision.0.checked_add(1).ok_or(BAD)?));
            entity["deleted"] = json!(change.op == "delete");
            for (name, field) in &change.fields {
                entity["fields"][name] =
                    json!({"value":field.value,"clock":[field.clock.0,field.clock.1,t.writer_id]});
            }
            Some(serde_json::to_string(&entity)?)
        } else {
            None
        };
        db.execute(
            "INSERT INTO sync_pending VALUES(?,?,?,?,?)",
            params![t.epoch, change.key(), t.id, order, body],
        )?;
    }
    Ok(())
}
fn validate_dependencies(db: &Connection, unit: &Unit, pages: &[Dependency]) -> Result<bool> {
    let mut divergent = false;
    let mut checked = BTreeSet::new();
    for dep in unit.transaction.dependencies.iter().chain(pages) {
        for hash in dep
            .readers
            .iter()
            .chain(std::iter::once(&dep.head))
            .filter(|h| !h.is_empty() && checked.insert(h.as_str()))
        {
            require(
                db.prepare_cached("SELECT 1 FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=? AND json_extract(value,'$.Unit.transaction.epoch')=? AND json_extract(value,'$.State')!='waiting'")?
                    .exists(params![format!("v2tx:{hash}"),unit.transaction.epoch])?,
                MISSING,
            )?
        }
        let head =
            graph_value(db, &head_name(&unit.transaction.epoch, &dep.key))?.unwrap_or_default();
        if text(&head, "Writer") != dep.head
            || dep.write
                && head["Readers"]
                    .as_array()
                    .is_some_and(|a| json!(dep.readers) != json!(a))
        {
            divergent = true
        }
    }
    Ok(divergent)
}
fn graph(db: &Connection, u: &Unit, conflict: bool, pages: &[Dependency]) -> Result<()> {
    let t = &u.transaction;
    let request = format!("v2request:{}:{}:{}", t.epoch, t.writer_id, t.request_id);
    require(
        graph_value(db, &request)?.is_none_or(|old| old == t.id),
        CONFLICT,
    )?;
    save_graph(db, &request, &json!(t.id))?;
    let mut branches = BTreeSet::new();
    if conflict {
        for d in t.dependencies.iter().chain(pages) {
            if let Some(h) = graph_value(db, &head_name(&t.epoch, &d.key))?
                && let Some(writer) = h["Writer"].as_str()
                && !writer.is_empty()
            {
                branches.insert(writer.to_string());
            }
        }
    }
    save_graph(
        db,
        &format!("v2tx:{}", t.id),
        &json!({"Unit":u,"State":if conflict{"conflict"}else{"applied"},"Branches":if conflict{json!(branches)}else{Value::Null}}),
    )?;
    for dep in t.dependencies.iter().chain(pages) {
        let mut head = graph_value(db, &head_name(&t.epoch, &dep.key))?
            .unwrap_or(json!({"Writer":"","Readers":[]}));
        if dep.write && !conflict {
            head = json!({"Writer":t.id,"Readers":[]})
        } else {
            let mut readers: Vec<String> = serde_json::from_value(head["Readers"].clone())?;
            readers.push(t.id.clone());
            readers.sort();
            readers.dedup();
            head["Readers"] = json!(readers)
        }
        save_graph(db, &head_name(&t.epoch, &dep.key), &head)?
    }
    Ok(())
}
pub(super) fn read_entity(db: &Connection, d: &str, k: &str, id: &str) -> Result<Value> {
    let mut v = json!({"domain":d,"type":k,"entityId":id,"revision":"0","deleted":false,"fields":{},"opaque":{},"blobs":[],"conflicts":[]});
    let mut stmt=db.prepare_cached("SELECT revision,deleted,tombstone_stamp,fields,opaque,blobs,conflicts FROM sync_entity_clock WHERE domain=? AND type=? AND entity_id=?")?;
    let mut rows = stmt.query([d, k, id])?;
    if let Some(row) = rows.next()? {
        v["revision"] = json!(Sequence(row.get(0)?));
        v["deleted"] = json!(row.get::<_, bool>(1)?);
        for (i, key) in ["tombstone", "fields", "opaque", "blobs", "conflicts"]
            .iter()
            .enumerate()
        {
            if let Some(bytes) = row.get::<_, Option<Vec<u8>>>(i + 2)? {
                v[key] = serde_json::from_slice(&bytes)?
            }
        }
    }
    Ok(v)
}
fn store_entity(db: &Connection, v: &Value) -> Result<()> {
    let rev: Sequence = serde_json::from_value(v["revision"].clone())?;
    db.prepare_cached("INSERT OR REPLACE INTO sync_entity_clock VALUES(?,?,?,?,?,?,?,?,?,?)")?
        .execute(params![
            text(v, "domain"),
            text(v, "type"),
            text(v, "entityId"),
            rev.0,
            v["deleted"].as_bool().ok_or(BAD)?,
            v.get("tombstone").map(encode).transpose()?,
            encode(&v["fields"])?,
            encode(&v["opaque"])?,
            encode(&v["blobs"])?,
            encode(&v["conflicts"])?
        ])?;
    Ok(())
}
#[cfg(test)]
pub(super) fn project_unit(
    db: &Connection,
    path: &Path,
    unit: &Unit,
    committed: Option<&Committed>,
) -> Result<(Committed, Value)> {
    let (projection, result) = project_checked(db, path, unit, committed, false)?;
    Ok((
        projection.or_else(|| committed.cloned()).ok_or(BAD)?,
        result,
    ))
}
fn project_checked(
    db: &Connection,
    path: &Path,
    unit: &Unit,
    committed: Option<&Committed>,
    echo_only: bool,
) -> Result<(Option<Committed>, Value)> {
    let mobile = managed::mobile::candidate(db, path, unit)?;
    let pages = managed::references::load(path, db, unit, committed.is_some())?;
    let mut conflict = validate_dependencies(db, unit, &pages)?;
    let mut echo = db
        .prepare_cached("SELECT 1 FROM sync_pending WHERE tx_id=? AND visible<>'reader'")?
        .exists([&unit.transaction.id])?;
    if let Some(choice) = &unit.file_resolution {
        require(!conflict, CONFLICT)?;
        managed::verify_choice(db, choice, unit)?;
    }
    let mut changes = vec![];
    let mut ids = vec![];
    let mut versions = vec![];
    for c in &unit.changes {
        let mut v = read_entity(db, &c.domain, &c.kind, &c.entity_id)?;
        echo &= v["conflicts"] == json!([]);
        let prior: Sequence = serde_json::from_value(v["revision"].clone())?;
        let same_parent = conflict
            && c.domain != "platform"
            && c.op == "upsert"
            && c.base_revision.is_none()
            && c.fields.contains_key("reeflatCollectionSchema")
            && v["conflicts"] == json!([])
            && c.fields.len() == v["fields"].as_object().ok_or(BAD)?.len()
            && c.fields.iter().all(|(name, field)| {
                v["fields"][name]["value"] == field.value
                    && v["fields"][name]["clock"][2] == unit.transaction.writer_id
            })
            && committed.is_none_or(|entry| {
                entry
                    .changes
                    .iter()
                    .all(|row| row["entityId"] != c.entity_id || row["conflicts"] == json!([]))
            });
        let divergent = if let Some(projection) = &mobile {
            projection.conflict && c.kind == "managed-file"
        } else {
            c.kind == "workspace"
                && c.domain == "platform"
                && c.patch.as_ref().is_some_and(|p| {
                    p["observedName"].is_string()
                        && p["observedName"] != v["fields"]["name"]["value"]
                })
                && prior.0 > 0
                || v["deleted"] == true && c.op != "restore" && unit.file_resolution.is_none()
                || conflict
                    && !same_parent
                    && c.fields.iter().any(|(name, field)| {
                        !derived(c, name) && v["fields"][name]["clock"] != json!(field.base)
                    })
                || c.base_revision.is_some_and(|n| n != prior) && c.op != "upsert"
        };
        let mut clocks = json!({});
        if divergent {
            conflict = true;
            let branch = &unit.transaction.id;
            let item = json!({"id":branch,"requestId":unit.transaction.request_id,"kind":if c.op=="delete"||v["deleted"]==true{"delete_edit"}else{"concurrent"},"baseRevision":c.base_revision,"current":v["fields"],"incoming":c.fields,"blobs":c.blobs,"operation":c.op});
            v["conflicts"].as_array_mut().ok_or(BAD)?.push(item);
            ids.push(branch);
        } else {
            if !conflict
                && (unit.file_resolution.is_some() || mobile.is_some())
                && c.base_revision == Some(prior)
                && (!c.fields.is_empty() || c.op == "delete")
                && unit.transaction.dependencies.iter().any(|d| {
                    d.key == c.key()
                        && d.write
                        && v["conflicts"].as_array().is_some_and(|entries| {
                            entries
                                .iter()
                                .all(|item| d.readers.iter().any(|r| item["id"] == *r))
                        })
                })
            {
                v["conflicts"] = json!([])
            }
            if let Some((ms, l)) = c.clock {
                v["tombstone"] = json!([ms, l, unit.transaction.writer_id])
            }
            v["deleted"] = json!(c.op == "delete");
            for (k, f) in &c.fields {
                if c.domain == "platform"
                    && c.kind == "workspace"
                    && k == "placement"
                    && !position::accept(
                        db,
                        &unit.transaction.space_id,
                        &c.entity_id,
                        &f.value,
                        &v["fields"][k]["value"],
                    )?
                {
                    echo = false;
                    continue;
                }
                let clock = json!([f.clock.0, f.clock.1, unit.transaction.writer_id]);
                v["fields"][k] = json!({"value":f.value,"clock":clock});
                clocks[k] = clock
            }
            if c.domain == "platform"
                && c.kind == "managed-file"
                && c.fields.contains_key("body")
                && c.base_revision == Some(prior)
                && v["conflicts"] == json!([])
                && c.blobs.len() == 1
            {
                v["blobs"] = json!([])
            }
            for reference in &c.blobs {
                let blob = json!(reference);
                let retained = v["blobs"].as_array_mut().ok_or(BAD)?;
                if !retained.contains(&blob) {
                    retained.push(blob)
                }
            }
        }
        v["revision"] = json!(Sequence(prior.0.checked_add(1).ok_or(BAD)?));
        store_entity(db, &v)?;
        versions.push(json!({"domain":c.domain,"type":c.kind,"entityId":c.entity_id,"revision":v["revision"],"clocks":clocks}));
        v["op"] = json!(c.op);
        changes.push(v)
    }
    graph(db, unit, !ids.is_empty(), &pages)?;
    if let Some(expected) = committed {
        require(
            (std::ptr::eq(unit, &expected.original)
                || encode(unit)? == encode(&expected.original)?)
                && unit.kind == expected.kind
                && unit.rule == expected.rule
                && encode(&changes)? == encode(&expected.changes)?,
            INTEGRITY,
        )?;
    }
    db.execute(
        "DELETE FROM sync_pending WHERE tx_id=?",
        [&unit.transaction.id],
    )?;
    echo &= ids.is_empty();
    require(!echo_only || echo, PENDING)?;
    let state = if echo {
        "accepted"
    } else if let Some(projection) = mobile {
        projection.apply(db, path, unit)?
    } else {
        managed::materialize(db, path, unit, false, Some(&changes))?;
        if ids.is_empty() {
            "accepted"
        } else {
            "conflict"
        }
    };
    Ok((
        committed.is_none().then(|| Committed {
            original: unit.clone(),
            kind: unit.kind.clone(),
            rule: unit.rule.clone(),
            changes,
        }),
        json!({"state":state,"entities":versions,"conflictIds":ids,"echo":echo}),
    ))
}
impl Root {
    pub fn entity(&self, domain: &str, kind: &str, key: &str) -> Result<Value> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        read_entity(&s.db[1], domain, kind, key)
    }
    pub(in crate::workspace) fn import_heads(&self, changes: &[Change]) -> Result<Vec<Value>> {
        require((1..=512).contains(&changes.len()), INVALID)?;
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        changes
            .iter()
            .map(|change| {
                read_entity(
                    &stores.db[1],
                    &change.domain,
                    &change.kind,
                    &change.entity_id,
                )
            })
            .collect()
    }
    pub fn enqueue(
        &self,
        epoch: &str,
        generation: &str,
        request: &str,
        changes: Vec<Change>,
    ) -> Result<Batch> {
        self.queue_unit(epoch, generation, request, changes, None)
    }
    fn queue_unit(
        &self,
        epoch: &str,
        generation: &str,
        request: &str,
        changes: Vec<Change>,
        file_resolution: Option<Value>,
    ) -> Result<Batch> {
        self.queue_prepared(epoch, generation, request, file_resolution, |_| Ok(changes))
    }
    fn queue_prepared(
        &self,
        epoch: &str,
        generation: &str,
        request: &str,
        file_resolution: Option<Value>,
        prepare: impl FnOnce(&Stores) -> Result<Vec<Change>>,
    ) -> Result<Batch> {
        let mut s = self.inner.lock().unwrap();
        s.check()?;
        require(!s.offline, DENY)?;
        let db = s.db[1].unchecked_transaction()?;
        let changes = prepare(&s)?;
        let batch =
            s.sign_and_queue(epoch, generation, request, changes, file_resolution, false)?;
        let events = batch
            .units
            .iter()
            .flat_map(|unit| &unit.changes)
            .map(|change| change.invalidation(&db, request, 0))
            .collect::<Result<Vec<_>>>()?;
        db.commit()?;
        s.changed();
        drop(s);
        self.committed(&events);
        Ok(batch)
    }
}
impl Stores {
    pub(in crate::workspace) fn allow_order_maintenance(&self) -> Result<bool> {
        if !self.publication_configured {
            return Ok(true);
        }
        let Some(binding) = self.publication_binding()? else {
            return Ok(false);
        };
        if binding["paused"] == true || binding["revoked"] == true || binding["role"] == "receiver"
        {
            return Ok(false);
        }
        if self.db[0].prepare_cached("SELECT 1 FROM app_settings WHERE scope=? AND setting_key IN ('bucket-crossing','sync-mode-switch') AND value_json<>'null'")?.exists([format!("device:{}", self.g.device_id)])? {
            return Ok(false);
        }
        self.check_sync_write(text(&binding, "epoch"))?;
        Ok(true)
    }

    pub(in crate::workspace) fn refresh_publication(&mut self) -> Result<()> {
        self.publication_configured = self.db[0].prepare_cached("SELECT 1 FROM app_settings WHERE scope=? AND (setting_key='sync-v1-binding' AND value_json<>'null' OR setting_key='bucket-binding' AND json_extract(value_json,'$.phase') IN ('ready','join'))")?.exists([format!("device:{}", self.g.device_id)])?;
        self.maintenance_guard = self
            .publication_configured
            .then_some(Self::allow_order_maintenance);
        self.retention_reader = self
            .publication_configured
            .then_some(local_commit::read_retained);
        if let Some(binding) = self.publication_binding()? {
            let epoch = text(&binding, "epoch");
            if is_id(epoch) {
                self.ensure_history_boundary(epoch)?;
            }
        }
        Ok(())
    }
    pub(super) fn publication_binding(&self) -> Result<Option<Value>> {
        if !self.publication_configured {
            return Ok(None);
        }
        let Some(raw)=self.db[0].query_row("SELECT value_json FROM app_settings WHERE scope=? AND (setting_key='sync-v1-binding' AND value_json<>'null' OR setting_key='bucket-binding' AND json_extract(value_json,'$.phase')='ready') ORDER BY setting_key DESC LIMIT 1",[format!("device:{}",self.g.device_id)],|r|r.get::<_,String>(0)).optional()? else{return Ok(None)};
        Ok(Some(serde_json::from_str(&raw)?))
    }
    pub(in crate::workspace) fn publication(&self) -> Result<Option<(String, String)>> {
        let Some(binding) = self.publication_binding()? else {
            return Ok(None);
        };
        let epoch = text(&binding, "epoch");
        self.check_sync_write(epoch)?;
        let generation = if binding["role"] == "hub" {
            self.db[0].query_row("SELECT json_extract(value_json,'$.generation') FROM app_settings WHERE scope=? AND setting_key=? AND json_extract(value_json,'$.revoked')=0 AND coalesce(json_extract(value_json,'$.retired'),0)=0",params![format!("sync-v1-members:{epoch}"),self.g.device_id],|r|r.get::<_,String>(0)).optional()?.unwrap_or_default()
        } else {
            binding["memberGeneration"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        if !is_id(epoch) || !is_id(&generation) {
            return Ok(None);
        }
        Ok(Some((epoch.into(), generation)))
    }
    pub(in crate::workspace) fn signed_batch(
        &self,
        epoch: &str,
        generation: &str,
        request: &str,
        changes: Vec<Change>,
        file_resolution: Option<Value>,
    ) -> Result<Batch> {
        self.sign_and_queue(epoch, generation, request, changes, file_resolution, true)
    }
    fn sign_and_queue(
        &self,
        epoch: &str,
        generation: &str,
        request: &str,
        changes: Vec<Change>,
        file_resolution: Option<Value>,
        local: bool,
    ) -> Result<Batch> {
        self.check_sync_write(epoch)?;
        let db = &self.db[1];
        require(!db.is_autocommit() && !self.offline, DENY)?;
        let key = self.sync_key()?;
        let draft = BatchPreparation {
            db,
            g: &self.g,
            epoch,
            generation,
            request,
            captured_references: None,
        }
        .draft(changes, file_resolution)?;
        let prepared = draft.sign(&key, &self.path)?;
        prepared.enqueue(db, local, false)?;
        Ok(prepared.batch)
    }
}

type OutgoingQueues = (Vec<Vec<u8>>, Option<Vec<u8>>);
type RecordReferences = BTreeMap<String, Vec<(String, String)>>;
struct BatchPreparation<'a> {
    db: &'a Connection,
    g: &'a Generation,
    epoch: &'a str,
    generation: &'a str,
    request: &'a str,
    captured_references: Option<&'a RecordReferences>,
}
struct BatchDraft {
    unit: Unit,
    visible: Vec<Value>,
}
struct PreparedBatch {
    pages: Vec<Dependency>,
    batch: Batch,
    visible: Vec<Value>,
    bytes: Vec<u8>,
    hash: String,
}
impl BatchPreparation<'_> {
    fn draft(self, changes: Vec<Change>, file_resolution: Option<Value>) -> Result<BatchDraft> {
        let Self {
            db,
            g,
            epoch,
            generation,
            request,
            captured_references,
        } = self;
        require(is_id(epoch) && is_id(generation) && is_id(request), DENY)?;
        let visible = changes
            .iter()
            .map(|c| visible_entity(db, epoch, &c.domain, &c.kind, &c.entity_id))
            .collect::<Result<Vec<_>>>()?;
        let mut deps = BTreeMap::new();
        for change in &changes {
            let k = change.key();
            let head = previous(db, epoch, &k)?;
            deps.insert(
                k.clone(),
                Dependency {
                    key: k,
                    write: true,
                    head: text(&head, "Writer").into(),
                    readers: serde_json::from_value(head["Readers"].clone()).unwrap_or_default(),
                },
            );
        }
        let mut references=db.prepare_cached("SELECT target_type,target_id FROM plugin_record_references WHERE plugin_key=? AND type_key=? AND entity_id=?")?;
        for change in changes
            .iter()
            .filter(|c| c.domain != "platform" && c.op != "delete")
        {
            let targets = match captured_references {
                Some(captured) => captured.get(&change.key()).cloned().unwrap_or_default(),
                None => references
                    .query_map(
                        params![change.domain, change.kind, change.entity_id],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()?,
            };
            for (kind, id) in targets {
                let key = format!("{}:{kind}/{id}", change.domain);
                let std::collections::btree_map::Entry::Vacant(slot) = deps.entry(key.clone())
                else {
                    continue;
                };
                let head = previous(db, epoch, &key)?;
                slot.insert(Dependency {
                    key,
                    write: false,
                    head: text(&head, "Writer").into(),
                    readers: vec![],
                });
            }
        }
        for change in changes.iter().filter(|c| {
            c.domain == "platform" && matches!(c.kind.as_str(), "workspace-panel" | "panel-clear")
        }) {
            let parent =
                change
                    .fields
                    .get("workspaceId")
                    .map(|field| field.value.clone())
                    .unwrap_or(
                        visible_entity(db, epoch, &change.domain, &change.kind, &change.entity_id)?
                            ["fields"]["workspaceId"]["value"]
                            .clone(),
                    );
            if let Some(id) = parent.as_str() {
                let key = format!("platform:workspace/{id}");
                let head = previous(db, epoch, &key)?;
                deps.entry(key.clone()).or_insert(Dependency {
                    key,
                    write: false,
                    head: text(&head, "Writer").into(),
                    readers: vec![],
                });
            }
        }
        for change in changes.iter().filter(|c| c.kind == "managed-file") {
            if let Some(assets) = change.fields.get("assetReferences") {
                let ids = assets.value.as_array().ok_or(INVALID)?;
                for value in ids {
                    let asset = value.as_str().filter(|s| is_id(s)).ok_or(INVALID)?;
                    let key = format!("platform:managed-file/{asset}");
                    let head = previous(db, epoch, &key)?;
                    require(
                        !text(&head, "Writer").is_empty()
                            || managed::references::checkpoint_asset(db, asset)?,
                        MISSING,
                    )?;
                    deps.entry(key.clone()).or_insert(Dependency {
                        key,
                        write: false,
                        head: text(&head, "Writer").into(),
                        readers: vec![],
                    });
                }
            }
        }
        let u = Unit {
            transaction: Transaction {
                member_generation: generation.into(),
                id: String::new(),
                space_id: g.space_id.clone(),
                epoch: epoch.into(),
                writer_id: g.device_id.clone(),
                request_id: request.into(),
                dependencies: deps.into_values().collect(),
                public_key: String::new(),
                signature: None,
            },
            kind: if changes.len() == 1 {
                "entity".into()
            } else {
                "transaction".into()
            },
            rule: if changes.len() == 1 {
                String::new()
            } else {
                changes
                    .iter()
                    .find(|c| c.domain != "platform")
                    .map_or_else(|| "platform".into(), |c| c.domain.clone())
            },
            changes,
            file_resolution,
        };
        if let Some(choice) = &u.file_resolution {
            managed::verify_choice(db, choice, &u)?;
        }
        Ok(BatchDraft { unit: u, visible })
    }
}
impl BatchDraft {
    fn sign(self, key: &SigningKey, base: &Path) -> Result<PreparedBatch> {
        let mut u = self.unit;
        let pages = managed::references::seal(base, &mut u)?;
        u.transaction.public_key = STANDARD.encode(key.verifying_key().to_bytes());
        u.transaction.id = u.fingerprint()?;
        u.transaction.signature =
            Some(STANDARD.encode(key.sign(u.transaction.id.as_bytes()).to_bytes()));
        u.verify(
            &u.transaction.space_id,
            &u.transaction.epoch,
            key.verifying_key().as_bytes(),
        )?;
        let batch = Batch {
            epoch: u.transaction.epoch.clone(),
            request_id: u.transaction.request_id.clone(),
            units: vec![u],
        };
        let bytes = encode(&batch)?;
        require(bytes.len() <= MAX_BATCH, LIMIT)?;
        let hash = digest(&bytes);
        Ok(PreparedBatch {
            pages,
            batch,
            visible: self.visible,
            bytes,
            hash,
        })
    }
}
impl PreparedBatch {
    fn enqueue(&self, db: &Connection, local: bool, revalidate: bool) -> Result<()> {
        let request = &self.batch.request_id;
        let epoch = &self.batch.epoch;
        let unit = &self.batch.units[0];
        require(!db.is_autocommit(), DENY)?;
        let existing: Option<String> = db
            .query_row(
                "SELECT body_sha256 FROM sync_outbox WHERE request_id=?",
                [request],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = existing {
            return require(old == self.hash, CONFLICT);
        }
        if revalidate {
            for dependency in unit.transaction.dependencies.iter().chain(&self.pages) {
                let current = previous(db, epoch, &dependency.key)?;
                require(
                    current["Writer"] == dependency.head
                        && (!dependency.write || current["Readers"] == json!(dependency.readers)),
                    PENDING,
                )?;
            }
            for (change, expected) in unit.changes.iter().zip(&self.visible) {
                require(
                    visible_entity(db, epoch, &change.domain, &change.kind, &change.entity_id)?
                        == *expected,
                    PENDING,
                )?;
            }
        }
        db.execute("INSERT INTO sync_outbox(request_id,epoch,body,body_sha256,status) VALUES(?,?,?,?,'queued')",params![request,epoch,self.bytes,self.hash])?;
        stage_projection(db, unit, &self.visible, local, &self.pages)
    }
}
impl Root {
    pub fn pending_batches(&self, epoch: &str) -> Result<Vec<Vec<u8>>> {
        let (mut small, large) = self.pending_queues(epoch)?;
        if small.is_empty() {
            small.extend(large)
        }
        Ok(small)
    }
    pub(super) fn pending_queues(&self, epoch: &str) -> Result<OutgoingQueues> {
        self.drain_history(epoch)?;
        self.prepared_queues(epoch)
    }
    pub(super) fn dispatch_queues(&self, epoch: &str) -> Result<(OutgoingQueues, bool)> {
        let consumed = self.drain_history(epoch)?;
        let queues = self.prepared_queues(epoch)?;
        let behind = if let Some(cursor) = consumed {
            let stores = self.inner.lock().unwrap();
            local_history::latest(&stores.db[1])? > cursor
        } else {
            false
        };
        Ok((queues, behind))
    }
    fn prepared_queues(&self, epoch: &str) -> Result<OutgoingQueues> {
        let (db, generation, mut tasks) = self.outgoing_page(epoch)?;
        let through = if tasks.len() == 256 {
            db.query_row(
                "SELECT coalesce(max(local_order),0) FROM sync_outbox",
                [],
                |r| r.get(0),
            )?
        } else {
            0
        };
        let mut result = vec![];
        let mut size = 1;
        let mut deferred = gaps::Barrier::default();
        let mut first_large = None;
        'pages: loop {
            let after = tasks.last().map_or(0, |t| t.order);
            let more = tasks.len() == 256 && after < through;
            for task in tasks {
                let Some(body)=db.query_row("SELECT body FROM sync_outbox WHERE epoch=? AND local_order=? AND request_id=? AND body_sha256=? AND status IN ('queued','sent')",params![epoch,task.order,task.request,task.hash],|r|r.get::<_,Vec<u8>>(0)).optional()? else {continue};
                require(digest(&body) == task.hash, INTEGRITY)?;
                let batch: Batch = serde_json::from_slice(&body)?;
                let blocked = batch.units.iter().any(|unit| deferred.blocked(unit));
                let large = batch
                    .units
                    .iter()
                    .flat_map(|u| &u.changes)
                    .flat_map(|c| &c.blobs)
                    .any(|b| b.bytes.0 > 1 << 20);
                if blocked || large {
                    for unit in &batch.units {
                        deferred.defer(unit);
                    }
                    if first_large.is_none() && !blocked {
                        first_large = Some(body);
                    }
                    continue;
                }
                size += body.len() + 4;
                if size > ENVELOPE {
                    break 'pages;
                }
                result.push(body);
                if result.len() == 16 {
                    break 'pages;
                }
            }
            if !more || deferred.sealed || !result.is_empty() {
                break;
            }
            tasks = local_commit::SendTask::read(&db, epoch, after, through)?;
        }
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        require(stores.g == generation, CONFLICT)?;
        Ok((result, first_large))
    }
    pub fn acknowledge(&self, epoch: &str, reply: &Value) -> Result<()> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        Self::apply_receipt(&s.db[1], epoch, reply)
    }
    pub(super) fn apply_receipt(db: &Connection, epoch: &str, reply: &Value) -> Result<()> {
        let seq: Sequence = serde_json::from_value(reply["serverSeq"].clone())?;
        require(db.execute("UPDATE sync_outbox SET status='terminal',server_seq=? WHERE request_id=? AND epoch=? AND (server_seq IS NULL OR server_seq=?)",params![seq.0,text(reply,"requestId"),epoch,seq.0])?==1,CONFLICT)
    }
    pub fn watermark(&self, epoch: &str) -> Result<(i64, i64, i64)> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        cursor(&s.db[1], &s.g.space_id, epoch)
    }
}
fn object(path: &Path, hash: &str) -> Result<PathBuf> {
    resolve_object(path, transfer_path(path, hash)?, hash)
}
fn transfer_path(path: &Path, hash: &str) -> Result<PathBuf> {
    require(hash_valid(hash), INVALID)?;
    let dest = path.join("files/.platform/transfers").join(hash);
    ancestry(&dest)?;
    Ok(dest)
}
fn verify_object(path: &Path, b: &Blob) -> Result<()> {
    verified_object(path, b).map(drop)
}
pub(crate) fn verified_object(path: &Path, b: &Blob) -> Result<File> {
    windows::authenticate(&object(path, &b.sha256)?, b)
}
fn import_object(path: &Path, b: &Blob, src: impl Read) -> Result<()> {
    require(b.bytes.0 >= 0, LIMIT)?;
    let dest = object(path, &b.sha256)?;
    let stage = Staging::new(dest.parent().ok_or(BAD)?)?;
    let file = stage.path.join(&b.sha256);
    let mut f = File::create_new(&file)?;
    let mut input = src.take(b.bytes.0 as u64);
    let mut block = vec![0; b.bytes.0.clamp(1, BLOCK_BYTES as i64) as usize];
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    while input.limit() > 0 {
        let n = input.read(&mut block)?;
        require(n > 0, MISSING)?;
        hash.update(&block[..n]);
        f.write_all(&block[..n])?
    }
    require(attachments::hex_digest(hash) == b.sha256, INTEGRITY)?;
    f.sync_all()?;
    drop(f);
    if present(&dest)? {
        verify_object(path, b)
    } else {
        fs::rename(file, dest)?;
        Ok(())
    }
}
fn replay(
    db: &Connection,
    path: &Path,
    space: &str,
    epoch: &str,
    entry: &Entry,
    key: &[u8],
    echo_only: bool,
) -> Result<Vec<Value>> {
    require(!entry.units.is_empty() && is_id(&entry.request_id), INVALID)?;
    let body = encode(entry)?;
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct BatchView<'a> {
        epoch: &'a str,
        request_id: &'a str,
        units: Vec<&'a Unit>,
    }
    let batch_hash = digest(encode(&BatchView {
        epoch,
        request_id: &entry.request_id,
        units: entry.units.iter().map(|unit| &unit.original).collect(),
    })?);
    let receipt: Option<(String, Option<i64>)> = db.query_row("SELECT body_sha256,server_seq FROM hub_sync_receipts WHERE writer_id=? AND request_id=?",params![entry.writer_id,entry.request_id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    if let Some((hash, seq)) = receipt {
        let logged: Option<(String, String, Vec<u8>, bool)> = db
            .query_row(
                "SELECT writer_id,request_id,body,published FROM hub_sync_log WHERE server_seq=?",
                [entry.seq.0],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        require(
            hash == batch_hash
                && seq == Some(entry.seq.0)
                && logged
                    == Some((
                        entry.writer_id.clone(),
                        entry.request_id.clone(),
                        body.clone(),
                        true,
                    )),
            CONFLICT,
        )?;
        for blob in generation::objects(entry) {
            verify_object(path, blob)?;
        }
        for unit in &entry.units {
            let u = &unit.original;
            u.verify(space, epoch, key)?;
            require(
                u.transaction.writer_id == entry.writer_id
                    && transaction(db, &u.transaction.id)?.is_some(),
                DENY,
            )?;
        }
        return Ok(vec![]);
    }
    let mut events = vec![];
    let mut results = vec![];
    for unit in &entry.units {
        let u = &unit.original;
        u.verify(space, epoch, key)?;
        require(
            u.transaction.writer_id == entry.writer_id
                && transaction(db, &u.transaction.id)?.is_none(),
            DENY,
        )?;
        for blob in u.changes.iter().flat_map(|c| &c.blobs) {
            verify_object(path, blob)?
        }
        let (_, mut result) = project_checked(db, path, u, Some(unit), echo_only)?;
        let echo = result.as_object_mut().ok_or(BAD)?.remove("echo") == Some(json!(true));
        results.push(result);
        if echo {
            continue;
        }
        for c in &u.changes {
            events.push(c.invalidation(db, &entry.request_id, entry.seq.0)?)
        }
    }
    db.execute(
        "INSERT INTO hub_sync_receipts VALUES(?,?,?,?,?)",
        params![
            entry.writer_id,
            entry.request_id,
            batch_hash,
            encode(&json!({"requestId":entry.request_id,"serverSeq":entry.seq,"results":results}))?,
            entry.seq.0
        ],
    )?;
    db.execute(
        "INSERT INTO hub_sync_log VALUES(?,?,?,?,1,?)",
        params![entry.seq.0, entry.writer_id, entry.request_id, body, now()],
    )?;
    Ok(events)
}
impl Root {
    pub fn store_sync_object(&self, b: &Blob, src: impl Read) -> Result<()> {
        let path = {
            let s = self.inner.lock().unwrap();
            s.check()?;
            s.path.clone()
        };
        import_object(&path, b, src)
    }
    pub fn sync_object(&self, b: &Blob) -> Result<File> {
        let (path, generation) = {
            let s = self.inner.lock().unwrap();
            s.check()?;
            (s.path.clone(), s.g.clone())
        };
        let file = verified_object(&path, b)?;
        let s = self.inner.lock().unwrap();
        s.check()?;
        require(s.g == generation, CONFLICT)?;
        Ok(file)
    }
    pub fn apply_page(
        &self,
        epoch: &str,
        page: &Value,
        authors: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Vec<Value>> {
        self.apply_queued_page(epoch, page, authors, None)
    }
    fn apply_queued_page(
        &self,
        epoch: &str,
        page: &Value,
        authors: &BTreeMap<String, Vec<u8>>,
        queued: Option<(&Generation, i64)>,
    ) -> Result<Vec<Value>> {
        require(
            page["epoch"] == epoch && encode(page)?.len() <= MAX_PULL,
            INVALID,
        )?;
        let consumed = self.drain_history(epoch)?;
        let mut s = self.inner.lock().unwrap();
        s.check()?;
        Self::history_drained(&s, consumed)?;
        if s.baseline_has_local_edits(epoch)? {
            require(
                page["entries"]
                    .as_array()
                    .ok_or(INVALID)?
                    .iter()
                    .all(|entry| entry["writerId"] == s.g.device_id),
                PENDING,
            )?;
        }
        require(!s.offline, DENY)?;
        require(queued.is_none_or(|(origin, _)| *origin == s.g), CONFLICT)?;
        s.check_sync_write(epoch)?;
        let path = s.path.clone();
        let space = s.g.space_id.clone();
        let db = s.db[1].transaction()?;
        require(!db.prepare("SELECT 1 FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type='rx-gap' LIMIT 1")?.exists([epoch])?,PENDING)?;
        let (mut after, latest, floor) = validate_page(&db, &space, epoch, page, None)?;
        let tail = held_tail(&db, &space, epoch)?;
        if let Some((_, position)) = queued {
            require(after == position && tail.is_some(), CONFLICT)?;
            verify_held(&db, epoch, after, &page["entries"])?;
            db.execute("DELETE FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type='held-window' AND entity_id=?",params![epoch,after.to_string()])?;
        } else {
            require(tail.is_none(), PENDING)?;
        }
        let mut events = vec![];
        for v in page["entries"].as_array().ok_or(INVALID)? {
            let entry: Entry = serde_json::from_value(v.clone())?;
            require(entry.seq.0 == after + 1 && entry.seq <= latest, MISSING)?;
            events.extend(replay(
                &db,
                &path,
                &space,
                epoch,
                &entry,
                authors.get(&entry.writer_id).ok_or(DENY)?,
                false,
            )?);
            after += 1;
        }
        require(tail.is_none_or(|end| after <= end), INTEGRITY)?;
        let pending = tail
            .filter(|end| after < *end)
            .map(held_marker)
            .transpose()?;
        db.execute("INSERT OR REPLACE INTO sync_cursor(space_id,epoch,last_applied_seq,latest_seq,visible_seq,floor_seq,last_confirmed_at,pending_entry) VALUES(?,?,?,?,?,?,?,?)",params![space,epoch,after,latest.0,after,floor.0,now(),pending])?;
        db.commit()?;
        s.changed();
        drop(s);
        self.committed(&events);
        Ok(events)
    }
}
impl Root {
    pub(crate) fn reconcile_pending(
        &self,
        epoch: &str,
        lookup: impl Fn(&Value) -> Result<Value>,
    ) -> Result<usize> {
        let pending = {
            let s = self.inner.lock().unwrap();
            s.check()?;
            let mut query=s.db[1].prepare("SELECT request_id,body_sha256 FROM sync_outbox WHERE epoch=? AND status='sent' ORDER BY local_order")?;
            query.query_map([epoch],|r|Ok(json!({"requestId":r.get::<_,String>(0)?,"requestHash":r.get::<_,String>(1)?,"epoch":epoch})))?.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut count = 0;
        for query in pending {
            let result = lookup(&query)?;
            require(
                result["query"] == query && result.get("receipt").is_some(),
                INTEGRITY,
            )?;
            let receipt = &result["receipt"];
            if receipt.is_null() {
                let s = self.inner.lock().unwrap();
                s.check()?;
                require(s.db[1].execute("UPDATE sync_outbox SET status='queued' WHERE epoch=? AND request_id=? AND body_sha256=? AND status='sent'",params![epoch,text(&query,"requestId"),text(&query,"requestHash")])?==1,CONFLICT)?;
            } else {
                require(
                    receipt["requestId"] == query["requestId"]
                        && receipt["results"].as_array().is_some_and(|a| !a.is_empty()),
                    INTEGRITY,
                )?;
                self.acknowledge(epoch, receipt)?;
                count += 1;
            }
        }
        Ok(count)
    }
    pub fn push_pending(
        &self,
        epoch: &str,
        send: impl FnOnce(&[u8]) -> Result<Value>,
    ) -> Result<usize> {
        self.push_prepared(epoch, self.pending_batches(epoch)?, send)
    }
    pub(super) fn push_prepared(
        &self,
        epoch: &str,
        pending: Vec<Vec<u8>>,
        send: impl FnOnce(&[u8]) -> Result<Value>,
    ) -> Result<usize> {
        if pending.is_empty() {
            return Ok(0);
        }
        let requests = pending
            .iter()
            .map(|raw| -> Result<_> {
                let batch: Batch = serde_json::from_slice(raw)?;
                Ok((batch.request_id, digest(raw)))
            })
            .collect::<Result<Vec<_>>>()?;
        let body = window(&pending.iter().map(Vec::as_slice).collect::<Vec<_>>())?;
        {
            let mut s = self.projection_slot();
            s.check()?;
            require(!s.offline, DENY)?;
            s.check_sync_write(epoch)?;
            let tx = s.db[1].transaction()?;
            require(
                !tx.prepare("SELECT 1 FROM sync_outbox WHERE epoch=? AND status='sent'")?
                    .exists([epoch])?,
                UNKNOWN,
            )?;
            {
                let mut claim=tx.prepare_cached("UPDATE sync_outbox SET status='sent' WHERE epoch=? AND request_id=? AND body_sha256=? AND status='queued'")?;
                for (request, hash) in &requests {
                    require(claim.execute(params![epoch, request, hash])? == 1, CONFLICT)?;
                }
            }
            tx.commit()?
        }
        let result = send(&body)?;
        let replies = result["receipts"].as_array().ok_or(INVALID)?;
        require(
            !replies.is_empty()
                && replies.len() <= requests.len()
                && encode(&result)?.len() <= 2 << 20,
            INVALID,
        )?;
        for (i, reply) in replies.iter().enumerate() {
            require(
                reply["requestId"] == requests[i].0
                    && reply["results"].as_array().is_some_and(|a| !a.is_empty()),
                INVALID,
            )?;
        }
        let stores = self.projection_slot();
        stores.check()?;
        let tx = stores.db[1].unchecked_transaction()?;
        for reply in replies {
            Self::apply_receipt(&tx, epoch, reply)?;
        }
        tx.commit()?;
        Ok(replies.len())
    }
    pub fn receive_page(
        &self,
        epoch: &str,
        page: &Value,
        authors: &BTreeMap<String, Vec<u8>>,
        domains: &BTreeSet<String>,
    ) -> Result<Vec<Value>> {
        require(
            page["epoch"] == epoch && encode(page)?.len() <= MAX_PULL,
            INVALID,
        )?;
        let entries = page["entries"].as_array().ok_or(INVALID)?;
        let origin = self.generation();
        let space = &origin.space_id;
        let (after, tail) = {
            let s = self.inner.lock().unwrap();
            s.check()?;
            (
                validate_page(&s.db[1], space, epoch, page, None)?.0,
                held_tail(&s.db[1], space, epoch)?,
            )
        };
        if tail.is_none() && allowed(entries, domains)? {
            match self.apply_page(epoch, page, authors) {
                Err(MISSING) => (),
                result => return result,
            }
        }
        let latest: Sequence = serde_json::from_value(page["latestSeq"].clone())?;
        let first: Sequence =
            serde_json::from_value(entries.first().ok_or(MISSING)?["seq"].clone())?;
        let start = first.0.checked_sub(1).ok_or(MISSING)?;
        let end = tail.unwrap_or(after);
        require((after..=end).contains(&start), MISSING)?;
        let mut next = start;
        for raw in entries {
            let entry: Entry = serde_json::from_value(raw.clone())?;
            next = next.checked_add(1).ok_or(LIMIT)?;
            require(
                entry.seq.0 == next && entry.seq <= latest && !entry.units.is_empty(),
                MISSING,
            )?;
            for committed in &entry.units {
                let unit = &committed.original;
                unit.verify(space, epoch, authors.get(&entry.writer_id).ok_or(DENY)?)?;
                require(unit.transaction.writer_id == entry.writer_id, DENY)?;
            }
        }
        let _consumer = self.history_consumer.lock().unwrap();
        let cache = self.held_consumer(&origin, epoch, true)?.ok_or(BAD)?;
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        require(!stores.offline && stores.g == origin, CONFLICT)?;
        stores.check_sync_write(epoch)?;
        let tx = stores.db[1].transaction()?;
        require(
            validate_page(&tx, space, epoch, page, None)?.0 == after
                && held_tail(&tx, space, epoch)? == tail,
            CONFLICT,
        )?;
        if start == end {
            tx.execute("INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(0,?,'held-window',?,?)",params![epoch,start.to_string(),digest(encode(entries)?).as_bytes()])?;
            tx.execute("INSERT INTO sync_cursor(space_id,epoch,pending_entry) VALUES(?,?,?) ON CONFLICT(space_id,epoch) DO UPDATE SET pending_entry=excluded.pending_entry",params![space,epoch,held_marker(next)?])?;
        } else {
            verify_held(&tx, epoch, start, &page["entries"])?;
        }
        tx.commit()?;
        drop(stores);
        cache.store_held(start, entries)?;
        Err(MISSING)
    }
    pub fn replay_held(
        &self,
        epoch: &str,
        authors: &BTreeMap<String, Vec<u8>>,
        domains: &BTreeSet<String>,
    ) -> Result<Vec<Value>> {
        let origin = self.generation();
        let (after, known, floor, tail) = {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            let (after, known, floor) = pull_position(&stores.db[1], &origin.space_id, epoch)?;
            let Some(tail) = held_tail(&stores.db[1], &origin.space_id, epoch)? else {
                return Ok(vec![]);
            };
            (after, known, floor, tail)
        };
        let Some(cache) = self.held_consumer(&origin, epoch, false)? else {
            return Ok(vec![]);
        };
        let Some(raw) = cache.held(after)? else {
            return Ok(vec![]);
        };
        let entries: Vec<Value> = serde_json::from_slice(&raw)?;
        require(!entries.is_empty() && allowed(&entries, domains)?, MISSING)?;
        let page = json!({"epoch":epoch,"latestSeq":Sequence(known.max(tail)),"floorSeq":Sequence(floor),"entries":entries});
        let result = self.apply_queued_page(epoch, &page, authors, Some((&origin, after)))?;
        cache.release_held(after)?;
        Ok(result)
    }
}

fn allowed(entries: &[Value], domains: &BTreeSet<String>) -> Result<bool> {
    for raw in entries {
        let entry: Entry = serde_json::from_value(raw.clone())?;
        if entry
            .units
            .iter()
            .flat_map(|u| &u.original.changes)
            .any(|c| !domains.contains(&c.domain))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn held_marker(through: i64) -> Result<Vec<u8>> {
    encode(&json!({"format":"held-windows-v1","through":through}))
}
fn held_tail(db: &Connection, space: &str, epoch: &str) -> Result<Option<i64>> {
    let marker: Option<Vec<u8>> = db
        .query_row(
            "SELECT pending_entry FROM sync_cursor WHERE space_id=? AND epoch=?",
            params![space, epoch],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    marker
        .map(|bytes| {
            let marker: Value = serde_json::from_slice(&bytes)?;
            require(marker["format"] == "held-windows-v1", PENDING)?;
            marker["through"].as_i64().ok_or(INTEGRITY)
        })
        .transpose()
}
fn verify_held(db: &Connection, epoch: &str, after: i64, entries: &Value) -> Result<()> {
    require(db.prepare("SELECT 1 FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type='held-window' AND entity_id=? AND body=?")?.exists(params![epoch,after.to_string(),digest(encode(entries)?).as_bytes()])?,CONFLICT)
}
