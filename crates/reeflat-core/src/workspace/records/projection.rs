use super::*;
#[derive(Clone, Default, Serialize, Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
pub struct Row {
    pub entity: String,
    pub revision: i64,
    pub cells: Map<Cell>,
    pub read_only: Option<Map<bool>>,
    pub conflicts: Option<Map<Vec<Cell>>>,
}
#[derive(Clone, Default, Serialize, Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
pub struct Record {
    #[serde(flatten)]
    pub row: Row,
    pub collection: String,
    pub business_time: String,
    pub created_at: i64,
    pub deleted: bool,
}
pub(super) fn term(v: &Fact) -> Result<String> {
    match v.kind {
        Kind::Instant => {
            time::OffsetDateTime::parse(&v.time.utc, &time::format_description::well_known::Rfc3339)
                .map_err(|_| INVALID_FACT)?
                .to_offset(time::UtcOffset::UTC)
                .format(time::macros::format_description!(
                    "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:9]Z"
                ))
                .map_err(|_| INVALID_FACT)
        }
        Kind::Text | Kind::Boolean | Kind::Integer | Kind::Decimal | Kind::Reference => {
            Ok(v.scalar.clone())
        }
        _ => Err(INVALID_FACT),
    }
}
pub(super) fn claim(db: &Connection, i: &f::Identity) -> Result<()> {
    let kind = serde_json::to_value(&i.kind)?;
    require(
        db.execute(
            "INSERT OR IGNORE INTO sparse_ids VALUES(?,?,?,?,?)",
            params![i.id, kind.as_str(), i.source, i.parent, i.created_by],
        )? == 1,
        REUSE,
    )
}
type History<'a> = Vec<(&'a Event, Cell)>;
fn merge(history: &History<'_>) -> Result<Fact> {
    let mut seen = BTreeMap::new();
    let mut live = Map::new();
    for (event, cell) in history {
        for item in cell.value.items.iter().flatten() {
            if let Some(old) = seen.insert(&item.id, item) {
                require(old == item, REUSE)?;
                continue;
            }
            if !history.iter().any(|(later, next)| {
                later.past.contains(&event.id)
                    && !next.value.items.iter().flatten().any(|i| i.id == item.id)
            }) {
                live.insert(item.id.clone(), item.clone());
            }
        }
    }
    Ok(Fact {
        kind: Kind::Set,
        items: Some(live.into_values().collect()),
        ..Default::default()
    })
}
pub(super) fn store_field(
    db: &Connection,
    row: &Record,
    d: &Descriptor,
    cell: &Cell,
    previous: Option<&Cell>,
) -> Result<()> {
    let entity = &row.row.entity;
    let v = &cell.value;
    if matches!(v.kind, Kind::Clear | Kind::Null) {
        return Ok(());
    }
    if !row.deleted && d.unique {
        let mut normalized = term(v)?;
        if v.kind == Kind::Decimal && normalized != "0" {
            let mut scale = v.measure.scale;
            while scale > 0 && normalized.ends_with('0') {
                normalized.pop();
                scale -= 1
            }
            if scale != 0 {
                normalized.push_str(&format!("e-{scale}"))
            }
        }
        require(
            db.execute(
                "INSERT OR IGNORE INTO sparse_claims VALUES(?,?,?)",
                params![d.id, normalized, entity],
            )? == 1,
            REV,
        )?;
    }
    let mut targets = Keys::new();
    if v.kind == Kind::Reference {
        targets.insert(v.scalar.clone());
    }
    for (position, item) in v.items.iter().flatten().enumerate() {
        if !previous.is_some_and(|old| old.value.items.iter().flatten().any(|i| i.id == item.id)) {
            claim(
                db,
                &f::Identity {
                    id: item.id.clone(),
                    kind: Class::Element,
                    parent: d.id.clone(),
                    source: d.source.clone(),
                    created_by: cell.head.clone(),
                },
            )?;
        }
        db.execute(
            "INSERT INTO sparse_items VALUES(?,?,?,?,?)",
            params![entity, d.id, item.id, position, body(&item.value)?],
        )?;
        targets.insert(item.value.scalar.clone());
    }
    if !row.deleted && !d.target.is_empty() {
        for target in targets {
            require(db.execute("INSERT INTO sparse_links SELECT ?,?,entity_id FROM sparse_records WHERE entity_id=? AND collection=? AND deleted=0",params![entity,d.id,target,d.target])?==1,PARENT)?;
        }
    }
    Ok(())
}
fn save(db: &Connection, catalog: &Catalog, row: &Record) -> Result<()> {
    let mut payload = row.row.cells.clone();
    let mut business_time = String::new();
    for (id, cell) in &mut payload {
        let d = catalog.get(id).ok_or(INVALID_FACT)?;
        store_field(db, row, d, cell, None)?;
        if cell.value.items.is_some() {
            cell.value.items = Some(vec![])
        }
        if d.timeline && !d.description.retired && cell.value.kind == Kind::Instant {
            business_time = term(&cell.value)?
        }
    }
    db.execute(
        "UPDATE sparse_records SET business_time=?,payload=? WHERE entity_id=?",
        params![business_time, body(&payload)?, row.row.entity],
    )?;
    Ok(())
}
fn attachment(
    db: &Connection,
    catalog: &Catalog,
    t: &Transaction,
    op: &Operation,
    m: &Manifest,
) -> Result<()> {
    for (key, kind) in [
        (&m.attachment_id, Class::Attachment),
        (&m.version_id, Class::Version),
        (&m.object_id, Class::Object),
    ] {
        if kind == Class::Attachment && !op.predecessor.is_empty() {
            continue;
        }
        let parent = if kind == Class::Version {
            &m.attachment_id
        } else {
            &t.dataset
        };
        claim(
            db,
            &f::Identity {
                id: key.clone(),
                kind,
                parent: parent.clone(),
                source: catalog[&op.collection].source.clone(),
                created_by: t.request.clone(),
            },
        )?
    }
    db.execute(
        "INSERT INTO sparse_objects VALUES(?,?,?,?)",
        params![m.object_id, m.sha256, m.bytes, m.layout],
    )?;
    db.execute(
        "INSERT INTO sparse_attachments VALUES(?,?,?,NULLIF(?,''),?,?,0)",
        params![
            m.version_id,
            m.attachment_id,
            m.object_id,
            op.predecessor,
            op.name,
            op.mime
        ],
    )?;
    for (key, _) in op.changes() {
        db.execute(
            "INSERT INTO sparse_assets VALUES(?,?,?)",
            params![op.entity, key, m.version_id],
        )?;
    }
    Ok(())
}
pub(super) fn project(db: &Connection, events: &[Event]) -> Result<(String, bool)> {
    for table in [
        "groups",
        "links",
        "claims",
        "items",
        "history",
        "conflicts",
        "receipts",
    ] {
        db.execute(&format!("DELETE FROM sparse_{table}"), [])?;
    }
    db.execute_batch("DELETE FROM sparse_assets WHERE version_id NOT IN (SELECT id FROM sparse_ids WHERE source IN (SELECT source FROM record_collections));
 DELETE FROM sparse_attachments WHERE version_id NOT IN (SELECT id FROM sparse_ids WHERE source IN (SELECT source FROM record_collections));
 DELETE FROM sparse_objects WHERE object_id NOT IN (SELECT id FROM sparse_ids WHERE source IN (SELECT source FROM record_collections));
 DELETE FROM sparse_records WHERE collection NOT IN (SELECT collection FROM record_collections);
 DELETE FROM sparse_descriptions WHERE version<0;
 DELETE FROM sparse_catalog WHERE version<0;
 DELETE FROM sparse_editions WHERE version<0;
 DELETE FROM sparse_ids WHERE source NOT IN (SELECT source FROM record_collections);")?;
    let b = snapshot(events)?;
    for identity in b.identities.values() {
        require(!db.prepare("SELECT 1 FROM sparse_ids WHERE id=? UNION ALL SELECT 1 FROM record_collections WHERE source=?")?.exists(params![identity.id,identity.source])?,REUSE)?
    }
    let mut rows = Map::new();
    let mut versions: Map<Map<History<'_>>> = Map::new();
    let mut edition = String::new();
    let mut proof = vec![];
    let mut conflict = false;
    for (n, event) in events.iter().enumerate() {
        let t = &event.envelope.transaction;
        proof.push(format!("{}{}", event.id, event.blocked));
        if !event.blocked.is_empty() {
            continue;
        }
        for (index, op) in t.operations.iter().enumerate() {
            let head = event.head(index);
            let position = (n * 256 + index + 1) as i64;
            if let Some(d) = &op.descriptor {
                let kind = serde_json::to_value(&d.kind)?;
                db.execute(
                    "INSERT OR IGNORE INTO sparse_ids VALUES(?,?,?,?,?)",
                    params![d.id, kind.as_str(), d.source, d.parent, d.created_by],
                )?;
                let version = position - (1 << 52);
                let raw = body(d)?;
                db.execute("INSERT INTO sparse_catalog VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET version=excluded.version,body=excluded.body",params![d.id,raw,version])?;
                db.execute(
                    "INSERT INTO sparse_descriptions VALUES(?,?,?)",
                    params![d.id, version, raw],
                )?;
                edition = head;
                db.execute(
                    "INSERT INTO sparse_editions VALUES(?,?)",
                    params![edition, version],
                )?;
                continue;
            }
            if op.action == "check" {
                continue;
            }
            let id = &op.entity;
            if op.action == "create" {
                claim(db, b.identities.get(id).ok_or(PARENT)?)?;
                rows.insert(
                    id.clone(),
                    Record {
                        collection: op.collection.clone(),
                        created_at: position,
                        row: Row {
                            entity: id.clone(),
                            ..Default::default()
                        },
                        deleted: b.life.get(id) != Some(&true),
                        ..Default::default()
                    },
                );
            }
            let row = rows.get_mut(id).ok_or(PARENT)?;
            row.row.revision += 1;
            for (field, v) in op.changes() {
                versions
                    .entry(id.clone())
                    .or_default()
                    .entry(field.clone())
                    .or_default()
                    .push((
                        event,
                        Cell {
                            head: head.clone(),
                            value: v.clone(),
                        },
                    ));
            }
        }
        db.execute(
            "INSERT INTO sparse_receipts VALUES(?,?,?,?)",
            params![t.request, event.id, t.operations[0].entity, n + 1],
        )?;
    }
    for (id, r) in &rows {
        db.execute("INSERT INTO sparse_records(entity_id,collection,deleted,business_time,created_at,revision,payload) VALUES(?,?,?,'',?,?,'{}')",params![id,r.collection,r.deleted,r.created_at,r.row.revision])?;
    }
    for (id, fields) in versions {
        let row = rows.get_mut(&id).ok_or(PARENT)?;
        for (field, history) in fields {
            let mut variants = Keys::new();
            let mut active = vec![];
            let d = b.catalog.get(&field).ok_or(INVALID_FACT)?;
            for (i, (event, cell)) in history.iter().enumerate() {
                db.execute(
                    "INSERT INTO sparse_history VALUES(?,?,?,?)",
                    params![id, field, i + 1, body(cell)?],
                )?;
                if history[i + 1..]
                    .iter()
                    .any(|(later, _)| later.past.contains(&event.id))
                {
                    continue;
                }
                variants.insert(body(&d.convert(cell)?.value)?);
                active.push(cell)
            }
            let mut selected = (*active.first().ok_or(BAD)?).clone();
            if d.field()?.kind == Kind::Set && active.len() > 1 {
                selected.value = merge(&history)?
            } else if variants.len() > 1 {
                conflict = true;
                let mut candidates = Keys::new();
                for cell in active {
                    let raw = body(&cell.value)?;
                    candidates.insert(format!("{}{}", cell.head, digest(&raw)));
                    db.execute(
                        "INSERT INTO sparse_conflicts VALUES(?,?,?,?)",
                        params![id, field, cell.head, raw],
                    )?;
                }
                let group = hash(&candidates)?;
                proof.push(format!("{id}/{field}/{group}"));
                db.execute(
                    "INSERT INTO sparse_groups VALUES(?,?,?)",
                    params![id, field, group],
                )?;
            }
            row.row.cells.insert(field, selected);
        }
        save(db, &b.catalog, row)?
    }
    for event in events.iter().filter(|e| e.blocked.is_empty()) {
        let t = &event.envelope.transaction;
        for op in &t.operations {
            if let Some(m) = &op.manifest {
                attachment(db, &b.catalog, t, op, m)?
            }
        }
    }
    db.execute(
        "UPDATE sparse_clock SET revision=revision+1,catalog=?",
        [edition],
    )?;
    proof.sort();
    Ok((hash(&(proof, rows, b.catalog))?, conflict))
}
