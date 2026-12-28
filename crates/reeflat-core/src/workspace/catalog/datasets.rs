use super::*;
use records::Authority;

pub(super) fn schema(manifest: &Value, dataset: &Value) -> Result<Value> {
    let key = dataset["collection"].as_str().ok_or(DECL)?;
    let typed = array(&manifest["storage"], "types")
        .iter()
        .find(|t| t["key"] == key);
    let open = array(manifest, "collections")
        .iter()
        .find(|t| t["key"] == key);
    let (id, fields) = match (typed, open) {
        (Some(t), None) => (string(t, "idKey"), &t["fields"]),
        (None, Some(t)) => ("entityId", &t["fields"]["properties"]),
        _ => return Err(DECL),
    };
    require(!id.is_empty(), DECL)?;
    let mut columns = json!({});
    for field in array(dataset, "fields") {
        let name = field.as_str().ok_or(DECL)?;
        let ty = string(&fields[name], "type");
        require(
            matches!(
                ty,
                "string" | "text" | "integer" | "timestamp" | "boolean" | "reference"
            ),
            DECL,
        )?;
        columns[name] = json!(ty);
    }
    Ok(json!({"idKey":id,"fields":columns,"aggregate":dataset["aggregate"]==true}))
}

struct Projection<'a> {
    provider: &'a Binding,
    consumer: &'a Binding,
    scope: String,
    schema: Value,
}
impl Authority for Projection<'_> {
    fn current(&self) -> bool {
        self.provider.live() && self.consumer.live()
    }
    fn reader(&self) -> (&str, &str) {
        (self.consumer.key(), &self.scope)
    }
    fn field(&self, _collection: &str, name: &str, write: bool) -> bool {
        !write
            && (self.schema["fields"].get(name).is_some()
                || name == self.schema["idKey"]
                || matches!(name, "revision" | "createdAt" | "updatedAt" | "deletedAt"))
    }
    fn record_index_kind(&self, key: &str, name: &str) -> &str {
        self.provider.record_index_kind(key, name)
    }
    fn record_indexes(&self) -> &[Value] {
        self.provider.record_indexes()
    }
    fn record_search(&self) -> &[Value] {
        self.provider.record_search()
    }
}

impl Host {
    pub(super) fn dataset(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        let actor = caller(ctx)?;
        require(actor.binding.current() && actor.stack.len() < 8, DENIED)?;
        require(encode(v)?.len() <= 15360, LARGE)?;
        if op == "datasets.discover" {
            require(
                shape(v, "version", "after")
                    && v["version"] == 1
                    && v.get("after").is_none_or(Value::is_string),
                INVALID,
            )?;
            let bindings = self.bindings.lock().unwrap().clone();
            let providers = bindings
                .values()
                .filter(|p| {
                    !actor.stack.iter().any(|k| k == p.key())
                        && !array(&p.package.manifest, "datasets").is_empty()
                        && p.current()
                })
                .collect::<Vec<_>>();
            let revision = digest(&encode(&(
                &actor.binding.activation,
                providers.iter().map(|p| &p.activation).collect::<Vec<_>>(),
            ))?);
            let mut items = Vec::new();
            let mut bytes = 0;
            let mut resume = string(v, "after");
            let mut cursor = String::new();
            for provider in &providers {
                for d in array(&provider.package.manifest, "datasets") {
                    let dataset = json!({"provider":provider.key(),"key":d["key"],"version":1});
                    let signature =
                        ring::hmac::sign(&self.root.cursor_key, &encode(&(&revision, &dataset))?);
                    let next = STANDARD.encode(signature);
                    if !resume.is_empty() {
                        if next == resume {
                            resume = "";
                        }
                        continue;
                    }
                    let item =
                        json!({"dataset":dataset,"schema":schema(&provider.package.manifest,d)?});
                    bytes += encode(&item)?.len() + 1;
                    if bytes > 14800 || items.len() == 32 {
                        require(!items.is_empty(), LARGE)?;
                        require(providers.iter().all(|p| p.live()), UNAVAILABLE)?;
                        return Ok(json!({"items":items,"nextCursor":cursor}));
                    }
                    cursor = next;
                    items.push(item)
                }
            }
            require(resume.is_empty(), CONFLICT)?;
            require(providers.iter().all(|p| p.live()), UNAVAILABLE)?;
            return Ok(json!({"items":items,"nextCursor":null}));
        }
        let target = &v["dataset"];
        require(
            shape(v, "dataset options", "")
                && shape(target, "provider key version", "")
                && target["version"] == 1
                && v["options"].is_object(),
            INVALID,
        )?;
        let provider = self.binding(string(target, "provider"))?;
        require(!actor.stack.iter().any(|k| k == provider.key()), DENIED)?;
        let m = &provider.package.manifest;
        let d = array(m, "datasets")
            .iter()
            .find(|d| d["key"] == target["key"])
            .ok_or(UNAVAILABLE)?;
        let projection = Projection {
            provider: &provider,
            consumer: &actor.binding,
            scope: digest(&encode(&(
                &actor.binding.activation,
                &provider.activation,
                target,
            ))?),
            schema: schema(m, d)?,
        };
        let mut input = v["options"].clone();
        require(
            ["typeKey", "withHeads", "includeDeleted", "deleted"]
                .iter()
                .all(|key| input.get(key).is_none()),
            DENIED,
        )?;
        input["typeKey"] = d["collection"].clone();
        let mut read = ctx.clone();
        read.read_only = true;
        let session = self.root.record_session(
            provider.key(),
            &provider.installation,
            true,
            !read.read_only,
            &projection,
        )?;
        let args = encode(&input)?;
        let reply = match op {
            "datasets.get" => session.execute("data.get", &args)?,
            "datasets.list" => session.record_page(&args)?,
            "datasets.aggregate" if d["aggregate"] == true => {
                session.execute("data.aggregate", &args)?
            }
            _ => return Err(DENIED),
        };
        require(provider.current() && actor.binding.current(), UNAVAILABLE)?;
        require(encode(&reply)?.len() <= 15360, LARGE)?;
        Ok(reply)
    }
}
