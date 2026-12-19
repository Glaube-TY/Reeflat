use super::*;
use export::{catalog, walk, walk_selected};
#[derive(Default, Serialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct SparseQuery {
    pub fields: Vec<String>,
    pub sort: String,
    pub from: String,
    pub until: String,
    #[serde(rename = "Match")]
    pub equal: Option<SparseMatch>,
    pub after: Option<SparseCursor>,
    pub count: bool,
    pub limit: usize,
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct SparseMatch {
    pub field: String,
    pub equal: Fact,
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct SparseCursor {
    pub time: String,
    pub entity: String,
    pub scope: String,
    pub created_at: i64,
}
#[derive(Serialize, Default)]
#[serde(rename_all = "PascalCase")]
pub struct SparsePage {
    pub rows: Option<Vec<Row>>,
    pub next: Option<SparseCursor>,
    pub total: Option<i64>,
}
fn unbound(db: &Connection) -> Result<()> {
    require(
        !db.prepare("SELECT 1 FROM sparse_replica")?.exists([])?,
        Error("forbidden"),
    )
}
fn edition(db: &Connection) -> Result<(String, i64)> {
    Ok(
        db.query_row("SELECT catalog,revision FROM sparse_clock", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?,
    )
}
fn read_one(db: &Connection, collection: &str, entity: &str) -> Result<Record> {
    require(is_id(entity) && is_id(collection), INVALID_FACT)?;
    let mut found = None;
    walk_selected(db, collection, entity, |r| {
        found = Some(r);
        Ok(())
    })?;
    found.ok_or(PARENT)
}
fn axis(catalog: &Catalog, collection: &str) -> String {
    catalog
        .values()
        .find(|d| d.parent == collection && d.timeline && !d.description.retired)
        .map_or_else(String::new, |d| d.id.clone())
}
impl Root {
    pub fn sparse_catalog(&self, version: &str) -> Result<(String, Catalog)> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        let db = &s.db[1];
        let (current, _) = edition(db)?;
        if version.is_empty() || version == current {
            return Ok((current, catalog(db)?));
        }
        let mut stmt=db.prepare("SELECT d.body FROM sparse_descriptions d JOIN (SELECT id,max(version) version FROM sparse_descriptions WHERE version<=(SELECT version FROM sparse_editions WHERE id=?) GROUP BY id) USING(id,version)")?;
        let mut result = Map::new();
        for raw in stmt.query_map([version], |r| r.get::<_, String>(0))? {
            let d: Descriptor = serde_json::from_str(&raw?)?;
            result.insert(d.id.clone(), d);
        }
        Ok((version.into(), result))
    }
    pub fn define_sparse(
        &self,
        source: &f::SourceBinding,
        base: &str,
        confirmed: bool,
        changes: &[Descriptor],
    ) -> Result<String> {
        require(!changes.is_empty(), INVALID_FACT)?;
        let mut s = self.inner.lock().unwrap();
        s.check()?;
        let db = s.db[1].unchecked_transaction()?;
        unbound(&db)?;
        let (current, revision) = edition(&db)?;
        require(base == current, REV)?;
        let mut descriptors = catalog(&db)?;
        let mut registry = f::Registry::default();
        for kind in [
            Class::Dataset,
            Class::Collection,
            Class::Field,
            Class::Option,
        ] {
            for d in descriptors.values().filter(|d| d.kind == kind) {
                registry
                    .register(d.description.identity.clone())
                    .map_err(Error)?
            }
        }
        let version = revision + 1;
        let edition = id()?;
        let mut touched = Keys::new();
        for d in changes {
            require(touched.insert(d.id.clone()), REUSE)?;
            source
                .register(&mut registry, d.description.identity.clone())
                .map_err(Error)?;
            let mut parent = &d.parent;
            while !parent.is_empty() {
                let prior = descriptors.get(parent).ok_or(INVALID_FACT)?;
                require(!prior.description.retired, ACCESS)?;
                parent = &prior.parent
            }
            d.validate(&descriptors, false, confirmed)?;
            if !descriptors.contains_key(&d.id) {
                projection::claim(&db, &d.description.identity)?
            }
            let raw = body(d)?;
            db.execute("INSERT INTO sparse_catalog VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET version=excluded.version,body=excluded.body",params![d.id,raw,version])?;
            db.execute(
                "INSERT INTO sparse_descriptions VALUES(?,?,?)",
                params![d.id, version, raw],
            )?;
            descriptors.insert(d.id.clone(), d.clone());
        }
        db.execute(
            "INSERT INTO sparse_editions VALUES(?,?)",
            params![edition, version],
        )?;
        db.execute(
            "UPDATE sparse_clock SET revision=?,catalog=?",
            params![version, edition],
        )?;
        db.commit()?;
        s.changed();
        Ok(edition)
    }
    pub fn record_sparse_conflict(
        &self,
        entity: &str,
        field: &str,
        head: &str,
        candidate: Cell,
    ) -> Result<()> {
        require(
            !head.is_empty() && !candidate.head.is_empty() && head != candidate.head,
            INVALID_FACT,
        )?;
        let mut s = self.inner.lock().unwrap();
        s.check()?;
        let db = s.db[1].unchecked_transaction()?;
        unbound(&db)?;
        let descriptors = catalog(&db)?;
        let d = descriptors.get(field).ok_or(INVALID_FACT)?;
        d.field()?.resolve(&candidate, false).map_err(Error)?;
        let r = read_one(&db, &d.parent, entity)?;
        require(
            r.row.cells.get(field).is_some_and(|c| c.head == head),
            PARENT,
        )?;
        let raw = body(&candidate.value)?;
        if db.execute(
            "INSERT OR IGNORE INTO sparse_conflicts VALUES(?,?,?,?)",
            params![entity, field, candidate.head, raw],
        )? == 0
        {
            return require(db.prepare("SELECT 1 FROM sparse_conflicts WHERE entity=? AND field=? AND head=? AND body=?")?.exists(params![entity,field,candidate.head,raw])?,REUSE);
        }
        db.execute(
            "UPDATE sparse_records SET revision=revision+1 WHERE entity_id=?",
            [entity],
        )?;
        db.execute("UPDATE sparse_clock SET revision=revision+1", [])?;
        db.commit()?;
        s.changed();
        Ok(())
    }
    pub fn apply_sparse(&self, v: &View, p: &f::Patch, create: bool) -> Result<i64> {
        require(
            p.dataset == v.dataset
                && p.collection == v.collection
                && p.author == v.subject
                && p.channel == v.channel,
            ACCESS,
        )?;
        require(!create || !p.strict, Error(f::BASIS))?;
        let mut message = p.signing_bytes().map_err(Error)?;
        if create {
            message.push(b'+')
        }
        let fingerprint = digest(message);
        let mut s = self.inner.lock().unwrap();
        s.check()?;
        let db = s.db[1].unchecked_transaction()?;
        unbound(&db)?;
        let descriptors = catalog(&db)?;
        let (current, _) = edition(&db)?;
        let mut fields = Map::new();
        for d in descriptors
            .values()
            .filter(|d| d.kind == Class::Field && d.parent == v.collection)
        {
            fields.insert(d.id.clone(), d.field()?.clone());
        }
        let writes = p.writes.as_ref().ok_or(INVALID_FACT)?;
        for k in p.read_heads.iter().flat_map(|m| m.keys()) {
            let d = descriptors.get(k).ok_or(ACCESS)?;
            let permission = if writes.contains_key(k) {
                "write"
            } else {
                "read"
            };
            require(v.allowed(k, permission) && d.parent == v.collection, ACCESS)?;
            if permission == "write" {
                require(d.successor.is_empty(), Error(f::SUCCESSOR))?;
                require(
                    d.source == v.subject
                        || descriptors
                            .get(&v.collection)
                            .is_some_and(|group| group.source == d.source),
                    ACCESS,
                )?
            }
        }
        if let Some((old, n)) = db
            .query_row(
                "SELECT digest,revision FROM sparse_receipts WHERE request=?",
                [&p.request],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
        {
            require(old == fingerprint, REUSE)?;
            return Ok(n);
        }
        require(p.catalog == current, Error(f::BASIS))?;
        let mut record = if create {
            Record {
                row: Row {
                    entity: p.record.clone(),
                    revision: 1,
                    ..Default::default()
                },
                collection: v.collection.clone(),
                created_at: elapsed().as_micros() as i64,
                ..Default::default()
            }
        } else {
            read_one(&db, &v.collection, &p.record)?
        };
        require(
            !p.read_heads.iter().flat_map(|m| m.keys()).any(|k| {
                record
                    .row
                    .conflicts
                    .as_ref()
                    .is_some_and(|m| m.contains_key(k))
            }),
            REV,
        )?;
        let basis = f::Snapshot {
            dataset: v.dataset.clone(),
            collection: v.collection.clone(),
            record: p.record.clone(),
            catalog: p.catalog.clone(),
            revision: record.row.revision,
            fields,
            cells: record.row.cells,
            applied: Default::default(),
        };
        let next = p.apply(&basis, &v.declared, &v.granted).map_err(Error)?;
        let revision = if create { 1 } else { next.revision };
        record.row.revision = revision;
        record.row.cells = next.cells;
        if create {
            for d in descriptors.values().filter(|d| {
                d.parent == v.collection && d.kind == Class::Field && !d.description.retired
            }) {
                d.field()?
                    .resolve(
                        &record.row.cells.get(&d.id).cloned().unwrap_or_default(),
                        true,
                    )
                    .map_err(Error)?;
            }
            let group = descriptors.get(&v.collection).ok_or(ACCESS)?;
            require(
                group.parent == v.dataset && !group.description.retired,
                ACCESS,
            )?;
            projection::claim(
                &db,
                &f::Identity {
                    id: p.record.clone(),
                    source: group.source.clone(),
                    created_by: p.request.clone(),
                    kind: Class::Record,
                    parent: v.collection.clone(),
                },
            )?;
        }
        let mut payload = record.row.cells.clone();
        for c in payload.values_mut() {
            if c.value.items.is_some() {
                c.value.items = Some(vec![])
            }
        }
        let time = if let Some(c) = payload.get(&axis(&descriptors, &v.collection))
            && c.value.kind == Kind::Instant
        {
            term(&c.value)?
        } else {
            String::new()
        };
        db.execute("INSERT INTO sparse_records(entity_id,collection,deleted,business_time,created_at,revision,payload) VALUES(?,?,0,?,?,?,?) ON CONFLICT(entity_id) DO UPDATE SET revision=excluded.revision,business_time=excluded.business_time,payload=excluded.payload",params![p.record,v.collection,time,record.created_at,revision,body(&payload)?])?;
        for k in writes.keys() {
            let prior = basis.cells.get(k);
            if let Some(old) = prior {
                db.execute(
                    "INSERT INTO sparse_history VALUES(?,?,?,?)",
                    params![p.record, k, revision - 1, body(old)?],
                )?;
            }
            for table in ["sparse_items", "sparse_claims", "sparse_links"] {
                db.execute(
                    &format!("DELETE FROM {table} WHERE entity=? AND field=?"),
                    params![p.record, k],
                )?;
            }
            projection::store_field(
                &db,
                &record,
                descriptors.get(k).ok_or(INVALID_FACT)?,
                record.row.cells.get(k).ok_or(BAD)?,
                prior,
            )?
        }
        db.execute(
            "INSERT INTO sparse_receipts VALUES(?,?,?,?)",
            params![p.request, fingerprint, p.record, revision],
        )?;
        db.execute("UPDATE sparse_clock SET revision=revision+1", [])?;
        db.commit()?;
        s.changed();
        Ok(revision)
    }
    pub fn rebuild_sparse_projection(&self, v: &View, key: &str) -> Result<()> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        let db = &s.db[1];
        let descriptors = catalog(db)?;
        let d = descriptors.get(key).ok_or(ACCESS)?;
        require(
            d.parent == v.collection
                && v.allowed(key, "read")
                && f::Scope {
                    subject: v.subject.clone(),
                    dataset: v.dataset.clone(),
                    channel: "search-index".into(),
                    field: key.into(),
                    purpose: "read".into(),
                }
                .allowed(&v.declared, &v.granted),
            ACCESS,
        )?;
        require(
            !matches!(d.field()?.kind, Kind::Struct | Kind::Set | Kind::Sequence),
            INVALID_FACT,
        )?;
        let tx = s.db[2].unchecked_transaction()?;
        tx.execute("DELETE FROM sparse_terms WHERE field=?", [key])?;
        let axis = axis(&descriptors, &v.collection);
        walk(db, &v.collection, |row| {
            require(
                !row.row
                    .conflicts
                    .as_ref()
                    .is_some_and(|m| m.contains_key(key)),
                REV,
            )?;
            let cell = d.convert(&row.row.cells.get(key).cloned().unwrap_or_default())?;
            let val = d.field()?.resolve(&cell, false).map_err(Error)?;
            if matches!(val.kind, Kind::Missing | Kind::Null) {
                return Ok(());
            }
            let time = if row
                .row
                .cells
                .get(&axis)
                .is_some_and(|c| c.value.kind == Kind::Instant)
            {
                row.business_time
            } else {
                String::new()
            };
            tx.execute(
                "INSERT INTO sparse_terms VALUES(?,?,?,?,?,?)",
                params![
                    key,
                    serde_json::to_value(val.kind)?.as_str(),
                    term(&val)?,
                    time,
                    row.created_at,
                    row.row.entity
                ],
            )?;
            Ok(())
        })?;
        tx.execute(
            "INSERT OR REPLACE INTO sparse_projection VALUES(?,?)",
            params![key, edition(db)?.1],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn query_sparse(&self, view: &View, queries: &[SparseQuery]) -> Result<Vec<SparsePage>> {
        require((1..=32).contains(&queries.len()), INVALID_FACT)?;
        let s = self.inner.lock().unwrap();
        s.check()?;
        let db = &s.db[1];
        let descriptors = catalog(db)?;
        let (edition, revision) = edition(db)?;
        let timeline = axis(&descriptors, &view.collection);
        let mut permissions = vec![];
        for (key, d) in &descriptors {
            for role in ["read", "write"] {
                if d.parent == view.collection
                    && d.kind == Class::Field
                    && !d.description.retired
                    && view.allowed(key, role)
                {
                    permissions.push(format!("{role}{key}"))
                }
            }
        }
        permissions.sort();
        let rights = digest(permissions.join("/"));
        queries
            .iter()
            .map(|q| {
                let mut v = view.clone();
                v.fields = q.fields.clone();
                v.check(&descriptors)?;
                require((1..=256).contains(&q.limit), INVALID_FACT)?;
                require(
                    (timeline.is_empty() || v.allowed(&timeline, "read"))
                        && (q.sort.is_empty() || q.sort == timeline)
                        && (!timeline.is_empty() || q.from.is_empty() && q.until.is_empty()),
                    ACCESS,
                )?;
                let mut spec = q.clone();
                spec.after = None;
                let scope = hash(&(
                    revision,
                    &v.subject,
                    &v.channel,
                    &rights,
                    &edition,
                    &v.collection,
                    spec,
                ))?;
                if let Some(cursor) = &q.after {
                    require(scope == cursor.scope, REV)?
                }
                let mut args: Vec<String> = vec![];
                let (connection, mut sql) = if let Some(filter) = &q.equal {
                    let d = descriptors.get(&filter.field).ok_or(ACCESS)?;
                    require(
                        d.parent == v.collection
                            && !d.description.retired
                            && v.allowed(&filter.field, "read"),
                        ACCESS,
                    )?;
                    require(
                        filter.equal.kind == d.field()?.kind
                            && filter.equal.measure == d.field()?.measure,
                        INVALID_FACT,
                    )?;
                    d.field()?
                        .resolve(
                            &Cell {
                                head: edition.clone(),
                                value: filter.equal.clone(),
                            },
                            false,
                        )
                        .map_err(Error)?;
                    args.extend([
                        d.id.clone(),
                        serde_json::to_value(filter.equal.kind)?
                            .as_str()
                            .ok_or(BAD)?
                            .into(),
                        term(&filter.equal)?,
                    ]);
                    require(
                        s.db[2]
                            .prepare(
                                "SELECT 1 FROM sparse_projection WHERE field=? AND revision=?",
                            )?
                            .exists(params![d.id, revision])?,
                        Error("sparse_index_not_ready"),
                    )?;
                    (
                        &s.db[2],
                        " FROM sparse_terms WHERE field=? AND kind=? AND term=?".to_string(),
                    )
                } else {
                    args.push(v.collection.clone());
                    (
                        db,
                        " FROM sparse_records WHERE collection=? AND deleted=0".to_string(),
                    )
                };
                for (value, clause) in [
                    (&q.from, " AND business_time>=?"),
                    (&q.until, " AND business_time<?"),
                ] {
                    if !value.is_empty() {
                        let mut val = Fact {
                            kind: Kind::Instant,
                            ..Default::default()
                        };
                        val.time.utc = value.clone();
                        let text = term(&val)?;
                        if value == &q.from
                            && let Some(c) = &q.after
                        {
                            require(c.time >= text, INVALID_FACT)?
                        }
                        sql.push_str(clause);
                        args.push(text)
                    }
                }
                let mut page = SparsePage::default();
                if q.count {
                    page.total = Some(connection.query_row(
                        &format!("SELECT count(*){sql}"),
                        rusqlite::params_from_iter(&args),
                        |r| r.get(0),
                    )?)
                }
                if let Some(c) = &q.after {
                    sql.push_str(
                        " AND (business_time,created_at,entity_id)>(?,CAST(? AS INTEGER),?)",
                    );
                    args.extend([c.time.clone(), c.created_at.to_string(), c.entity.clone()])
                }
                let mut stmt = connection.prepare(&format!(
                    "SELECT entity_id{sql} ORDER BY business_time,created_at,entity_id LIMIT {}",
                    q.limit + 1
                ))?;
                let keys = stmt
                    .query_map(rusqlite::params_from_iter(&args), |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for key in keys.iter().take(q.limit) {
                    let r = read_one(db, &v.collection, key)?;
                    if keys.len() > q.limit {
                        page.next = Some(SparseCursor {
                            time: r.business_time,
                            entity: key.clone(),
                            scope: scope.clone(),
                            created_at: r.created_at,
                        })
                    }
                    page.rows
                        .get_or_insert_default()
                        .push(v.visible(r.row, &descriptors)?)
                }
                Ok(page)
            })
            .collect()
    }
}
