use super::*;

const SCALE: i64 = 1_000_000;
const TOP: i64 = 999_999_999_999_999_999;

fn sort_key(primary: i64, secondary: i64) -> Result<i64> {
    require(
        (0..=TOP / SCALE).contains(&primary) && (0..SCALE).contains(&secondary),
        ARG,
    )?;
    Ok(primary * SCALE + secondary)
}

fn field_names(request: &Value) -> Result<Vec<&str>> {
    let Some(fields) = request.as_array() else {
        require(request.is_null(), ARG)?;
        return Ok(Vec::new());
    };
    require((1..=12).contains(&fields.len()), ARG)?;
    fields
        .iter()
        .map(|field| {
            let key = field.as_str().ok_or(ARG)?;
            require((1..=64).contains(&key.len()), ARG)?;
            Ok(key)
        })
        .collect()
}

pub(super) fn posting_fields(words: &[&str]) -> Vec<String> {
    let mut result = vec!["order".to_owned()];
    for letter in words
        .iter()
        .flat_map(|word| word.to_lowercase().chars().collect::<Vec<_>>())
        .collect::<std::collections::BTreeSet<_>>()
    {
        result.push(format!("term/{}", letter as u32));
    }
    result
}

impl Model<'_> {
    fn revise(&self, file: &str, stamp: &str) -> Result<bool> {
        if let Some(prior) = self.get("version", file)? {
            if prior == stamp {
                return Ok(false);
            }
            if let Some(raw) = self.get("fields", file)? {
                for field in serde_json::from_str::<Vec<String>>(&raw)? {
                    self.remove(&field, file)?;
                }
                self.remove("fields", file)?;
            }
            self.remove("summary", file)?;
            self.remove("version", file)?;
        }
        Ok(!stamp.is_empty())
    }
    fn save(
        &self,
        file: &str,
        stamp: &str,
        summary: &Value,
        at: i64,
        fields: &[String],
    ) -> Result<()> {
        self.put("version", file, stamp)?;
        self.put("summary", file, &body(summary)?)?;
        self.put("fields", file, &body(&fields)?)?;
        for field in fields {
            self.place(field, file, at, 1)?;
        }
        Ok(())
    }
    fn edges(
        &self,
        field: &str,
        range: (i64, i64),
        after: Option<Edge>,
        descending: bool,
        limit: usize,
    ) -> Result<Vec<Edge>> {
        let (op, order, initial) = if descending {
            ("<", "DESC", (range.1, "~".to_owned()))
        } else {
            (">", "ASC", (range.0, String::new()))
        };
        let edge = after.unwrap_or(initial);
        let query = format!(
            "SELECT number_key,entity_id FROM record_index_rows INDEXED BY record_number_order WHERE collection=? AND field_id=? AND deleted=0 AND (number_key,entity_id){op}(?,?) AND number_key {} ? ORDER BY number_key {order}, entity_id {order} LIMIT ?",
            if descending { ">=" } else { "<=" }
        );
        Ok(self
            .db
            .prepare_cached(&query)?
            .query_map(
                params![
                    self.scope,
                    field,
                    edge.0,
                    edge.1,
                    if descending { range.0 } else { range.1 },
                    limit
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn summary(&self, file: &str) -> Result<Value> {
        Ok(serde_json::from_str(
            &self.get("summary", file)?.ok_or(BAD)?,
        )?)
    }

    pub(super) fn change_count(&self, key: &str, delta: i64) -> Result<()> {
        let count = self
            .get("count", key)?
            .as_deref()
            .unwrap_or("0")
            .parse::<i64>()
            .map_err(|_| BAD)?
            + delta;
        require(count >= 0, BAD)?;
        if count == 0 {
            self.remove("count", key)
        } else {
            self.put("count", key, &count.to_string())
        }
    }
}

impl Session<'_> {
    pub(in super::super) fn sorted_fields(
        &self,
        s: &Stores,
        request: &Value,
        state: &str,
        limit: usize,
    ) -> Result<Value> {
        let filter = &request["filter"];
        let names = field_names(&filter["fields"])?;
        let mimes = filter["mimes"].as_array().ok_or(ARG)?;
        let modulus = filter["modulus"].as_i64().unwrap_or(1);
        require(
            names.len() == 4
                && (1..=4).contains(&mimes.len())
                && mimes.iter().all(Value::is_string)
                && (1..=SCALE).contains(&modulus)
                && (1..=20).contains(&limit),
            ARG,
        )?;
        let prefix = string(request, "pathPrefix");
        valid_path(prefix)?;
        let prefix = format!("{prefix}/");
        let model = self.model(s, "number", &json!([prefix, names, mimes, modulus]))?;
        let (proof, after) = self.position(&model.scope, request, state)?;
        let ensure = model.ensure(self, s, state, |file, current, _| {
            let matching = current.filter(|c| {
                c.relative_path.starts_with(&prefix)
                    && mimes.iter().any(|mime| c.mime.as_deref() == mime.as_str())
                    && !c.is_attachment()
            });
            let stamp = matching.map_or("", |c| c.version.as_str());
            if model.get("version", file)?.as_deref() == Some(stamp) {
                return Ok(true);
            }
            let bytes = matching.map(|c| c.index_bytes(s, 0)).transpose()?;
            if let Some(prior) = model.get("summary", file)? {
                let old: Value = serde_json::from_str(&prior)?;
                if old["deleted"] != true {
                    model.change_count(string(&old, "countKey"), -1)?;
                }
            }
            if !model.revise(file, stamp)? {
                return Ok(true);
            }
            let c = matching.ok_or(BAD)?;
            let (header, text) = split(&bytes.ok_or(BAD)?, names[3])?;
            let major = header[names[0]].as_i64().ok_or(BAD)?;
            let minor = header[names[1]].as_i64().ok_or(BAD)?;
            let at = sort_key(major, minor)?;
            let facet = &header[names[2]];
            require(
                facet.is_null() || facet.as_str().is_some_and(|tag| tag.len() <= 128),
                BAD,
            )?;
            let tag = body(facet)?;
            let key = format!("{major:012}/{tag}");
            let fields = if c.content_deleted {
                vec!["deleted".to_owned()]
            } else {
                model.change_count(&key, 1)?;
                vec![
                    "order".to_owned(),
                    format!("facet/{tag}"),
                    format!("remainder/{}", major % modulus),
                ]
            };
            let mut summary = c.metadata();
            summary["values"] = json!([
                major,
                minor,
                facet,
                text.chars().take(360).collect::<String>()
            ]);
            summary["countKey"] = json!(key);
            let order = if c.content_deleted {
                s.db[1].query_row(
                    "SELECT updated_at FROM managed_files WHERE file_id=?",
                    [file],
                    |r| r.get(0),
                )?
            } else {
                at
            };
            model.save(file, stamp, &summary, order, &fields)?;
            Ok(true)
        })?;
        if let Some(mut progress) = ensure {
            progress["nextCursor"] = json!(self.index_token(&proof, &(i64::MIN, id()?))?);
            return Ok(progress);
        }
        let after = after.filter(|edge| edge.0 != i64::MIN);
        let lower = filter["from"].as_i64().unwrap_or(0);
        let upper = filter["through"].as_i64().unwrap_or(TOP / SCALE);
        require(lower <= upper, ARG)?;
        let range = (sort_key(lower, 0)?, sort_key(upper, SCALE - 1)?);
        if filter["grouped"] == true {
            require(upper - lower < 32, ARG)?;
            let mut groups = vec![];
            let mut samples = vec![];
            let take = filter["samples"].as_u64().unwrap_or(0);
            require(take <= 2, ARG)?;
            let mut statement=model.db.prepare_cached("SELECT entity_id,text_key FROM record_index_rows WHERE collection=? AND field_id='count' AND entity_id>=? AND entity_id<? ORDER BY entity_id LIMIT 33")?;
            for major in lower..=upper {
                let mut values = vec![];
                let mut rows = statement.query(params![
                    model.scope,
                    format!("{major:012}/"),
                    format!("{major:012}0")
                ])?;
                while let Some(row) = rows.next()? {
                    require(values.len() < 32, LIMIT)?;
                    let key: String = row.get(0)?;
                    let count: String = row.get(1)?;
                    values.push(json!([
                        serde_json::from_str::<Value>(&key[13..])?,
                        count.parse::<i64>().map_err(|_| BAD)?
                    ]));
                }
                if values.is_empty() {
                    continue;
                }
                groups.push(json!([major, values]));
                if take > 0 {
                    let field = if filter["facet"].is_null() {
                        "order".to_owned()
                    } else {
                        format!("facet/{}", body(&filter["facet"])?)
                    };
                    for (_, file) in model.edges(
                        &field,
                        (sort_key(major, 0)?, sort_key(major, SCALE - 1)?),
                        None,
                        true,
                        take as usize,
                    )? {
                        let row = model.summary(&file)?;
                        samples.push(json!([
                            file,
                            row["versionId"],
                            row["revision"],
                            major,
                            row["values"][1],
                            row["values"][2],
                            row["values"][3]
                                .as_str()
                                .unwrap_or_default()
                                .chars()
                                .take(18)
                                .collect::<String>()
                        ]));
                    }
                }
            }
            return Ok(json!({"groups":groups,"samples":samples,"nextCursor":null}));
        }
        let field = if request["deleted"] == true {
            "deleted".to_owned()
        } else if let Some(rem) = filter["remainder"].as_i64() {
            format!("remainder/{rem}")
        } else if filter["facet"].is_string() {
            format!("facet/{}", body(&filter["facet"])?)
        } else {
            "order".to_owned()
        };
        let edges = model.edges(&field, range, after, filter["ascending"] != true, limit + 1)?;
        let mut items = Vec::new();
        let mut next = None;
        let mut previous = None;
        let mut size = 0;
        for edge in edges {
            let row = model.summary(&edge.1)?;
            size += encode(&row)?.len();
            if items.len() == limit || size > 13500 {
                next = Some(self.index_token(&proof, &previous.ok_or(LIMIT)?)?);
                break;
            }
            require(!self.has_conflict(s, &edge.1)?, CONFLICT)?;
            items.push(row);
            previous = Some(edge);
        }
        Ok(json!({"items":items,"nextCursor":next}))
    }
}

impl Session<'_> {
    pub(in super::super) fn references(&self, s: &Stores, v: &Value, state: &str) -> Result<Value> {
        let prefix = string(v, "pathPrefix");
        valid_path(prefix)?;
        let ext = string(v, "fileExtension");
        let mime = string(v, "fileMime");
        let reference = string(v, "referenceMime");
        let sort = string(v, "sortBy");
        let names = field_names(&v["filter"]["fields"])?;
        let selected = field_names(&v["filter"]["select"])?;
        let query = string(&v["filter"], "query").trim().to_lowercase();
        let descending = match string(v, "sortOrder") {
            "asc" => false,
            "desc" => true,
            _ => return Err(ARG),
        };
        require(
            (1..=16).contains(&ext.len())
                && ext
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && (1..=255).contains(&reference.len())
                && (1..=255).contains(&mime.len())
                && matches!(sort, "reference" | "updated" | "created")
                && query.len() <= 1024
                && (query.is_empty() || !names.is_empty())
                && (selected.is_empty() || !names.is_empty()),
            ARG,
        )?;
        let model = self.model(
            s,
            "references",
            &json!([prefix, ext, mime, reference, sort, names, selected]),
        )?;
        let (proof, after) = self.position(&model.scope, v, state)?;
        let ready = model.ensure(self, s, state, |file, current, _| {
            let linked;
            let mut reference_file = current;
            if current.is_none_or(|c| !c.relative_path.starts_with(&format!("{prefix}/"))) {
                if current.is_some_and(|c| c.mime.as_deref() != Some(mime)) {
                    return Ok(true);
                }
                let path = format!("{prefix}/{file}.json");
                let key: Option<String> = s.db[1].prepare_cached("SELECT file_id FROM managed_files WHERE module_key=? AND deleted_at IS NULL AND logical_path=?")?
                    .query_row(params![self.module, path], |r| r.get(0)).optional()?;
                if let Some(key) = key {
                    linked = self.current_file(s, &key)?;
                    reference_file = linked.as_ref();
                } else {
                    model.revise(file, "")?;
                    return Ok(true);
                }
            }
            let Some(link) = reference_file else { return Ok(true) };
            let Some(target) = link.relative_path.strip_prefix(prefix)
                .and_then(|path| path.strip_prefix('/'))
                .and_then(|name| name.strip_suffix(".json"))
                .filter(|key| is_id(key))
            else { return Ok(true) };
            if link.content_deleted || link.mime.as_deref() != Some(reference) {
                model.revise(target, "")?;
                return Ok(true);
            }
            let times: Option<(i64, i64, i64)> = s.db[1].prepare_cached("SELECT m.created_at,m.updated_at,mv.created_at FROM managed_files m JOIN managed_file_versions v ON v.file_id=m.file_id AND v.revision=m.revision JOIN file_objects o USING(object_id) JOIN managed_file_versions mv ON mv.version_id=? WHERE m.file_id=? AND m.module_key=? AND m.file_extension=? AND o.mime=? AND m.deleted_at IS NULL")?
                .query_row(params![link.version, target, self.module, ext, mime], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
            let Some((created, updated, version)) = times else {
                model.revise(target, "")?;
                return Ok(true);
            };
            let at = match sort {
                "reference" => version,
                "created" => created,
                _ => updated,
            };
            let stamp = format!("{}:{at}", link.version);
            if !model.revise(target, &stamp)? { return Ok(true) }
            let mut stored = json!({"fileId":link.file,"revision":link.revision()});
            if !names.is_empty() {
                require(!link.is_attachment(), DENY)?;
                let payload: Value = serde_json::from_slice(&link.index_bytes(s, 0)?)?;
                for field in &selected {
                    let value = &payload[*field];
                    require(value.is_null() || value.is_number() || value.is_boolean() || value.as_str().is_some_and(|s| s.len() <= 8192), BAD)?;
                    stored["values"][*field] = value.clone();
                }
                for field in &names {
                    let value = &payload[*field];
                    require(value.is_null() || value.as_str().is_some_and(|s| s.len() <= 8192), BAD)?;
                    stored["values"][*field] = value.clone();
                }
            }
            let words = names.iter().filter_map(|key| stored["values"][*key].as_str()).collect::<Vec<_>>();
            model.save(target, &stamp, &stored, at, &posting_fields(&words))?;
            Ok(true)
        })?;
        if let Some(mut progress) = ready {
            progress["nextCursor"] = json!(self.index_token(&proof, &(i64::MIN, id()?))?);
            return Ok(progress);
        }
        let field = query
            .chars()
            .next()
            .map(|c| format!("term/{}", c as u32))
            .unwrap_or_else(|| "order".to_owned());
        let edges = model.edges(
            &field,
            (0, i64::MAX),
            after.filter(|edge| edge.0 != i64::MIN),
            descending,
            129,
        )?;
        let mut items = vec![];
        let mut next = None;
        let mut previous = None;
        let mut size = 0;
        for (position, edge) in edges.into_iter().enumerate() {
            if position == 128 || items.len() == 5 {
                next = Some(self.index_token(&proof, &previous.ok_or(BAD)?)?);
                break;
            }
            let row = model.summary(&edge.1)?;
            if !query.is_empty()
                && !names.iter().any(|field| {
                    string(&row["values"], field)
                        .to_lowercase()
                        .contains(&query)
                })
            {
                previous = Some(edge);
                continue;
            }
            let file = &edge.1;
            let link = string(&row, "fileId");
            let conflict = self.has_conflict(s, link)? || self.has_conflict(s, file)?;
            let item = if names.is_empty() {
                require(!conflict, CONFLICT)?;
                let control = self.current_file(s, file)?.ok_or(CONFLICT)?;
                let mut entry = control.metadata();
                if let Some(d) = self.display(s, &control, false)? {
                    entry["display"] = json!({"title":d["title"],"icon":d["icon"]});
                }
                entry
            } else {
                let mut reference = row;
                reference["conflicted"] = json!(conflict);
                json!({"fileId":file,"reference":reference})
            };
            size += encode(&item)?.len();
            if size > 13500 {
                next = Some(self.index_token(&proof, &previous.ok_or(LIMIT)?)?);
                break;
            }
            previous = Some(edge);
            items.push(item);
        }
        let loading = items.is_empty() && next.is_some();
        Ok(json!({"items":items,"nextCursor":next,"loading":loading}))
    }
}
