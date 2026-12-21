use super::*;
use base64::engine::general_purpose::URL_SAFE;
#[derive(Serialize)]
struct State<'a> {
    module: &'a str,
    fingerprint: String,
}
pub(super) fn page(mut entries: Vec<Value>, v: &Value, state: &str, limit: usize) -> Result<Value> {
    let mut query = v.clone();
    query.as_object_mut().ok_or(ARG)?.remove("cursor");
    let scope = hash(&(state, query))?;
    let mut offset = number(v, "offset") as usize;
    if let Some(token) = v["cursor"].as_str() {
        let (proof, start): (String, usize) =
            serde_json::from_slice(&URL_SAFE.decode(token).map_err(|_| ARG)?).map_err(|_| ARG)?;
        require(proof == scope && start <= entries.len(), CONFLICT)?;
        offset = start
    }
    let total = entries.len();
    let end = total.min(offset.saturating_add(limit));
    let next = if end < total {
        Some(URL_SAFE.encode(encode(&(scope, end))?))
    } else {
        None
    };
    entries.truncate(end);
    entries.drain(..offset.min(end));
    Ok(json!({"items":entries,"totalCount":total,"nextCursor":next}))
}
fn index_offset(v: &Value, key: &str) -> Result<usize> {
    v.get(key).map_or(Ok(0), |n| {
        usize::try_from(n.as_u64().ok_or(ARG)?).map_err(|_| ARG)
    })
}
fn index_window(v: &Value) -> Result<(usize, usize)> {
    let limit = index_offset(v, "limit")?;
    let ext = string(v, "fileExtension");
    let filter = if v.get("filter").is_some() {
        &v["filter"]
    } else {
        v
    };
    require(
        (1..=5).contains(&limit)
            && (1..=16).contains(&ext.len())
            && ext
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && (1..=128).contains(&string(filter, "mime").len()),
        ARG,
    )?;
    Ok((limit, index_offset(v, "offset")?))
}
fn simple_note(text: &str) -> bool {
    text.chars()
        .all(|ch| ch.is_ascii() || ('\u{3400}'..='\u{9fff}').contains(&ch))
}
fn index_stamp(seconds: i64) -> Result<String> {
    Ok(stamp(seconds)?.replace(".000Z", "Z"))
}
impl Session<'_> {
    fn branch_page(&self, s: &Stores, v: &Value, state: &str) -> Result<Value> {
        let (limit, offset) = index_window(v)?;
        let parent = string(v, "parentId");
        require(
            v["parentId"].is_string() && (parent.is_empty() || is_id(parent)),
            ARG,
        )?;
        let state = hash(&(state, string(v, "fileExtension"), string(v, "mime"), parent))?;
        require(
            v.get("state")
                .is_none_or(|token| token == "" || token == &state),
            CONFLICT,
        )?;
        let mut rows=s.db[1].prepare("SELECT f.file_id, EXISTS(SELECT 1 FROM sync_entity_clock c WHERE c.domain='platform' AND c.type='managed-file' AND c.entity_id=f.file_id AND json_array_length(CAST(c.conflicts AS TEXT))>0) FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN file_objects o ON o.object_id=v.object_id WHERE f.module_key=? AND f.deleted_at IS NULL AND f.file_extension=? AND o.mime=?")?;
        let mut files = vec![];
        for row in rows.query_map(
            params![self.module, string(v, "fileExtension"), string(v, "mime")],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )? {
            let (file, conflicted) = row?;
            if conflicted {
                return Ok(
                    json!({"items":[],"state":state,"missing":[],"conflicted":true,"totalCount":0}),
                );
            }
            files.push(file);
        }
        let mut missing = vec![];
        let mut items = vec![];
        for file in files {
            let c = self.current_file(s, &file)?.ok_or(BAD)?;
            if let Some(d) = self.display(s, &c, true)? {
                if d["parentId"] == parent && missing.is_empty() {
                    items.push(json!({"fileId":file,"versionId":c.version,"revision":c.revision(),"title":d["title"],"icon":d["icon"],"tags":d["tags"],"updated":d["updated"]}));
                }
            } else {
                items.clear();
                missing.push(json!({"fileId":file,"versionId":c.version,"revision":c.revision(),"contentHash":c.content_hash}));
                if missing.len() == 5 {
                    break;
                }
            }
        }
        items.sort_by_cached_key(|item| {
            (
                string(item, "title").to_ascii_lowercase(),
                string(item, "fileId").to_owned(),
            )
        });
        let total = items.len();
        let items: Vec<_> = items.into_iter().skip(offset).take(limit).collect();
        Ok(
            json!({"items":items,"state":state,"missing":missing,"conflicted":false,"totalCount":total}),
        )
    }
    fn filtered_page(&self, s: &Stores, v: &Value, state: &str) -> Result<Value> {
        let filter = &v["filter"];
        let (limit, offset) = index_window(v)?;
        let window = index_offset(v, "ascendingWindow")?;
        let title = string(filter, "title");
        let tag = string(filter, "tag");
        let prefix = v["pathPrefix"].as_str().ok_or(ARG)?;
        let cursor = &filter["scanAfter"];
        let scanning = !cursor.is_null();
        let all_notes = scanning
            && self.module == "notes"
            && v["fileExtension"] == "md"
            && filter["mime"] == "text/markdown"
            && prefix.is_empty();
        if !all_notes {
            valid_path(prefix)?;
        }
        require(
            offset <= 50 - limit
                && (window == 0 || (offset + limit..=50).contains(&window))
                && (!scanning || offset == 0 && window == 0)
                && filter.get("title").is_none_or(Value::is_string)
                && filter.get("tag").is_none_or(Value::is_string)
                && title.len() <= 640
                && tag.len() <= 256,
            ARG,
        )?;
        require(v.get("sortBy").is_none_or(Value::is_string), ARG)?;
        let column = match string(v, "sortBy") {
            "" | "updated" => "updated_at",
            "created" => "created_at",
            _ => return Err(ARG),
        };
        let after = if scanning && cursor != &json!({}) {
            let at = string(cursor, "at");
            let file = string(cursor, "fileId");
            require(
                cursor.as_object().is_some_and(|o| o.len() == 2) && is_id(file) && at.len() == 20,
                ARG,
            )?;
            let whole = at.strip_suffix('Z').ok_or(ARG)?;
            let seconds = reeflat_contract::wire::parse_utc_time(&format!("{whole}.000Z"))
                .map_err(|_| ARG)?
                / 1_000_000;
            require(index_stamp(seconds)? == at, ARG)?;
            Some((seconds, file))
        } else {
            None
        };
        let match_display = !title.is_empty() || !tag.is_empty();
        let probe = all_notes
            && !title.is_empty()
            && simple_note(title)
            && !title.contains([' ', '\t', '\r', '\n', '\'']);
        let budget = if probe {
            40
        } else if window != 0 {
            window
        } else {
            offset + limit
        };
        let mut stmt=s.db[1].prepare(&format!("SELECT f.file_id,f.created_at,f.updated_at FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN file_objects o ON o.object_id=v.object_id WHERE f.module_key=? AND f.deleted_at IS NULL AND f.file_extension=? AND o.mime=? ORDER BY f.{column} DESC,f.file_id DESC"))?;
        let mut rows = stmt.query(params![
            self.module,
            string(v, "fileExtension"),
            string(filter, "mime")
        ])?;
        let mut candidates = vec![];
        let mut next = None;
        let mut examined = 0;
        let path = format!("{prefix}/").to_ascii_lowercase();
        let needle = title.to_ascii_lowercase();
        while let Some(row) = rows.next()? {
            let file: String = row.get(0)?;
            let created: i64 = row.get(1)?;
            let updated: i64 = row.get(2)?;
            let sort = if column == "created_at" {
                created
            } else {
                updated
            };
            if after.is_some_and(|key| (sort, file.as_str()) >= key) {
                continue;
            }
            let c = self.current_file(s, &file)?.ok_or(BAD)?;
            if !all_notes && !c.path().to_ascii_lowercase().starts_with(&path) {
                continue;
            }
            let display = self.display(s, &c, false)?;
            let needs = match_display
                && display
                    .as_ref()
                    .is_none_or(|d| !tag.is_empty() && !d["tags"].is_array());
            if let Some(d) = &display
                && match_display
                && !needs
            {
                let name = string(d, "title");
                let broad = all_notes && (!simple_note(title) || !simple_note(name));
                if !broad && !name.to_ascii_lowercase().contains(&needle)
                    || !tag.is_empty()
                        && !d["tags"]
                            .as_array()
                            .is_some_and(|tags| tags.contains(&filter["tag"]))
                {
                    continue;
                }
            }
            examined += 1;
            if probe && examined == budget {
                next = Some(json!({"at":index_stamp(updated)?,"fileId":file}));
            }
            let skipped = if probe && needs && c.size <= 65536 {
                let bytes = c.bytes(s)?;
                let text = String::from_utf8_lossy(&bytes);
                !text.contains('\\')
                    && simple_note(&text)
                    && !text.to_ascii_lowercase().contains(&needle)
            } else {
                false
            };
            if !skipped {
                let mut source = json!({"versionId":c.version,"revision":c.revision(),"contentHash":c.content_hash});
                if let Some(d) = display {
                    source["display"] = json!({"title":d["title"],"icon":d["icon"]});
                }
                candidates.push((json!({"fileId":file,"path":c.path(),"createdAt":index_stamp(created)?,"updatedAt":index_stamp(updated)?,"source":source}),needs));
            }
            if examined == budget || probe && candidates.len() == limit {
                break;
            }
        }
        if window != 0 {
            candidates.reverse();
        }
        let missing: Vec<_> = candidates
            .iter()
            .filter(|(_, needs)| *needs)
            .take(limit)
            .map(|(entry, _)| entry)
            .collect();
        let items: Vec<_> = candidates
            .iter()
            .skip(offset)
            .take(limit)
            .filter(|_| scanning || missing.is_empty())
            .map(|(entry, _)| entry)
            .collect();
        let mut result = json!({"items":items,"missing":missing,"state":state});
        if let Some(cursor) = next
            && items.len() < limit
        {
            result["nextAfter"] = cursor;
        }
        Ok(result)
    }

    pub(super) fn file_state(&self, s: &Stores) -> Result<String> {
        let db = &s.db[1];
        let mut stmt=db.prepare("SELECT f.file_id,f.revision,v.version_id FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision WHERE f.module_key=? ORDER BY f.file_id")?;
        let mut values = stmt
            .query_map([&self.module], |r| {
                Ok(json!([
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?
                ]))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt=db.prepare("SELECT 'sha256:'||lower(hex(substr(c.conflicts,1,32))),c.entity_id FROM sync_entity_clock c JOIN managed_files f ON f.file_id=c.entity_id WHERE c.domain='platform' AND c.type='managed-file' AND length(c.conflicts)>4 AND f.module_key=? ORDER BY c.entity_id")?;
        let conflicts = stmt
            .query_map([&self.module], |r| {
                Ok(json!([r.get::<_, String>(0)?, r.get::<_, String>(1)?]))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !conflicts.is_empty() {
            values.push(json!(conflicts))
        }
        body(&State {
            module: &self.module,
            fingerprint: hash(&values)?,
        })
    }
    fn display(&self, s: &Stores, c: &Control, branch: bool) -> Result<Option<Value>> {
        let scope = format!(
            "file-{}-v1:{}",
            if branch { "branch" } else { "display" },
            self.module
        );
        let result=s.db[2].query_row("SELECT title,plain_text,owner_entity_type_key FROM domain_search_entities WHERE owner_domain_key=? AND entity_id=?",params![scope,c.file],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional()?;
        let Some((title, payload, parent)) = result else {
            return Ok(None);
        };
        let mut d: Value = serde_json::from_str(&payload)?;
        if d["versionId"] != c.version || d["contentHash"] != c.content_hash {
            return Ok(None);
        }
        d["title"] = json!(title);
        d["parentId"] = json!(parent);
        Ok(Some(d))
    }
    fn cache(&self, s: &Stores, v: &Value) -> Result<Value> {
        let items = v["items"].as_array().ok_or(ARG)?;
        require((1..=5).contains(&items.len()), ARG)?;
        let tx = s.db[2].unchecked_transaction()?;
        for item in items {
            let c = self.current_file(s, string(item, "fileId"))?.ok_or(MISS)?;
            require(
                item["versionId"] == c.version && item["contentHash"] == c.content_hash,
                CONFLICT,
            )?;
            let title = item["title"].as_str().ok_or(ARG)?;
            require(
                title.len() <= 640 && item["icon"].as_str().is_none_or(|i| i.len() <= 128),
                ARG,
            )?;
            let mut d =
                json!({"versionId":c.version,"contentHash":c.content_hash,"icon":item["icon"]});
            if !item["tags"].is_null() {
                require(
                    item["tags"]
                        .as_array()
                        .is_some_and(|a| a.iter().all(Value::is_string)),
                    ARG,
                )?;
                d["tags"] = item["tags"].clone()
            }
            let branch = &item["branch"];
            let parent = string(branch, "parentId");
            if !branch.is_null() {
                require(
                    (parent.is_empty() || is_id(parent))
                        && parent != c.file
                        && item["tags"].is_array()
                        && branch["updated"].is_string(),
                    ARG,
                )?;
                d["updated"] = branch["updated"].clone()
            }
            let created: i64 = s.db[1].query_row(
                "SELECT created_at FROM managed_file_versions WHERE version_id=?",
                [&c.version],
                |r| r.get(0),
            )?;
            for (kind, source) in [("display", "platform:managed-file"), ("branch", parent)] {
                if kind == "branch" && branch.is_null() {
                    continue;
                }
                tx.execute("INSERT INTO domain_search_entities(owner_domain_key,owner_entity_type_key,root_entity_id,entity_kind,entity_id,title,plain_text,root_updated_at) VALUES(?1,?2,?3,'root',?3,?4,?5,?6) ON CONFLICT(owner_domain_key,entity_id) DO UPDATE SET owner_entity_type_key=excluded.owner_entity_type_key,title=excluded.title,plain_text=excluded.plain_text,root_updated_at=excluded.root_updated_at",params![format!("file-{kind}-v1:{}",self.module),source,c.file,title,body(&d)?,created])?;
            }
        }
        self.check(false)?;
        tx.commit()?;
        Ok(Value::Null)
    }
    fn rebuild(&self, s: &Stores, state: &str) -> Result<Value> {
        let tx = s.db[2].unchecked_transaction()?;
        tx.execute(
            "DELETE FROM managed_file_search_fts WHERE module_key=?",
            [&self.module],
        )?;
        let mut excluded = vec![];
        let mut count = 0;
        for file in ids(
            &s.db[1],
            "SELECT file_id FROM managed_files WHERE module_key=? AND deleted_at IS NULL ORDER BY created_at,file_id",
            [&self.module],
        )? {
            let c = self.current_file(s, &file)?.ok_or(BAD)?;
            let bytes = c.bytes(s)?;
            let Ok(text) = std::str::from_utf8(&bytes) else {
                excluded.push(file);
                continue;
            };
            if text.contains('\0') {
                excluded.push(file);
                continue;
            }
            let time: i64 = s.db[1].query_row(
                "SELECT created_at FROM managed_files WHERE file_id=?",
                [&c.file],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO managed_file_search_fts VALUES(?,?,?,?,?)",
                params![self.module, c.file, c.version, time, text],
            )?;
            count += 1
        }
        tx.execute(
            "INSERT OR REPLACE INTO managed_file_search_metadata VALUES(?,?,?,'ready')",
            params![self.module, body(&(&s.g.state_id, state))?, id()?],
        )?;
        self.check(false)?;
        tx.commit()?;
        Ok(json!({"indexed":count,"excludedBinary":excluded,"complete":true,"nextCursor":null}))
    }
    pub(super) fn file_index(&self, s: &Stores, op: &str, v: &Value) -> Result<Value> {
        let state = self.file_state(s)?;
        let limit = v["limit"].as_u64().unwrap_or(20) as usize;
        let recent = op == "files.recent";
        let prefix = string(v, "pathPrefix");
        let ext = string(v, "fileExtension");
        let mut items = vec![];
        let mut conflicts = 0;
        match op {
            "files.index.rebuild" => return self.rebuild(s, &state),
            "files.index.displays" => return self.cache(s, v),
            "files.index.summaries" => {
                let files = v["fileIds"].as_array().ok_or(ARG)?;
                require((1..=5).contains(&files.len()), ARG)?;
                for file in files {
                    let key = file.as_str().ok_or(ARG)?;
                    require(is_id(key), ARG)?;
                    if let Some(c) = self.current_file(s, key)? {
                        let mut item = c.metadata();
                        if let Some(d) = self.display(s, &c, false)? {
                            item["display"] = json!({"title":d["title"],"icon":d["icon"]})
                        }
                        items.push(item)
                    }
                }
                return Ok(Value::Array(items));
            }
            "files.search" => {
                let query = string(v, "query").trim();
                require(
                    !query.is_empty() && query.encode_utf16().count() <= 256 && limit <= 20,
                    ARG,
                )?;
                require(s.db[2].prepare("SELECT 1 FROM managed_file_search_metadata WHERE module_key=? AND source_proof=? AND status='ready'")?.exists(params![self.module,body(&(&s.g.state_id,&state))?])?,Error("plugin_index_not_ready"))?;
                let literal = v["literal"] == true;
                require(
                    v["markdown"] != true || literal && self.module == "notes",
                    DENY,
                )?;
                let phrase = if literal {
                    query.to_string()
                } else {
                    format!("\"{}\"", query.replace('"', "\"\""))
                };
                let predicate = if literal {
                    "instr(lower(content),lower(?))>0"
                } else {
                    "managed_file_search_fts MATCH ?"
                };
                let mut stmt=s.db[2].prepare(&format!("SELECT file_id,version_id FROM managed_file_search_fts WHERE module_key=? AND {predicate} ORDER BY file_created_at DESC,file_id"))?;
                for row in stmt.query_map(params![self.module, phrase], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })? {
                    let (file, version) = row?;
                    if let Some(c) = self.current_file(s, &file)?
                        && c.version == version
                        && !c.content_deleted
                    {
                        items.push(json!({"fileId":file,"versionId":version}))
                    }
                }
                let mut result = page(items, v, &state, limit)?;
                result.as_object_mut().ok_or(BAD)?.remove("totalCount");
                return Ok(result);
            }
            "files.list" => require(
                limit <= 20
                    && (v["newestDeleted"] != true || v["deleted"] == true)
                    && (v["newestUpdated"] != true || v["deleted"] != true),
                ARG,
            )?,
            "files.index.filtered" => return self.filtered_page(s, v, &state),
            "files.index.branch" => return self.branch_page(s, v, &state),
            "files.recent" => {
                require(
                    limit <= 5
                        && number(v, "offset") <= 50 - limit as i64
                        && !ext.is_empty()
                        && matches!(string(v, "sortBy"), "" | "created" | "updated"),
                    ARG,
                )?;
                valid_path(prefix)?
            }
            "files.lookup" => (),
            "files.index.references" => return self.references(s, v, &state),
            _ => return Err(ARG),
        }
        if !prefix.is_empty() {
            valid_path(prefix)?
        }
        let lookup = if op == "files.lookup" {
            self.logical(s, string(v, "path"))?
        } else {
            String::new()
        };
        let order = if recent && v["sortBy"] == "created" {
            "created_at DESC,file_id DESC"
        } else if recent || v["newestUpdated"] == true || v["newestDeleted"] == true {
            "updated_at DESC,file_id DESC"
        } else if !prefix.is_empty() {
            "logical_path,file_id"
        } else {
            "created_at,file_id"
        };
        let search = string(v, "bodyQuery");
        if !search.is_empty() {
            require(self.module == "notes", DENY)?;
            require(
                ext == "md" && v["newestUpdated"] == true && search.len() <= 1024,
                ARG,
            )?
        }
        for file in ids(
            &s.db[1],
            &format!(
                "SELECT file_id FROM managed_files WHERE module_key=? AND ((deleted_at IS NOT NULL)=? OR ?) ORDER BY {order}"
            ),
            params![self.module, v["deleted"] == true, !lookup.is_empty()],
        )? {
            let c = self.current_file(s, &file)?.ok_or(BAD)?;
            if !ext.is_empty() && ext != c.extension
                || !prefix.is_empty() && !c.path().starts_with(&format!("{prefix}/"))
            {
                continue;
            }
            if !lookup.is_empty() {
                if c.path().eq_ignore_ascii_case(&lookup)
                    || !c.content_deleted
                        && v["logicalOnly"] != true
                        && location(&s.db[3], &c)?.eq_ignore_ascii_case(&lookup)
                {
                    require(!self.has_conflict(s, &file)?, CONFLICT)?;
                    return Ok(c.metadata());
                }
                continue;
            }
            if !search.is_empty()
                && !String::from_utf8_lossy(&c.bytes(s)?)
                    .to_lowercase()
                    .contains(&search.to_lowercase())
            {
                continue;
            }
            let (created, updated): (i64, i64) = s.db[1].query_row(
                "SELECT created_at,updated_at FROM managed_files WHERE file_id=?",
                [&file],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let at = stamp(created)?;
            if v["createdFrom"].as_str().is_some_and(|t| t > at.as_str())
                || v["createdUntil"].as_str().is_some_and(|t| t <= at.as_str())
            {
                continue;
            }
            if self.has_conflict(s, &file)? {
                conflicts += 1
            }
            if recent {
                let mut entry = json!({"fileId":file,"path":c.path(),"createdAt":at,"updatedAt":stamp(updated)?});
                if v["includeDisplay"] == true {
                    let mut source = json!({"versionId":c.version,"revision":c.revision(),"contentHash":c.content_hash});
                    if let Some(d) = self.display(s, &c, false)? {
                        source["display"] = json!({"title":d["title"],"icon":d["icon"]})
                    }
                    entry["source"] = source
                }
                items.push(entry)
            } else {
                let mut item = c.metadata();
                if v["createdFrom"].is_string() || v["createdUntil"].is_string() {
                    item["createdAt"] = json!(at)
                }

                items.push(item)
            }
        }
        if op == "files.lookup" {
            return Ok(Value::Null);
        }
        let mut result = page(items, v, &state, limit)?;
        match op {
            "files.recent" => Ok(result["items"].take()),
            _ => {
                result["state"] = json!(state);
                if conflicts != 0 {
                    result["conflictCount"] = json!(conflicts)
                }
                Ok(result)
            }
        }
    }
}
impl Session<'_> {
    fn references(&self, s: &Stores, v: &Value, state: &str) -> Result<Value> {
        let prefix = string(v, "pathPrefix");
        valid_path(prefix)?;
        let ext = string(v, "fileExtension");
        let reference = string(v, "referenceMime");
        let mime = string(v, "fileMime");
        require(
            (1..=16).contains(&ext.len())
                && ext
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && (1..=255).contains(&reference.len())
                && (1..=255).contains(&mime.len()),
            ARG,
        )?;
        let (column, tie) = match string(v, "sortBy") {
            "reference" => ("mv.created_at", "mv.version_id"),
            "updated" => ("target.updated_at", "target.file_id"),
            "created" => ("target.created_at", "target.file_id"),
            _ => return Err(ARG),
        };
        let direction = match string(v, "sortOrder") {
            "asc" => "ASC",
            "desc" => "DESC",
            _ => return Err(ARG),
        };
        let mut stmt=s.db[1].prepare(&format!("SELECT target.file_id,f.file_id FROM managed_files f JOIN managed_file_versions mv ON mv.file_id=f.file_id AND mv.revision=f.revision JOIN file_objects mo ON mo.object_id=mv.object_id JOIN managed_files target ON target.module_key=f.module_key AND target.file_id=substr(f.logical_path,length(?1)+2,36) JOIN managed_file_versions tv ON tv.file_id=target.file_id AND tv.revision=target.revision JOIN file_objects objects ON objects.object_id=tv.object_id WHERE f.module_key=?2 AND f.deleted_at IS NULL AND f.file_extension='json' AND mo.mime=?3 AND f.logical_path=?1||'/'||target.file_id||'.json' AND target.deleted_at IS NULL AND target.file_extension=?4 AND objects.mime=?5 ORDER BY {column} {direction},{tie} {direction}"))?;
        let mut entries = vec![];
        for row in stmt.query_map(params![prefix, self.module, reference, ext, mime], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })? {
            let (file, link) = row?;
            require(!self.has_conflict(s, &link)?, CONFLICT)?;
            let c = self.current_file(s, &file)?.ok_or(BAD)?;
            let mut item = c.metadata();
            if let Some(d) = self.display(s, &c, false)? {
                item["display"] = json!({"title":d["title"],"icon":d["icon"]})
            }
            entries.push(item)
        }
        let mut output = page(entries, v, state, 5)?;
        output.as_object_mut().ok_or(BAD)?.remove("totalCount");
        Ok(output)
    }
}
