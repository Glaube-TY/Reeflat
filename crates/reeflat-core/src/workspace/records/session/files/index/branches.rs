use super::*;
use ring::hmac;

const WATCH: &str = "
CREATE TEMP TABLE IF NOT EXISTS branch_changes(module TEXT,file TEXT,PRIMARY KEY(module,file)) WITHOUT ROWID;
CREATE TEMP TABLE IF NOT EXISTS branch_seen(module TEXT PRIMARY KEY,stamp TEXT) WITHOUT ROWID;
CREATE TEMP TRIGGER IF NOT EXISTS watch_file_insert AFTER INSERT ON main.managed_files BEGIN
 INSERT INTO branch_changes VALUES(NEW.module_key,NEW.file_id) ON CONFLICT DO NOTHING;
END;
CREATE TEMP TRIGGER IF NOT EXISTS watch_file_update AFTER UPDATE ON main.managed_files BEGIN
 INSERT INTO branch_changes VALUES(NEW.module_key,NEW.file_id) ON CONFLICT DO NOTHING;
END;
CREATE TEMP TRIGGER IF NOT EXISTS watch_file_delete AFTER DELETE ON main.managed_files BEGIN
 INSERT INTO branch_changes VALUES(OLD.module_key,OLD.file_id) ON CONFLICT DO NOTHING;
END;
CREATE TEMP TRIGGER IF NOT EXISTS watch_file_conflict AFTER INSERT ON main.file_conflicts BEGIN
 INSERT INTO branch_changes SELECT module_key,file_id FROM managed_files WHERE file_id=NEW.file_id ON CONFLICT DO NOTHING;
END;
CREATE TEMP TRIGGER IF NOT EXISTS watch_file_resolution AFTER DELETE ON main.file_conflicts BEGIN
 INSERT INTO branch_changes SELECT module_key,file_id FROM managed_files WHERE file_id=OLD.file_id ON CONFLICT DO NOTHING;
END;";

struct Branches<'a> {
    db: &'a Connection,
    group: String,
}

type Boundary = (String, String);

fn watch(db: &Connection) -> Result<()> {
    if !db
        .prepare_cached("SELECT 1 FROM sqlite_temp_master WHERE name='branch_seen'")?
        .exists([])?
    {
        db.execute_batch(WATCH)?;
    }
    Ok(())
}

impl Branches<'_> {
    fn value(&self, field: &str, file: &str) -> Result<Option<String>> {
        Ok(self.db.prepare_cached("SELECT text_key FROM record_index_rows WHERE collection=? AND field_id=? AND entity_id=?")?
            .query_row(params![self.group,field,file], |r| r.get(0)).optional()?)
    }
    fn put(&self, field: &str, file: &str, text: &str, revision: i64) -> Result<()> {
        self.db.prepare_cached("INSERT OR REPLACE INTO record_index_rows(collection,field_id,entity_id,revision,deleted,text_key) VALUES(?,?,?,?,0,?)")?
            .execute(params![self.group,field,file,revision,text])?;
        Ok(())
    }
    fn remove(&self, field: &str, file: &str) -> Result<()> {
        self.db
            .prepare_cached(
                "DELETE FROM record_index_rows WHERE collection=? AND field_id=? AND entity_id=?",
            )?
            .execute(params![self.group, field, file])?;
        Ok(())
    }
    fn count(&self, field: &str) -> Result<i64> {
        Ok(self.db.prepare_cached("SELECT revision FROM record_index_rows WHERE collection=? AND field_id='counts' AND entity_id=?")?
            .query_row(params![self.group,field], |r| r.get(0)).optional()?.unwrap_or(0))
    }
    fn change(&self, file: &str, fields: &[String], title: &str, sign: i64) -> Result<()> {
        for field in fields {
            let count = self.count(field)? + sign;
            require(count >= 0, BAD)?;
            if count == 0 {
                self.remove("counts", field)?;
            } else {
                self.put("counts", field, "", count)?;
            }
            if let Some((bucket, tag)) = field.split_once("/tag/") {
                let tags = format!("{bucket}/tags");
                if count == 0 {
                    self.remove(&tags, tag)?;
                } else {
                    self.put(&tags, tag, &tag.to_ascii_lowercase(), count)?;
                }
                if count == 0 || count == 1 && sign == 1 {
                    self.put("counts", &tags, "", self.count(&tags)? + sign)?;
                }
            }
            if sign == 1 {
                self.put(field, file, title, 1)?;
            } else {
                self.remove(field, file)?;
            }
        }
        Ok(())
    }
    fn conflict_view(&self, file: &str) -> Result<Option<Value>> {
        self.value("conflict-view", file)?
            .map(|v| serde_json::from_str(&v).map_err(Into::into))
            .transpose()
    }
    fn clear_links(&self, scope: &str, file: &str, forward: bool) -> Result<()> {
        let (edges, reverse) = if forward {
            ("outgoing", "backlinks")
        } else {
            ("backlinks", "outgoing")
        };
        let field = format!("{scope}/{edges}/{file}");
        let mut statement = self.db.prepare_cached(
            "SELECT entity_id FROM record_index_rows WHERE collection=? AND field_id=?",
        )?;
        let mut rows = statement.query(params![self.group, field])?;
        while let Some(row) = rows.next()? {
            let peer: String = row.get(0)?;
            let mirror = format!("{scope}/{reverse}/{peer}");
            let count = self.count(&mirror)?;
            require(count > 0, BAD)?;
            self.remove(&mirror, file)?;
            if count == 1 {
                self.remove("counts", &mirror)?;
            } else {
                self.put("counts", &mirror, "", count - 1)?;
            }
        }
        self.db
            .prepare_cached("DELETE FROM record_index_rows WHERE collection=? AND field_id=?")?
            .execute(params![self.group, field])?;
        self.remove("counts", &field)
    }
    fn add_link(&self, field: &str, id: &str, revision: i64) -> Result<()> {
        if self.value(field, id)?.is_none() {
            self.put("counts", field, "", self.count(field)? + 1)?;
        }
        self.put(field, id, id, revision)
    }
    fn queue_incoming(&self, scope: &str, file: &str, job: &str) -> Result<()> {
        let queue = format!("{scope}/pending");
        let moved = format!("{scope}/location");
        if self.value(&moved, file)?.as_deref() == Some(job) {
            return Ok(());
        }
        self.db.prepare_cached("INSERT OR IGNORE INTO record_index_rows(collection,field_id,entity_id,revision,deleted,text_key)
            SELECT collection,?1,entity_id,revision,0,?2 FROM record_index_rows WHERE collection=?3 AND field_id=?4")?
            .execute(params![queue,job,self.group,format!("{scope}/backlinks/{file}")])?;
        self.put(&moved, file, job, 1)
    }
    fn save_links(&self, scope: &str, file: &str, revision: i64, links: &Value) -> Result<()> {
        if links["start"] == true {
            self.clear_links(scope, file, true)?;
        }
        for entry in links["targets"].as_array().ok_or(ARG)? {
            let target = entry.as_str().ok_or(ARG)?;
            require(is_id(target), ARG)?;
            self.add_link(&format!("{scope}/outgoing/{file}"), target, revision)?;
            self.add_link(&format!("{scope}/backlinks/{target}"), file, revision)?;
        }
        if links["complete"] == true {
            self.remove(&format!("{scope}/pending"), file)?;
        }
        Ok(())
    }
    fn track_source(&self, file: &str, current: Option<(&str, &str, i64)>) -> Result<()> {
        if let Some(previous) = self.value("source", file)? {
            let (scope, version) = previous.split_once('/').ok_or(BAD)?;
            if current.is_some_and(|(now, id, _)| now == scope && id == version) {
                return Ok(());
            }
            self.clear_links(scope, file, true)?;
            self.remove(&format!("{scope}/pending"), file)?;
            self.remove("source", file)?;
            if current.is_none() {
                self.clear_links(scope, file, false)?;
                self.remove(&format!("{scope}/location"), file)?;
            }
        }
        if let Some((scope, version, revision)) = current {
            self.put("source", file, &format!("{scope}/{version}"), revision)?;
            self.put(&format!("{scope}/pending"), file, version, revision)?;
        }
        Ok(())
    }
    #[cfg(test)]
    fn relation_size(&self, field: &str) -> Result<i64> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT count(*) FROM record_index_rows WHERE collection=? AND field_id=?",
            )?
            .query_row(params![self.group, field], |row| row.get(0))?)
    }
    fn read(
        &self,
        field: &str,
        anchor: Option<&Boundary>,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Boundary>> {
        let mut statement = self
            .db
            .prepare_cached(&Self::seek_sql(reverse, anchor.is_some()))?;
        let mut rows = match anchor {
            Some((title, id)) => statement.query(params![self.group, field, limit, title, id])?,
            None => statement.query(params![self.group, field, limit])?,
        };
        let mut results = Vec::new();
        while let Some(row) = rows.next()? {
            results.push((row.get(0)?, row.get(1)?));
        }
        Ok(results)
    }
    fn seek_sql(reverse: bool, bounded: bool) -> String {
        let (direction, comparison) = if reverse { ("DESC", "<") } else { ("ASC", ">") };
        let predicate = if bounded {
            format!(" AND (text_key,entity_id){comparison}(?4,?5)")
        } else {
            String::new()
        };
        format!(
            "SELECT text_key,entity_id FROM record_index_rows INDEXED BY record_text_order WHERE collection=?1 AND field_id=?2 AND deleted=0 AND text_key IS NOT NULL{predicate} ORDER BY text_key {direction},entity_id {direction} LIMIT ?3"
        )
    }
    fn bounds(&self, field: &str, id: &str) -> Result<Boundary> {
        Ok((self.value(field, id)?.ok_or(CONFLICT)?, id.to_owned()))
    }
}

#[cfg(test)]
#[test]
fn branch_windows_scale() -> Result<()> {
    use rusqlite::StatementStatus;
    let db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../../../../index.sql"))?;
    let branch = Branches {
        db: &db,
        group: "branch-scale".into(),
    };
    for size in [0, 1, 4, 5, 6, 1000, 10_000, 100_000] {
        let tx = db.unchecked_transaction()?;
        tx.execute("WITH RECURSIVE ids(n) AS (SELECT 1 WHERE ?1>=1 UNION ALL SELECT n+1 FROM ids WHERE n<?1) INSERT OR IGNORE INTO record_index_rows(collection,field_id,entity_id,revision,deleted,text_key) SELECT ?2,'children',printf('%06d',n),1,0,'中文' || printf('%06d',n/8) FROM ids", params![size,branch.group])?;
        tx.commit()?;
        let mut truth: Vec<_> = (1..=size)
            .map(|position| (format!("中文{:06}", position / 8), format!("{position:06}")))
            .collect();
        truth.sort_unstable();
        for reverse in [false, true] {
            if reverse {
                truth.reverse();
            }
            let mut boundary = None;
            let mut loaded = 0;
            let mut pages = 0;
            loop {
                let page = branch.read("children", boundary.as_ref(), reverse, 5)?;
                assert_eq!(
                    page.as_slice(),
                    &truth[loaded..(loaded + 5).min(truth.len())]
                );
                loaded += page.len();
                pages += 1;
                if page.len() != 5 {
                    break;
                }
                boundary = page.last().cloned();
            }
            assert_eq!(loaded, size as usize);
            println!("branch-oracle rows={size} reverse={reverse} pages={pages} matched={loaded}");
        }
        if size < 1000 {
            continue;
        }
        let target = size - 10;
        let edge = branch.bounds("children", &format!("{target:06}"))?;
        for reverse in [false, true] {
            let sql = Branches::seek_sql(reverse, true);
            let plan: String = db.query_row(
                &format!("EXPLAIN QUERY PLAN {sql}"),
                params![branch.group, "children", 5, edge.0, edge.1],
                |row| row.get(3),
            )?;
            assert!(plan.starts_with("SEARCH ") && plan.contains("record_text_order"));
            println!("branch-plan rows={size} reverse={reverse} query={plan}");
            let statement = db.prepare_cached(&sql)?;
            statement.reset_status(StatementStatus::VmStep);
            drop(statement);
            let items = branch.read("children", Some(&edge), reverse, 5)?;
            let statement = db.prepare_cached(&sql)?;
            let scan = statement.get_status(StatementStatus::FullscanStep);
            let sort = statement.get_status(StatementStatus::Sort);
            let steps = statement.get_status(StatementStatus::VmStep);
            println!(
                "branch-window rows={size} reverse={reverse} candidates={} fullscan={scan} sort={sort} vm={steps}",
                items.len()
            );
            assert_eq!((scan, sort, items.len()), (0, 0, 5));
            assert!(steps > 0 && steps < 512);
            for (n, row) in items.iter().enumerate() {
                let step = (n + 1) as i32;
                assert_eq!(
                    row.1,
                    format!("{:06}", target + if reverse { -step } else { step })
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn branch_reference_queue_scale() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../../../../index.sql"))?;
    let branch = Branches {
        db: &db,
        group: "queue".into(),
    };
    let tx = db.unchecked_transaction()?;
    let moved = "01963000-6000-7000-8000-000000000001";
    let stamp = "01963000-6000-7000-8000-000000000002";
    let scope = "md";
    let pending = "md/pending";
    let targets = json!({"start":true,"targets":[moved],"complete":true});
    let size = 20_001;
    for n in 0..size {
        let id = format!("01963000-6000-7000-8001-{n:012}");
        branch.save_links(scope, &id, 3, &targets)?;
    }
    assert_eq!(branch.relation_size(pending)?, 0);
    branch.queue_incoming(scope, moved, stamp)?;
    assert_eq!(branch.relation_size(pending)?, size);
    let mut done = 0;
    while let Some((event, id)) = branch.read(pending, None, false, 1)?.pop() {
        assert_eq!(event, stamp);
        branch.save_links(scope, &id, 4, &targets)?;
        done += 1;
        if done == 521 {
            branch.queue_incoming(scope, moved, stamp)?;
        }
        assert!(done <= size);
    }
    assert_eq!(done, size);
    assert_eq!(
        branch.relation_size(&format!("md/backlinks/{moved}"))?,
        size
    );
    println!("branch-queue reverse={size} applied={done} replay_at=521 pending=0");
    tx.commit()?;
    Ok(())
}

fn bucket(extension: &str, mime: &str) -> String {
    format!("{extension}:{}", digest(mime.as_bytes()))
}

fn created_key(at: i64, title: &str) -> String {
    use std::fmt::Write;
    let mut key = format!("{:016x}", (at as u64) ^ (1 << 63));
    for unit in title.encode_utf16() {
        write!(&mut key, "{unit:04x}").unwrap();
    }
    key
}

impl Branches<'_> {
    fn created_range(
        &self,
        field: &str,
        bounds: &(String, String),
        after: Option<&Boundary>,
        limit: usize,
    ) -> Result<Vec<Boundary>> {
        let start = (&bounds.0, "");
        let (lower, id) = after.map_or(start, |key| (&key.0, key.1.as_str()));
        let mut stmt = self.db.prepare_cached(
            "SELECT text_key,entity_id FROM record_index_rows INDEXED BY record_text_order
             WHERE collection=? AND field_id=? AND deleted=0 AND (text_key,entity_id)>(?,?) AND text_key<?
             ORDER BY text_key,entity_id LIMIT ?",
        )?;
        Ok(stmt
            .query_map(
                params![self.group, field, lower, id, bounds.1, limit],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .collect::<rusqlite::Result<_>>()?)
    }
}

impl Session<'_> {
    fn project_created(
        &self,
        s: &Stores,
        index: &Branches,
        file: &str,
        current: Option<&Control>,
        at: i64,
    ) -> Result<()> {
        if let Some(old) = index.value("entries", file)? {
            index.remove(&old, file)?;
            index.remove("entries", file)?;
        }
        let Some(c) = current.filter(|c| !c.content_deleted && !c.is_attachment()) else {
            return Ok(());
        };
        let Some(mime) = c.mime.as_deref() else {
            return Ok(());
        };
        let display = self.display(s, c, true)?;
        let kind = if display.is_some() {
            "ordered"
        } else {
            "missing"
        };
        let field = format!("{kind}/{}", bucket(&c.extension, mime));
        let key = created_key(at, display.as_ref().map_or("", |row| string(row, "title")));
        index.put(&field, file, &key, c.revision())?;
        index.put("entries", file, &field, c.revision())
    }

    fn created_page(&self, s: &Stores, v: &Value, revision: &str, limit: usize) -> Result<Value> {
        let filter = &v["filter"];
        let second = |key: &str| -> Result<i64> {
            let micros =
                reeflat_contract::wire::parse_utc_time(string(filter, key)).map_err(|_| ARG)?;
            Ok((micros + 999_999).div_euclid(1_000_000))
        };
        let from = second("createdFrom")?;
        let until = second("createdUntil")?;
        require(
            from <= until
                && string(v, "parentId").is_empty()
                && v["around"].is_null()
                && v["descending"] != true
                && string(v, "mime") == string(filter, "mime"),
            ARG,
        )?;
        let scope = bucket(string(v, "fileExtension"), string(v, "mime"));
        let field = format!("ordered/{scope}");
        let bounds = (created_key(from, ""), created_key(until, ""));
        let model = self.model(s, "creation", &Value::Null)?;
        let index = Branches {
            db: &s.db[2],
            group: model.scope.clone(),
        };
        let state = hash(&(
            &index.group,
            &s.g.generation,
            &self.installation,
            self.authority.reader(),
            revision,
            &field,
            filter,
            limit,
        ))?;
        let signer = &self.root.cursor_key;
        let sign = |file: &str, position: &str| -> Result<String> {
            let encoded = URL_SAFE.encode(encode(&(file, digest(position.as_bytes())))?);
            let signature = hmac::sign(signer, format!("{state}/{encoded}").as_bytes());
            Ok(format!("{encoded}.{}", URL_SAFE.encode(signature)))
        };
        let mut after = None;
        if let Some(cursor) = v["cursor"].as_str() {
            let (encoded, signature) = cursor.split_once('.').ok_or(ARG)?;
            hmac::verify(
                signer,
                format!("{state}/{encoded}").as_bytes(),
                &URL_SAFE.decode(signature).map_err(|_| ARG)?,
            )
            .map_err(|_| CONFLICT)?;
            let (file, previous): (String, String) =
                serde_json::from_slice(&URL_SAFE.decode(encoded).map_err(|_| ARG)?)
                    .map_err(|_| ARG)?;
            if !file.is_empty() {
                let anchor = index.bounds(&field, &file)?;
                require(previous == digest(anchor.0.as_bytes()), CONFLICT)?;
                after = Some(anchor);
            }
        }
        if model
            .ensure(self, s, revision, |file, current, at| {
                self.project_created(s, &index, file, current, at)?;
                Ok(true)
            })?
            .is_some()
        {
            return Ok(json!({"items":[],"missing":[],"nextCursor":sign("",&id()?)?}));
        }
        let mut missing = vec![];
        for (_, file) in index.created_range(&format!("missing/{scope}"), &bounds, None, 5)? {
            let c = self.current_file(s, &file)?.ok_or(CONFLICT)?;
            missing.push(json!({"fileId":file,"versionId":c.version,"revision":c.revision(),"contentHash":c.content_hash}));
        }
        if !missing.is_empty() {
            return Ok(
                json!({"items":[],"missing":missing,"nextCursor":sign("",string(&missing[0],"fileId"))?}),
            );
        }
        let mut keys = index.created_range(&field, &bounds, after.as_ref(), limit + 1)?;
        let next = if keys.len() > limit {
            keys.pop();
            let edge = keys.last().ok_or(BAD)?;
            Some(sign(&edge.1, &edge.0)?)
        } else {
            None
        };
        let mut items = vec![];
        for (key, file) in keys {
            let c = self.current_file(s, &file)?.ok_or(CONFLICT)?;
            let display = self.display(s, &c, true)?.ok_or(CONFLICT)?;
            let at = (u64::from_str_radix(key.get(..16).ok_or(BAD)?, 16).map_err(|_| BAD)?
                ^ (1 << 63)) as i64;
            require(key == created_key(at, string(&display, "title")), CONFLICT)?;
            items.push(json!({"fileId":file,"title":display["title"],"createdAt":stamp(at)?}));
        }
        Ok(json!({"items":items,"missing":[],"nextCursor":next}))
    }
}

impl Session<'_> {
    fn branch_group(&self) -> String {
        format!("@file-branch:{}", self.module)
    }
    fn project(&self, s: &Stores, index: &Branches, file: &str) -> Result<()> {
        if let Some(old) = index.value("entries", file)? {
            let fields: Vec<String> = serde_json::from_str(&old)?;
            index.change(file, &fields, "", -1)?;
            index.remove("entries", file)?;
        }
        let Some(c) = self.current_file(s, file)? else {
            return index.track_source(file, None);
        };
        let conflicted = self.has_conflict(s, file)?;
        if c.content_deleted && !conflicted || c.mime.is_none() {
            return index.track_source(file, None);
        }
        let scope = bucket(&c.extension, c.mime.as_deref().unwrap_or_default());
        if !conflicted {
            index.track_source(file, Some((&scope, &c.version, c.revision())))?;
        }
        let mut fields = Vec::new();
        let mut key = String::new();
        let display = if conflicted {
            fields.push(format!("{scope}/conflicts"));
            index.conflict_view(file)?
        } else {
            self.display(s, &c, true)?
        };
        if let Some(display) = display {
            key = string(&display, "title").to_ascii_lowercase();
            fields.push(format!("{scope}/all"));
            fields.push(format!("{scope}/parent/{}", string(&display, "parentId")));
            if let Some(tags) = display["tags"].as_array() {
                for tag in tags {
                    fields.push(format!("{scope}/tag/{}", tag.as_str().ok_or(BAD)?));
                }
                fields.sort_unstable();
                fields.dedup();
            }
        } else {
            fields.push(format!("{scope}/missing"));
        }
        index.change(file, &fields, &key, 1)?;
        index.put("entries", file, &body(&fields)?, c.revision())
    }
    pub(super) fn refresh_branches(
        &self,
        s: &Stores,
        db: &Connection,
        items: &[Value],
    ) -> Result<()> {
        let index = Branches {
            db,
            group: self.branch_group(),
        };
        let model = self.model(s, "creation", &Value::Null)?;
        let created = Branches {
            db,
            group: model.scope,
        };
        if created.value("status", "source")?.is_some() {
            for item in items {
                if item["branch"].is_object() && item["selection"].is_null() {
                    let file = string(item, "fileId");
                    let current = self.current_file(s, file)?;
                    let at: i64 = s.db[1].query_row(
                        "SELECT created_at FROM managed_files WHERE file_id=?",
                        [file],
                        |row| row.get(0),
                    )?;
                    self.project_created(s, &created, file, current.as_ref(), at)?;
                }
            }
        }
        if index.value("boundary", "state")?.is_none() {
            return Ok(());
        }
        for item in items {
            if !item["branch"].is_null() {
                let file = string(item, "fileId");
                if let Some(selection) = item.get("selection") {
                    let c = self.conflict_target(s, selection)?.0;
                    let projection = json!({"fileId":file,"versionId":c.version,"revision":c.revision(),
                        "selection":selection,"conflicted":true,"title":item["title"],"icon":item["icon"],
                        "tags":item["tags"],"updated":item["branch"]["updated"],"parentId":item["branch"]["parentId"]});
                    index.put("conflict-view", file, &body(&projection)?, c.revision())?;
                }
                self.project(s, &index, file)?;
                if let Some(links) = item.get("links") {
                    let c = self.current_file(s, file)?.ok_or(CONFLICT)?;
                    let scope = bucket(&c.extension, c.mime.as_deref().unwrap_or_default());
                    if let Some(stamp) = links.get("relocated") {
                        let job = stamp.as_str().ok_or(ARG)?;
                        require(is_id(job), ARG)?;
                        index.queue_incoming(&scope, file, job)?;
                        index.put(&format!("{scope}/pending"), file, job, c.revision())?;
                    } else {
                        index.save_links(&scope, file, c.revision(), links)?;
                    }
                }
            }
        }
        Ok(())
    }
    fn projected<'a>(&self, s: &'a Stores, state: &str) -> Result<Branches<'a>> {
        let catalog = &s.db[1];
        watch(catalog)?;
        let index = Branches {
            db: &s.db[2],
            group: self.branch_group(),
        };
        let prior = index.value("boundary", "state")?;
        let seen: Option<String> = catalog
            .prepare_cached("SELECT stamp FROM branch_seen WHERE module=?")?
            .query_row([&self.module], |row| row.get(0))
            .optional()?;
        let dirty = catalog
            .prepare_cached("SELECT 1 FROM branch_changes WHERE module=?")?
            .exists([&self.module])?;
        if prior.as_deref() != Some(state) || dirty {
            let tx = index.db.unchecked_transaction()?;
            let rebuild = seen.is_none() || seen != prior || !dirty;
            let sql = if rebuild {
                tx.execute(
                    "DELETE FROM record_index_rows WHERE collection=?",
                    [&index.group],
                )?;
                "SELECT file_id FROM managed_files WHERE module_key=? AND (deleted_at IS NULL OR file_id IN file_conflicts)"
            } else {
                "SELECT file FROM branch_changes WHERE module=?"
            };
            let mut statement = catalog.prepare_cached(sql)?;
            let mut rows = statement.query([&self.module])?;
            while let Some(row) = rows.next()? {
                let file: String = row.get(0)?;
                if !rebuild {
                    index.remove("conflict-view", &file)?;
                }
                self.project(s, &index, &file)?;
            }
            index.put("boundary", "state", state, 1)?;
            self.check(false)?;
            tx.commit()?;
            catalog.execute("DELETE FROM branch_changes WHERE module=?", [&self.module])?;
        }
        if seen.as_deref() != Some(state) {
            catalog.execute(
                "INSERT OR REPLACE INTO branch_seen VALUES(?,?)",
                params![self.module, state],
            )?;
        }
        Ok(index)
    }
    pub(super) fn branch_page(&self, s: &Stores, v: &Value, revision: &str) -> Result<Value> {
        let (limit, offset) = index_window(v)?;
        let parent = v["parentId"].as_str().ok_or(ARG)?;
        let around = string(v, "around");
        let cursor = string(v, "cursor");
        let filter = &v["filter"];
        let tag = string(filter, "tag");
        let category = string(filter, "kind");
        if category == "created" {
            require(offset == 0, ARG)?;
            return self.created_page(s, v, revision, limit);
        }
        let tags = category == "tags";
        let relation = matches!(category, "backlinks" | "outgoing");
        let pending = category == "pending";
        let target = string(filter, "fileId");
        require(
            (parent.is_empty() || is_id(parent))
                && (around.is_empty() || cursor.is_empty())
                && (offset == 0 || offset <= 5 && cursor.is_empty() && around.is_empty())
                && (around.is_empty() || tags && around.len() <= 256 || is_id(around))
                && (category.is_empty()
                    || parent.is_empty()
                        && (matches!(category, "all" | "tag" | "tags" | "pending")
                            || relation && is_id(target)))
                && (category == "tag") == !tag.is_empty()
                && tag.len() <= 256,
            ARG,
        )?;
        let scope = bucket(string(v, "fileExtension"), string(v, "mime"));
        let field = match category {
            "all" | "tags" | "pending" => format!("{scope}/{category}"),
            "backlinks" | "outgoing" => format!("{scope}/{category}/{target}"),
            "tag" => format!("{scope}/tag/{tag}"),
            _ => format!("{scope}/parent/{parent}"),
        };
        let descending = v["descending"] == true;
        let index = self.projected(s, revision)?;
        let state = hash(&(
            "branch",
            &s.g.state_id,
            &s.g.generation,
            &self.installation,
            self.authority.reader(),
            revision,
            &field,
            descending,
            limit,
            filter,
        ))?;
        require(
            v.get("state")
                .is_none_or(|token| token == "" || token == &state),
            CONFLICT,
        )?;
        let conflicted =
            filter["withConflicts"] != true && index.count(&format!("{scope}/conflicts"))? > 0;
        let mut missing = Vec::new();
        if !conflicted {
            for (_, file) in index.read(&format!("{scope}/missing"), None, false, 5)? {
                let c = self.current_file(s, &file)?.ok_or(BAD)?;
                if self.has_conflict(s, &file)? {
                    missing.push(json!({"fileId":file,"selection":self.display_selection(s,&c)?}));
                } else {
                    missing.push(json!({"fileId":file,"versionId":c.version,"revision":c.revision(),"contentHash":c.content_hash}));
                }
            }
        }
        if conflicted || !missing.is_empty() {
            return Ok(
                json!({"items":[],"state":state,"missing":missing,"conflicted":conflicted,"totalCount":0,"nextCursor":null,"previousCursor":null}),
            );
        }
        let signer = &self.root.cursor_key;
        let mut backward = false;
        let mut entries = if !around.is_empty() {
            let anchor = index.bounds(&field, around)?;
            let mut before = index.read(&field, Some(&anchor), !descending, limit - 1)?;
            let after = index.read(&field, Some(&anchor), descending, limit - 1)?;
            before.truncate((limit / 2).max(limit - 1 - after.len()));
            before.reverse();
            before.push(anchor);
            before.extend(after.into_iter().take(limit - before.len()));
            before
        } else if !cursor.is_empty() {
            let (encoded, signature) = cursor.split_once('.').ok_or(ARG)?;
            hmac::verify(
                signer,
                format!("{state}/{encoded}").as_bytes(),
                &URL_SAFE.decode(signature).map_err(|_| ARG)?,
            )
            .map_err(|_| CONFLICT)?;
            let (back, id, last_key): (bool, String, String) =
                serde_json::from_slice(&URL_SAFE.decode(encoded).map_err(|_| ARG)?)
                    .map_err(|_| ARG)?;
            backward = back;
            let anchor = index.bounds(&field, &id)?;
            require(last_key == digest(anchor.0.as_bytes()), CONFLICT)?;
            let mut rows = index.read(&field, Some(&anchor), descending ^ back, limit)?;
            require(!rows.is_empty(), CONFLICT)?;
            if back {
                rows.reverse();
            }
            rows
        } else {
            let mut rows = index.read(&field, None, descending, limit + offset)?;
            rows.drain(..offset.min(rows.len()));
            rows
        };
        let token = |edge: Option<&Boundary>, back: bool| -> Result<Option<String>> {
            let Some(boundary) = edge else {
                return Ok(None);
            };
            if index
                .read(&field, Some(boundary), descending ^ back, 1)?
                .is_empty()
            {
                return Ok(None);
            }
            let encoded =
                URL_SAFE.encode(encode(&(back, &boundary.1, digest(boundary.0.as_bytes())))?);
            let signature = hmac::sign(signer, format!("{state}/{encoded}").as_bytes());
            Ok(Some(format!("{encoded}.{}", URL_SAFE.encode(signature))))
        };
        let previous = token(entries.first(), true)?;
        let next = token(entries.last(), false)?;
        let total = if pending {
            None
        } else {
            Some(index.count(&field)?)
        };
        let mut items = Vec::new();
        for (key, file) in entries.drain(..) {
            if tags {
                items.push(
                    json!({"name":file,"count":index.count(&format!("{scope}/tag/{file}"))?}),
                );
            } else {
                let c = self.current_file(s, &file)?.ok_or(CONFLICT)?;
                if pending {
                    let mut source = c.metadata();
                    source["cause"] = json!(key);
                    items.push(source);
                    continue;
                }
                if self.has_conflict(s, &file)? {
                    let row = index.conflict_view(&file)?.ok_or(CONFLICT)?;
                    require(
                        self.conflict_target(s, &row["selection"])?.0.version == row["versionId"],
                        CONFLICT,
                    )?;
                    items.push(row);
                    continue;
                }
                let d = self.display(s, &c, true)?.ok_or(CONFLICT)?;
                items.push(json!({"fileId":file,"versionId":c.version,"revision":c.revision(),"title":d["title"],"icon":d["icon"],"tags":d["tags"],"updated":d["updated"],"parentId":d["parentId"]}));
            }
        }
        Ok(
            json!({"items":items,"state":state,"catalog":revision,"missing":[],"conflicted":false,"totalCount":total,"backward":backward,"previousCursor":previous,"nextCursor":next}),
        )
    }
}
