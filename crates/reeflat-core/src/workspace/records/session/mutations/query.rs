use super::*;
use base64::engine::general_purpose::URL_SAFE;
use std::cmp::Ordering;
mod aggregate;
#[cfg(test)]
mod analytics_tests;
#[cfg(test)]
mod measurements;
#[cfg(test)]
mod search_tests;
mod secondary;
#[cfg(not(test))]
fn read_lock(root: &Root) -> std::sync::MutexGuard<'_, Stores> {
    root.inner.lock().unwrap()
}
#[cfg(test)]
use measurements::read_lock;
fn compare(left: &Value, right: &Value) -> Ordering {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a
            .as_f64()
            .partial_cmp(&b.as_f64())
            .unwrap_or(Ordering::Equal),
        (Value::String(a), Value::String(b)) => a.cmp(b),
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Greater,
        (_, Value::Null) => Ordering::Less,
        _ => left.to_string().cmp(&right.to_string()),
    }
}
fn matches(row: &Value, filter: &Value) -> bool {
    let left = &row[string(filter, "field")];
    let right = &filter["value"];
    match string(filter, "op") {
        "eq" => left == right,
        "ne" => left != right,
        "contains" => left.as_str().is_some_and(|s| {
            s.to_ascii_lowercase()
                .contains(&string(filter, "value").to_ascii_lowercase())
        }),
        op if left.is_number() && right.is_number() || left.is_string() && right.is_string() => {
            match op {
                "gt" => compare(left, right).is_gt(),
                "gte" => compare(left, right).is_ge(),
                "lt" => compare(left, right).is_lt(),
                "lte" => compare(left, right).is_le(),
                _ => false,
            }
        }
        _ => false,
    }
}
struct Snapshot {
    base: PathBuf,
    state: Connection,
    generation: Generation,
    revision: i64,
}
impl Session<'_> {
    pub(in crate::workspace::records::session) fn read_page(
        &self,
        v: &Value,
        operation: &str,
        exact: bool,
    ) -> Result<Value> {
        self.check(false)?;
        let key = string(v, "typeKey");
        validate_key(key)?;
        let group = collection(&self.module, key);
        let (base, generation) = {
            let stores = read_lock(self.root);
            (stores.path.clone(), stores.g.clone())
        };
        let state = database::read_state(&base, &generation)?;
        #[cfg(test)]
        measurements::observe(&state);
        state.execute_batch("BEGIN")?;
        let revision = {
            let stores = read_lock(self.root);
            stores.check()?;
            require(stores.g == generation, CHANGED)?;
            database::verify_generation(&state, 1, &generation)?;
            if operation != "data.get" {
                let writer = &stores.db[1];
                writer
                    .prepare_cached(
                        "INSERT OR IGNORE INTO record_heads(collection,revision) VALUES(?,0)",
                    )?
                    .execute([&group])?;
                writer
                    .prepare_cached("SELECT revision FROM record_heads WHERE collection=?")?
                    .query_row([&group], |row| row.get(0))?
            } else {
                0
            }
        };
        let snapshot = Snapshot {
            base,
            state,
            generation,
            revision,
        };
        let result = self.query_records(&snapshot, v, operation, exact);
        snapshot.state.execute_batch("ROLLBACK")?;
        let stores = read_lock(self.root);
        stores.check()?;
        require(stores.g == snapshot.generation, CHANGED)?;
        drop(stores);
        self.check(false)?;
        result
    }
    fn query_records(
        &self,
        snapshot: &Snapshot,
        v: &Value,
        operation: &str,
        exact: bool,
    ) -> Result<Value> {
        let db = &snapshot.state;
        let key = string(v, "typeKey");
        validate_key(key)?;

        let group = collection(&self.module, key);
        let plan = typed::schema(db, &self.module, key)?;
        if operation == "data.search" {
            return self.search_records(snapshot, v, plan.as_ref());
        }
        let id_key = plan.as_ref().map_or("entityId", |d| string(d, "idKey"));
        let mut names = Map::new();
        for d in catalog(db)?
            .into_values()
            .filter(|d| d.parent == group && d.kind == Class::Field)
        {
            if self.authority.field(key, &d.description.title, false) {
                names.insert(d.id.clone(), d.description.title);
            }
        }
        let row = |entity: &str, r: Stored| -> Result<(Value, Map<String>)> {
            require(
                !r.deleted || v["includeDeleted"] == true || v["deleted"] == true,
                MISS,
            )?;
            let mut fields = json!({(id_key):entity,"revision":r.revision,"createdAt":stamp(r.created)?,"updatedAt":stamp(r.updated)?,"deletedAt":if r.deleted{Some(stamp(r.updated)?)}else{None}});
            let mut heads = Map::new();
            for (uuid, name) in &names {
                let cell = r.cells.get(uuid);
                heads.insert(
                    name.clone(),
                    cell.map_or_else(String::new, |c| c.head.clone()),
                );
                if plan.is_some() {
                    fields[name] = cell.map(typed::decode).transpose()?.unwrap_or(Value::Null)
                } else if let Some(c) = cell.filter(|c| c.value.kind == Kind::Text) {
                    fields[name] = serde_json::from_str(&c.value.scalar)?
                }
            }
            Ok((fields, heads))
        };
        if operation == "data.get" {
            let entity = string(v, "entityId");
            let (record, heads) = row(entity, load_row(db, &group, entity)?.ok_or(MISS)?)?;
            return Ok(if v["withHeads"] == true {
                json!({"record":record,"readHeads":heads})
            } else {
                record
            });
        }
        let limit = v["limit"].as_u64().unwrap_or(25) as usize;
        require((1..=128).contains(&limit), ARG)?;
        let order = v["orderBy"].as_str().unwrap_or("createdAt");
        let allowed = |k: &str| -> Result<()> {
            require(!k.is_empty() && k.len() <= 128 && !k.contains('\0'), ARG)?;
            require(!valid_field(k) || self.authority.field(key, k, false), DENY)
        };
        allowed(order)?;
        let common = v["filters"].as_array().map_or(&[][..], Vec::as_slice);
        let any = v["anyFilters"].as_array().map_or(&[][..], Vec::as_slice);
        require(
            any.len() <= 8
                && any
                    .iter()
                    .all(|g| g.as_array().is_some_and(|a| !a.is_empty())),
            ARG,
        )?;
        let groups = any.iter().filter_map(Value::as_array).collect::<Vec<_>>();
        let mut count = 0;
        for filter in common.iter().chain(groups.iter().flat_map(|g| g.iter())) {
            count += 1;
            allowed(string(filter, "field"))?;
            require(
                count <= 32
                    && filter.as_object().is_some_and(|m| m.len() == 3)
                    && filter.get("value").is_some()
                    && match string(filter, "op") {
                        "eq" | "ne" => true,
                        "contains" => filter["value"].is_string(),
                        "gt" | "gte" | "lt" | "lte" => {
                            filter["value"].is_string() || filter["value"].is_number()
                        }
                        _ => false,
                    },
                ARG,
            )?
        }

        if operation == "data.aggregate" {
            return self.aggregate(
                snapshot,
                v,
                plan.as_ref(),
                &names,
                |id, r| Ok(row(id, r)?.0),
            );
        }
        let generation: i64 =
            db.query_row("SELECT revision FROM sparse_clock", [], |r| r.get(0))?;
        let mut query = v.clone();
        query.as_object_mut().ok_or(ARG)?.remove("cursor");
        let g = &snapshot.generation;
        let scope = hash(&(
            &g.space_id,
            &g.state_id,
            &g.generation,
            &self.installation,
            self.authority.reader(),
            &self.module,
            &group,
            &names,
            exact,
            snapshot.revision,
            query,
        ))?;
        let message = |entity: &str| format!("{scope}/{entity}");
        let signer = &self.root.cursor_key;
        let anchor = if let Some(token) = v["cursor"].as_str() {
            let (entity, tag) = token.split_once('.').ok_or(ARG)?;
            require(is_id(entity) && tag.len() == 44, ARG)?;
            let signature = URL_SAFE.decode(tag).map_err(|_| ARG)?;
            ring::hmac::verify(signer, message(entity).as_bytes(), &signature)
                .map_err(|_| CONFLICT)?;
            Some(row(entity, load_row(db, &group, entity)?.ok_or(CONFLICT)?)?.0)
        } else {
            None
        };
        let compare_rows = |a: &Value, b: &Value| {
            let ordering = compare(&a[order], &b[order])
                .then_with(|| string(a, id_key).cmp(string(b, id_key)));
            if v["descending"] == true && a[order].is_null() == b[order].is_null() {
                ordering.reverse()
            } else {
                ordering
            }
        };
        let mut total = 0usize;
        let mut items = Vec::with_capacity(limit + 2);
        if groups.is_empty()
            && valid_field(order)
            && names.contains_key(&field(&self.module, key, order))
            && !self.authority.record_indexes().is_empty()
            && let Ok((ids, count)) =
                self.indexed_page(snapshot, v, plan.as_ref(), anchor.as_ref(), exact)
        {
            total = usize::try_from(count).map_err(|_| BAD)?;
            let mut fetch=db.prepare("SELECT revision,created_at,updated_at,deleted,payload,entity_id FROM json_each(?) j CROSS JOIN sparse_records r ON r.entity_id=j.value WHERE collection=? AND deleted=?")?;
            let mut found = fetch.query(params![
                serde_json::to_string(&ids)?,
                group,
                v["deleted"] == true
            ])?;
            for id in &ids {
                let source = found.next()?.ok_or(CHANGED)?;
                require(source.get_ref(5)?.as_str().map_err(|_| BAD)? == id, CHANGED)?;
                let item = row(id, stored_row(source)?)?.0;
                require(
                    common.iter().all(|f| matches(&item, f))
                        && items
                            .last()
                            .or(anchor.as_ref())
                            .is_none_or(|before| compare_rows(before, &item).is_lt()),
                    CHANGED,
                )?;
                items.push(item)
            }
            #[cfg(test)]
            measurements::visited(ids.len(), true);
        } else {
            let mut statement=db.prepare("SELECT revision,created_at,updated_at,deleted,payload,entity_id FROM sparse_records WHERE collection=? AND deleted=?")?;
            let mut rows = statement.query(params![group, v["deleted"] == true])?;
            while let Some(source) = rows.next()? {
                #[cfg(test)]
                measurements::visited(1, false);
                let (item, _) = row(
                    source.get_ref(5)?.as_str().map_err(|_| BAD)?,
                    stored_row(source)?,
                )?;
                let accept = |filter: &Value| matches(&item, filter);
                if common.iter().all(accept)
                    && (groups.is_empty() || groups.iter().any(|g| g.iter().all(accept)))
                {
                    total += 1;
                    if anchor
                        .as_ref()
                        .is_some_and(|a| !compare_rows(&item, a).is_gt())
                    {
                        continue;
                    }
                    let at = items.partition_point(|prior| compare_rows(prior, &item).is_lt());
                    if at <= limit {
                        items.insert(at, item);
                        items.truncate(limit + 1);
                    }
                }
            }
        }
        let mut more = items.len() > limit;
        items.truncate(limit);
        loop {
            let cursor = if more {
                let entity = string(items.last().ok_or(LIMIT)?, id_key);
                let tag = ring::hmac::sign(signer, message(entity).as_bytes());
                let next = format!("{entity}.{}", URL_SAFE.encode(tag));
                require(v["cursor"] != next, CONFLICT)?;
                Some(next)
            } else {
                None
            };
            let mut page = json!({"items":items,"nextCursor":cursor,"queryVector":{"platform":{"epoch":g.state_id,"revision":generation}}});
            if exact {
                page["totalCount"] = json!(total);
            }
            if encode(&page)?.len() <= 15360 {
                return Ok(page);
            }
            require(items.len() > 1, LIMIT)?;
            items.pop();
            more = true;
        }
    }
}
