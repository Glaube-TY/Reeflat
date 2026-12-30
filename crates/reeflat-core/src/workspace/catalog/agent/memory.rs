use super::*;

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Memory {
    id: String,
    revision: i64,
    text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    original_digest: String,
    enabled: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    shared: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    shared_state: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Removal {
    id: String,
    revision: i64,
    #[serde(default)]
    shared_state: String,
}
impl Memory {
    fn original_key(&self) -> String {
        format!("memory-body:{}:{}", self.id, self.original_digest)
    }
    fn abbreviate(&mut self) -> Option<String> {
        if self.text.len() <= 1024 {
            return None;
        }
        let original = std::mem::take(&mut self.text);
        self.original_digest = digest(original.as_bytes());
        let suffix = original.ceil_char_boundary(original.len() - 509);
        self.text = format!("{}…{}", clip(&original, 512), &original[suffix..]);
        Some(original)
    }
    fn preview(mut self, s: &Store<'_>) -> Result<Value> {
        let has_body = !self.original_digest.is_empty();
        let available = has_body
            && s.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM app_settings WHERE scope=? AND setting_key=?)",
                params![s.scope, self.original_key()],
                |r| r.get::<_, bool>(0),
            )?;
        require(!has_body || available || self.shared, BAD)?;
        self.original_digest.clear();
        let mut row = json!(self);
        if has_body {
            row[if available {
                "hasOriginal"
            } else {
                "summaryOnly"
            }] = json!(true);
        }
        Ok(row)
    }
    fn public(mut self, s: &Store<'_>) -> Result<Value> {
        let mut summary_only = false;
        if !self.original_digest.is_empty() {
            match s.read::<String>(&self.original_key())? {
                Some(original) => {
                    require(digest(original.as_bytes()) == self.original_digest, BAD)?;
                    self.text = original;
                }
                None => {
                    require(self.shared, BAD)?;
                    summary_only = true;
                }
            }
            self.original_digest.clear();
        }
        let mut row = json!(self);
        if summary_only {
            row["summaryOnly"] = json!(true);
        }
        Ok(row)
    }
    fn valid(&self) -> bool {
        !self.text.trim().is_empty() && self.text.len() <= 1024 && !self.text.contains('\0')
    }
    fn shared(h: &Host, key: &str) -> Result<(Option<Self>, String)> {
        require(is_id(key), INVALID)?;
        let mut setting = h
            .platform_files()?
            .memory_setting(key, &Value::Null, None)?;
        let state = string(&setting, "state").to_owned();
        let mut record = setting["value"].take();
        if record.is_null() {
            return Ok((None, state));
        }
        require(
            shape(&record, "format value", "") && record["format"] == 1,
            BAD,
        )?;
        let mut row: Self = serde_json::from_value(record["value"].take()).map_err(|_| BAD)?;
        require(
            row.id == key
                && (1..9007199254740991).contains(&row.revision)
                && (row.original_digest.is_empty()
                    || row.original_digest.len() == 64
                        && row.original_digest.bytes().all(|b| b.is_ascii_hexdigit()))
                && !row.shared
                && row.shared_state.is_empty()
                && row.valid(),
            BAD,
        )?;
        row.shared = true;
        row.shared_state = state.clone();
        Ok((Some(row), state))
    }
}
impl Providers {
    fn visit_memories(&self, h: &Host, ctx: &Context, mut visit: impl FnMut(Memory)) -> Result<()> {
        let shared: BTreeSet<_> = h.platform_files()?.memory_ids()?.into_iter().collect();
        for key in &shared {
            ctx.check_current().map_err(|_| DENIED)?;
            if let (Some(row), _) = Memory::shared(h, key)? {
                visit(row);
            }
        }
        let mut before = String::from("memory;");
        loop {
            let rows: Vec<Memory> = self.access(h, ctx, |s| s.before("memory:", &before, 32))?;
            let complete = rows.len() < 32;
            for memory in rows {
                let key = format!("memory:{}", memory.id);
                require(is_id(&memory.id) && key < before && memory.valid(), BAD)?;
                before = key;
                if !shared.contains(&memory.id) {
                    visit(memory);
                }
            }
            if complete {
                return Ok(());
            }
        }
    }
    pub(super) fn recall(&self, h: &Host, ctx: &Context, prompt: &str) -> Result<Vec<String>> {
        let terms = |s: &str| {
            let lower = s.to_lowercase();
            let mut words = BTreeSet::new();
            for word in lower
                .split(|c: char| !c.is_alphanumeric())
                .filter(|s| !s.is_empty())
            {
                if word.is_ascii() {
                    words.insert(word.to_owned());
                } else {
                    let mut prev = None;
                    for c in word.chars() {
                        if let Some(left) = prev {
                            words.insert(format!("{left}{c}"));
                        }
                        prev = Some(c);
                    }
                    if word.chars().count() == 1 {
                        words.insert(word.to_owned());
                    }
                }
            }
            words
        };
        let query = terms(clip(prompt, 4096));
        let mut selected = Vec::new();
        self.visit_memories(h, ctx, |memory| {
            if !memory.enabled {
                return;
            }
            let score = terms(&memory.text).intersection(&query).count();
            let rank = (score, memory.id);
            let index = selected.partition_point(|(current, _)| current >= &rank);
            if index < 6 {
                selected.insert(index, (rank, memory.text));
                selected.truncate(6);
            }
        })?;
        Ok(selected.into_iter().map(|(_, text)| text).collect())
    }
    fn memory_page(&self, h: &Host, ctx: &Context, input: Value) -> Result<Value> {
        if input.get("id").is_some() {
            let request: Removal = parse(input)?;
            let (shared, _) = Memory::shared(h, &request.id)?;
            return self.access(h, ctx, |s| {
                let current = match shared {
                    Some(row) => row,
                    None => s
                        .read::<Memory>(&format!("memory:{}", request.id))?
                        .ok_or(MISSING)?,
                };
                require(
                    current.id == request.id
                        && current.revision == request.revision
                        && current.shared_state == request.shared_state,
                    CONFLICT,
                )?;
                current.public(s)
            });
        }
        let window = input["window"] == true;
        require(
            input == json!({}) || window && shape(&input, "window", "cursor"),
            INVALID,
        )?;
        let cursor = string(&input, "cursor");
        require(cursor.is_empty() || is_id(cursor), INVALID)?;
        let before = if cursor.is_empty() {
            String::from("memory;")
        } else {
            format!("memory:{cursor}")
        };
        let shared: BTreeSet<_> = h.platform_files()?.memory_ids()?.into_iter().collect();
        let (count,local)=self.access(h,ctx,|s|{
            let local=s.before::<Memory>("memory:",&before,9)?;
            let unique=s.db.query_row("SELECT count(*) FROM app_settings WHERE scope=? AND setting_key>='memory:' AND setting_key<'memory;' AND substr(setting_key,8) NOT IN (SELECT value FROM json_each(?))",params![s.scope,serde_json::to_string(&shared)?],|r|r.get::<_,usize>(0))?;
            Ok((unique+shared.len(),local))
        })?;
        let mut local: BTreeMap<_, _> =
            local.into_iter().map(|row| (row.id.clone(), row)).collect();
        let mut keys: BTreeSet<String> = local.keys().cloned().collect();
        keys.extend(
            shared
                .iter()
                .rev()
                .filter(|key| cursor.is_empty() || key.as_str() < cursor)
                .take(9)
                .cloned(),
        );
        let more = keys.len() > 8;
        let mut rows = Vec::new();
        for key in keys.into_iter().rev().take(8) {
            let memory = if shared.contains(&key) {
                Memory::shared(h, &key)?.0.ok_or(CONFLICT)?
            } else {
                local.remove(&key).ok_or(BAD)?
            };
            rows.push(self.access(h, ctx, |s| memory.preview(s))?);
        }
        if !window {
            return Ok(Value::Array(rows));
        }
        let next = more.then(|| rows.last().unwrap()["id"].clone());
        Ok(json!({"items":rows,"total":count,"nextCursor":next}))
    }
    pub(super) fn memory(&self, h: &Host, ctx: &Context, op: &str, input: Value) -> Result<Value> {
        let deleting = op == "memory.delete";
        let mut next: Memory = match op {
            "memory.list" => return self.memory_page(h, ctx, input),
            "memory.delete" => {
                let change: Removal = parse(input)?;
                Memory {
                    id: change.id,
                    revision: change.revision,
                    shared_state: change.shared_state,
                    ..Default::default()
                }
            }
            "memory.save" => {
                let mut row: Memory = parse(input)?;
                row.text = row.text.trim().to_owned();
                require(
                    row.original_digest.is_empty()
                        && !row.text.is_empty()
                        && !row.text.contains('\0'),
                    INVALID,
                )?;
                row
            }
            _ => return Err(INVALID),
        };
        let creating = !deleting && next.id.is_empty();
        if creating {
            require(next.revision == 0 && next.shared_state.is_empty(), INVALID)?;
            next.id = id()?;
        }
        let key = format!("memory:{}", next.id);
        let (shared, state) = Memory::shared(h, &next.id)?;
        let current = match shared {
            Some(row) => Some(row),
            None => self.access(h, ctx, |s| s.read(&key))?,
        };
        require(
            match &current {
                Some(row) => {
                    !creating
                        && row.revision == next.revision
                        && row.shared_state == next.shared_state
                }
                None => creating,
            },
            CONFLICT,
        )?;
        if !deleting {
            require(next.revision < 9007199254740990, CONFLICT)?;
            next.revision += 1;
        }
        let publish = std::mem::take(&mut next.shared);
        next.shared_state.clear();
        if publish {
            self.access(h, ctx, |s| {
                for saved in s.list()? {
                    let secret = saved.key(s).map_err(|_| DENIED)?;
                    require(secret.is_empty() || !next.text.contains(&secret), INVALID)?;
                }
                Ok(())
            })?;
        }
        let original = next.abbreviate();
        let obsolete = current
            .as_ref()
            .filter(|row| {
                !row.original_digest.is_empty() && row.original_digest != next.original_digest
            })
            .map(Memory::original_key);
        self.access(h, ctx, |s| {
            let tx = s.db.unchecked_transaction()?;
            if let Some(text) = original {
                s.save(&next.original_key(), &text)?;
            }
            if !publish {
                if deleting {
                    s.remove(&key)?;
                } else {
                    s.save(&key, &next)?;
                }
            }
            tx.commit()?;
            Ok(())
        })?;
        if publish || current.is_some_and(|row| row.shared) {
            let value = if publish {
                json!({"format":1,"value":next})
            } else {
                Value::Null
            };
            let result = h
                .platform_files()?
                .memory_setting(&next.id, &value, Some(&state))?;
            if publish {
                next.shared = true;
                next.shared_state = string(&result, "state").into();
            }
        }
        self.access(h, ctx, |s| {
            if publish {
                s.remove(&key)?;
            }
            if let Some(prior) = obsolete {
                s.remove(&prior)?;
            }
            if deleting {
                Ok(Value::Bool(true))
            } else {
                next.public(s)
            }
        })
    }
}
