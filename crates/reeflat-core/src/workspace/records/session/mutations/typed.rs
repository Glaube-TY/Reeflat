use super::*;
const INVALID_SCHEMA: Error = Error("invalid_storage_declaration");
const RELATION: [&str; 11] = [
    "relationTypeKey",
    "sourceDomainKey",
    "sourceEntityTypeKey",
    "sourceId",
    "sourceKey",
    "sourceKind",
    "sourceProvider",
    "targetDomainKey",
    "targetEntityTypeKey",
    "targetId",
    "targetKind",
];
fn field_name(k: &str) -> bool {
    k.len() <= 64
        && k.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && k.bytes().all(|b| b.is_ascii_alphanumeric())
        && !matches!(
            k,
            "revision" | "createdAt" | "updatedAt" | "deletedAt" | "reeflatCollectionSchema"
        )
}
fn kind(spec: &Value) -> Result<Kind> {
    Ok(match string(spec, "type") {
        "text" => Kind::Text,
        "integer" => Kind::Integer,
        "boolean" => Kind::Boolean,
        "timestamp" => Kind::Instant,
        "reference" => Kind::Reference,
        _ => return Err(INVALID_SCHEMA),
    })
}
fn limits(spec: &Value) -> Result<(i64, i64)> {
    let (low, high, min, max) = if spec["type"] == "text" {
        ("minLength", "maxLength", 0, 4096)
    } else {
        ("minimum", "maximum", -9007199254740991, 9007199254740991)
    };
    let a = spec[low].as_i64().ok_or(INVALID_SCHEMA)?;
    let b = spec[high].as_i64().ok_or(INVALID_SCHEMA)?;
    require(a >= min && a <= b && b <= max, INVALID_SCHEMA)?;
    Ok((a, b))
}
fn normalize(mut declaration: Value) -> Result<Value> {
    if let Some(spec) = declaration.get("reference") {
        require(
            declaration.as_object().is_some_and(|m| m.len() == 2)
                && spec.as_object().is_some_and(|m| m.len() == 4)
                && ["sourceIntent", "targetType", "targetKind", "relationType"]
                    .iter()
                    .all(|k| reeflat_contract::schema::plugin_key(string(spec, k))),
            INVALID_SCHEMA,
        )?;
        declaration["idKey"] = json!("relationId");
        declaration["fields"] = json!({});
        for name in RELATION {
            declaration["fields"][name] =
                json!({"type":"text","nullable":false,"minLength":1,"maxLength":128})
        }
        declaration["uniqueKeys"] = json!([[
            "relationTypeKey",
            "sourceId",
            "sourceKind",
            "targetId",
            "targetKind"
        ]]);
        return Ok(declaration);
    }
    let id = string(&declaration, "idKey");
    let fields = declaration["fields"].as_object().ok_or(INVALID_SCHEMA)?;
    require(
        field_name(id)
            && id != "relationId"
            && (1..=32).contains(&fields.len())
            && declaration.as_object().is_some_and(|m| {
                m.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "idKey" | "key" | "fields" | "uniqueKeys" | "activeUniqueKeys"
                    )
                })
            }),
        INVALID_SCHEMA,
    )?;
    for (name, spec) in fields {
        require(
            name != id && field_name(name) && spec["nullable"].is_boolean(),
            INVALID_SCHEMA,
        )?;
        let count = match kind(spec)? {
            Kind::Text | Kind::Integer => {
                limits(spec)?;
                4
            }
            Kind::Reference => {
                require(
                    reeflat_contract::schema::plugin_key(string(spec, "targetType")),
                    INVALID_SCHEMA,
                )?;
                3
            }
            _ => 2,
        };
        require(
            spec.as_object().is_some_and(|m| m.len() == count),
            INVALID_SCHEMA,
        )?
    }
    let mut keys = Keys::new();
    for group in ["uniqueKeys", "activeUniqueKeys"] {
        if let Some(raw) = declaration.get(group) {
            let mut sets: Vec<Vec<String>> =
                serde_json::from_value(raw.clone()).map_err(|_| INVALID_SCHEMA)?;
            for names in &mut sets {
                names.sort();
                require(
                    (1..=8).contains(&names.len())
                        && names.windows(2).all(|w| w[0] != w[1])
                        && names.iter().all(|n| declaration["fields"].get(n).is_some())
                        && keys.insert(names.join(","))
                        && keys.len() <= 8,
                    INVALID_SCHEMA,
                )?
            }
            sets.sort();
            if sets.is_empty() {
                declaration
                    .as_object_mut()
                    .ok_or(INVALID_SCHEMA)?
                    .remove(group);
            } else {
                declaration[group] = json!(sets)
            }
        }
    }
    Ok(declaration)
}
pub(super) fn schema(db: &Connection, module: &str, key: &str) -> Result<Option<Value>> {
    let raw = db
        .query_row(
            "SELECT declaration FROM record_collections WHERE plugin_key=? AND type_key=?",
            params![module, key],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let Some(raw) = raw else { return Ok(None) };
    let v: Value = serde_json::from_str(&raw)?;
    if v["open"] == true {
        return Ok(None);
    }
    Ok(Some(normalize(v)?))
}
fn valid_module(module: &str) -> bool {
    reeflat_contract::schema::plugin_key(module)
        && !matches!(module, "platform" | "replication" | "knowledge")
}
impl Root {
    pub(in crate::workspace) fn typed_declaration(
        module: &str,
        key: &str,
        raw: &str,
    ) -> Result<bool> {
        let declaration = wire::decode_value(raw.as_bytes()).map_err(|_| BAD)?;
        require(declaration["key"] == key, BAD)?;
        if declaration["open"] == true {
            require(declaration == json!({"key":key,"open":true}), BAD)?;
            return Ok(false);
        }
        require(
            valid_module(module)
                && reeflat_contract::schema::plugin_key(key)
                && key.len() + module.len() < 128
                && key != ASSETS,
            BAD,
        )?;
        normalize(declaration).map_err(|_| BAD)?;
        Ok(true)
    }
    pub(in crate::workspace) fn compile_records(module: &str, raw: &[u8]) -> Result<Map<Value>> {
        require(valid_module(module) && raw.len() <= 65536, INVALID_SCHEMA)?;
        let schema = wire::decode_value(raw).map_err(|_| INVALID_SCHEMA)?;
        let types = schema["types"].as_array().ok_or(INVALID_SCHEMA)?;
        require(
            schema.as_object().is_some_and(|m| m.len() == 2)
                && schema["format"] == 1
                && (1..=16).contains(&types.len()),
            INVALID_SCHEMA,
        )?;
        let mut plans = Map::new();
        let mut dependencies = Map::new();
        for declaration in types {
            let key = string(declaration, "key");
            require(
                reeflat_contract::schema::plugin_key(key)
                    && key.len() + module.len() < 128
                    && key != ASSETS
                    && !plans.contains_key(key),
                INVALID_SCHEMA,
            )?;
            let plan = normalize(declaration.clone())?;
            let mut refs = Keys::new();
            for spec in plan["fields"].as_object().ok_or(INVALID_SCHEMA)?.values() {
                if let Some(target) = spec["targetType"].as_str()
                    && target != key
                {
                    refs.insert(target.to_string());
                }
            }
            if let Some(reference) = plan.get("reference") {
                let target = string(reference, "targetType");
                require(
                    types
                        .iter()
                        .any(|item| item["key"] == target && item.get("reference").is_none()),
                    INVALID_SCHEMA,
                )?;
            }
            dependencies.insert(key.to_string(), refs);
            plans.insert(key.to_string(), plan);
        }
        let mut ready = Keys::new();
        while !dependencies.is_empty() {
            let key = dependencies
                .iter()
                .find(|(_, refs)| refs.is_subset(&ready))
                .map(|(k, _)| k.clone())
                .ok_or(INVALID_SCHEMA)?;
            dependencies.remove(&key);
            ready.insert(key);
        }
        Ok(plans)
    }
    pub fn declare_records(&self, module: &str, raw: &[u8]) -> Result<()> {
        let plans = Self::compile_records(module, raw)?;
        let mut s = self.inner.lock().unwrap();
        s.check()?;
        let db = s.db[1].unchecked_transaction()?;
        Self::install_plans(&db, module, plans)?;
        db.commit()?;
        s.changed();
        Ok(())
    }
    pub(super) fn install_plans(db: &Connection, module: &str, plans: Map<Value>) -> Result<()> {
        for (key, plan) in plans {
            let stored = if plan.get("reference").is_some() {
                json!({"key":key,"reference":plan["reference"]})
            } else {
                plan.clone()
            };
            let raw = canonical(&stored)?;
            if let Some(old) = db
                .query_row(
                    "SELECT declaration FROM record_collections WHERE plugin_key=? AND type_key=?",
                    params![module, key],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                require(raw == old, INVALID_SCHEMA)?;
                continue;
            }
            declare(db, module, &key, &plan["fields"], true)?;
            db.execute(
                "UPDATE record_collections SET declaration=? WHERE plugin_key=? AND type_key=?",
                params![raw, module, key],
            )?;
        }
        db.execute(
            "INSERT INTO domain_query_states VALUES(?,?,0) ON CONFLICT(domain_key) DO NOTHING",
            params![module, id()?],
        )?;
        Ok(())
    }
}
pub(super) fn field_kind(spec: &Value) -> Result<Kind> {
    kind(spec)
}
pub(super) fn fact(spec: &Value, value: &Value) -> Result<Fact> {
    if value.is_null() {
        require(spec["nullable"] == true, ARG)?;
        return Ok(Fact {
            kind: Kind::Null,
            ..Default::default()
        });
    }
    let mut result = Fact {
        kind: kind(spec)?,
        ..Default::default()
    };
    match result.kind {
        Kind::Text | Kind::Reference => {
            let text = value.as_str().ok_or(ARG)?;
            if result.kind == Kind::Reference {
                require(is_id(text), ARG)?
            } else {
                let (a, b) = limits(spec)?;
                require((a..=b).contains(&(text.chars().count() as i64)), ARG)?
            }
            result.scalar = text.into()
        }
        Kind::Boolean => result.scalar = value.as_bool().ok_or(ARG)?.to_string(),
        Kind::Integer => {
            let n = value.as_i64().ok_or(ARG)?;
            let (a, b) = limits(spec)?;
            require((a..=b).contains(&n), ARG)?;
            result.scalar = n.to_string()
        }
        Kind::Instant => {
            let text = value.as_str().ok_or(ARG)?;
            let t =
                time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
                    .map_err(|_| ARG)?;
            require(stamp(t.unix_timestamp())? == text, ARG)?;
            result.time.utc = text.replace(".000Z", "Z")
        }
        _ => return Err(ARG),
    }
    Ok(result)
}
pub(super) fn decode(c: &Cell) -> Result<Value> {
    let v = &c.value;
    Ok(match v.kind {
        Kind::Null | Kind::Missing | Kind::Clear => Value::Null,
        Kind::Text | Kind::Reference => json!(v.scalar),
        Kind::Boolean | Kind::Integer => serde_json::from_str(&v.scalar)?,
        Kind::Instant => json!(v.time.utc.replace('Z', ".000Z")),
        _ => return Err(BAD),
    })
}
impl Session<'_> {
    pub(super) fn typed_values(&self, row: &mut Stored, plan: &Value, cmd: &Value) -> Result<bool> {
        let key = string(plan, "key");
        let entity = string(cmd, "entityId");
        let updates = cmd["values"].as_object().ok_or(ARG)?;
        let fields = plan["fields"].as_object().ok_or(BAD)?;
        require(row.revision != 0 || updates.len() == fields.len(), ARG)?;
        let mut changed = false;
        for (name, raw) in updates {
            let spec = fields.get(name).ok_or(ARG)?;
            let uuid = field(&self.module, key, name);
            let value = fact(spec, raw)?;
            let previous = row.cells.get(&uuid);
            if previous.is_none() && value.kind == Kind::Null
                || previous.is_some_and(|c| c.value == value)
            {
                continue;
            }
            require(row.revision == 0 || plan["reference"].is_null(), CONFLICT)?;
            let head = derived(&format!(
                "{entity}/{uuid}/{}/{}",
                previous.map_or("", |c| c.head.as_str()),
                body(&value)?
            ));
            row.cells.insert(uuid, Cell { head, value });
            changed = true
        }
        Ok(changed)
    }
    pub(super) fn constraints(
        module: &str,
        authority: Option<&dyn Authority>,
        db: &Connection,
        plan: &Value,
        row: &Stored,
        cmd: &Value,
    ) -> Result<()> {
        let key = string(plan, "key");
        let entity = string(cmd, "entityId");
        let linking = authority.is_some() && row.revision == 0 && plan.get("reference").is_some();
        db.prepare_cached("DELETE FROM plugin_unique_keys WHERE entity_id=?")?
            .execute([entity])?;
        db.prepare_cached("DELETE FROM plugin_record_references WHERE entity_id=?")?
            .execute([entity])?;
        let mut values = json!({});
        for (name, spec) in plan["fields"].as_object().ok_or(BAD)? {
            let uuid = field(module, key, name);
            let value = row
                .cells
                .get(&uuid)
                .map(decode)
                .transpose()?
                .unwrap_or(Value::Null);
            let target = if name == "targetId" && plan.get("reference").is_some() {
                plan["reference"]["targetType"].as_str()
            } else {
                spec["targetType"].as_str()
            };
            if let Some(target) = target
                && !value.is_null()
            {
                let id = value.as_str().ok_or(ARG)?;
                require(db.prepare_cached("SELECT 1 FROM plugin_records WHERE entity_id=? AND plugin_key=? AND type_key=? AND (?=0 OR deleted_at IS NULL)")?.exists(params![id,module,target,linking])?,CONFLICT)?;
                db.prepare_cached("INSERT INTO plugin_record_references VALUES(?,?,?,?,?,?)")?
                    .execute(params![module, key, entity, name, target, id])?;
            }
            values[name] = match kind(spec)? {
                Kind::Boolean => value.as_bool().map_or(Value::Null, |b| json!(i64::from(b))),
                Kind::Instant if !value.is_null() => json!(
                    time::OffsetDateTime::parse(
                        value.as_str().ok_or(BAD)?,
                        &time::format_description::well_known::Rfc3339
                    )
                    .map_err(|_| BAD)?
                    .unix_timestamp()
                ),
                _ => value,
            };
        }
        if let Some(spec) = plan.get("reference") {
            let provider = string(&values, "sourceProvider");
            let domain = string(&values, "sourceDomainKey");
            let source_type = string(&values, "sourceEntityTypeKey");
            let source_id = string(&values, "sourceId");
            let file = domain == "platform" && source_type == "managed-file";
            require(
                values["targetDomainKey"] == module
                    && values["targetKind"] == spec["targetKind"]
                    && values["targetEntityTypeKey"] == spec["targetType"]
                    && values["relationTypeKey"] == spec["relationType"]
                    && is_id(string(&values, "targetId"))
                    && values["sourceKind"] == "entity"
                    && is_id(source_id)
                    && valid_module(provider)
                    && reeflat_contract::schema::plugin_key(string(&values, "sourceKey"))
                    && (file
                        || (domain == provider
                            && reeflat_contract::schema::plugin_key(source_type))),
                DENY,
            )?;
            if linking || authority.is_none() {
                require(!db.prepare_cached("SELECT 1 FROM entity_ownerships WHERE entity_id=? AND (owner_domain_key<>? OR entity_type_key<>?)")?.exists(params![source_id,domain,source_type])?,DENY)?;
                if file {
                    let source = db.prepare_cached("SELECT module_key,file_extension,deleted_at IS NULL FROM managed_files WHERE file_id=?")?
                        .query_row([source_id], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,bool>(2)?))).optional()?;
                    if let Some((owner, extension, active)) = source {
                        require(owner == provider && (!linking || active), DENY)?;
                        values["fileExtension"] = json!(extension);
                    } else {
                        require(!linking, DENY)?;
                    }
                } else if linking {
                    require(db.prepare_cached("SELECT 1 FROM plugin_records WHERE entity_id=? AND plugin_key=? AND type_key=? AND deleted_at IS NULL")?.exists(params![source_id,provider,source_type])?,DENY)?;
                }
            }
            if linking {
                require(
                    authority
                        .ok_or(DENY)?
                        .reference(string(spec, "sourceIntent"), &values, true),
                    DENY,
                )?;
            }
        }
        let mut index = 0;
        for group in ["uniqueKeys", "activeUniqueKeys"] {
            if group == "activeUniqueKeys" && cmd["operation"] == "delete" {
                continue;
            }
            for names in plan[group].as_array().into_iter().flatten() {
                let tuple = names
                    .as_array()
                    .ok_or(BAD)?
                    .iter()
                    .map(|k| values[k.as_str().unwrap_or_default()].clone())
                    .collect::<Vec<_>>();
                if !tuple.iter().any(Value::is_null) {
                    require(
                        db.prepare_cached(
                            "INSERT OR IGNORE INTO plugin_unique_keys VALUES(?,?,?,?,?)",
                        )?
                        .execute(params![
                            module,
                            key,
                            entity,
                            index,
                            canonical(&json!(tuple))?
                        ])? == 1,
                        CONFLICT,
                    )?
                }
                index += 1
            }
        }
        Ok(())
    }
}
