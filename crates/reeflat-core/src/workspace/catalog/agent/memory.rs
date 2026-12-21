use super::*;

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Memory {
    id: String,
    revision: i64,
    text: String,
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
    fn memories(&self, h: &Host, ctx: &Context) -> Result<Vec<Memory>> {
        let local: Vec<Memory> = self.access(h, ctx, |s| s.records("memory:", 48))?;
        let mut merged: BTreeMap<_, _> = local.into_iter().map(|m| (m.id.clone(), m)).collect();
        for key in h.platform_files()?.memory_ids()? {
            if let (Some(row), _) = Memory::shared(h, &key)? {
                merged.insert(key, row);
            }
        }
        Ok(merged.into_values().rev().collect())
    }
    pub(super) fn memory(&self, h: &Host, ctx: &Context, op: &str, input: Value) -> Result<Value> {
        let deleting = op == "memory.delete";
        let mut next: Memory = match op {
            "memory.list" if input == json!({}) => return Ok(json!(self.memories(h, ctx)?)),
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
                require(row.valid(), INVALID)?;
                row
            }
            _ => return Err(INVALID),
        };
        let creating = !deleting && next.id.is_empty();
        if creating {
            require(
                next.revision == 0
                    && next.shared_state.is_empty()
                    && self.memories(h, ctx)?.len() < 48,
                INVALID,
            )?;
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
        self.access(h, ctx, |s| {
            if publish {
                for saved in s.list()? {
                    let secret = saved.key(s).map_err(|_| DENIED)?;
                    require(secret.is_empty() || !next.text.contains(&secret), INVALID)?;
                }
                Ok(())
            } else if deleting {
                s.remove(&key)
            } else {
                s.save(&key, &next)
            }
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
        Ok(if deleting {
            Value::Bool(true)
        } else {
            json!(next)
        })
    }
}
