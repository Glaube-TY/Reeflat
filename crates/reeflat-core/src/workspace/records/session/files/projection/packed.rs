use super::*;
use std::io::{BufRead, BufReader, Cursor, Seek, SeekFrom};

#[derive(Serialize, Deserialize, Default)]
pub(super) struct Batch {
    request: String,
    digest: String,
    offset: u64,
    prefix: String,
    pub(super) progress: mutations::ImportProgress,
    groups: Keys,
    group: String,
    pub(super) count: usize,
    complete: bool,
    pub(super) rejected: Option<u64>,
}

impl Batch {
    pub(super) fn report(&self, c: &Control) -> Value {
        json!({"requestId":c.request,"sourceHash":c.content_hash,"offset":self.offset.to_string(),"rows":self.progress.rows,
            "batches":self.progress.batches,"group":self.group,"rejected":self.rejected,"complete":self.complete})
    }

    fn next(&mut self, input: &mut impl BufRead, schema: &Value) -> Result<Option<Value>> {
        if self.offset == 0 {
            require(token(input)? == b'{', ARG)?;
        }
        loop {
            if self.group.is_empty() {
                if !self.groups.is_empty() {
                    match token(input)? {
                        b'}' => {
                            require(
                                self.groups.len()
                                    == schema["groups"].as_object().ok_or(ARG)?.len() + 1,
                                ARG,
                            )?;
                            require(token(input)? == 0 && input.fill_buf()?.is_empty(), ARG)?;
                            self.complete = true;
                            return Ok(None);
                        }
                        b',' => (),
                        _ => return Err(ARG),
                    }
                }
                let group: String = serde_json::from_value(parse(input)?).map_err(|_| ARG)?;
                require(
                    self.groups.insert(group.clone()) && token(input)? == b':',
                    ARG,
                )?;
                if group == "format" {
                    require(token(input)? == b'1', ARG)?;
                    continue;
                }
                require(
                    schema["groups"][&group].is_object() && token(input)? == b'[',
                    ARG,
                )?;
                if peek(input)? == b']' {
                    input.consume(1);
                    continue;
                }
                self.group = group;
            } else {
                match token(input)? {
                    b']' => {
                        self.group.clear();
                        continue;
                    }
                    b',' => (),
                    _ => return Err(ARG),
                }
            }
            return Ok(Some(parse(input)?));
        }
    }

    fn read(
        &mut self,
        input: &mut (impl BufRead + Seek),
        schema: &Value,
        rows: &mut Vec<(String, Value)>,
    ) -> Result<()> {
        input.seek(SeekFrom::Start(self.offset))?;
        while rows.len() < 256 {
            let Some(row) = self.next(input, schema)? else {
                break;
            };
            rows.push((self.group.clone(), row));
            if input.stream_position()? - self.offset >= 128 * 1024 {
                break;
            }
            self.offset = self.offset.max(1);
        }
        self.offset = input.stream_position()?;
        Ok(())
    }
}

fn peek(input: &mut impl BufRead) -> Result<u8> {
    loop {
        let buffer = input.fill_buf()?;
        if buffer.is_empty() {
            return Ok(0);
        }
        let n = buffer
            .iter()
            .take_while(|ch| matches!(ch, b' ' | b'\n' | b'\r' | b'\t'))
            .count();
        if n == 0 {
            require(buffer[0] != 0, ARG)?;
            return Ok(buffer[0]);
        }
        input.consume(n);
    }
}

fn token(input: &mut impl BufRead) -> Result<u8> {
    let next = peek(input)?;
    if next != 0 {
        input.consume(1);
    }
    Ok(next)
}

fn parse(input: &mut impl BufRead) -> Result<Value> {
    peek(input)?;
    Value::deserialize(&mut serde_json::Deserializer::from_reader(
        input.take(65536),
    ))
    .map_err(|_| ARG)
}

fn unpack(schema: &Value, group: &str, values: Value) -> Result<Value> {
    let spec = &schema["groups"][group];
    let fields = spec["columns"].as_array().ok_or(ARG)?;
    let values = values.as_array().ok_or(ARG)?;
    require(!values.is_empty() && values.len() <= fields.len(), ARG)?;
    let mut row = spec.get("defaults").cloned().unwrap_or(json!({}));
    require(row.is_object(), ARG)?;
    for (field, value) in fields.iter().zip(values) {
        if !value.is_null() {
            row[field.as_str().ok_or(ARG)?] = value.clone();
        }
    }
    if let Some(validators) = spec["rules"].as_object() {
        for (key, rule) in validators {
            let value = &row[key];
            if rule["optional"] == true && value.is_null() {
                continue;
            }
            if let Some(max) = rule["text"].as_u64() {
                let text = value.as_str().ok_or(ARG)?;
                require(
                    !text.trim().is_empty()
                        && text.encode_utf16().count() <= max as usize
                        && !text.chars().any(|ch| ch.is_ascii_control()),
                    ARG,
                )?;
                row[key] = json!(text.trim());
            } else if let Some(bound) = rule["integer"].as_u64() {
                let number = value.as_i64().ok_or(ARG)?;
                require(
                    number.unsigned_abs() <= bound
                        && (rule["nonzero"] != true || number != 0)
                        && (rule["positive"] != true || number > 0),
                    ARG,
                )?;
            } else if let Some(variants) = rule.as_array() {
                require(variants.contains(value), ARG)?;
            } else if rule["id"] == true {
                require(value.as_str().is_some_and(is_id), ARG)?;
            } else if rule["date"] == true {
                let date = value.as_str().ok_or(ARG)?;
                require(
                    date.len() == 10 && timestamp(&format!("{date}T00:00:00.000Z")).is_ok(),
                    ARG,
                )?;
            }
        }
    }
    if let Some(by) = spec["constraints"].as_object() {
        for (field, variants) in by {
            let Some(rules) = variants.get(string(&row, field)) else {
                continue;
            };
            for required in rules["required"].as_array().into_iter().flatten() {
                require(!row[required.as_str().ok_or(ARG)?].is_null(), ARG)?;
            }
            for forbidden in rules["absent"].as_array().into_iter().flatten() {
                require(row[forbidden.as_str().ok_or(ARG)?].is_null(), ARG)?;
            }
            if let Some(name) = rules["positive"].as_str() {
                require(number(&row, name) > 0, ARG)?;
            }
            if let Some(pair) = rules["distinct"].as_array() {
                require(
                    pair.len() == 2
                        && row[pair[0].as_str().ok_or(ARG)?] != row[pair[1].as_str().ok_or(ARG)?],
                    ARG,
                )?;
            }
            if let Some(fields) = rules["oneOf"].as_array() {
                require(
                    fields
                        .iter()
                        .filter(|item| !row[item.as_str().unwrap_or_default()].is_null())
                        .count()
                        == 1,
                    ARG,
                )?;
            }
        }
    }
    if let Some(parts) = spec["allocations"].as_object() {
        for (name, rule) in parts {
            if row[name].is_null() {
                continue;
            }
            let items = row[name].as_array().ok_or(ARG)?;
            let key = string(rule, "key");
            let amount = string(rule, "sum");
            require(
                (2..=number(rule, "maxItems") as usize).contains(&items.len()),
                ARG,
            )?;
            let mut seen = Keys::new();
            let mut sum = 0i128;
            for item in items {
                let label = string(item, key);
                let n = number(item, amount);
                require(
                    !label.trim().is_empty()
                        && label.encode_utf16().count() <= number(rule, "labelLength") as usize
                        && seen.insert(label.trim().to_owned())
                        && n > 0,
                    ARG,
                )?;
                sum += n as i128;
            }
            require(sum == number(&row, amount) as i128, ARG)?;
        }
    }
    Ok(row)
}

fn verify_prefix(
    session: &Session<'_>,
    s: &Stores,
    c: &Control,
    batch: &Batch,
    start: u64,
    prior: &str,
) -> Result<String> {
    use crate::workspace::attachments::hex_digest;
    use ring::digest::{Context, SHA256};
    let key = format!("projection/{}/{}", session.module, c.file);
    let previous = session
        .root
        .file_cache
        .lock()
        .unwrap()
        .prefixes
        .get(&key)
        .filter(|(owner, hash)| *owner == session.installation && hex_digest(hash.clone()) == prior)
        .cloned();
    let (position, mut accumulator) = match previous {
        Some((_, hash)) if start > 0 => (start, hash),
        _ => (0, Context::new(&SHA256)),
    };
    let mut input = open_file(&s.path.join("files").join(c.relative_object()))?;
    require(
        input.metadata()?.len() == c.size && batch.offset <= c.size && position <= batch.offset,
        CHANGED,
    )?;
    input.seek(SeekFrom::Start(position))?;
    let mut left = batch.offset - position;
    let mut buffer = vec![0u8; 65536];
    while left > 0 {
        session.check(false)?;
        let n = left.min(buffer.len() as u64) as usize;
        input.read_exact(&mut buffer[..n])?;
        accumulator.update(&buffer[..n]);
        left -= n as u64;
    }
    let proof = hex_digest(accumulator.clone());
    let mut cache = session.root.file_cache.lock().unwrap();
    cache.prefixes.remove(&key);
    if batch.complete {
        require(batch.offset == c.size && proof == c.content_hash, CHANGED)?;
    } else {
        cache
            .prefixes
            .insert(key, (session.installation.clone(), accumulator));
    }
    Ok(proof)
}

pub(super) fn advance(
    session: &Session<'_>,
    s: &Stores,
    projection: &Projection<'_>,
    c: &Control,
    prior: Option<&str>,
) -> Result<Batch> {
    let mut batch: Batch = if let Some(raw) = prior {
        serde_json::from_str(raw)?
    } else {
        Batch {
            request: c.request.clone(),
            digest: c.content_hash.clone(),
            ..Batch::default()
        }
    };
    require(
        batch.request == c.request && batch.digest == c.content_hash,
        CONFLICT,
    )?;
    let (position, proof) = (batch.offset, batch.prefix.clone());
    let index = &s.db[2];
    let collection = format!("file-values/{}/{}", session.module, c.file);
    let identity = hash(&(&c.content_hash, &c.request, &c.version, projection.schema))?;
    let batch_key = batch.progress.request(&identity, &c.request);
    let mut rows: Vec<(String, Value)> = vec![];
    let saved=index.prepare_cached("SELECT text_key FROM record_index_rows WHERE collection=? AND field_id=? AND entity_id=?")?.query_row(params![collection,identity,batch_key],|r|r.get::<_,String>(0)).optional()?;
    let cached = saved.is_some();
    if let Some(raw) = saved {
        (batch, rows) = serde_json::from_str(&raw)?;
        require(
            batch.request == c.request && batch.digest == c.content_hash,
            BAD,
        )?;
    } else {
        let result = if c.external() {
            let source = open_file(&s.path.join("files").join(c.relative_object()))?;
            batch.read(
                &mut BufReader::with_capacity(65536, source),
                projection.schema,
                &mut rows,
            )
        } else {
            let source = c.published(session, s)?;
            batch.read(
                &mut Cursor::new(source.bytes()),
                projection.schema,
                &mut rows,
            )
        };
        if result == Err(ARG) {
            batch.rejected = Some(batch.progress.rows + rows.len() as u64 + 1);
            return Ok(batch);
        }
        result?;
    }
    for (position, (group, values)) in rows.iter().enumerate() {
        let result = unpack(projection.schema, group, values.clone()).and_then(|row| {
            let key = projection.schema["groups"][group]["columns"][0]
                .as_str()
                .ok_or(ARG)?;
            let id = string(&row, key).to_owned();
            require(id != c.file, ARG)?;
            projection.upsert(
                c,
                group,
                &id,
                row,
                batch.progress.rows + position as u64 + 1,
            )
        });
        if result == Err(ARG) {
            batch.complete = false;
            batch.group = group.clone();
            batch.rejected = Some(batch.progress.rows + position as u64 + 1);
            return Ok(batch);
        }
        result?;
    }
    if c.external() {
        let current = verify_prefix(session, s, c, &batch, position, &proof)?;
        require(!cached || current == batch.prefix, CHANGED)?;
        batch.prefix = current;
    }
    batch.count = rows.len();
    if !cached {
        session.check(false)?;
        let tx = index.unchecked_transaction()?;
        if batch.progress.rows == 0 {
            tx.execute(
                "DELETE FROM record_index_rows WHERE collection=? AND field_id<>?",
                params![collection, identity],
            )?;
        }
        tx.execute("INSERT INTO record_index_rows(collection,field_id,entity_id,revision,deleted,text_key) VALUES(?,?,?,?,0,?)",params![collection,identity,batch_key,batch.progress.rows,body(&(&batch,&rows))?])?;
        tx.commit()?;
    }
    batch.progress.advance(batch.count as u64, batch.complete)?;
    Ok(batch)
}
