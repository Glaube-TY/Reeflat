use super::*;

mod packed;
mod query;
mod range;

const WATCH: &str = "
CREATE TEMP TABLE file_value_seen(module TEXT PRIMARY KEY,stamp TEXT,schema_id TEXT) WITHOUT ROWID;
CREATE TEMP TABLE file_value_plans(module TEXT,scope TEXT,n INTEGER,UNIQUE(module,scope));
CREATE TEMP TABLE file_value_groups(module TEXT,scope TEXT,k TEXT,amount TEXT,n INTEGER,earliest TEXT,PRIMARY KEY(module,scope,k)) WITHOUT ROWID;
CREATE TEMP TABLE file_value_pending(module TEXT,source TEXT,kind INTEGER DEFAULT 1,checkpoint TEXT,PRIMARY KEY(module,source)) WITHOUT ROWID;
CREATE INDEX file_value_queue ON file_value_pending(module,kind,source);
CREATE TEMP TABLE file_value_rows(
 module TEXT,group_key TEXT,id TEXT,version TEXT,revision INTEGER,payload TEXT,
 sort_key TEXT,end_key TEXT,title_key TEXT,reminder_key TEXT,duration_key INTEGER,source TEXT,origin TEXT,
 PRIMARY KEY(module,id)
) WITHOUT ROWID;
CREATE INDEX file_value_order ON file_value_rows(module,group_key,sort_key,id);
CREATE INDEX file_value_periods ON file_value_rows(module,group_key,duration_key,sort_key,title_key,id,end_key);
CREATE INDEX file_value_alerts ON file_value_rows(module,group_key,reminder_key,id);
CREATE INDEX file_value_sources ON file_value_rows(module,source);
CREATE TEMP TABLE file_value_terms(
 module TEXT,group_key TEXT,field TEXT,term TEXT,sort_key TEXT,id TEXT,
 PRIMARY KEY(module,group_key,field,term,sort_key,id)
) WITHOUT ROWID;
CREATE INDEX file_value_term_owner ON file_value_terms(module,id);
CREATE TEMP TABLE file_value_links(module TEXT,id TEXT,field TEXT,target TEXT,group_key TEXT,attr TEXT,expected TEXT,ordinal INTEGER,series_key TEXT,PRIMARY KEY(module,id,field)) WITHOUT ROWID;
CREATE UNIQUE INDEX file_value_series ON file_value_links(module,field,target,series_key) WHERE series_key IS NOT NULL;
CREATE TEMP TABLE file_value_verify(module TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TRIGGER file_value_drop AFTER DELETE ON file_value_rows BEGIN
 DELETE FROM file_value_links WHERE module=OLD.module AND id=OLD.id;
 DELETE FROM file_value_terms WHERE module=OLD.module AND id=OLD.id;
END;
CREATE UNIQUE INDEX file_value_origins ON file_value_rows(module,group_key,origin) WHERE origin IS NOT NULL;
CREATE TEMP TRIGGER file_values_insert AFTER INSERT ON main.managed_files BEGIN
 INSERT INTO file_value_pending(module,source) VALUES(NEW.module_key,NEW.file_id) ON CONFLICT DO UPDATE SET checkpoint=NULL;
END;
CREATE TEMP TRIGGER file_values_update AFTER UPDATE ON main.managed_files BEGIN
 INSERT INTO file_value_pending(module,source) VALUES(NEW.module_key,NEW.file_id) ON CONFLICT DO UPDATE SET checkpoint=NULL;
END;
CREATE TEMP TRIGGER file_values_delete AFTER DELETE ON main.managed_files BEGIN
 INSERT INTO file_value_pending(module,source) VALUES(OLD.module_key,OLD.file_id) ON CONFLICT DO UPDATE SET checkpoint=NULL;
END;
CREATE TEMP TRIGGER file_values_conflict AFTER INSERT ON main.file_conflicts BEGIN
 INSERT INTO file_value_pending(module,source) SELECT module_key,file_id FROM managed_files WHERE file_id=NEW.file_id ON CONFLICT DO UPDATE SET checkpoint=NULL;
END;
CREATE TEMP TRIGGER file_values_resolution AFTER DELETE ON main.file_conflicts BEGIN
 INSERT INTO file_value_pending(module,source) SELECT module_key,file_id FROM managed_files WHERE file_id=OLD.file_id ON CONFLICT DO UPDATE SET checkpoint=NULL;
END;";

fn timestamp(raw: &str) -> Result<(String, i64)> {
    let at = if raw.len() == 20 && raw.ends_with('Z') {
        format!("{}.000Z", &raw[..19])
    } else {
        raw.to_owned()
    };
    let micros = reeflat_contract::wire::parse_utc_time(&at).map_err(|_| ARG)?;
    Ok((at, micros / 1000))
}

struct Projection<'a> {
    db: &'a Connection,
    module: &'a str,
    schema: &'a Value,
}

impl Projection<'_> {
    fn upsert(
        &self,
        c: &Control,
        group: &str,
        id: &str,
        mut row: Value,
        ordinal: u64,
    ) -> Result<()> {
        let packed = ordinal > 0;
        let spec = &self.schema["groups"][group];
        let key = spec["columns"][0].as_str().ok_or(ARG)?;
        require(
            is_id(id) && row.is_object() && (row.get(key).is_none() || row[key] == id),
            ARG,
        )?;
        row[key] = json!(id);
        let parent = string(self.schema, "parent");
        let removed = string(self.schema, "removed");
        let origin = string(self.schema, "origin");
        let mut revision = if packed { 1 } else { c.revision() };
        let mut source = c.file.clone();
        if packed {
            row[parent] = json!(c.file);
        }
        if !packed && row[parent].is_string() {
            source = row[parent].as_str().ok_or(ARG)?.to_owned();
            let prior=self.db.prepare_cached("SELECT origin FROM file_value_rows WHERE module=? AND group_key IN (?,'') AND id=? AND source=?")?
                .query_row(params![self.module,group,id,source],|r| r.get::<_,Option<String>>(0)).optional()?.ok_or(ARG)?;
            if let Some(previous) = prior {
                row[origin] = json!(previous);
            }
            revision += 1;
            self.db.execute(
                "DELETE FROM file_value_rows WHERE module=? AND id=?",
                params![self.module, id],
            )?;
        } else {
            require(
                row[removed] != true
                    && (packed
                        || !self
                            .db
                            .prepare_cached(
                                "SELECT 1 FROM file_value_rows WHERE module=? AND id=?",
                            )?
                            .exists(params![self.module, id])?),
                ARG,
            )?;
        }
        let mut sort_key = string(&row, string(spec, "sort")).to_owned();
        let mut end_key = String::new();
        let mut reminder = String::new();
        let mut title = "";
        let mut duration = 0;
        if let Some(fields) = spec["range"].as_array() {
            require(fields.len() == 4, ARG)?;
            let field = |index: usize| &row[fields[index].as_str().unwrap_or_default()];
            let (start, from) = timestamp(field(0).as_str().ok_or(ARG)?)?;
            let (end, until) = timestamp(field(1).as_str().ok_or(ARG)?)?;
            title = field(2).as_str().ok_or(ARG)?;
            require(
                from < until && !title.trim().is_empty() && title.chars().count() <= 160,
                ARG,
            )?;
            sort_key = start;
            end_key = end;
            duration = ((until - from) as u64).next_power_of_two().ilog2();
            if !field(3).is_null() {
                let (stamp, millis) = timestamp(field(3).as_str().ok_or(ARG)?)?;
                require(millis >= 0, ARG)?;
                reminder = stamp;
            }
        }
        self.db
            .prepare_cached("INSERT INTO file_value_rows VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)")?
            .execute(params![
                self.module,
                if row[removed] == true { "" } else { group },
                id,
                c.version,
                revision,
                body(&row)?,
                sort_key,
                end_key,
                title,
                reminder,
                duration,
                source,
                row[origin].as_str()
            ])
            .map_err(|e| {
                if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                    ARG
                } else {
                    e.into()
                }
            })?;
        if row[removed] != true
            && let Some(links) = spec["links"].as_object()
        {
            let mut insert = self
                .db
                .prepare_cached("INSERT INTO file_value_links VALUES(?,?,?,?,?,?,?,?,?)")?;
            for (field, link) in links {
                let target = if let Some((parent, child)) = field.split_once('.') {
                    &row[parent][child]
                } else {
                    &row[field]
                };
                if target.is_null() {
                    continue;
                }
                let key = target.as_str().ok_or(ARG)?;
                require(is_id(key) && id != key, ARG)?;
                let attr = string(link, "same");
                let series = if let Some(pointer) = link["series"].as_str() {
                    let date = row.pointer(pointer).and_then(Value::as_str).ok_or(ARG)?;
                    require(
                        date.len() == 10 && timestamp(&format!("{date}T00:00:00.000Z")).is_ok(),
                        ARG,
                    )?;
                    Some(date)
                } else {
                    None
                };
                insert
                    .execute(params![
                        self.module,
                        id,
                        field,
                        key,
                        string(link, "group"),
                        attr,
                        if attr.is_empty() {
                            ""
                        } else {
                            string(&row, attr)
                        },
                        ordinal,
                        series
                    ])
                    .map_err(|e| {
                        if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                            ARG
                        } else {
                            e.into()
                        }
                    })?;
            }
        }
        if row[removed] != true
            && let Some(facets) = spec["facets"].as_object()
        {
            let mut insert = self
                .db
                .prepare_cached("INSERT OR IGNORE INTO file_value_terms VALUES(?,?,?,?,?,?)")?;
            for (field, paths) in facets {
                for path in paths.as_array().ok_or(ARG)? {
                    let path = path.as_str().ok_or(ARG)?;
                    let mut emit = |value: &Value| -> Result<()> {
                        if !value.is_null() {
                            insert.execute(params![
                                self.module,
                                group,
                                field,
                                body(value)?,
                                sort_key,
                                id
                            ])?;
                        }
                        Ok(())
                    };
                    if let Some((list, key)) = path.split_once('.') {
                        if let Some(items) = row[list].as_array() {
                            for item in items {
                                emit(&item[key])?;
                            }
                        } else {
                            emit(&row[list][key])?;
                        }
                    } else {
                        emit(&row[path])?;
                    }
                }
            }
        }
        Ok(())
    }

    fn prepare(&self, state: &str) -> Result<()> {
        let schema_id = hash(self.schema)?;
        let prior = self
            .db
            .prepare_cached("SELECT stamp,schema_id FROM file_value_seen WHERE module=?")?
            .query_row([self.module], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .optional()?;
        let packed = string(self.schema, "packed");
        let dirty = self
            .db
            .prepare_cached("SELECT 1 FROM file_value_pending WHERE module=?")?
            .exists([self.module])?;
        let rebuild = prior
            .as_ref()
            .is_none_or(|(stamp, key)| *key != schema_id || !dirty && stamp != state);
        if rebuild || prior.as_ref().is_some_and(|(stamp, _)| stamp != state) {
            self.db
                .execute("DELETE FROM file_value_plans WHERE module=?", [self.module])?;
            self.db.execute(
                "DELETE FROM file_value_groups WHERE module=?",
                [self.module],
            )?;
        }
        if rebuild {
            self.db
                .execute("DELETE FROM file_value_rows WHERE module=?", [self.module])?;
            self.db.execute(
                "DELETE FROM file_value_pending WHERE module=?",
                [self.module],
            )?;
            self.db.execute("INSERT INTO file_value_pending(module,source,kind) SELECT module_key,file_id,logical_path<>?2||'/'||file_id||'.json' FROM managed_files WHERE module_key=?1 AND (deleted_at IS NULL OR file_id IN file_conflicts)",params![self.module,packed])?;
        } else if !packed.is_empty() && prior.as_ref().is_some_and(|(stamp, _)| stamp != state) {
            self.db.execute("UPDATE file_value_pending SET kind=0 WHERE module=?1 AND EXISTS(SELECT 1 FROM managed_files WHERE file_id=source AND module_key=?1 AND logical_path=?2||'/'||source||'.json')",params![self.module,packed])?;
        }
        if prior.is_none_or(|(stamp, _)| stamp != state) || rebuild {
            self.db.execute(
                "INSERT OR REPLACE INTO file_value_seen VALUES(?,?,?)",
                params![self.module, state, schema_id],
            )?;
        }
        Ok(())
    }
}

impl Session<'_> {
    pub(super) fn project_files(&self, s: &Stores, v: &Value, state: &str) -> Result<Value> {
        let db = &s.db[1];
        if !db
            .prepare_cached("SELECT 1 FROM sqlite_temp_master WHERE name='file_value_seen'")?
            .exists([])?
        {
            db.execute_batch(WATCH)?;
        }
        let schema = &v["schema"];
        require(
            schema["groups"].as_object().is_some_and(|m| !m.is_empty()),
            ARG,
        )?;
        let projection = Projection {
            db,
            module: &self.module,
            schema,
        };
        let tx = db.unchecked_transaction()?;
        projection.prepare(state)?;
        let mut processed = 0;
        let mut progress = None;
        while processed < 256 {
            let pending=db.prepare_cached("SELECT source,kind,checkpoint FROM file_value_pending WHERE module=? ORDER BY kind,source LIMIT 1")?
                .query_row([&self.module],|r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<String>>(2)?))).optional()?;
            let Some((file, kind, checkpoint)) = pending else {
                break;
            };
            require(!self.has_conflict(s, &file)?, CONFLICT)?;
            if checkpoint.is_none() {
                if kind == 0 {
                    db.execute("INSERT INTO file_value_pending(module,source) SELECT module,id FROM file_value_rows WHERE module=? AND source=? AND EXISTS(SELECT 1 FROM managed_files WHERE file_id=id) ON CONFLICT DO NOTHING",params![self.module,file])?;
                }
                db.prepare_cached("DELETE FROM file_value_rows WHERE module=? AND source=?")?
                    .execute(params![self.module, file])?;
            }
            if let Some(c) = self.current_file(s, &file)?.filter(|c| !c.content_deleted) {
                let path = c.path();
                let (group, leaf) = path.split_once('/').ok_or(ARG)?;
                require(
                    leaf == format!("{file}.json") && c.mime.as_deref() == Some("application/json"),
                    ARG,
                )?;
                if kind == 0 {
                    db.execute(
                        "INSERT OR IGNORE INTO file_value_verify VALUES(?)",
                        [&self.module],
                    )?;
                    let batch = packed::advance(self, s, &projection, &c, checkpoint.as_deref())?;
                    processed += batch.count.max(1);
                    let report = batch.report(&c);
                    if !batch.progress.terminal() {
                        if batch.rejected.is_some() {
                            return Ok(report);
                        }
                        db.execute("UPDATE file_value_pending SET checkpoint=? WHERE module=? AND source=?",params![body(&batch)?,self.module,file])?;
                        progress = Some(report);
                        break;
                    }
                    progress = Some(report);
                } else {
                    let row: Value = serde_json::from_slice(&c.bytes(s)?).map_err(|_| ARG)?;
                    projection.upsert(&c, group, &file, row, 0)?;
                    processed += 1;
                }
            } else {
                processed += 1;
            }
            db.prepare_cached("DELETE FROM file_value_pending WHERE module=? AND source=?")?
                .execute(params![self.module, file])?;
        }
        let pending = db
            .prepare_cached("SELECT 1 FROM file_value_pending WHERE module=?")?
            .exists([&self.module])?;
        if !pending
            && db
                .prepare_cached("SELECT 1 FROM file_value_verify WHERE module=?")?
                .exists([&self.module])?
        {
            let invalid=db.query_row("SELECT l.ordinal FROM file_value_links l LEFT JOIN file_value_rows r ON r.module=l.module AND r.id=l.target WHERE l.module=? AND (r.id IS NULL OR r.group_key<>l.group_key OR (l.attr<>'' AND json_extract(r.payload,'$.'||l.attr) IS NOT l.expected)) LIMIT 1",[&self.module],|r|r.get::<_,u64>(0)).optional()?;
            if let Some(row) = invalid {
                return Ok(json!({"rejected":row.max(1)}));
            }
            db.execute(
                "DELETE FROM file_value_verify WHERE module=?",
                [&self.module],
            )?;
        }
        self.check(false)?;
        tx.commit()?;
        if pending || v["progress"] == true {
            return Ok(
                json!({"pending":pending,"state":state,"processed":processed,"batch":progress}),
            );
        }
        if v["range"].is_object() {
            return range::query(db, &self.module, v, state, self.root);
        }
        query::query(&projection, v, state, self.root)
    }
}
