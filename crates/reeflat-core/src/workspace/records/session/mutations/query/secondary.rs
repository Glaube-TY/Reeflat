use super::*;
mod search;
mod timing;
mod window;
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
    authority: &'a dyn Authority,
    analyzer: i64,
    snapshot: &'a Snapshot,
    revision: i64,
    group: String,
    declaration: String,
    fields: Map<Column>,
    typed: bool,
}

impl Index<'_> {
    fn read_head(&self, db: &Connection) -> Result<Option<Watermark>> {
        Ok(db.query_row("SELECT source_revision,live_count,deleted_count FROM record_index_heads WHERE collection=? AND state_id=? AND declaration_hash=? AND version=1 AND analyzer=? AND status='ready'",params![self.group,self.snapshot.generation.state_id,self.declaration,self.analyzer],|r|Ok(Watermark{source:r.get(0)?,live:r.get(1)?,deleted:r.get(2)?})).optional()?)
    }
    fn covers(&self, db: &Connection, head: &Watermark) -> Result<bool> {
        if self.analyzer!=0 && db.prepare("SELECT 1 FROM record_index_rows r LEFT JOIN record_search_fts s ON s.rowid=r.number_key WHERE r.collection=? AND r.field_id GLOB '@*' AND r.deleted=0 AND (s.collection IS NOT r.collection OR s.field_id IS NOT substr(r.field_id,2) OR s.entity_id IS NOT r.entity_id OR s.revision IS NOT r.revision) LIMIT 1")?.exists([&self.group])?{return Ok(false)}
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
                require(self.authority.current(), DENY)?;
                let mut rows = if let Some(ids) = changes {
                    incoming.query(params![self.group, ids])?
                } else {
                    incoming.query(params![self.group, deleted, last])?
                };
                let mut batch = Vec::new();
                let mut documents = Vec::new();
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
                        let id = col.id.strip_prefix(['@', '!']).unwrap_or(&col.id);
                        let value = match record.cells.get(id) {
                            _ if col.id == "$created" => json!(stamp(record.created)?),
                            Some(c) if self.typed => typed::decode(c)?,
                            Some(c) if c.value.kind == Kind::Text => {
                                serde_json::from_str(&c.value.scalar)?
                            }
                            _ => Value::Null,
                        };
                        let mut number = None;
                        let mut text = None;
                        if col.id.starts_with('!') {
                            text = Some(col.group_key(&value, record.created)?);
                        } else if col.kind == "search" {
                            if !record.deleted {
                                let original = value.as_str().unwrap_or_default();
                                let mut tokens = search::tokens(&self.group, original);
                                if self.analyzer == search::SUBSTRING {
                                    tokens.push_str(&search::substring(original));
                                }
                                documents.push((
                                    batch.len(),
                                    id,
                                    last.clone(),
                                    record.revision,
                                    tokens,
                                ));
                            }
                        } else if !value.is_null() {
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
                    let chunk = if db.is_autocommit() {
                        Some(db.unchecked_transaction()?)
                    } else {
                        None
                    };
                    if !documents.is_empty() {
                        let highest: i64 = db.query_row(
                            "SELECT coalesce(max(rowid),0) FROM record_search_fts",
                            [],
                            |r| r.get(0),
                        )?;
                        for (i, doc) in documents.iter().enumerate() {
                            batch[doc.0].4 = Some(highest.checked_add(i as i64 + 1).ok_or(LIMIT)?)
                        }
                        db.execute("INSERT INTO record_search_fts(rowid,collection,field_id,entity_id,revision,tokens) SELECT ?1+key+1,?2,json_extract(value,'$[1]'),json_extract(value,'$[2]'),json_extract(value,'$[3]'),json_extract(value,'$[4]') FROM json_each(?3)",params![highest,self.group,serde_json::to_string(&documents)?])?;
                    }
                    insert.execute(params![self.group, serde_json::to_string(&batch)?])?;
                    if let Some(chunk) = chunk {
                        chunk.commit()?;
                        #[cfg(test)]
                        search_tests::INDEX_WRITES.set((0, search_tests::INDEX_WRITES.get().1 + 1));
                        std::thread::yield_now();
                    }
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
        let mut tx = db.transaction()?;
        #[cfg(test)]
        let before = tx.total_changes();
        database::verify_generation(&tx, 2, &self.snapshot.generation)?;
        let mut head = Watermark::default();
        if let (Some(old), Some(ids)) = (prior, changes) {
            head = old;
            let keys = serde_json::to_string(ids)?;
            for (position, field) in self.fields.values().enumerate() {
                if field.kind == "search" {
                    tx.execute("DELETE FROM record_search_fts WHERE rowid IN (SELECT number_key FROM record_index_rows WHERE collection=? AND field_id=? AND entity_id IN (SELECT value FROM json_each(?))) AND collection=?",params![self.group,field.id,keys,self.group])?;
                }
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
            tx.execute("DELETE FROM record_search_fts WHERE rowid IN (SELECT number_key FROM record_index_rows WHERE collection=?1 AND field_id GLOB '@*') AND collection=?1",[&self.group])?;
            tx.execute(
                "DELETE FROM record_index_rows WHERE collection=?",
                [&self.group],
            )?;
            if self.analyzer == 0 {
                self.fill(&tx, None, &mut head)?;
            } else {
                tx.execute(
                    "INSERT OR REPLACE INTO record_index_heads VALUES(?,?,?,0,1,?,'building',0,0)",
                    params![
                        self.group,
                        self.snapshot.generation.state_id,
                        self.declaration,
                        self.analyzer
                    ],
                )?;
                tx.commit()?;
                self.fill(db, None, &mut head)?;
                tx = db.transaction()?;
            }
        }
        require(self.authority.current(), DENY)?;
        tx.execute(
            "INSERT OR REPLACE INTO record_index_heads VALUES(?,?,?,?,1,?,'ready',?,?)",
            params![
                self.group,
                self.snapshot.generation.state_id,
                self.declaration,
                head.source,
                self.analyzer,
                head.live,
                head.deleted
            ],
        )?;
        tx.commit()?;
        #[cfg(test)]
        search_tests::INDEX_WRITES.set((
            db.total_changes() - before,
            search_tests::INDEX_WRITES.get().1,
        ));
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
                params![self.group, self.revision],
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
            #[cfg(test)]
            search_tests::INDEX_WRITES.set((0, 0));
            let next = self.repair(&mut writer, prior, hot.then_some(changes.as_slice()))?;
            db = open()?;
            require(self.read_head(&db)?.as_ref() == Some(&next), CHANGED)?;
            next
        };
        let stamp = token(&head)?;
        let stores = read_lock(root);
        require(stores.g == *g, CHANGED)?;
        let writer = &stores.db[1];
        if writer.execute("UPDATE record_heads SET receipt=?,published=revision WHERE collection=? AND revision=?",params![stamp,self.group,self.revision])?==1{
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
        &'a self,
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
        let search = self
            .authority
            .record_search()
            .iter()
            .find(|entry| entry["collection"] == key);
        require(
            (!hints.is_empty() || search.is_some()) && hints.len() <= 8,
            ARG,
        )?;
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
        if let Some(plan) = plan.filter(|_| !hints.is_empty()) {
            for (name, spec) in plan["fields"].as_object().ok_or(ARG)? {
                fields.entry(name.clone()).or_insert_with(|| Column {
                    id: field(&self.module, key, name),
                    kind: string(spec, "type").to_owned(),
                });
            }
            fields.insert(
                "createdAt".to_owned(),
                Column {
                    id: "$created".into(),
                    kind: "timestamp".into(),
                },
            );
            for hint in &hints {
                let name = string(hint, "field");
                let column = fields.get(name).ok_or(ARG)?;
                fields.insert(
                    format!("!{name}"),
                    Column {
                        id: format!("!{}", column.id),
                        kind: column.kind.clone(),
                    },
                );
            }
        }
        if let Some(entry) = search {
            for column in entry["fields"].as_array().ok_or(ARG)? {
                let name = column.as_str().ok_or(ARG)?;
                let id = format!("@{}", field(&self.module, key, name));
                fields.insert(
                    id.clone(),
                    Column {
                        id,
                        kind: "search".into(),
                    },
                );
            }
        }
        let declaration = hash(&(
            plan,
            search,
            &hints,
            fields
                .values()
                .map(|c| (&c.id, &c.kind))
                .collect::<Vec<_>>(),
        ))?;
        Ok(Index {
            authority: self.authority,
            analyzer: if search.is_some() && plan.is_some() && !hints.is_empty() {
                search::SUBSTRING
            } else if search.is_some() {
                search::ANALYZER
            } else {
                0
            },
            snapshot,
            revision: snapshot.revision,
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
        backward: bool,
    ) -> Result<(Vec<String>, i64, bool)> {
        let order = v["orderBy"].as_str().unwrap_or("createdAt");
        let index = self.secondary(snapshot, v, plan)?;
        let identity = plan.map_or("entityId", |p| string(p, "idKey"));
        if v["window"] == true
            || v["grouped"] == true
            || v.get("related").is_some()
            || v["anyFilters"].as_array().is_some_and(|a| !a.is_empty())
            || v["filters"].as_array().is_some_and(|filters| {
                filters
                    .iter()
                    .any(|f| f["field"] != order || f["op"] == "contains")
            })
        {
            return self.ordered_window(&index, v, anchor, identity, exact, backward);
        }
        let (ids, count) = index.page(self.root, v, order, anchor, identity, exact)?;
        Ok((ids, count, false))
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
            let Some((_, _)) = column.range(filter) else {
                continue;
            };
            let (name, hint) = if column.number() {
                ("number_key", "record_number_order")
            } else {
                ("text_key", "record_text_order")
            };
            let (db, _) = index.ready(self.root)?;
            let mut sql = format!(
                "SELECT entity_id FROM record_index_rows INDEXED BY {hint} WHERE collection=? AND field_id=? AND deleted=? AND {name} IS NOT NULL"
            );
            let mut args = vec![
                Sql::Text(index.group),
                Sql::Text(column.id.clone()),
                Sql::Integer((v["deleted"] == true).into()),
            ];
            for bound in v["filters"].as_array().into_iter().flatten() {
                if bound["field"] == filter["field"]
                    && let Some((op, key)) = column.range(bound)
                {
                    sql.push_str(&format!(" AND {name}{op}?"));
                    args.push(key);
                }
            }
            return Ok((db, sql, args));
        }
        Err(ARG)
    }
}
