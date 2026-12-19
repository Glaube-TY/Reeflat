use super::*;
#[derive(Default, Clone)]
pub(super) struct Access {
    reads: Keys,
    writes: Keys,
}
#[derive(Clone)]
pub(super) struct Event {
    pub envelope: Envelope,
    pub id: String,
    pub past: Keys,
    pub blocked: String,
    access: Access,
}
impl Event {
    pub fn head(&self, i: usize) -> String {
        derived(&format!("{}/{i}", self.id))
    }
}
pub(super) fn tips(events: &[Event]) -> Option<Vec<String>> {
    let mut keys = Keys::new();
    for e in events {
        keys.insert(e.id.clone());
        for p in e.envelope.transaction.parents.iter().flatten() {
            keys.remove(p);
        }
    }
    (!keys.is_empty()).then(|| keys.into_iter().collect())
}
impl Member {
    pub(super) fn check(&self, t: &Transaction) -> Result<()> {
        require(t.dataset == self.dataset, ACCESS)?;
        for op in &t.operations {
            let n = op.changes().count();
            require(
                op.manifest.is_some()
                    || op.predecessor.is_empty() && op.name.is_empty() && op.mime.is_empty(),
                INVALID_FACT,
            )?;
            if matches!(op.action.as_str(), "describe" | "reinstate") {
                require(
                    self.schema
                        && op
                            .descriptor
                            .as_ref()
                            .is_some_and(|d| d.source == self.source)
                        && op.entity.is_empty()
                        && op.collection.is_empty()
                        && n + op.reads().count() == 0
                        && !op.strict
                        && op.manifest.is_none(),
                    ACCESS,
                )?;
                continue;
            }
            require(
                op.descriptor.is_none()
                    && is_id(&op.entity)
                    && op.entity.to_lowercase() == op.entity,
                INVALID_FACT,
            )?;
            match op.action.as_str() {
                "create" | "patch" | "resolve" => {
                    require(op.action != "create" || self.lifecycle, ACCESS)?;
                    require(n > 0, INVALID_FACT)?
                }
                "delete" | "restore" | "check" => require(
                    n == 0
                        && if op.action == "check" {
                            op.reads().next().is_some()
                        } else {
                            self.lifecycle
                        },
                    ACCESS,
                )?,
                _ => return Err(INVALID_FACT),
            }
            for (field, purpose) in op
                .reads()
                .map(|k| (k, "read"))
                .chain(op.changes().map(|(k, _)| (k, "write")))
            {
                require(
                    f::Scope {
                        subject: t.author.clone(),
                        dataset: t.dataset.clone(),
                        field: field.clone(),
                        purpose: purpose.into(),
                        channel: "local".into(),
                    }
                    .allowed(&self.declared, &self.granted),
                    ACCESS,
                )?
            }
            if let Some(m) = &op.manifest {
                m.validate().map_err(Error)?;
                require(
                    n == 1
                        && op
                            .changes()
                            .all(|(_, v)| v.kind == Kind::Reference && v.scalar == m.version_id)
                        && leaf(&op.name)
                        && op.mime.len() <= 255
                        && op.mime.contains('/')
                        && !op.mime.contains(['\r', '\n']),
                    INVALID_FACT,
                )?
            }
        }
        Ok(())
    }
}
#[derive(Default)]
pub(super) struct Snapshot {
    pub catalog: Catalog,
    pub identities: Map<f::Identity>,
    pub life: Map<bool>,
    heads: Map<Keys>,
}
impl Snapshot {
    fn note(&mut self, key: &str, event: &Event, i: usize) {
        let heads = self.heads.entry(key.into()).or_default();
        heads.retain(|head| !event.past.contains(&head[..64]));
        heads.insert(format!("{}/{i}", event.id));
    }
    fn entity(&mut self, t: &Transaction, op: &Operation) -> Result<()> {
        let c = self.catalog.get(&op.collection).ok_or(ACCESS)?;
        let identity = f::Identity {
            id: op.entity.clone(),
            kind: Class::Record,
            parent: op.collection.clone(),
            source: c.source.clone(),
            created_by: t.request.clone(),
        };
        require(
            self.identities
                .insert(op.entity.clone(), identity)
                .is_none(),
            REUSE,
        )
    }
}
pub(super) fn snapshot(events: &[Event]) -> Result<Snapshot> {
    let mut b = Snapshot::default();
    for e in events {
        let t = &e.envelope.transaction;
        for (i, op) in t.operations.iter().enumerate() {
            let id = &op.entity;
            if !e.blocked.is_empty() {
                if op.action == "delete" {
                    b.life.insert(id.clone(), false);
                    b.note(id, e, i)
                }
                continue;
            }
            if let Some(d) = &op.descriptor {
                b.catalog.insert(d.id.clone(), d.clone());
                b.identities
                    .insert(d.id.clone(), d.description.identity.clone());
                b.note(&format!("catalog/{}", d.id), e, i);
                continue;
            }
            if op.action == "create" {
                b.entity(t, op)?
            }
            if op.lifecycle() {
                b.life.insert(id.clone(), op.action != "delete");
                b.note(id, e, i)
            }
            if op.action != "check" {
                b.note(&format!("row/{id}"), e, i)
            }
            for (field, v) in op.changes() {
                b.note(&format!("{id}/{field}"), e, i);
                for item in v.items.iter().flatten() {
                    b.note(&format!("{id}/{field}/{}", item.id), e, i)
                }
            }
        }
    }
    Ok(b)
}
fn field<'a>(catalog: &'a Catalog, key: &str, collection: &str) -> Result<&'a Descriptor> {
    catalog
        .get(key)
        .filter(|d| d.parent == collection && d.kind == Class::Field && !d.description.retired)
        .ok_or(ACCESS)
}
pub(super) fn derive(
    prior: &[Event],
    t: &Transaction,
    member: &Member,
    access: &mut Access,
) -> Result<Vec<Option<Vec<String>>>> {
    member.check(t)?;
    let mut b = snapshot(prior)?;
    let mut touched = Keys::new();
    let mut result = vec![];
    for op in &t.operations {
        let mut deps = Keys::new();
        let mut need = |key: &str| {
            if let Some(heads) = b.heads.get(key) {
                for head in heads {
                    deps.insert(format!("{key}={head}"));
                }
            } else {
                deps.insert(format!("{key}="));
            }
        };
        let id = &op.entity;
        if let Some(d) = &op.descriptor {
            require(touched.insert(d.id.clone()), REUSE)?;
            let mut registry = f::Registry::default();
            let mut lineage = vec![];
            let mut parent = d.parent.as_str();
            while !parent.is_empty() {
                let ancestor = b.catalog.get(parent).ok_or(INVALID_FACT)?;
                require(!ancestor.description.retired, ACCESS)?;
                lineage.push(ancestor);
                parent = &ancestor.parent;
            }
            require(lineage.last().copied().unwrap_or(d).id == t.dataset, ACCESS)?;
            for ancestor in lineage.iter().rev() {
                registry
                    .register(ancestor.description.identity.clone())
                    .map_err(Error)?
            }
            registry
                .register(d.description.identity.clone())
                .map_err(Error)?;
            if let Some(old) = b.identities.get(&d.id) {
                require(old == &d.description.identity, REUSE)?
            }
            d.validate(&b.catalog, op.action == "reinstate", true)?;
            for key in [&d.id, &d.parent, &d.target, &d.successor] {
                if !key.is_empty() {
                    need(&format!("catalog/{key}"))
                }
            }
            b.catalog.insert(d.id.clone(), d.clone());
            b.identities
                .insert(d.id.clone(), d.description.identity.clone());
            access.writes.insert(format!("catalog/{}", d.id));
        } else {
            let c = b.catalog.get(&op.collection).ok_or(ACCESS)?;
            require(
                c.kind == Class::Collection
                    && c.parent == t.dataset
                    && !c.description.retired
                    && b.catalog
                        .get(&t.dataset)
                        .is_some_and(|d| !d.description.retired),
                ACCESS,
            )?;
            let source = c.source.clone();
            need(&format!("catalog/{}", t.dataset));
            need(&format!("catalog/{}", op.collection));
            need(id);
            require(touched.insert(id.clone()), REUSE)?;
            if op.action == "create" {
                require(!b.identities.contains_key(id), REUSE)?;
                b.identities.insert(
                    id.clone(),
                    f::Identity {
                        id: id.clone(),
                        kind: Class::Record,
                        parent: op.collection.clone(),
                        source: source.clone(),
                        created_by: t.request.clone(),
                    },
                );
                b.life.insert(id.clone(), true);
                for d in b.catalog.values().filter(|d| {
                    d.parent == op.collection && d.kind == Class::Field && !d.description.retired
                }) {
                    let field = d.field()?;
                    require(
                        !field.required
                            || field.default.is_some()
                            || op.changes().any(|(k, _)| k == &d.id),
                        Error(f::REQUIRED),
                    )?
                }
            } else {
                require(
                    b.identities
                        .get(id)
                        .is_some_and(|r| r.parent == op.collection)
                        && b.life.get(id).copied().unwrap_or(false) != (op.action == "restore"),
                    PARENT,
                )?
            }
            if op.lifecycle() {
                access.writes.insert(id.clone());
            } else {
                access.reads.insert(id.clone());
            }
            let row = format!("row/{id}");
            if op.action != "check" {
                access.writes.insert(row.clone());
            }
            if op.strict || matches!(op.action.as_str(), "delete" | "restore") {
                need(&row);
                access.reads.insert(row);
            }
            for key in op.reads() {
                field(&b.catalog, key, &op.collection)?;
                let cell = format!("{id}/{key}");
                need(&cell);
                need(&format!("catalog/{key}"));
                access.reads.insert(cell);
            }
            for (key, value) in op.changes() {
                let d = field(&b.catalog, key, &op.collection)?;
                require(d.source == source || member.source == d.source, ACCESS)?;
                let cell = format!("{id}/{key}");
                let mut variants = Keys::new();
                let mut found = false;
                for e in prior {
                    for (index, before) in e.envelope.transaction.operations.iter().enumerate() {
                        let active = b
                            .heads
                            .get(&cell)
                            .is_some_and(|h| h.contains(&format!("{}/{index}", e.id)));
                        let previous = before.writes.as_ref().and_then(|w| w.get(key));
                        if let Some(previous) = previous
                            && before.entity == *id
                        {
                            if active {
                                variants.insert(body(previous)?);
                            }
                            if value.kind == Kind::Set {
                                for item in value.items.iter().flatten() {
                                    for old in previous
                                        .items
                                        .iter()
                                        .flatten()
                                        .filter(|old| old.id == item.id)
                                    {
                                        require(old == item, REUSE)?
                                    }
                                }
                            }
                        }
                        if let (Some(m), Some(old)) = (&op.manifest, &before.manifest)
                            && m.attachment_id == old.attachment_id
                        {
                            require(
                                before.entity == *id
                                    && previous.is_some_and(|v| v.kind == Kind::Reference)
                                    && !op.predecessor.is_empty(),
                                REUSE,
                            )?;
                            found |= old.version_id == op.predecessor && active;
                        }
                    }
                }
                if op.manifest.is_some() {
                    require(d.target.is_empty(), INVALID_FACT)?;
                    require(op.predecessor.is_empty() || found, PARENT)?
                }
                need(&format!("catalog/{key}"));
                need(&cell);
                let definition = d.field()?;
                require(
                    variants.len() <= 1 || op.action == "resolve" || definition.kind == Kind::Set,
                    REV,
                )?;
                access.writes.insert(cell.clone());
                require(
                    value.kind != Kind::Missing
                        && (!definition.required
                            || !matches!(value.kind, Kind::Clear | Kind::Null)),
                    INVALID_FACT,
                )?;
                definition
                    .resolve(
                        &Cell {
                            head: t.request.clone(),
                            value: value.clone(),
                        },
                        false,
                    )
                    .map_err(Error)?;
                if d.unique && !matches!(value.kind, Kind::Null | Kind::Clear) {
                    require(
                        access
                            .writes
                            .insert(format!("unique/{key}/{}", term(value)?)),
                        REV,
                    )?;
                    access.reads.insert(cell.clone());
                }
                for k in b
                    .heads
                    .keys()
                    .filter(|s| s.starts_with(&format!("{cell}/")))
                {
                    need(k)
                }
                for item in value.items.iter().flatten() {
                    need(&format!("{cell}/{}", item.id))
                }
                if !d.target.is_empty() {
                    for target in value
                        .items
                        .iter()
                        .flatten()
                        .map(|i| &i.value)
                        .chain((value.kind == Kind::Reference).then_some(value))
                    {
                        let record = &target.scalar;
                        require(
                            target.kind == Kind::Reference
                                && b.life.get(record) == Some(&true)
                                && b.identities
                                    .get(record)
                                    .is_some_and(|r| r.parent == d.target),
                            PARENT,
                        )?;
                        need(record);
                        access.reads.insert(record.clone());
                    }
                }
            }
        }
        result.push((!deps.is_empty()).then(|| deps.into_iter().collect()))
    }
    Ok(result)
}
fn isolate(events: &mut [Event]) -> Result<()> {
    let mut groups: Map<Keys> = Map::new();
    for (i, e) in events.iter().enumerate() {
        for p in &events[..i] {
            if e.past.contains(&p.id) {
                continue;
            }
            if !e.access.reads.is_disjoint(&p.access.writes)
                || !p.access.reads.is_disjoint(&e.access.writes)
                || e.access.writes.intersection(&p.access.writes).any(|k| {
                    !k.contains('/') || k.starts_with("unique/") || k.starts_with("catalog/")
                })
            {
                let mut group = Keys::from([p.id.clone(), e.id.clone()]);
                for id in [&p.id, &e.id] {
                    if let Some(old) = groups.get(id) {
                        group.extend(old.iter().cloned())
                    }
                }
                for id in &group {
                    groups.insert(id.clone(), group.clone());
                }
            }
        }
    }
    for e in events {
        e.blocked = String::new();
        if let Some(group) = groups.get(&e.id) {
            e.blocked = hash(group)?;
            continue;
        }
        let t = &e.envelope.transaction;
        for (op, deps) in t.operations.iter().zip(&t.dependencies) {
            if op.action == "restore" {
                continue;
            }
            for dep in deps.iter().flatten() {
                if let Some(group) = dep
                    .split_once('=')
                    .and_then(|(_, v)| v.get(..64))
                    .and_then(|id| groups.get(id))
                    .cloned()
                {
                    e.blocked = hash(&group)?;
                    groups.insert(e.id.clone(), group);
                }
            }
        }
    }
    Ok(())
}
impl Replica<'_> {
    pub(super) fn graph(&self, entries: Vec<Envelope>) -> Result<(Vec<Event>, Map<Envelope>)> {
        let mut waiting = Map::new();
        let mut requests = Map::new();
        for envelope in entries {
            let id = self.verify(&envelope)?;
            require(
                requests
                    .insert(envelope.transaction.request.clone(), id.clone())
                    .is_none_or(|prev| prev == id),
                REUSE,
            )?;
            waiting.insert(id, envelope);
        }
        let mut ordered: Vec<Event> = vec![];
        let mut known = Keys::new();
        while !waiting.is_empty() {
            let before = waiting.len();
            for id in waiting.keys().cloned().collect::<Vec<_>>() {
                let t = &waiting[&id].transaction;
                let mut past: Keys = t.parents.iter().flatten().cloned().collect();
                if !past.is_subset(&known) {
                    continue;
                }
                let mut prior = vec![];
                for event in ordered.iter().rev() {
                    if past.contains(&event.id) {
                        prior.push(event.clone());
                        past.extend(event.past.iter().cloned());
                    }
                }
                prior.reverse();
                require(
                    tips(&prior).unwrap_or_default() == t.parents.clone().unwrap_or_default(),
                    DEP,
                )?;
                isolate(&mut prior)?;
                let mut access = Access::default();
                require(
                    derive(&prior, t, &self.members[&t.author], &mut access)? == t.dependencies,
                    DEP,
                )?;
                known.insert(id.clone());
                ordered.push(Event {
                    id: id.clone(),
                    envelope: waiting.remove(&id).unwrap(),
                    access,
                    past,
                    blocked: String::new(),
                })
            }
            if before == waiting.len() {
                break;
            }
        }
        require(
            waiting.len() <= 128 && encode(&waiting)?.len() <= 8 << 20,
            LARGE,
        )?;
        isolate(&mut ordered)?;
        Ok((ordered, waiting))
    }
}
