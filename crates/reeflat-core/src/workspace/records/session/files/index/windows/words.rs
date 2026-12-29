use super::*;
use fields::posting_fields;

fn extract_utf8(bytes: &[u8], more: bool) -> Result<(&str, &[u8])> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok((text, &[])),
        Err(error) if more && error.error_len().is_none() => {
            let (valid, remainder) = bytes.split_at(error.valid_up_to());
            Ok((std::str::from_utf8(valid).map_err(|_| ARG)?, remainder))
        }
        _ => Err(ARG),
    }
}

pub(super) fn split(bytes: &[u8], field: &str) -> Result<(Value, String)> {
    let raw = extract_utf8(bytes, true)?.0;
    if let Some((header, content)) = raw.split_once('\n') {
        return Ok((serde_json::from_str(header)?, content.to_owned()));
    }
    let header: Value = serde_json::from_str(raw)?;
    let text = header[field].as_str().ok_or(BAD)?.to_owned();
    Ok((header, text))
}

impl Model<'_> {
    fn clear_parts(&self, file: &str) -> Result<()> {
        let field = format!("parts/{file}");
        let mut statement=self.db.prepare_cached("SELECT entity_id,revision,text_key FROM record_index_rows WHERE collection=? AND field_id=?")?;
        let mut rows = statement.query(params![self.scope, field])?;
        while let Some(row) = rows.next()? {
            let part: String = row.get(0)?;
            let rowid: i64 = row.get(1)?;
            let fields: String = row.get(2)?;
            for term in serde_json::from_str::<Vec<String>>(&fields)? {
                self.remove(&term, &part)?;
            }
            self.db
                .prepare_cached("DELETE FROM managed_file_search_fts WHERE rowid=?")?
                .execute([rowid])?;
        }
        self.db
            .prepare_cached("DELETE FROM record_index_rows WHERE collection=? AND field_id=?")?
            .execute(params![self.scope, field])?;
        self.remove("partial", file)
    }
    fn insert_part(&self, c: &Control, at: i64, offset: u64, text: &str) -> Result<()> {
        let part = format!("{}/{offset:020}", c.file);
        let rowid = self
            .db
            .prepare_cached("INSERT INTO managed_file_search_fts VALUES(?,?,?,?,?)")?
            .insert(params![c.module_key, c.file, c.version, at, text])?;
        let fields = posting_fields(&[text]);
        self.db.prepare_cached("INSERT OR REPLACE INTO record_index_rows(collection,field_id,entity_id,revision,deleted,text_key) VALUES(?,?,?,?,0,?)")?
            .execute(params![self.scope,format!("parts/{}",c.file),part,rowid,body(&fields)?])?;
        for field in fields {
            self.place(&field, &part, at, rowid)?;
        }
        Ok(())
    }
    fn next_part(
        &self,
        stores: &Stores,
        file: &str,
        current: Option<&Control>,
        at: i64,
        field: &str,
        excluded: &mut Vec<String>,
    ) -> Result<bool> {
        let stamp = current.map_or("", |c| c.version.as_str());
        if self.get("version", file)?.as_deref() == Some(stamp) {
            return Ok(true);
        }
        let partial = self
            .get("partial", file)?
            .map(|raw| serde_json::from_str::<(String, u64, String, Vec<u8>)>(&raw))
            .transpose()?;
        let (offset, mut tail, mut remainder) =
            if let Some((_, offset, tail, remainder)) = partial.filter(|p| p.0 == stamp) {
                (offset, tail, remainder)
            } else {
                if self.get("indexed", file)?.is_some() {
                    self.change_count("total", -1)?;
                    self.remove("indexed", file)?;
                }
                self.remove("version", file)?;
                self.clear_parts(file)?;
                (0, String::new(), Vec::new())
            };
        let Some(c) = current else { return Ok(true) };
        let bytes = c.index_bytes(stores, offset)?;
        let next = offset + bytes.len() as u64;
        remainder.extend_from_slice(&bytes);
        let Ok((text, rest)) = extract_utf8(&remainder, next < c.size).and_then(|pair| {
            require(!pair.0.contains('\0'), ARG)?;
            Ok(pair)
        }) else {
            excluded.push(file.to_owned());
            self.clear_parts(file)?;
            self.put("version", file, stamp)?;
            return Ok(true);
        };
        if offset == 0 && !field.is_empty() {
            tail.push_str(&split(text.as_bytes(), field)?.1);
        } else {
            tail.push_str(text);
        }
        self.insert_part(c, at, offset, &tail)?;
        if next < c.size {
            let begin = tail.floor_char_boundary(tail.len().saturating_sub(1024));
            self.put(
                "partial",
                file,
                &body(&(stamp, next, &tail[begin..], rest))?,
            )?;
            return Ok(false);
        }
        self.remove("partial", file)?;
        self.change_count("total", 1)?;
        self.put("indexed", file, stamp)?;
        self.put("version", file, stamp)?;
        Ok(true)
    }
}

impl Session<'_> {
    pub(in super::super) fn rebuild(
        &self,
        s: &Stores,
        request: &Value,
        state: &str,
    ) -> Result<Value> {
        let filter = &request["filter"];
        let model = self.model(s, "content", filter)?;
        let (proof, _) = self.position(&model.scope, request, state)?;
        let field = string(filter, "text");
        let allowed = filter["mimes"].as_array();
        require(
            field.len() <= 64
                && allowed.is_none_or(|mimes| {
                    (1..=4).contains(&mimes.len()) && mimes.iter().all(Value::is_string)
                }),
            ARG,
        )?;
        let mut excluded = Vec::new();
        let building = model.ensure(self, s, state, |file, current, at| {
            let source = current.filter(|c| {
                !c.content_deleted
                    && !c.is_attachment()
                    && allowed.is_none_or(|a| a.iter().any(|m| m.as_str() == c.mime.as_deref()))
            });
            if current.is_some_and(Control::is_attachment) && allowed.is_none() {
                excluded.push(file.to_owned());
            }
            model.next_part(s, file, source, at, field, &mut excluded)
        })?;
        let indexed = model
            .get("count", "total")?
            .unwrap_or_default()
            .parse::<i64>()
            .unwrap_or(0);
        let mut response = building.unwrap_or_else(|| json!({"complete":true,"nextCursor":null}));
        if response["complete"] != true {
            response["nextCursor"] = json!(self.index_token(&proof, &(indexed, id()?))?);
        }
        response["indexed"] = json!(indexed);
        response["excludedBinary"] = json!(excluded);
        Ok(response)
    }

    pub(in super::super) fn search_index(
        &self,
        s: &Stores,
        request: &Value,
        state: &str,
        limit: usize,
    ) -> Result<Value> {
        let query = string(request, "query").trim();
        require(
            !query.is_empty() && query.encode_utf16().count() <= 256 && (1..=20).contains(&limit),
            ARG,
        )?;
        let literal = request["literal"] == true;
        require(
            request["markdown"] != true || literal && self.module == "notes",
            DENY,
        )?;
        let model = self.model(s, "content", &request["filter"])?;
        require(model.ready(state)?, Error("plugin_index_not_ready"))?;
        let (proof, after) = self.position(&model.scope, request, state)?;
        let needle = query.to_lowercase();
        let field = if literal {
            format!("term/{}", needle.chars().next().ok_or(ARG)? as u32)
        } else {
            "order".to_owned()
        };
        let phrase = format!("\"{}\"", query.replace('"', "\"\""));
        let mut rows = Vec::new();
        let mut edge = after.unwrap_or((i64::MAX, String::new()));
        let mut next = None;
        let mut size = 0;
        let mut statement=model.db.prepare_cached("SELECT number_key,entity_id,revision FROM record_index_rows INDEXED BY record_number_order WHERE collection=? AND field_id=? AND deleted=0 AND number_key IS NOT NULL AND (number_key,entity_id)<(?,?) ORDER BY number_key DESC,entity_id DESC LIMIT 1")?;
        let snippets = request["filter"]["text"].is_string();
        for probe in 0..=96 {
            let candidate = statement
                .query_row(params![model.scope, field, edge.0, edge.1], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                })
                .optional()?;
            let Some((at, part, rowid)) = candidate else {
                break;
            };
            if rows.len() == limit || probe == 96 {
                next = Some(self.index_token(&proof, &edge)?);
                break;
            }
            let (file, _) = part.split_once('/').ok_or(BAD)?;
            let block: Option<String> = if literal {
                model
                    .db
                    .prepare_cached("SELECT content FROM managed_file_search_fts WHERE rowid=?")?
                    .query_row([rowid], |r| r.get(0))
                    .optional()?
            } else {
                model.db.prepare_cached("SELECT content FROM managed_file_search_fts WHERE rowid=? AND managed_file_search_fts MATCH ?")?.query_row(params![rowid,phrase],|r|r.get(0)).optional()?
            };
            if let Some(text) = block
                && (!literal || text.to_lowercase().contains(&needle))
            {
                let c = self.current_file(s, file)?.ok_or(CONFLICT)?;
                require(
                    !c.content_deleted
                        && model.get("version", file)?.as_deref() == Some(&c.version),
                    Error("plugin_index_not_ready"),
                )?;
                let mut hit = json!({"fileId":file,"versionId":c.version});
                if snippets {
                    let lower = text.to_lowercase();
                    let index = lower.find(&needle).unwrap_or(0);
                    let start = lower[..index].chars().count().saturating_sub(90);
                    hit["snippet"] = json!(text.chars().skip(start).take(360).collect::<String>());
                    size += encode(&hit)?.len();
                    if size > 12288 {
                        next = Some(self.index_token(&proof, &edge)?);
                        break;
                    }
                }
                rows.push(hit);
                edge = (at, file.to_owned());
            } else {
                edge = (at, part);
            }
        }
        Ok(json!({"items":rows,"nextCursor":next}))
    }
}
