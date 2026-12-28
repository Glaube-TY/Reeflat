use super::*;
use rusqlite::{params_from_iter, types::Value as Sql};

struct Column {
    id: String,
    kind: String,
}
impl Column {
    fn number(&self) -> bool {
        matches!(self.kind.as_str(), "integer" | "timestamp" | "boolean")
    }
    fn key(&self, value: &Value) -> Option<Sql> {
        match self.kind.as_str() {
            "integer" => value
                .as_i64()
                .filter(|v| v.unsigned_abs() <= 9007199254740991)
                .map(Sql::Integer),
            "boolean" => value.as_bool().map(|v| Sql::Integer(v.into())),
            "timestamp" => {
                let text = value.as_str()?;
                let seconds = time::OffsetDateTime::parse(
                    text,
                    &time::format_description::well_known::Rfc3339,
                )
                .ok()?
                .unix_timestamp();
                (stamp(seconds).ok()? == text).then_some(Sql::Integer(seconds))
            }
            _ => value.as_str().map(|v| Sql::Text(v.into())),
        }
    }
}
#[derive(Default, PartialEq, Serialize)]
struct Watermark {
    source: i64,
    live: i64,
    deleted: i64,
}
struct Index<'a> {
    snapshot: &'a Snapshot,
    group: String,
    declaration: String,
    fields: Map<Column>,
    typed: bool,
}

impl Index<'_> {
    fn read_head(&self, db: &Connection) -> Result<Option<Watermark>> {
        Ok(db.query_row("SELECT source_revision,live_count,deleted_count FROM record_index_heads WHERE collection=? AND state_id=? AND declaration_hash=? AND version=1 AND analyzer=0 AND status='ready'",params![self.group,self.snapshot.generation.state_id,self.declaration],|r|Ok(Watermark{source:r.get(0)?,live:r.get(1)?,deleted:r.get(2)?})).optional()?)
    }
    fn covers(&self, db: &Connection, head: &Watermark) -> Result<bool> {
        let mut source=self.snapshot.state.prepare("SELECT entity_id,revision FROM sparse_records WHERE collection=? AND deleted=? ORDER BY entity_id")?;
        let mut index=db.prepare("SELECT entity_id,revision FROM record_index_rows WHERE collection=? AND field_id=? AND deleted=? ORDER BY entity_id")?;
        for field in self.fields.values() {
            let mut observed = Watermark::default();
            for deleted in [false, true] {
                let mut expected = source.query(params![self.group, deleted])?;
                let mut found = index.query(params![self.group, field.id, deleted])?;
                while let Some(row) = expected.next()? {
                    let Some(entry) = found.next()? else {
                        return Ok(false);
                    };
                    if entry.get_ref(0)? != row.get_ref(0)?
                        || entry.get_ref(1)? != row.get_ref(1)?
                    {
                        return Ok(false);
                    }
                    observed.source = observed.source.checked_add(row.get(1)?).ok_or(BAD)?;
                    if deleted {
                        observed.deleted += 1
                    } else {
                        observed.live += 1
                    }
                }
                if found.next()?.is_some() {
                    return Ok(false);
                }
            }
            if observed != *head {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn fill(&self, db: &Connection, changes: Option<&str>, head: &mut Watermark) -> Result<()> {
        let mut incoming=self.snapshot.state.prepare(if changes.is_some(){
            "SELECT revision,created_at,updated_at,deleted,payload,entity_id FROM json_each(?2) j CROSS JOIN sparse_records r ON r.entity_id=j.value WHERE collection=?1"
        }else{
            "SELECT revision,created_at,updated_at,deleted,payload,entity_id FROM sparse_records WHERE collection=?1 AND deleted=?2 AND entity_id>?3 ORDER BY entity_id LIMIT 512"
        })?;
        let mut insert=db.prepare("INSERT INTO record_index_rows SELECT ?1,json_extract(value,'$[0]'),json_extract(value,'$[1]'),json_extract(value,'$[2]'),json_extract(value,'$[3]'),json_extract(value,'$[4]'),json_extract(value,'$[5]') FROM json_each(?2)")?;
        for deleted in [false, true] {
            let mut last = String::new();
            loop {
                let mut rows = if let Some(ids) = changes {
                    incoming.query(params![self.group, ids])?
                } else {
                    incoming.query(params![self.group, deleted, last])?
                };
                let mut batch = Vec::new();
                while let Some(row) = rows.next()? {
                    let record = stored_row(row)?;
                    last = row.get(5)?;
                    head.source = head.source.checked_add(record.revision).ok_or(BAD)?;
                    if record.deleted {
                        head.deleted += 1
                    } else {
                        head.live += 1
                    }
                    for col in self.fields.values() {
                        let value = match record.cells.get(&col.id) {
                            Some(c) if self.typed => typed::decode(c)?,
                            Some(c) if c.value.kind == Kind::Text => {
                                serde_json::from_str(&c.value.scalar)?
                            }
                            _ => Value::Null,
                        };
                        let mut number = None;
                        let mut text = None;
                        if !value.is_null() {
                            match col.key(&value).ok_or(ARG)? {
                                Sql::Text(s) => text = Some(s),
                                Sql::Integer(n) => number = Some(n),
                                _ => return Err(ARG),
                            }
                        }
                        batch.push((
                            col.id.as_str(),
                            last.clone(),
                            record.revision,
                            record.deleted,
                            number,
                            text,
                        ));
                    }
                }
                if !batch.is_empty() {
                    insert.execute(params![self.group, serde_json::to_string(&batch)?])?;
                }
                if changes.is_some() {
                    return Ok(());
                }
                if batch.len() < 512 * self.fields.len() {
                    break;
                }
            }
        }
        Ok(())
    }
    fn repair(
        &self,
        db: &mut Connection,
        prior: Option<Watermark>,
        changes: Option<&[String]>,
    ) -> Result<Watermark> {
        let tx = db.transaction()?;
        database::verify_generation(&tx, 2, &self.snapshot.generation)?;
        let mut head = Watermark::default();
        if let (Some(old), Some(ids)) = (prior, changes) {
            head = old;
            let keys = serde_json::to_string(ids)?;
            for (position, field) in self.fields.values().enumerate() {
                let mut remove=tx.prepare_cached("DELETE FROM record_index_rows WHERE collection=? AND field_id=? AND entity_id IN (SELECT value FROM json_each(?)) RETURNING revision,deleted")?;
                let mut removed = remove.query(params![self.group, field.id, keys])?;
                while let Some(row) = removed.next()? {
                    if position == 0 {
                        head.source = head.source.checked_sub(row.get(0)?).ok_or(BAD)?;
                        if row.get::<_, bool>(1)? {
                            head.deleted -= 1
                        } else {
                            head.live -= 1
                        }
                    }
                }
            }
            self.fill(&tx, Some(&keys), &mut head)?;
        } else {
            tx.execute(
                "DELETE FROM record_index_rows WHERE collection=?",
                [&self.group],
            )?;
            self.fill(&tx, None, &mut head)?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO record_index_heads VALUES(?,?,?,?,1,0,'ready',?,?)",
            params![
                self.group,
                self.snapshot.generation.state_id,
                self.declaration,
                head.source,
                head.live,
                head.deleted
            ],
        )?;
        tx.commit()?;
        Ok(head)
    }
    fn ready(&self, root: &Root) -> Result<(Connection, Watermark)> {
        let _publish = root.record_index.try_lock().map_err(|_| CONFLICT)?;
        let g = &self.snapshot.generation;
        let (receipt, changes) = {
            let stores = read_lock(root);
            require(stores.g == *g, CHANGED)?;
            let writer = &stores.db[1];
            let stamp: Option<String> = writer.query_row(
                "SELECT receipt FROM record_heads WHERE collection=? AND revision=?",
                params![self.group, self.snapshot.revision],
                |r| r.get(0),
            )?;
            let ids = writer
                .prepare_cached(
                    "SELECT entity_id FROM record_changes WHERE collection=? LIMIT 512",
                )?
                .query_map([&self.group], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            (stamp, ids)
        };
        let open = || -> Result<Connection> {
            let db = database::read_role(&self.snapshot.base, g, 2)?;
            #[cfg(test)]
            measurements::observe(&db);
            db.execute_batch("BEGIN")?;
            database::verify_generation(&db, 2, g)?;
            Ok(db)
        };
        let mut db = open()?;
        let prior = self.read_head(&db)?;
        let token = |head: &Watermark| hash(&(&self.declaration, head));
        let hot = if let (Some(stamp), Some(head)) = (&receipt, &prior) {
            *stamp == token(head)?
        } else {
            false
        };
        if hot && changes.is_empty() {
            return Ok((db, prior.ok_or(BAD)?));
        }
        let head = if !hot
            && let Some(head) = &prior
            && self.covers(&db, head)?
        {
            prior.ok_or(BAD)?
        } else {
            drop(db);
            let mut writer = database::connect(&g.directory(&self.snapshot.base), 2, false)?;
            #[cfg(test)]
            measurements::observe(&writer);
            let next = self.repair(&mut writer, prior, hot.then_some(changes.as_slice()))?;
            db = open()?;
            require(self.read_head(&db)?.as_ref() == Some(&next), CHANGED)?;
            next
        };
        let stamp = token(&head)?;
        let stores = read_lock(root);
        require(stores.g == *g, CHANGED)?;
        let writer = &stores.db[1];
        if writer.execute("UPDATE record_heads SET receipt=?,published=revision WHERE collection=? AND revision=?",params![stamp,self.group,self.snapshot.revision])?==1{
            writer.execute("DELETE FROM record_changes WHERE collection=?",[&self.group])?;
        }
        Ok((db, head))
    }
    fn page(
        &self,
        root: &Root,
        v: &Value,
        order: &str,
        anchor: Option<&Value>,
        identity: &str,
        exact: bool,
    ) -> Result<(Vec<String>, i64)> {
        let column = self.fields.get(order).ok_or(ARG)?;
        let deleted = v["deleted"] == true;
        let limit = v["limit"].as_u64().unwrap_or(25) as usize + 1;
        let (dir, op) = if v["descending"] == true {
            ("DESC", "<")
        } else {
            ("ASC", ">")
        };
        let (name, index) = if column.number() {
            ("number_key", "record_number_order")
        } else {
            ("text_key", "record_text_order")
        };
        let base = "collection=? AND field_id=? AND deleted=?";
        let mut args = vec![
            Sql::Text(self.group.clone()),
            Sql::Text(column.id.clone()),
            Sql::Integer(deleted.into()),
        ];
        let mut predicate = format!("{base} AND {name} IS NOT NULL");
        let mut missing = true;
        let mut present = true;
        for filter in v["filters"].as_array().into_iter().flatten() {
            require(filter["field"] == order, ARG)?;
            let operator = match string(filter, "op") {
                "eq" if filter["value"].is_null() => {
                    present = false;
                    continue;
                }
                "eq" => "=",
                "gt" => ">",
                "gte" => ">=",
                "lt" => "<",
                "lte" => "<=",
                _ => return Err(ARG),
            };
            require(operator == "=" || column.kind != "boolean", ARG)?;
            missing = false;
            args.push(column.key(&filter["value"]).ok_or(ARG)?);
            predicate.push_str(&format!(" AND {name}{operator}?"));
        }
        let (db, head) = self.ready(root)?;
        let absent = format!("{base} AND number_key IS NULL AND text_key IS NULL");
        let count = if !exact {
            0
        } else if present && missing {
            if deleted { head.deleted } else { head.live }
        } else if present || missing {
            let (hint, conditions) = if missing {
                ("record_missing_order", &absent)
            } else {
                (index, &predicate)
            };
            db.query_row(
                &format!(
                    "SELECT count(*) FROM record_index_rows INDEXED BY {hint} WHERE {conditions}"
                ),
                params_from_iter(&args),
                |r| r.get(0),
            )?
        } else {
            0
        };
        let mut ids = Vec::with_capacity(limit);
        let select = |ids: &mut Vec<String>,
                      hint: &str,
                      conditions: &str,
                      sort: &str,
                      values: &[Sql]|
         -> Result<()> {
            if ids.len() >= limit {
                return Ok(());
            }
            let mut stmt=db.prepare(&format!("SELECT entity_id FROM record_index_rows INDEXED BY {hint} WHERE {conditions} ORDER BY {sort}entity_id {dir} LIMIT {}",limit-ids.len()))?;
            for id in stmt.query_map(params_from_iter(values), |r| r.get::<_, String>(0))? {
                ids.push(id?)
            }
            #[cfg(test)]
            measurements::seek(&stmt);
            Ok(())
        };
        if present && anchor.is_none_or(|a| !a[order].is_null()) {
            let sort = format!("{name} {dir},");
            if let Some(a) = anchor {
                args.push(column.key(&a[order]).ok_or(ARG)?);
                args.push(Sql::Text(string(a, identity).into()));
                select(
                    &mut ids,
                    index,
                    &format!("{predicate} AND {name}=? AND entity_id{op}?"),
                    &sort,
                    &args,
                )?;
                args.pop();
                select(
                    &mut ids,
                    index,
                    &format!("{predicate} AND {name}{op}?"),
                    &sort,
                    &args,
                )?;
            } else {
                select(&mut ids, index, &predicate, &sort, &args)?;
            }
        }
        if missing {
            args.truncate(3);
            if let Some(a) = anchor.filter(|a| a[order].is_null()) {
                args.push(Sql::Text(string(a, identity).into()));
                select(
                    &mut ids,
                    "record_missing_order",
                    &format!("{absent} AND entity_id{op}?"),
                    "",
                    &args,
                )?;
            } else {
                select(&mut ids, "record_missing_order", &absent, "", &args)?;
            }
        }
        Ok((ids, count))
    }
}
impl Session<'_> {
    fn secondary<'a>(
        &self,
        snapshot: &'a Snapshot,
        v: &Value,
        plan: Option<&Value>,
    ) -> Result<Index<'a>> {
        let key = string(v, "typeKey");

        let hints = self
            .authority
            .record_indexes()
            .iter()
            .filter(|hint| hint["collection"] == key)
            .collect::<Vec<_>>();
        require(!hints.is_empty() && hints.len() <= 8, ARG)?;
        let mut fields = Map::new();
        for hint in &hints {
            let name = string(hint, "field");
            let kind = plan.map_or_else(
                || self.authority.record_index_kind(key, name),
                |p| string(&p["fields"][name], "type"),
            );
            fields.insert(
                name.into(),
                Column {
                    id: field(&self.module, key, name),
                    kind: kind.to_owned(),
                },
            );
        }
        let declaration = hash(&(
            plan,
            hints,
            fields
                .values()
                .map(|c| (&c.id, &c.kind))
                .collect::<Vec<_>>(),
        ))?;
        Ok(Index {
            snapshot,
            group: collection(&self.module, key),
            declaration,
            fields,
            typed: plan.is_some(),
        })
    }
    pub(super) fn indexed_page(
        &self,
        snapshot: &Snapshot,
        v: &Value,
        plan: Option<&Value>,
        anchor: Option<&Value>,
        exact: bool,
    ) -> Result<(Vec<String>, i64)> {
        let order = v["orderBy"].as_str().unwrap_or("createdAt");
        self.secondary(snapshot, v, plan)?.page(
            self.root,
            v,
            order,
            anchor,
            plan.map_or("entityId", |p| string(p, "idKey")),
            exact,
        )
    }
}

impl Session<'_> {
    pub(super) fn filtered_source(
        &self,
        snapshot: &Snapshot,
        v: &Value,
        plan: Option<&Value>,
    ) -> Result<(Connection, String, Vec<Sql>)> {
        let index = self.secondary(snapshot, v, plan)?;
        for filter in v["filters"].as_array().into_iter().flatten() {
            let Some(column) = index.fields.get(string(filter, "field")) else {
                continue;
            };
            let op = match string(filter, "op") {
                "eq" => "=",
                "lt" => "<",
                "lte" => "<=",
                "gt" => ">",
                "gte" => ">=",
                _ => continue,
            };
            let Some(key) = column.key(&filter["value"]) else {
                continue;
            };
            let (name, hint) = if column.number() {
                ("number_key", "record_number_order")
            } else {
                ("text_key", "record_text_order")
            };
            let (db, _) = index.ready(self.root)?;
            return Ok((
                db,
                format!(
                    "SELECT entity_id FROM record_index_rows INDEXED BY {hint} WHERE collection=? AND field_id=? AND deleted=? AND {name} IS NOT NULL AND {name}{op}?"
                ),
                vec![
                    Sql::Text(index.group),
                    Sql::Text(column.id.clone()),
                    Sql::Integer((v["deleted"] == true).into()),
                    key,
                ],
            ));
        }
        Err(ARG)
    }
}
