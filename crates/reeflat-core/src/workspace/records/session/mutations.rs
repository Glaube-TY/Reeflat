use super::*;
mod asset;
mod bulk;
pub(super) use bulk::ImportProgress;
mod query;
mod typed;
impl Stores {
    pub(in crate::workspace) fn migration_record(
        db: &Connection,
        module: &str,
        command: &Value,
    ) -> Result<Value> {
        record_image(db, module, command)?.ok_or(MISS)
    }
}

fn record_image(writes: &Connection, module: &str, command: &Value) -> Result<Option<Value>> {
    let entity = string(command, "entityId");
    let key = string(command, "typeKey");
    let Some(row) = load_row(writes, &collection(module, key), entity)? else {
        return Ok(None);
    };
    let plan = typed::schema(writes, module, key)?;
    let mut payload = json!({"revision":row.revision,"createdAt":row.created,"updatedAt":row.updated,"deletedAt":row.deleted.then_some(row.updated)});
    let id_key = plan.as_ref().map_or("entityId", |v| string(v, "idKey"));
    payload[id_key] = json!(entity);
    let mut names = writes
        .prepare_cached("SELECT json_extract(body,'$.Title') FROM sparse_catalog WHERE id=?")?;
    for (uuid, cell) in &row.cells {
        let name: String = names.query_row([uuid], |r| r.get(0))?;
        payload[name] = if plan.is_some() {
            typed::decode(cell)?
        } else if cell.value.kind == Kind::Clear {
            Value::Null
        } else {
            serde_json::from_str(&cell.value.scalar)?
        };
    }
    payload["reeflatCollectionSchema"] = json!(match plan {
        None => "open".to_string(),
        Some(_) => {
            let mut stmt = writes.prepare(
                "SELECT declaration FROM record_collections WHERE plugin_key=? ORDER BY type_key",
            )?;
            let declarations = stmt
                .query_map([module], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let types = declarations
                .iter()
                .map(|raw| serde_json::from_str::<Value>(raw))
                .collect::<serde_json::Result<Vec<_>>>()?;
            canonical(&json!({"format":1,"types":types}))?
        }
    });
    Ok(Some(payload))
}
fn valid_field(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 128
        && !k.contains('\0')
        && !matches!(
            k,
            "entityId" | "revision" | "createdAt" | "updatedAt" | "deletedAt"
        )
}
fn source(module: &str) -> String {
    derived(&format!("reeflat/records/source/{module}"))
}
fn collection(module: &str, key: &str) -> String {
    derived(&format!("reeflat/records/collection/{module}/{key}"))
}
fn field(module: &str, key: &str, name: &str) -> String {
    derived(&format!("reeflat/records/field/{module}/{key}/{name}"))
}
fn created(uuid: &str) -> String {
    derived(&format!("reeflat/records/create/{uuid}"))
}
fn validate_key(key: &str) -> Result<()> {
    require(
        key.len() <= 126 && reeflat_contract::schema::plugin_key(key),
        ARG,
    )
}
fn declare(db: &Connection, module: &str, key: &str, values: &Value, typed: bool) -> Result<()> {
    let dataset = derived(&format!("reeflat/records/dataset/{module}"));
    let group = collection(module, key);
    let owner = source(module);
    for definitions in [
        vec![
            (Class::Dataset, dataset.clone(), "", module),
            (Class::Collection, group.clone(), &dataset, key),
        ],
        values
            .as_object()
            .ok_or(ARG)?
            .keys()
            .map(|name| {
                (
                    Class::Field,
                    field(module, key, name),
                    group.as_str(),
                    name.as_str(),
                )
            })
            .collect(),
    ] {
        let mut version = None;
        for (kind, uuid, parent, name) in definitions {
            let identity = f::Identity {
                kind: kind.clone(),
                id: uuid.clone(),
                parent: parent.into(),
                source: owner.clone(),
                created_by: created(&uuid),
            };
            let d = Descriptor {
                description: f::Description {
                    identity,
                    title: name.into(),
                    position: 0,
                    retired: false,
                },
                definition: if kind == Class::Field {
                    Some(Definition {
                        id: uuid.clone(),
                        kind: if typed {
                            typed::field_kind(&values[name])?
                        } else {
                            Kind::Text
                        },
                        ..Default::default()
                    })
                } else {
                    None
                },
                timeline: false,
                unique: false,
                target: String::new(),
                successor: String::new(),
            };
            if let Some(raw) = db
                .query_row("SELECT body FROM sparse_catalog WHERE id=?", [&uuid], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?
            {
                require(body(&d)? == raw, CONFLICT)?;
                continue;
            }
            if version.is_none() {
                let edition = id()?;
                let next: i64 = db.query_row(
                    "UPDATE sparse_clock SET revision=revision+1,catalog=? RETURNING revision",
                    [&edition],
                    |r| r.get(0),
                )?;
                db.execute(
                    "INSERT INTO sparse_editions VALUES(?,?)",
                    params![edition, next],
                )?;
                version = Some(next)
            }
            let raw = body(&d)?;
            require(
                db.execute(
                    "INSERT OR IGNORE INTO sparse_ids VALUES(?,?,?,?,?)",
                    params![
                        uuid,
                        serde_json::to_value(kind)?.as_str(),
                        owner,
                        parent,
                        d.created_by
                    ],
                )? == 1,
                CONFLICT,
            )?;
            db.execute(
                "INSERT INTO sparse_catalog VALUES(?,?,?)",
                params![uuid, raw, version],
            )?;
            db.execute(
                "INSERT INTO sparse_descriptions VALUES(?,?,?)",
                params![uuid, version, raw],
            )?;
        }
    }
    db.execute(
        "INSERT OR IGNORE INTO record_collections VALUES(?,?,?,?,?)",
        params![
            module,
            key,
            owner,
            group,
            body(&json!({"key":key,"open":true}))?
        ],
    )?;
    Ok(())
}
#[derive(Default)]
struct Stored {
    revision: i64,
    created: i64,
    updated: i64,
    deleted: bool,
    cells: Map<Cell>,
}
fn load_row(db: &Connection, group: &str, entity: &str) -> Result<Option<Stored>> {
    let mut stmt=db.prepare_cached("SELECT revision,created_at,updated_at,deleted,payload FROM sparse_records WHERE collection=? AND entity_id=?")?;
    let mut iter = stmt.query(params![group, entity])?;
    let Some(row) = iter.next()? else {
        return Ok(None);
    };
    stored_row(row).map(Some)
}
fn stored_row(row: &rusqlite::Row<'_>) -> Result<Stored> {
    Ok(Stored {
        revision: row.get(0)?,
        created: row.get(1)?,
        updated: row.get(2)?,
        deleted: row.get(3)?,
        cells: serde_json::from_str(&row.get::<_, String>(4)?)?,
    })
}
fn ack(db: &Connection, module: &str, command: &Value, revision: i64) -> Result<Value> {
    let schema = typed::schema(db, module, string(command, "typeKey"))?;
    let name = schema.as_ref().map_or("entityId", |d| string(d, "idKey"));
    Ok(json!({(name):command["entityId"],"revision":revision}))
}
fn response(db: &Connection, module: &str, input: &Value, result: &Value) -> Result<Value> {
    if result["outcome"] == "rejected" {
        return Err(match string(result, "error") {
            "conflict" => CONFLICT,
            "forbidden" => DENY,
            "not_found" => MISS,
            "capability_unavailable" => UNAVAILABLE,
            _ => ARG,
        });
    }
    let revisions = result["revisions"].as_array().ok_or(BAD)?;
    if let Some(commands) = input["mutations"].as_array() {
        require(commands.len() == revisions.len(), BAD)?;
        return Ok(Value::Array(
            commands
                .iter()
                .zip(revisions)
                .map(|(cmd, n)| ack(db, module, cmd, n.as_i64().unwrap_or_default()))
                .collect::<Result<Vec<_>>>()?,
        ));
    }
    ack(
        db,
        module,
        input,
        revisions.first().and_then(Value::as_i64).ok_or(BAD)?,
    )
}
impl Session<'_> {
    fn validate_mutation(&self, command: &mut Value, batch: bool, attachment: bool) -> Result<()> {
        let op = string(command, "operation");
        let key = string(command, "typeKey");
        validate_key(key)?;
        require(attachment || key != ASSETS, DENY)?;
        let rev = command["expectedRevision"].as_i64().ok_or(ARG)?;
        let values = command["values"].as_object().ok_or(ARG)?;
        require(
            is_id(string(command, "entityId"))
                && (0..=9007199254740991).contains(&rev)
                && matches!(op, "create" | "patch") == (rev == 0)
                && (matches!(op, "create" | "update" | "delete" | "restore")
                    || batch && op == "check"
                    || !batch && op == "patch")
                && values.len() <= 32
                && (values.is_empty()
                    || !matches!(op, "delete" | "check") && (op != "restore" || batch)),
            ARG,
        )?;
        require(
            command.as_object().is_some_and(|fields| {
                fields.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "operation"
                            | "typeKey"
                            | "entityId"
                            | "expectedRevision"
                            | "values"
                            | "replace"
                            | "readHeads"
                    )
                })
            }),
            ARG,
        )?;
        if let Some(replace) = command.get("replace") {
            require(
                replace.is_boolean() && (replace == false || op == "update"),
                ARG,
            )?
        }
        if op == "patch" {
            self.check(false)?;
            let heads = command["readHeads"].as_object().ok_or(ARG)?;
            require(
                !values.is_empty()
                    && heads.len() <= 256
                    && values.keys().all(|k| heads.contains_key(k)),
                ARG,
            )?;
            for (k, h) in heads {
                require(
                    valid_field(k) && h.as_str().is_some_and(|s| s.is_empty() || is_id(s)),
                    ARG,
                )?;
                require(self.authority.field(key, k, false), DENY)?
            }
        } else {
            require(command.get("readHeads").is_none(), ARG)?
        }
        for k in values.keys() {
            require(valid_field(k), ARG)?;
            require(self.authority.field(key, k, true), DENY)?
        }
        if command["replace"] == false {
            command.as_object_mut().ok_or(ARG)?.remove("replace");
        }
        Ok(())
    }
    fn mutate(&self, db: &Connection, cmd: &Value) -> Result<i64> {
        let key = string(cmd, "typeKey");
        let entity = string(cmd, "entityId");
        let op = string(cmd, "operation");
        let group = collection(&self.module, key);
        let mut row = load_row(db, &group, entity)?;
        let create = op == "create";
        let time = now();
        if create {
            require(
                row.is_none()
                    && !db
                        .prepare("SELECT 1 FROM entity_ownerships WHERE lower(entity_id)=lower(?)")?
                        .exists([entity])?,
                CONFLICT,
            )?;
            row = Some(Stored {
                created: time,
                updated: time,
                ..Default::default()
            })
        }
        let mut row = row.ok_or(MISS)?;
        if !create {
            require(db.prepare("SELECT 1 FROM entity_ownerships WHERE entity_id=? AND owner_domain_key=? AND entity_type_key=? AND purged_at IS NULL")?.exists(params![entity,self.module,key])?,DENY)?
        }
        if op == "patch" {
            require(!row.deleted, CONFLICT)?;
            for (k, h) in cmd["readHeads"].as_object().ok_or(ARG)? {
                let uuid = field(&self.module, key, k);
                require(
                    db.prepare("SELECT 1 FROM sparse_catalog WHERE id=?")?
                        .exists([&uuid])?,
                    DENY,
                )?;
                require(
                    h == row.cells.get(&uuid).map_or("", |c| c.head.as_str()),
                    CONFLICT,
                )?
            }
        } else {
            require(row.revision == number(cmd, "expectedRevision"), CONFLICT)?
        }
        if op == "check" {
            return Ok(row.revision);
        }
        let updates = cmd["values"].as_object().ok_or(ARG)?;
        require(
            !(row.deleted && op == "update"
                || !row.deleted && op == "restore" && !updates.is_empty()),
            CONFLICT,
        )?;
        let mut changed = create || row.deleted != (op == "delete");
        let plan = typed::schema(db, &self.module, key)?;
        if let Some(plan) = &plan {
            changed |= self.typed_values(&mut row, plan, cmd)?
        } else {
            declare(db, &self.module, key, &cmd["values"], false)?;
            if cmd["replace"] == true {
                for (uuid, c) in &mut row.cells {
                    let name: String = db.query_row(
                        "SELECT json_extract(body,'$.Title') FROM sparse_catalog WHERE id=?",
                        [uuid],
                        |r| r.get(0),
                    )?;
                    if c.value.kind != Kind::Clear
                        && !updates.contains_key(&name)
                        && self.authority.field(key, &name, true)
                    {
                        c.head = derived(&body(&(entity, uuid, &c.head, Value::Null))?);
                        c.value = Fact {
                            kind: Kind::Clear,
                            ..Default::default()
                        };
                        changed = true
                    }
                }
            }
            for (name, value) in updates {
                let uuid = field(&self.module, key, name);
                let scalar = canonical(value)?;
                let prior = row.cells.entry(uuid.clone()).or_default();
                if prior.value.scalar != scalar || prior.head.is_empty() {
                    prior.head = derived(&body(&(entity, uuid, &prior.head, &scalar))?);
                    prior.value = Fact {
                        kind: Kind::Text,
                        scalar,
                        ..Default::default()
                    };
                    changed = true
                }
            }
        }
        if !changed {
            return Ok(row.revision);
        }
        require(
            row.cells
                .values()
                .map(|c| c.value.scalar.len())
                .sum::<usize>()
                <= 12288,
            LIMIT,
        )?;
        let updated = time.max(row.updated);
        let deleted = (op == "delete").then_some(updated);
        let payload = body(&row.cells)?;
        if create {
            db.execute(
                "INSERT INTO entity_ownerships VALUES(?,'module',?,?,NULL,NULL)",
                params![entity, self.module, key],
            )?;
            require(
                db.execute(
                    "INSERT OR IGNORE INTO sparse_ids VALUES(?,'record',?,?,?)",
                    params![entity, source(&self.module), group, created(entity)],
                )? == 1,
                CONFLICT,
            )?;
            db.execute(
                "INSERT INTO sparse_records VALUES(?,?,0,'',?,1,?,NULL,?)",
                params![entity, group, time, time, payload],
            )?;
        } else {
            require(db.execute("UPDATE sparse_records SET revision=revision+1,updated_at=?,deleted_at=?,deleted=?,payload=? WHERE entity_id=? AND revision=?",params![updated,deleted,deleted.is_some(),payload,entity,row.revision])?==1,CONFLICT)?
        }
        if let Some(plan) = &plan {
            Self::constraints(&self.module, Some(self.authority), db, plan, &row, cmd)?
        }
        if key == ASSETS {
            Self::persist_asset(&self.module, db, &cmd["values"], !create)?
        }
        db.execute("UPDATE sparse_clock SET revision=revision+1", [])?;
        Ok(row.revision + 1)
    }
    pub(super) fn records(&self, s: &Stores, op: &str, v: &Value) -> Result<Value> {
        let request = string(v, "requestId");
        let runtime = &s.db[3];
        match op {
            name if name.starts_with("data.import.") => self.import_records(s, name, v),
            "data.pending" => Ok(json!(ids(
                runtime,
                "SELECT request_id FROM plugin_data_write_intents WHERE installation_id=? AND module_key=? ORDER BY created_at,request_id",
                params![self.installation, self.module]
            )?)),
            "data.outcome" | "data.forget" => {
                self.report(s, request, op == "data.forget", v["typeKey"].as_str())
            }
            "data.commit" => self.commit_records(
                s,
                request,
                json!({"operation":"commit","mutations":v["mutations"]}),
                false,
            ),
            _ => {
                let mut command = v.clone();
                command.as_object_mut().ok_or(ARG)?.remove("requestId");
                command["operation"] = json!(&op[5..]);
                if command["expectedRevision"].is_null() {
                    command["expectedRevision"] = json!(0)
                }
                if command["values"].is_null() {
                    command["values"] = json!({})
                }
                self.commit_records(s, request, command, false)
            }
        }
    }
    fn commit_records(
        &self,
        s: &Stores,
        request: &str,
        mut input: Value,
        attachment: bool,
    ) -> Result<Value> {
        if let Some(commands) = input.get_mut("mutations").and_then(Value::as_array_mut) {
            require((1..=32).contains(&commands.len()), ARG)?;
            for cmd in commands {
                self.validate_mutation(cmd, true, false)?
            }
        } else {
            self.validate_mutation(&mut input, false, attachment)?
        }
        let raw = canonical(&input)?;
        require(raw.len() <= 7168, ARG)?;
        let fingerprint = database::fingerprint(&self.installation, &self.module, &raw)?;
        let db = &s.db[1];
        let runtime = &s.db[3];
        if let Some(proof) = receipt(db, &s.g.device_id, request, &self.module, &fingerprint)? {
            return response(db, &self.module, &input, &proof);
        }
        if let Some((owner,module,bytes))=runtime.query_row("SELECT installation_id,module_key,body FROM plugin_data_write_intents WHERE request_id=?",[request],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Vec<u8>>(2)?))).optional()?{
 require(owner==self.installation&&module==self.module&&bytes==raw.as_bytes(),CONFLICT)?;return Err(UNKNOWN)
 }
        require(runtime.execute("INSERT INTO plugin_data_write_intents SELECT ?,?,?,?,?,?,'unknown',NULL,NULL,NULL WHERE (SELECT count(*)<4096 AND coalesce(sum(body_size),0)+?<=8388608 AND count(*) FILTER(WHERE installation_id=? AND module_key=?)<128 FROM plugin_data_write_intents)",params![request,self.installation,self.module,raw.len(),raw.as_bytes(),now(),raw.len(),self.installation,self.module])?==1,LIMIT)?;
        self.checkpoint("intent")?;
        #[cfg(test)]
        let write_start = std::time::Instant::now();
        let mut tx = db.unchecked_transaction()?;
        let commands = input["mutations"]
            .as_array()
            .map_or(std::slice::from_ref(&input), Vec::as_slice);
        let mut writes = tx.savepoint()?;
        local_history::begin(&writes, &s.g.device_id, request, &self.module, &input)?;
        let result = commands
            .iter()
            .map(|c| {
                let prior = record_image(&writes, &self.module, c)?;
                let revision = self.mutate(&writes, c)?;
                let value = record_image(&writes, &self.module, c)?.ok_or(MISS)?;
                let mut refs = writes.prepare("SELECT target_type,target_id FROM plugin_record_references WHERE plugin_key=? AND type_key=? AND entity_id=? ORDER BY target_type,target_id")?;
                let refs = refs.query_map(params![self.module,string(c,"typeKey"),string(c,"entityId")], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
                local_history::append(&writes, "record-values", string(c,"entityId"), prior.as_ref(), &json!({"command":c,"value":value,"references":refs}))?;
                Ok(revision)
            })
            .collect::<Result<Vec<_>>>();
        let mut proof = json!({"outcome":"confirmed","workspace":null,"preferences":null,"error":null,"revisions":null});
        match result {
            Ok(revs) => {
                local_history::finish(&writes)?;
                writes.commit()?;
                proof["revisions"] = json!(revs)
            }
            Err(err @ (ARG | MISS | DENY | CONFLICT | UNAVAILABLE)) => {
                writes.rollback()?;
                drop(writes);
                proof["outcome"] = json!("rejected");
                proof["error"] = json!(err.0)
            }
            Err(e) => return Err(e),
        }
        tx.execute(
            "INSERT INTO local_command_receipts VALUES(?,?,?,?,?,?)",
            params![
                s.g.device_id,
                request,
                self.module,
                fingerprint,
                canonical(&proof)?,
                now()
            ],
        )?;
        self.check(true)?;
        tx.commit()?;
        #[cfg(test)]
        crate::workspace::tests::save_timing::record(2, write_start.elapsed());
        self.checkpoint("committed")?;
        let batch = input.get("mutations").is_some();
        let revisions = if batch && !proof["revisions"].is_null() {
            Some(encode(&proof["revisions"])?)
        } else {
            None
        };
        runtime.execute("UPDATE plugin_data_write_intents SET outcome=?,result_revision=?,result_revisions=?,error_code=? WHERE request_id=?",params![proof["outcome"].as_str(),if batch{None}else{proof["revisions"][0].as_i64()},revisions,proof["error"].as_str(),request])?;
        self.checkpoint("projected")?;
        response(db, &self.module, &input, &proof)
    }
    fn report(
        &self,
        s: &Stores,
        request: &str,
        forget: bool,
        collection: Option<&str>,
    ) -> Result<Value> {
        let runtime = &s.db[3];
        let Some((raw,time))=runtime.query_row("SELECT body,created_at FROM plugin_data_write_intents WHERE request_id=? AND installation_id=? AND module_key=?",params![request,self.installation,self.module],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,i64>(1)?))).optional()? else{return if forget{Err(MISS)}else{Ok(Value::Null)}};
        let mut cmd: Value = serde_json::from_slice(&raw)?;
        if collection.is_some_and(|key| cmd["typeKey"] != key) {
            return Ok(Value::Null);
        }
        let key = database::fingerprint(&self.installation, &self.module, &canonical(&cmd)?)?;
        let proof = receipt(&s.db[1], &s.g.device_id, request, &self.module, &key)?;
        if forget {
            require(proof.is_some(), CONFLICT)?;
            runtime.execute(
                "DELETE FROM plugin_data_write_intents WHERE request_id=?",
                [request],
            )?;
            return Ok(Value::Null);
        }
        let proof = proof.unwrap_or(json!({"outcome":"unknown"}));
        for c in cmd["mutations"]
            .as_array()
            .map_or(std::slice::from_ref(&cmd), Vec::as_slice)
        {
            for k in c["values"].as_object().ok_or(BAD)?.keys() {
                require(self.authority.field(string(c, "typeKey"), k, true), DENY)?
            }
        }
        cmd["result"] = if proof["outcome"] != "confirmed" {
            Value::Null
        } else if cmd.get("mutations").is_some() {
            proof["revisions"].clone()
        } else {
            response(&s.db[1], &self.module, &cmd, &proof)?
        };
        cmd["error"] = proof["error"].clone();
        cmd["outcome"] = proof["outcome"].clone();
        cmd["createdAt"] = json!(stamp(time)?);
        cmd["requestId"] = json!(request);
        Ok(cmd)
    }
}
pub(in crate::workspace) struct ReplicaPlan {
    module: String,
    key: String,
    declaration: String,
    plan: Value,
}

pub(in crate::workspace) fn apply_replica(
    db: &Connection,
    installed: &mut Option<ReplicaPlan>,
    module: &str,
    key: &str,
    entity: &str,
    projection: &Value,
) -> Result<()> {
    validate_key(module)?;
    validate_key(key)?;
    require(
        is_id(entity) && !matches!(module, "platform" | "replication" | "knowledge"),
        DENY,
    )?;
    let cells = projection["fields"].as_object().ok_or(ARG)?;
    let schema = string(&projection["fields"]["reeflatCollectionSchema"], "value");
    let plan = if schema == "open" {
        require(typed::schema(db, module, key)?.is_none(), CONFLICT)?;
        None
    } else {
        if installed.as_ref().is_none_or(|prior| {
            prior.key != key || prior.module != module || prior.declaration != schema
        }) {
            let plans = Root::compile_records(module, schema.as_bytes())?;
            require(plans.contains_key(key), DENY)?;
            Root::install_plans(db, module, plans)?;
            *installed = Some(ReplicaPlan {
                module: module.to_owned(),
                key: key.to_owned(),
                declaration: schema.to_owned(),
                plan: typed::schema(db, module, key)?.ok_or(CONFLICT)?,
            });
        }
        Some(&installed.as_ref().ok_or(CONFLICT)?.plan)
    };
    let identity = plan.map_or("entityId", |p| string(p, "idKey"));
    require(projection["fields"][identity]["value"] == entity, DENY)?;
    let group = collection(module, key);
    let existing = load_row(db, &group, entity)?;
    let mut row = existing.unwrap_or_default();
    let revision = projection["fields"]["revision"]["value"]
        .as_i64()
        .ok_or(ARG)?;
    let deleted = projection["deleted"] == true;
    if row.revision > revision || row.revision == revision && row.deleted == deleted {
        return Ok(());
    }
    let created_at = projection["fields"]["createdAt"]["value"]
        .as_i64()
        .ok_or(ARG)?;
    let updated_at = projection["fields"]["updatedAt"]["value"]
        .as_i64()
        .ok_or(ARG)?;
    require(
        revision > 0 && updated_at >= created_at && created_at > 0,
        ARG,
    )?;
    let mut values = json!({});
    for (name, cell) in cells {
        if name == identity
            || matches!(
                name.as_str(),
                "revision" | "createdAt" | "updatedAt" | "deletedAt" | "reeflatCollectionSchema"
            )
        {
            continue;
        }
        require(valid_field(name), ARG)?;
        let value = &cell["value"];
        let uuid = field(module, key, name);
        let fact = match plan {
            Some(plan) => typed::fact(plan["fields"].get(name).ok_or(ARG)?, value)?,
            None => Fact {
                kind: Kind::Text,
                scalar: canonical(value)?,
                ..Default::default()
            },
        };
        let prior = row.cells.get(&uuid);
        if prior.is_none_or(|c| c.value != fact) {
            require(
                row.revision == 0 || plan.is_none_or(|p| p.get("reference").is_none()),
                CONFLICT,
            )?;
            let before = prior.map_or("", |c| c.head.as_str());
            let head = if plan.is_some() {
                derived(&format!("{entity}/{uuid}/{before}/{}", body(&fact)?))
            } else {
                derived(&body(&(entity, &uuid, before, &fact.scalar))?)
            };
            row.cells.insert(uuid, Cell { head, value: fact });
        }
        values[name] = value.clone();
    }
    if plan.is_none() {
        declare(db, module, key, &values, false)?;
    }
    require(
        row.cells
            .values()
            .map(|cell| cell.value.scalar.len())
            .sum::<usize>()
            <= 12288,
        LIMIT,
    )?;
    if row.revision == 0 {
        require(
            !db.prepare_cached("SELECT 1 FROM entity_ownerships WHERE lower(entity_id)=lower(?)")?
                .exists([entity])?,
            CONFLICT,
        )?;
        db.prepare_cached("INSERT INTO entity_ownerships VALUES(?,'module',?,?,NULL,NULL)")?
            .execute(params![entity, module, key])?;
        db.prepare_cached("INSERT INTO sparse_ids VALUES(?,'record',?,?,?)")?
            .execute(params![entity, source(module), group, created(entity)])?;
    } else {
        require(db.prepare_cached("SELECT 1 FROM entity_ownerships WHERE entity_id=? AND owner_domain_key=? AND entity_type_key=? AND purged_at IS NULL")?.exists(params![entity,module,key])?,DENY)?;
    }
    let revision = revision.max(row.revision + 1);
    db.prepare_cached("INSERT INTO sparse_records VALUES(?,?,?,'',?,?,?,?,?) ON CONFLICT(entity_id) DO UPDATE SET deleted=excluded.deleted,revision=excluded.revision,updated_at=excluded.updated_at,deleted_at=excluded.deleted_at,payload=excluded.payload")?.execute(params![entity,group,deleted,created_at,revision,updated_at,deleted.then_some(updated_at),body(&row.cells)?])?;
    if key == ASSETS && !deleted {
        require(values["manifest"]["attachmentId"] == entity, ARG)?;
        Session::persist_asset(module, db, &values, row.revision != 0)?;
    }
    if let Some(plan) = plan {
        let cmd = json!({"entityId":entity,"operation":if deleted{"delete"}else{"update"}});
        Session::constraints(module, None, db, plan, &row, &cmd)?;
    }
    db.prepare_cached("UPDATE sparse_clock SET revision=revision+1")?
        .execute([])?;
    Ok(())
}
