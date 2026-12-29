use super::*;

const HOME: &str = "settings/k-mobile-home.json";

impl Projection {
    pub(in crate::workspace::sync) fn apply(
        mut self,
        db: &Connection,
        base: &Path,
        unit: &Unit,
    ) -> Result<&'static str> {
        if self.heads.len() > 1 {
            let key = head_name(&unit.transaction.epoch, &row(unit, "managed-file")?.key());
            let current = graph_value(db, &key)?.ok_or(BAD)?;
            let writer = if self.heads.remove(text(&current, "Writer")) {
                text(&current, "Writer").to_string()
            } else {
                self.heads.pop_first().ok_or(BAD)?
            };
            save_graph(db, &key, &json!({"Writer":writer,"Readers":self.heads}))?;
        }
        if !self.skip {
            materialize(db, base, unit, true, None)?;
        }
        Ok(if self.conflict {
            "conflict"
        } else if self.merged {
            "merged"
        } else {
            "accepted"
        })
    }
}

pub(in crate::workspace::sync) struct Projection {
    heads: BTreeSet<String>,
    pub(in crate::workspace::sync) conflict: bool,
    merged: bool,
    skip: bool,
}

fn heads(db: &Connection, epoch: &str, key: &str) -> Result<BTreeSet<String>> {
    let Some(h) = graph_value(db, &head_name(epoch, key))? else {
        return Ok(BTreeSet::new());
    };
    let mut result: BTreeSet<String> = serde_json::from_value(h["Readers"].clone())?;
    let writer = text(&h, "Writer");
    if !writer.is_empty() {
        result.insert(writer.into());
    }
    Ok(result)
}
fn fingerprint(heads: &BTreeSet<String>) -> String {
    digest(format!(
        "mobile-home\0{}",
        heads.iter().cloned().collect::<Vec<_>>().join("\0")
    ))
}
fn member(db: &Connection, id: &str, file: &str) -> Result<Unit> {
    let record = transaction(db, id)?.ok_or(MISSING)?;
    let unit: Unit = serde_json::from_value(record["Unit"].clone())?;
    require(
        unit.transaction.id == id
            && unit
                .changes
                .iter()
                .any(|c| c.domain == "platform" && c.kind == "managed-file" && c.entity_id == file),
        CONFLICT,
    )?;
    Ok(unit)
}
fn row<'a>(unit: &'a Unit, kind: &str) -> Result<&'a Change> {
    unit.changes.iter().find(|c| c.kind == kind).ok_or(INVALID)
}
fn field<'a>(c: &'a Change, name: &str) -> Result<&'a Value> {
    Ok(&c.fields.get(name).ok_or(INVALID)?.value)
}
fn document(base: &Path, blob: &Blob) -> Result<Value> {
    require((1..=8192).contains(&blob.bytes.0), INVALID)?;
    verify_object(base, blob)?;
    let doc: Value = serde_json::from_reader(open_file(&object(base, &blob.sha256)?)?.take(8193))?;
    require(
        doc.as_object().is_some_and(|o| o.len() == 2) && hash_valid(text(&doc, "priorState")),
        INVALID,
    )?;
    catalog::Host::validate_mobile_layout(None, &doc["value"])?;
    Ok(doc)
}
pub(super) fn parent(unit: &Unit, key: &str) -> Result<String> {
    unit.transaction
        .dependencies
        .iter()
        .find(|dependency| dependency.key == key && dependency.write)
        .map(|dependency| dependency.head.clone())
        .ok_or(BAD)
}
fn intersection(
    ancestors: BTreeSet<String>,
    mut next: impl FnMut(&str) -> Result<String>,
) -> Result<String> {
    let mut roots = ancestors.into_iter();
    let mut common = roots.next().ok_or(BAD)?;
    let mut parents = BTreeMap::<String, String>::new();
    for other in roots {
        let mut paths = [common, other];
        let mut visited = BTreeMap::new();
        common = 'meet: loop {
            require(paths.iter().any(|id| !id.is_empty()), BAD)?;
            if paths[0] == paths[1] {
                break paths[0].clone();
            }
            for (side, head) in paths
                .iter_mut()
                .enumerate()
                .filter(|(_, head)| !head.is_empty())
            {
                if let Some(prior) = visited.insert(head.clone(), side) {
                    require(prior != side, BAD)?;
                    break 'meet head.clone();
                }
                if let Some(parent) = parents.get(head) {
                    *head = parent.clone();
                } else {
                    let parent = next(head)?;
                    parents.insert(std::mem::replace(head, parent.clone()), parent);
                }
            }
        };
    }
    require(!common.is_empty(), BAD)?;
    Ok(common)
}
pub(super) fn ancestor(db: &Connection, file: &str, parents: BTreeSet<String>) -> Result<Unit> {
    let key = format!("platform:managed-file/{file}");
    let checked = |id: &str| {
        let tx = member(db, id, file)?;
        require(tx.fingerprint()? == id, INTEGRITY)?;
        Ok(tx)
    };
    let prior = intersection(parents, |id| parent(&checked(id)?, &key))?;
    checked(&prior)
}

#[test]
fn mobile_common_point_covers_long_history_and_many_heads() -> Result<()> {
    let parents = (0..34).map(|n| format!("{:06}", 5000 + n)).collect();
    let mut calls = 0;
    let point = intersection(parents, |id| {
        calls += 1;
        let index = id.parse::<usize>().map_err(|_| BAD)?;
        Ok(if index == 0 {
            String::new()
        } else if index > 5000 {
            "000001".to_owned()
        } else {
            format!("{:06}", index - 1)
        })
    })?;
    assert_eq!(point, "000001");
    assert!(calls <= 5035);
    let cycle = BTreeSet::from(["left".to_owned(), "right".to_owned()]);
    assert_eq!(intersection(cycle, |id| Ok(id.to_owned())), Err(BAD));
    eprintln!(
        "L3_COMMON_POINT {}",
        json!({"heads":34,"lookups":calls,"cycleRejected":true})
    );
    Ok(())
}

pub(super) fn active_heads(
    db: &Connection,
    conflicts: &[Value],
    file: &str,
) -> Result<BTreeSet<String>> {
    let record = transaction(db, text(conflicts.first().ok_or(BAD)?, "id"))?.ok_or(BAD)?;
    let epoch = text(&record["Unit"]["transaction"], "epoch");
    heads(db, epoch, &format!("platform:managed-file/{file}"))
}
pub(super) fn choices(
    db: &Connection,
    conflicts: &[Value],
    file: &str,
    local: &str,
) -> Result<(Vec<Value>, Vec<Blob>)> {
    let mut entries = vec![];
    let mut blobs = vec![];
    for id in active_heads(db, conflicts, file)? {
        let unit = member(db, &id, file)?;
        let version = row(&unit, "managed-file-version")?;
        let blob: Blob =
            serde_json::from_value(field(row(&unit, "managed-file")?, "body")?.clone())?;
        entries.push(json!({"transactionId":unit.transaction.request_id,"versionId":version.entity_id,"deviceId":unit.transaction.writer_id,"local":unit.transaction.request_id==local,"revision":field(version,"revision")?,"size":blob.bytes.0,"deleted":false}));
        blobs.push(blob);
    }
    Ok((entries, blobs))
}
impl Stores {
    pub(in crate::workspace) fn mobile_basis(
        &self,
        file: &str,
        version: &str,
    ) -> Result<Option<String>> {
        let Some(binding) = self.publication_binding()? else {
            return Ok(None);
        };
        let db = &self.db[1];
        let ids = heads(
            db,
            text(&binding, "epoch"),
            &format!("platform:managed-file/{file}"),
        )?;
        if ids.len() > 1 {
            for id in &ids {
                if row(&member(db, id, file)?, "managed-file-version")?.entity_id == version {
                    return Ok(Some(fingerprint(&ids)));
                }
            }
        }
        Ok(None)
    }
}

pub(in crate::workspace::sync) fn candidate(
    db: &Connection,
    base: &Path,
    unit: &Unit,
) -> Result<Option<Projection>> {
    let mut found = None;
    for c in unit
        .changes
        .iter()
        .filter(|c| c.domain == "platform" && c.kind == "managed-file")
    {
        let known = read_entity(db, "platform", "managed-file", &c.entity_id)?;
        let current = &known["fields"];
        let value = |key: &str| {
            c.fields
                .get(key)
                .map_or(&current[key]["value"], |f| &f.value)
        };
        let existing =
            current["moduleKey"]["value"] == "platform" && current["path"]["value"] == HOME;
        if !existing && !(value("moduleKey") == "platform" && value("path") == HOME) {
            continue;
        }
        require(
            value("moduleKey") == "platform"
                && value("path") == HOME
                && value("fileExtension") == "json"
                && value("fileId") == c.entity_id.as_str()
                && value("deletedAt").is_null()
                && (existing || known["revision"] == "0"),
            INVALID,
        )?;
        found = Some(c);
    }
    let Some(file) = found else { return Ok(None) };
    let t = &unit.transaction;
    let version = row(unit, "managed-file-version")?;
    let object = row(unit, "file-object")?;
    let key = file.key();
    require(
        unit.changes.len() == 3
            && t.dependencies.len() == 3
            && unit.changes.iter().all(|c| {
                c.domain == "platform"
                    && c.op == "upsert"
                    && c.patch.is_none()
                    && (c.kind == "managed-file" || c.base_revision.is_none())
            })
            && t.dependencies
                .iter()
                .all(|d| d.write && (d.key == key || d.head.is_empty() && d.readers.is_empty())),
        INVALID,
    )?;
    let blob: Blob = serde_json::from_value(field(file, "body")?.clone())?;
    let doc = document(base, &blob)?;
    let revision = field(version, "revision")?.as_i64().ok_or(INVALID)?;
    let prior = field(version, "previousVersionId")?;
    let dep = t
        .dependencies
        .iter()
        .find(|d| d.key == key)
        .ok_or(INVALID)?;
    let mut parents: BTreeSet<String> = dep.readers.iter().cloned().collect();
    if !dep.head.is_empty() {
        require(parents.insert(dep.head.clone()), INVALID)?;
    }
    require(
        revision >= 1
            && (revision == 1) == prior.is_null()
            && file
                .fields
                .get("revision")
                .is_none_or(|field| field.value == revision)
            && field(version, "createdAt")?.as_i64().is_some()
            && field(version, "createdAt")? == field(version, "updatedAt")?
            && field(object, "createdAt")?.as_i64().is_some()
            && field(object, "createdAt")? == field(object, "updatedAt")?
            && field(version, "fileId")? == &file.entity_id
            && field(version, "versionId")? == &version.entity_id
            && field(version, "objectId")? == &object.entity_id
            && field(version, "requestId")? == &t.request_id
            && field(version, "expectedState")?.is_null()
            && field(version, "deletedAt")?.is_null()
            && (field(version, "contentDeleted")? == false
                || field(version, "contentDeleted")? == 0),
        INVALID,
    )?;
    require(
        field(object, "objectId")? == &object.entity_id
            && field(object, "contentHash")? == &blob.sha256
            && *field(object, "size")? == blob.bytes.0
            && *field(object, "relativePath")? == relative("platform", &object.entity_id)?
            && field(object, "mime")?.is_null()
            && field(object, "deletedAt")?.is_null()
            && object.blobs.len() == 1
            && json!(object.blobs[0]) == json!(blob)
            && version.blobs.is_empty()
            && (file.blobs.is_empty()
                || unit.file_resolution.is_some()
                    && file.blobs.len() == 1
                    && json!(file.blobs[0]) == json!(blob)),
        INTEGRITY,
    )?;
    let control = json!({"contentDeleted":false,"contentHash":blob.sha256,"expectedRevision":revision-1,"expectedState":null,"fileExtension":"json","fileId":file.entity_id,"mime":null,"moduleKey":"platform","objectId":object.entity_id,"path":HOME,"requestId":t.request_id,"size":blob.bytes.0,"versionId":version.entity_id});
    require(
        *field(version, "requestDigest")? == digest(canonical(&control)?),
        INTEGRITY,
    )?;
    let mut previous = heads(db, &t.epoch, &key)?;
    if parents.len() > 1 && unit.file_resolution.is_none() {
        require(
            read_entity(db, "platform", "managed-file", &file.entity_id)?["conflicts"] == json!([]),
            CONFLICT,
        )?;
    }
    let mut linked = false;
    for id in &parents {
        let parent = member(db, id, &file.entity_id)?;
        linked |= prior == &row(&parent, "managed-file-version")?.entity_id;
        previous.remove(id);
    }
    let expected = if parents.is_empty()
        && version
            .fields
            .get("retiredParent")
            .is_some_and(|flag| flag.value == true)
    {
        let ancestor = prior.as_str().ok_or(INVALID)?;
        require(
            previous.is_empty() && is_id(ancestor) && revision > 1 && file.base_revision.is_none(),
            CONFLICT,
        )?;
        digest(format!("{}\0{HOME}\0{}", t.space_id, ancestor))
    } else if parents.is_empty() {
        require(previous.is_empty() && prior.is_null(), CONFLICT)?;
        digest(format!("{HOME}\0"))
    } else {
        require(linked, CONFLICT)?;
        if parents.len() > 1 {
            fingerprint(&parents)
        } else {
            digest(format!(
                "{}\0{HOME}\0{}",
                t.space_id,
                prior.as_str().ok_or(INVALID)?
            ))
        }
    };
    require(doc["priorState"] == expected, CONFLICT)?;
    let mut conflict = false;
    for id in &previous {
        let sibling = member(db, id, &file.entity_id)?;
        let other: Blob =
            serde_json::from_value(field(row(&sibling, "managed-file")?, "body")?.clone())?;
        conflict |= document(base, &other)?["value"] != doc["value"];
    }
    let merged = !previous.is_empty() && !conflict;
    let mut skip = conflict;
    if merged {
        let local=db.query_row("SELECT o.content_hash,o.size FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN file_objects o USING(object_id) WHERE f.file_id=?",[&file.entity_id],|r|Ok(Blob{sha256:r.get(0)?,bytes:Sequence(r.get(1)?)}))?;
        skip = document(base, &local)?["value"] == doc["value"];
    }
    previous.insert(t.id.clone());
    Ok(Some(Projection {
        heads: previous,
        conflict,
        merged,
        skip,
    }))
}
