use super::*;
#[derive(Clone)]
pub struct View {
    pub subject: String,
    pub dataset: String,
    pub collection: String,
    pub channel: String,
    pub declared: Grants,
    pub granted: Grants,
    pub fields: Vec<String>,
}
impl View {
    pub(super) fn allowed(&self, field: &str, purpose: &str) -> bool {
        f::Scope {
            subject: self.subject.clone(),
            dataset: self.dataset.clone(),
            field: field.into(),
            channel: self.channel.clone(),
            purpose: purpose.into(),
        }
        .allowed(&self.declared, &self.granted)
    }
    pub(super) fn check(&self, catalog: &Catalog) -> Result<()> {
        require(
            !self.fields.is_empty()
                && self.fields.iter().all(|id| {
                    self.allowed(id, "read")
                        && catalog.get(id).is_some_and(|d| {
                            d.kind == Class::Field
                                && !d.description.retired
                                && d.parent == self.collection
                        })
                })
                && catalog
                    .get(&self.collection)
                    .is_some_and(|d| d.parent == self.dataset && !d.description.retired)
                && catalog
                    .get(&self.dataset)
                    .is_some_and(|d| d.kind == Class::Dataset && !d.description.retired),
            ACCESS,
        )
    }
    pub(super) fn visible(&self, raw: Row, catalog: &Catalog) -> Result<Row> {
        let mut cells = Map::new();
        let mut conflicts = Map::new();
        let mut read_only = Map::new();
        for key in &self.fields {
            let d = &catalog[key];
            let cell = d.convert(&raw.cells.get(key).cloned().unwrap_or_default())?;
            d.field()?.resolve(&cell, false).map_err(Error)?;
            if let Some(branches) = raw.conflicts.as_ref().and_then(|c| c.get(key)) {
                conflicts.insert(
                    key.clone(),
                    branches
                        .iter()
                        .map(|c| d.convert(c))
                        .collect::<Result<Vec<_>>>()?,
                );
            }
            if conflicts.contains_key(key)
                || !self.allowed(key, "write")
                || d.source != self.subject && d.source != catalog[&self.collection].source
                || !d.successor.is_empty()
            {
                read_only.insert(key.clone(), true);
            }
            cells.insert(key.clone(), cell);
        }
        Ok(Row {
            entity: raw.entity,
            revision: raw.revision,
            cells,
            conflicts: Some(conflicts),
            read_only: Some(read_only),
        })
    }
}
pub(super) fn catalog(db: &Connection) -> Result<Catalog> {
    let mut stmt = db.prepare("SELECT body FROM sparse_catalog ORDER BY id")?;
    let mut result = Catalog::new();
    for raw in stmt.query_map([], |r| r.get::<_, String>(0))? {
        let d: Descriptor = serde_json::from_str(&raw?)?;
        result.insert(d.id.clone(), d);
    }
    Ok(result)
}
pub(super) fn walk(
    db: &Connection,
    collection: &str,
    visit: impl FnMut(Record) -> Result<()>,
) -> Result<()> {
    walk_selected(db, collection, "", visit)
}
pub(super) fn walk_selected(
    db: &Connection,
    collection: &str,
    entity: &str,
    mut visit: impl FnMut(Record) -> Result<()>,
) -> Result<()> {
    let mut stmt=db.prepare("SELECT entity_id,collection,deleted,business_time,created_at,revision,payload FROM sparse_records WHERE (?1='' OR (collection=?1 AND deleted=0)) AND (?2='' OR entity_id=?2) ORDER BY entity_id")?;
    let mut rows = stmt.query([collection, entity])?;
    let mut items = db.prepare(
        "SELECT field,element,body FROM sparse_items WHERE entity=? ORDER BY field,position",
    )?;
    let mut branches = db.prepare(
        "SELECT field,head,body FROM sparse_conflicts WHERE entity=? ORDER BY field,head",
    )?;
    while let Some(r) = rows.next()? {
        let mut row = Row {
            entity: r.get(0)?,
            revision: r.get(5)?,
            cells: serde_json::from_str(&r.get::<_, String>(6)?)?,
            ..Default::default()
        };
        let mut iter = items.query([&row.entity])?;
        while let Some(i) = iter.next()? {
            row.cells
                .get_mut(&i.get::<_, String>(0)?)
                .ok_or(BAD)?
                .value
                .items
                .get_or_insert_default()
                .push(f::Item {
                    id: i.get(1)?,
                    value: serde_json::from_str(&i.get::<_, String>(2)?)?,
                })
        }
        let mut iter = branches.query([&row.entity])?;
        while let Some(i) = iter.next()? {
            row.conflicts
                .get_or_insert_default()
                .entry(i.get(0)?)
                .or_default()
                .push(Cell {
                    head: i.get(1)?,
                    value: serde_json::from_str(&i.get::<_, String>(2)?)?,
                })
        }
        visit(Record {
            row,
            collection: r.get(1)?,
            deleted: r.get(2)?,
            business_time: r.get(3)?,
            created_at: r.get(4)?,
        })?
    }
    Ok(())
}
#[derive(Serialize)]
struct Original<'a> {
    cell: &'a Cell,
    entity: &'a str,
    field: &'a str,
}
impl Root {
    pub fn export_sparse(&self, out: impl Write, view: Option<&View>) -> Result<()> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        Self::emit_sparse(&stores.db[1], out, view)
    }
    pub(super) fn emit_sparse(
        db: &Connection,
        mut out: impl Write,
        view: Option<&View>,
    ) -> Result<()> {
        let catalog = catalog(db)?;
        if let Some(v) = view {
            v.check(&catalog)?
        }
        let mut hash = Sha256::new();
        let mut emit = |kind: &str, content: String| -> Result<()> {
            let line = format!("{{\"type\":\"{kind}\",\"content\":{content}}}\n");
            out.write_all(line.as_bytes())?;
            hash.update(line);
            Ok(())
        };
        emit(
            "format",
            body(
                &json!({"checksum":"sha256 of preceding UTF-8 lines including LF","missing":"absent cell","numbers":"coefficient * 10^-Scale","restricted":view.is_some(),"time":"UTC with precision, zone and local day","version":SPARSE_FORMAT}),
            )?,
        )?;
        for (key, d) in &catalog {
            let mut d = d.clone();
            if let Some(v) = view {
                match d.kind {
                    Class::Dataset if key == &v.dataset => (),
                    Class::Collection if key == &v.collection => (),
                    Class::Option if v.fields.contains(&d.parent) => (),
                    Class::Field if v.fields.contains(key) => {
                        if !v.fields.contains(&d.successor) {
                            d.successor.clear()
                        }
                        if d.target != v.collection {
                            d.target.clear()
                        }
                    }
                    _ => continue,
                }
            }
            emit("descriptor", body(&d)?)?
        }
        walk(db, view.map_or("", |v| &v.collection), |mut r| {
            if let Some(v) = view {
                let mut row = v.visible(r.row, &catalog)?;
                row.revision = 0;
                return emit("record", body(&row)?);
            }
            if !r.row.cells.iter().any(|(k, c)| {
                catalog
                    .get(k)
                    .is_some_and(|d| d.timeline && !d.description.retired)
                    && c.value.kind == Kind::Instant
            }) {
                r.business_time.clear()
            }
            for (field, cell) in &mut r.row.cells {
                let next = catalog.get(field).ok_or(BAD)?.convert(cell)?;
                if next.value.kind != cell.value.kind || next.value.measure != cell.value.measure {
                    emit(
                        "originalCell",
                        body(&Original {
                            cell,
                            entity: &r.row.entity,
                            field,
                        })?,
                    )?;
                    *cell = next
                }
            }
            emit("record", body(&r)?)
        })?;
        if view.is_none() {
            for (kind, sql) in [
                (
                    "signedTransaction",
                    "SELECT json_object('id',id,'isolation',isolation,'envelope',json(envelope)) FROM sparse_journal WHERE pending=0 ORDER BY id",
                ),
                (
                    "fieldConflict",
                    "SELECT json_object('entity',entity,'field',field,'id',group_id) FROM sparse_groups ORDER BY entity,field",
                ),
                (
                    "edition",
                    "SELECT json_object('id',id,'version',version) FROM sparse_editions ORDER BY version",
                ),
                (
                    "description",
                    "SELECT json_object('version',version,'descriptor',json(body)) FROM sparse_descriptions ORDER BY version,id",
                ),
                (
                    "identity",
                    "SELECT json_object('id',id,'kind',kind,'source',source,'parent',parent,'createdBy',created_by) FROM sparse_ids ORDER BY id",
                ),
                (
                    "history",
                    "SELECT json_object('entity',entity,'field',field,'revision',revision,'cell',json(body)) FROM sparse_history ORDER BY entity,field,revision",
                ),
                (
                    "relation",
                    "SELECT json_object('entity',entity,'field',field,'target',target) FROM sparse_links ORDER BY entity,field,target",
                ),
                (
                    "object",
                    "SELECT json_object('id',object_id,'sha256',sha256,'bytes',bytes,'layout',layout) FROM sparse_objects ORDER BY object_id",
                ),
                (
                    "attachment",
                    "SELECT json_object('id',attachment,'version',version_id,'object',object_id,'predecessor',predecessor,'name',name,'mime',mime,'deleted',deleted) FROM sparse_attachments ORDER BY version_id",
                ),
                (
                    "asset",
                    "SELECT json_object('entity',entity,'field',field,'version',version_id) FROM sparse_assets ORDER BY entity,field,version_id",
                ),
            ] {
                let mut stmt = db.prepare(sql)?;
                for raw in stmt.query_map([], |r| r.get::<_, String>(0))? {
                    emit(
                        kind,
                        body(&serde_json::value::RawValue::from_string(raw?)?)?,
                    )?
                }
            }
        }
        let sum = hash
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        writeln!(out, "{{\"type\":\"sha256\",\"content\":\"{sum}\"}}")?;
        Ok(())
    }
}
