use super::*;
use base64::engine::general_purpose::URL_SAFE;
use std::cmp::Ordering;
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
impl Session<'_> {
    pub(super) fn query_records(&self, s: &Stores, v: &Value, list: bool) -> Result<Value> {
        let key = string(v, "typeKey");
        validate_key(key)?;
        let db = &s.db[1];
        let group = collection(&self.module, key);
        let plan = typed::schema(db, &self.module, key)?;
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
        let row = |entity: &str| -> Result<(Value, Map<String>)> {
            let r = load_row(db, &group, entity)?.ok_or(MISS)?;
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
            if let Some(reference) = plan.as_ref().and_then(|p| p.get("reference")) {
                require(
                    self.authority
                        .reference(string(reference, "sourceIntent"), &fields, false),
                    DENY,
                )?
            }
            Ok((fields, heads))
        };
        if !list {
            let (record, heads) = row(string(v, "entityId"))?;
            return Ok(if v["withHeads"] == true {
                json!({"record":record,"readHeads":heads})
            } else {
                record
            });
        }
        let limit = v["limit"].as_u64().unwrap_or(25) as usize;
        require(limit <= 128, ARG)?;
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
        let generation: i64 =
            db.query_row("SELECT revision FROM sparse_clock", [], |r| r.get(0))?;
        let mut query = v.clone();
        query.as_object_mut().ok_or(ARG)?.remove("cursor");
        let proof = hash(&query)?;
        let mut offset = 0;
        if let Some(cursor) = v["cursor"].as_str() {
            let token: Value = serde_json::from_slice(&URL_SAFE.decode(cursor).map_err(|_| ARG)?)
                .map_err(|_| ARG)?;
            require(
                token["session"] == self.installation
                    && token["generation"] == generation
                    && token["query"] == proof,
                CONFLICT,
            )?;
            offset = token["offset"].as_u64().ok_or(ARG)? as usize;
        }
        let mut records = vec![];
        for entity in ids(
            db,
            "SELECT entity_id FROM sparse_records WHERE collection=? AND deleted=?",
            params![group, v["deleted"] == true],
        )? {
            let (item, _) = row(&entity)?;
            let accept = |filter: &Value| matches(&item, filter);
            if common.iter().all(accept)
                && (groups.is_empty() || groups.iter().any(|g| g.iter().all(accept)))
            {
                records.push(item)
            }
        }
        records.sort_by(|a, b| {
            let ordering = compare(&a[order], &b[order])
                .then_with(|| string(a, id_key).cmp(string(b, id_key)));
            if v["descending"] == true && a[order].is_null() == b[order].is_null() {
                ordering.reverse()
            } else {
                ordering
            }
        });
        let total = records.len();
        require(offset <= total, ARG)?;
        let mut items = records
            .into_iter()
            .skip(offset)
            .take(limit)
            .collect::<Vec<_>>();
        loop {
            let next = offset + items.len();
            let cursor = if next < total {
                Some(URL_SAFE.encode(encode(&json!({"session":self.installation,"query":proof,"generation":generation,"offset":next}))?))
            } else {
                None
            };
            let page = json!({"items":items,"totalCount":total,"nextCursor":cursor,"queryVector":{"platform":{"epoch":s.g.state_id,"revision":generation}}});
            if encode(&page)?.len() <= 15360 {
                return Ok(page);
            }
            require(items.len() > 1, LIMIT)?;
            items.pop();
        }
    }
}
