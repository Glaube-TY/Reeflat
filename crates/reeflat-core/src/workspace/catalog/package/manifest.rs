use super::*;
pub(in crate::workspace::catalog) struct Operation {
    pub descriptor: Descriptor,
    pub input: OperationSchema,
    pub output: OperationSchema,
    pub collection: Option<(String, String)>,
}
fn unique(v: &Value, k: &str, n: usize) -> Result<()> {
    let items = v[k].as_array().ok_or(DECL)?;
    let mut seen = BTreeSet::new();
    require(
        items.len() <= n
            && items.iter().all(|item| {
                let name = string(item, "key");
                plugin_key(name) && seen.insert(name)
            }),
        DECL,
    )
}
fn semantic_intents(value: &Value) -> Result<usize> {
    let Some(tags) = value.get("semanticIntents") else {
        return Ok(0);
    };
    let tags = strings(tags, 8)?;
    require(
        !tags.is_empty() && tags.iter().all(|tag| plugin_key(tag) && tag.contains('.')),
        DECL,
    )?;
    Ok(tags.len())
}
fn names(v: &Value) -> bool {
    shape(v, "en zh", "")
        && ["en", "zh"]
            .iter()
            .all(|k| (1..=128).contains(&string(v, k).encode_utf16().count()))
}
fn env(v: &Value) -> Result<Option<EnvironmentSupport>> {
    v.get("environments")
        .map(|value| EnvironmentSupport::decode(value).ok_or(DECL))
        .transpose()
}
fn instance(v: &Value) -> bool {
    v.is_null() || v.as_i64().is_some_and(|i| i > 0)
}
fn strings(v: &Value, max: usize) -> Result<Vec<String>> {
    let entries = v.as_array().ok_or(DECL)?;
    let mut seen = BTreeSet::new();
    require(entries.len() <= max, DECL)?;
    entries
        .iter()
        .map(|value| {
            let s = value.as_str().ok_or(DECL)?;
            require(seen.insert(s), DECL)?;
            Ok(s.to_owned())
        })
        .collect()
}
fn transports(v: &Value) -> Result<Vec<String>> {
    let Some(value) = v.get("transports") else {
        return Ok(vec![]);
    };
    let list = strings(value, 3)?;
    require(
        list.iter()
            .all(|s| matches!(s.as_str(), "cli" | "http" | "mcp")),
        DECL,
    )?;
    Ok(list)
}
fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn collection_input(action: &str, fields: &Value) -> Value {
    let text = json!({"type":"string"});
    let boolean = json!({"type":"boolean"});
    match action {
        "aggregate" => object(
            json!({"metrics":{"type":"array","items":{}},"groupBy":{"type":"array","items":text},"filters":{"type":"array","items":{}},"date":{},"limit":{"type":"integer","minimum":1,"maximum":128},"cursor":text,"deleted":boolean,"maxRows":{"type":"integer"},"maxGroups":{"type":"integer"}}),
            &["metrics"],
        ),
        "search" => object(
            json!({"query":text,"field":text,"limit":{"type":"integer","minimum":1,"maximum":128},"cursor":text}),
            &["query"],
        ),
        "list" => {
            let filter = json!({"type":"array","items":object(json!({"field":text,"op":{"type":"string","enum":["eq","ne","contains","gt","gte","lt","lte"]},"value":{}}),&["field","op","value"])});
            object(
                json!({"filters":filter,"anyFilters":{"type":"array","items":filter},"deleted":boolean,"limit":{"type":"integer","minimum":1,"maximum":100},"cursor":text,"descending":boolean,"orderBy":text}),
                &[],
            )
        }
        "get" => object(
            json!({"entityId":text,"includeDeleted":boolean}),
            &["entityId"],
        ),
        "outcome" => object(json!({"requestId":text}), &["requestId"]),
        "create" => object(
            json!({"requestId":text,"entityId":text,"values":fields}),
            &["requestId", "entityId", "values"],
        ),
        _ => {
            let mut input = object(
                json!({"requestId":text,"entityId":text,"expectedRevision":{"type":"integer","minimum":1}}),
                &["requestId", "entityId", "expectedRevision"],
            );
            if action == "update" {
                let mut patch = fields.clone();
                patch["required"] = json!([]);
                patch.as_object_mut().unwrap().remove("oneOf");
                input["properties"]["values"] = patch;
                input["properties"]["replace"] = boolean;
                input["required"] = json!(["requestId", "entityId", "expectedRevision", "values"]);
                input["oneOf"] = json!([{"properties":{"replace":{"type":"boolean","enum":[false]}}},{"properties":{"replace":{"type":"boolean","enum":[true]},"values":fields},"required":["replace"]}]);
            }
            input
        }
    }
}
fn expand(m: &Value) -> Result<Vec<Value>> {
    let mut ops = array(m, "operations").to_vec();
    if m.get("collections").is_some() {
        unique(m, "collections", 8)?
    }
    for c in array(m, "collections") {
        let key = string(c, "key");
        let prefix = c
            .get("operationPrefix")
            .map_or(key, |_| string(c, "operationPrefix"));
        let fields = &c["fields"];
        require(
            shape(
                c,
                "key apiContractKey operations fields",
                "operationPrefix description transports safety environments",
            ) && key.len() <= 126
                && plugin_key(prefix)
                && plugin_key(string(c, "apiContractKey"))
                && string(c, "description").len() <= 512
                && fields["type"] == "object"
                && fields["properties"].as_object().is_some_and(|p| {
                    !p.is_empty()
                        && p.keys().all(|k| {
                            k.len() <= 128
                                && !matches!(
                                    k.as_str(),
                                    "entityId"
                                        | "revision"
                                        | "createdAt"
                                        | "updatedAt"
                                        | "deletedAt"
                                )
                        })
                }),
            DECL,
        )?;
        OperationSchema::decode(fields).map_err(|_| DECL)?;
        let mut actions = strings(&c["operations"], 8)?;
        require(
            !actions.is_empty()
                && actions.iter().all(|a| {
                    matches!(
                        a.as_str(),
                        "list" | "get" | "aggregate" | "create" | "update" | "delete" | "restore"
                    ) || (a == "search"
                        && array(m, "recordSearch")
                            .iter()
                            .any(|d| d["collection"] == key))
                }),
            DECL,
        )?;
        let writes = |action: &str| matches!(action, "create" | "update" | "delete" | "restore");
        if actions.iter().any(|a| writes(a)) {
            actions.push("outcome".into())
        }
        if let Some(s) = c.get("safety") {
            require(
                s.as_object().is_some_and(|v| {
                    v.iter().all(|(a, l)| {
                        actions.contains(a)
                            && matches!(a.as_str(), "create" | "update" | "delete" | "restore")
                            && (l == "routine" || l == "high-impact")
                    })
                }),
                DECL,
            )?
        }
        for action in actions {
            let write = writes(&action);
            let description = format!("{action} {key}. {}", string(c, "description"));
            let mut op = json!({"key":format!("{prefix}-{action}"),"domainOperationKey":if write{"write"}else{"read"},"inputSchema":collection_input(&action,fields),"outputSchema":{},"description":description.trim_end(),"collection":key,"action":action,"apiContractKey":c["apiContractKey"],"transports":transports(c)?});
            if let Some(e) = c.get("environments") {
                op["environments"] = e.clone()
            }
            if write {
                op["agent"] = json!({"safety":c["safety"][&action].as_str().unwrap_or(if action=="delete"{"high-impact"}else{"routine"}),"outcome":format!("{prefix}-outcome")});
                if action == "create" {
                    op["agent"]["allocate"] = json!(["entityId"])
                }
            }
            ops.push(op)
        }
    }
    require(ops.len() <= 128, DECL)?;
    Ok(ops)
}
pub(in crate::workspace::catalog) fn operations(m: &Value) -> Result<BTreeMap<String, Operation>> {
    let mut result = BTreeMap::new();
    let mut contracts = BTreeMap::new();
    for (i, item) in expand(m)?.iter().enumerate() {
        let key = string(item, "key");
        let hosted = i >= array(m, "operations").len();
        require(
            plugin_key(key)
                && !result.contains_key(key)
                && (hosted
                    || shape(
                        item,
                        "key domainOperationKey inputSchema outputSchema",
                        "description environments agent",
                    ))
                && matches!(string(item, "domainOperationKey"), "read" | "write")
                && item
                    .get("description")
                    .is_none_or(|s| s.as_str().is_some_and(|s| s.len() <= 4096)),
            DECL,
        )?;
        let input = OperationSchema::decode(&item["inputSchema"]).map_err(|_| DECL)?;
        let output = OperationSchema::decode(&item["outputSchema"]).map_err(|_| DECL)?;
        let agent = if hosted {
            item.get("agent").map(policy)
        } else {
            item.get("agent")
                .map(|v| AgentOperationPolicy::decode(v, &input).ok_or(DECL))
                .transpose()?
        };
        let mut descriptor = Descriptor {
            provider: string(m, "key").into(),
            operation_id: format!("{}/{key}", string(m, "key")),
            operation_key: key.into(),
            domain_operation_key: string(item, "domainOperationKey").into(),
            description: string(item, "description").into(),
            input_schema: Some(raw(&item["inputSchema"])?),
            output_schema: Some(raw(&item["outputSchema"])?),
            agent,
            environments: env(item)?,
            ..Default::default()
        };
        if hosted {
            descriptor.api_contract_key = string(item, "apiContractKey").to_owned();
            descriptor.transports = transports(item)?;
            let mut group = descriptor.transports.clone();
            group.sort();
            require(
                contracts
                    .insert(descriptor.api_contract_key.clone(), group.clone())
                    .is_none_or(|old| old == group),
                DECL,
            )?;
            descriptor.watchable = descriptor.domain_operation_key == "read";
        }
        result.insert(
            key.to_owned(),
            Operation {
                descriptor,
                input,
                output,
                collection: hosted.then(|| {
                    (
                        string(item, "collection").into(),
                        string(item, "action").into(),
                    )
                }),
            },
        );
    }
    let mut declared = BTreeSet::new();
    for api in array(m, "providedApis") {
        let key = string(api, "apiContractKey");
        let keys = strings(&api["operations"], 128)?;
        require(
            shape(api, "apiContractKey operations", "transports")
                && plugin_key(key)
                && declared.insert(key)
                && !keys.is_empty(),
            DECL,
        )?;
        let channels = transports(api)?;
        let mut group = channels.clone();
        group.sort();
        require(
            contracts
                .insert(key.to_owned(), group.clone())
                .is_none_or(|old| old == group),
            DECL,
        )?;
        for k in keys {
            let d = &mut result.get_mut(&k).ok_or(DECL)?.descriptor;
            require(d.api_contract_key.is_empty(), DECL)?;
            d.api_contract_key = key.into();
            d.transports = channels.clone();
            d.watchable = d.domain_operation_key == "read";
        }
    }
    require(contracts.len() <= 8, DECL)?;
    for operation in result.values() {
        let d = &operation.descriptor;
        if let Some(a) = &d.agent {
            require(
                !d.api_contract_key.is_empty()
                    && (a.staging || d.domain_operation_key == "write")
                    && a.outcome != d.operation_key
                    && (a.use_result
                        || result.get(&a.outcome).is_some_and(|o| {
                            !o.descriptor.api_contract_key.is_empty()
                                && operation.input.matches_agent_receipt(&o.input)
                        })),
                DECL,
            )?;
        }
    }
    Ok(result)
}
fn valid_choices(field: &Value) -> bool {
    let Some(options) = field.get("options") else {
        return true;
    };
    let mut seen = BTreeSet::new();
    field["kind"] == "number"
        && options.as_array().is_some_and(|choices| {
            !choices.is_empty()
                && choices.iter().all(|choice| {
                    shape(choice, "value label", "")
                        && names(&choice["label"])
                        && choice["value"].as_i64().is_some_and(|n| {
                            n.unsigned_abs() <= 1_000_000_000_000 && seen.insert(n)
                        })
                })
        })
}
pub(in crate::workspace::catalog) fn config_valid(field: &Value, v: &Value) -> bool {
    if field.get("options").is_some() {
        return array(field, "options").iter().any(|o| o["value"] == *v);
    }
    match string(field, "kind") {
        "text" => v.as_str().is_some_and(|s| s.encode_utf16().count() <= 512),
        "toggle" => v.is_boolean(),
        "number" => v.as_f64().is_some_and(|n| n.abs() <= 1e12),
        _ => false,
    }
}
pub(in crate::workspace::catalog) const FEATURES: [&str; 8] = [
    SPARSE_FORMAT,
    "record-indexes@1",
    "record-aggregate@1",
    "record-search@1",
    "dataset-query@1",
    "entity-summary@1",
    "domain-invalidation@1",
    "bulk-import@1",
];
fn features(m: &Value) -> Result<()> {
    let known = FEATURES;
    if let Some(list) = m.get("requiredFeatures") {
        let names = strings(list, known.len()).map_err(|_| UNSUP)?;
        require(
            !names.is_empty() && names.iter().all(|k| known.contains(&k.as_str())),
            UNSUP,
        )?;
    }
    Ok(())
}
pub(in crate::workspace::catalog) fn compatible(m: &Value) -> Result<()> {
    features(m)?;
    let v = m
        .get("minAppVersion")
        .ok_or(Error("min_app_version_missing"))?
        .as_str()
        .unwrap_or_default();
    let min = backup::release(v).map_err(|_| Error("invalid_min_app_version"))?;
    require(
        backup::release(APP_VERSION)? >= min,
        Error("app_version_too_low"),
    )?;
    require(
        m.get("dataSchemaVersion").is_none_or(|v| {
            m["runtime"] != "static" && v.as_i64().is_some_and(|n| (1..=wire::SAFE).contains(&n))
        }),
        Error("invalid_manifest"),
    )
}
pub(super) fn admit(
    m: &Value,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<String, Operation>> {
    features(m)?;
    require(m["format"] == 1 && m.get("sdk").is_none(), UNSUP)?;
    require(
        shape(
            m,
            "format key version name runtime entry maxInstances operations providedApis apiDependencies defaultViewKey views configuration intervals storage dependencies files",
            "entitySources entitySourceIntents semanticIntents calendarSource notificationSources appearance appIcon url author readme preview environments description collections minAppVersion dataSchemaVersion syncDependencies searchSources requiredFeatures retiredFields recordIndexes recordSearch datasets resources",
        ),
        DECL,
    )?;
    let key = string(m, "key");
    let version = string(m, "version");
    require(
        plugin_key(key)
            && key != "platform"
            && version.len() <= 64
            && version.split('.').count() == 3
            && version.split('.').all(|n| {
                !n.is_empty()
                    && n.bytes().all(|x| x.is_ascii_digit())
                    && (n == "0" || !n.starts_with('0'))
            })
            && names(&m["name"])
            && instance(&m["maxInstances"]),
        DECL,
    )?;
    env(m)?;
    for (k, limit) in [
        ("operations", 128),
        ("views", 16),
        ("intervals", 8),
        ("dependencies", 64),
    ] {
        unique(m, k, limit)?
    }
    for (k, limit) in [("apiDependencies", 64), ("providedApis", 8)] {
        require(m[k].as_array().is_some_and(|a| a.len() <= limit), DECL)?
    }
    if let Some(description) = m.get("description") {
        require(
            shape(description, "en zh", "")
                && ["en", "zh"].iter().all(|k| {
                    let s = string(description, k);
                    !s.trim().is_empty() && s.len() <= 4096
                }),
            DECL,
        )?
    }
    let entry = string(m, "entry");
    if let Some(resources) = m.get("resources") {
        let records = resources.as_object().ok_or(DECL)?;
        require(
            m["runtime"] != "static" && (1..=128).contains(&records.len()),
            DECL,
        )?;
        for (key, name) in records {
            let path = name.as_str().ok_or(DECL)?;
            require(
                plugin_key(key)
                    && path != entry
                    && m["files"].get(path).is_some()
                    && !matches!(
                        path.rsplit('.')
                            .next()
                            .unwrap()
                            .to_ascii_lowercase()
                            .as_str(),
                        "js" | "cjs"
                            | "mjs"
                            | "wasm"
                            | "exe"
                            | "dll"
                            | "so"
                            | "dylib"
                            | "html"
                            | "htm"
                    ),
                DECL,
            )?;
        }
    }
    match string(m, "runtime") {
        "ecmascript" => require(
            entry.ends_with(".js")
                && files.get(entry).is_some_and(|b| {
                    !b.is_empty() && b.len() <= 1 << 20 && std::str::from_utf8(b).is_ok()
                }),
            DECL,
        )?,
        "none" => require(
            m["entry"].is_null()
                && array(m, "operations").is_empty()
                && array(m, "intervals").is_empty(),
            DECL,
        )?,
        "static" => require(
            m["entry"].is_null()
                && m["maxInstances"].is_null()
                && m["storage"].is_null()
                && key.len() <= 64
                && key != "reeflat-default"
                && shape(&m["appearance"], "entry resources icons", "")
                && [
                    "dependencies",
                    "operations",
                    "configuration",
                    "providedApis",
                    "apiDependencies",
                    "views",
                    "intervals",
                    "collections",
                ]
                .iter()
                .all(|k| array(m, k).is_empty()),
            DECL,
        )?,
        _ => return Err(DECL),
    }
    if !m["storage"].is_null() {
        Root::compile_records(key, &encode(&m["storage"])?)?;
    }
    if let Some(datasets) = m.get("datasets") {
        unique(m, "datasets", 8)?;
        require(
            !array(m, "datasets").is_empty() && encode(datasets)?.len() <= 8192,
            DECL,
        )?;
        for dataset in array(m, "datasets") {
            let names = strings(&dataset["fields"], 32)?;
            require(
                shape(dataset, "key version collection fields", "aggregate")
                    && dataset["version"] == 1
                    && dataset.get("aggregate").is_none_or(Value::is_boolean)
                    && !names.is_empty()
                    && names
                        .iter()
                        .all(|n| !n.is_empty() && n.len() <= 128 && !n.contains('\0')),
                DECL,
            )?;
            super::super::datasets::schema(m, dataset)?;
        }
    }
    if let Some(search) = m.get("recordSearch") {
        let collections = search.as_array().ok_or(DECL)?;
        require(
            (1..=8).contains(&collections.len()) && encode(search)?.len() <= 4096,
            DECL,
        )?;
        let mut seen = BTreeSet::new();
        for entry in collections {
            let key = string(entry, "collection");
            let names = strings(&entry["fields"], 8)?;
            require(
                shape(entry, "collection fields", "") && seen.insert(key) && !names.is_empty(),
                DECL,
            )?;
            for name in names {
                let typed = array(&m["storage"], "types")
                    .iter()
                    .find(|d| d["key"] == key)
                    .and_then(|d| d["fields"].get(&name));
                let open = array(m, "collections")
                    .iter()
                    .find(|d| d["key"] == key)
                    .and_then(|d| d["fields"]["properties"].get(&name));
                require(
                    !name.is_empty()
                        && name.len() <= 128
                        && !name.contains('\0')
                        && typed.map_or_else(
                            || open.is_some_and(|d| d["type"] == "string"),
                            |d| d["type"] == "text",
                        ),
                    DECL,
                )?
            }
        }
    }
    if let Some(indexes) = m.get("recordIndexes") {
        let groups = indexes.as_array().ok_or(DECL)?;
        require(
            (1..=8).contains(&groups.len()) && encode(indexes)?.len() <= 4096,
            DECL,
        )?;
        let mut seen = BTreeSet::new();
        for index in groups {
            let collection = string(index, "collection");
            let field = string(index, "field");
            let definition = array(&m["storage"], "types")
                .iter()
                .find(|d| d["key"] == collection)
                .and_then(|d| d["fields"].get(field))
                .or_else(|| {
                    array(m, "collections")
                        .iter()
                        .find(|d| d["key"] == collection)
                        .and_then(|d| d["fields"]["properties"].get(field))
                })
                .ok_or(DECL)?;
            require(
                shape(index, "collection field direction", "")
                    && matches!(string(index, "direction"), "asc" | "desc")
                    && seen.insert((collection, field))
                    && !field.is_empty()
                    && field.len() <= 128
                    && !field.contains('\0')
                    && matches!(
                        string(definition, "type"),
                        "text" | "string" | "integer" | "timestamp" | "boolean" | "reference"
                    ),
                DECL,
            )?;
        }
    }
    let ops = operations(m)?;
    for dep in array(m, "dependencies") {
        require(
            shape(dep, "key required", "") && dep["required"].is_boolean() && dep["key"] != key,
            DECL,
        )?
    }
    let mut dependencies = BTreeSet::new();
    for dep in array(m, "apiDependencies") {
        require(
            shape(dep, "provider apiContractKey operationKey required", "")
                && plugin_key(string(dep, "provider"))
                && plugin_key(string(dep, "apiContractKey"))
                && matches!(string(dep, "operationKey"), "read" | "write")
                && dep["required"].is_boolean()
                && dependencies.insert((
                    string(dep, "provider"),
                    string(dep, "apiContractKey"),
                    string(dep, "operationKey"),
                )),
            DECL,
        )?
    }
    unique(m, "configuration", array(m, "configuration").len())?;
    for item in array(m, "configuration") {
        require(
            shape(item, "key kind label initial", "options group")
                && names(&item["label"])
                && item.get("group").is_none_or(|v| {
                    v.as_str().is_some_and(|group| {
                        !group.is_empty()
                            && group.trim() == group
                            && group.encode_utf16().count() <= 128
                            && !group.chars().any(char::is_control)
                    })
                })
                && valid_choices(item)
                && config_valid(item, &item["initial"]),
            DECL,
        )?
    }
    for item in array(m, "intervals") {
        require(
            shape(item, "key periodMs", "")
                && string(item, "key").len() <= 64
                && (1000..=86400000).contains(&number(item, "periodMs")),
            DECL,
        )?
    }
    display(m, files)?;
    views(m, &ops)?;
    Ok(ops)
}
fn display(m: &Value, files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    if let Some(author) = m.get("author") {
        let text = author.as_str().ok_or(DECL)?;
        require(!text.trim().is_empty()&&text.trim().chars().count()<=80&&!text.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),DECL)?
    }
    if m.get("url").is_some() {
        let (owner, repo) = string(m, "url")
            .strip_prefix("https://github.com/")
            .and_then(|s| s.split_once('/'))
            .ok_or(DECL)?;
        require(
            (1..=39).contains(&owner.len())
                && !owner.contains("--")
                && !owner.starts_with('-')
                && !owner.ends_with('-')
                && owner
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && (1..=100).contains(&repo.len())
                && !matches!(repo, "." | "..")
                && repo
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
            DECL,
        )?
    }
    let mut display = BTreeSet::new();
    let mut total = 0;
    if let Some(r) = m.get("readme") {
        require(
            shape(r, "default", "en zh") && r["default"] == "README.md",
            DECL,
        )?;
        for name in r.as_object().unwrap().values() {
            let name = name.as_str().ok_or(DECL)?;
            let bytes = files.get(name).ok_or(DECL)?;
            require(
                display.insert(name)
                    && name.ends_with(".md")
                    && (1..=65536).contains(&bytes.len())
                    && std::str::from_utf8(bytes).is_ok()
                    && !bytes.contains(&0),
                DECL,
            )?;
            total += bytes.len()
        }
    }
    for (key, limit) in [("appIcon", 256 << 10), ("preview", 768 << 10)] {
        if let Some(name) = m.get(key) {
            let name = name.as_str().ok_or(DECL)?;
            let file = files.get(name).ok_or(DECL)?;
            require(
                display.insert(name)
                    && (1..=limit).contains(&file.len())
                    && match name.rsplit('.').next() {
                        Some("png") => file.starts_with(b"\x89PNG\r\n\x1a\n") && file.len() > 24,
                        Some("webp") => {
                            file.starts_with(b"RIFF") && file.get(8..12) == Some(b"WEBP")
                        }
                        Some("jpg" | "jpeg") => {
                            key == "preview" && file.starts_with(&[255, 216, 255])
                        }
                        Some("svg") => key == "appIcon" && safe_svg(file),
                        _ => false,
                    },
                PACKAGE,
            )?;
            total += file.len();
        }
    }
    require(total <= 1 << 20, DECL)?;
    if m["runtime"] != "static" {
        return require(m.get("appearance").is_none(), DECL);
    }
    let a = &m["appearance"];
    let resources = strings(&a["resources"], m["files"].as_object().ok_or(DECL)?.len())?;
    let icons = a["icons"].as_object().ok_or(DECL)?;
    require(
        !resources.is_empty()
            && resources.len() + display.len() == m["files"].as_object().ok_or(DECL)?.len(),
        DECL,
    )?;
    if !a["entry"].is_null() {
        let key = string(a, "entry");
        require(
            key.ends_with(".css") && resources.iter().any(|v| v == key),
            DECL,
        )?
    } else {
        require(!icons.is_empty(), DECL)?
    }
    for name in &resources {
        require(
            !display.contains(name.as_str())
                && m["files"].get(name).is_some()
                && match name.rsplit('.').next() {
                    Some("css" | "woff2") => !a["entry"].is_null(),
                    Some("svg") => files.get(name).is_none_or(|bytes| safe_svg(bytes)),
                    Some("png" | "jpg" | "jpeg" | "webp") => true,
                    _ => false,
                },
            DECL,
        )?
    }
    let declared = resources.into_iter().collect::<BTreeSet<_>>();
    for (k, name) in icons {
        require(
            plugin_key(k)
                && k.len() <= 64
                && name.as_str().is_some_and(|r| {
                    declared.contains(r) && !r.ends_with(".css") && !r.ends_with(".woff2")
                }),
            DECL,
        )?;
    }
    Ok(())
}

#[test]
fn theme_directory_is_limited_by_declared_files() -> Result<()> {
    let mut manifest = json!({"runtime":"static","files":{},"appearance":{"entry":"style.css","icons":{},"resources":["style.css"]}});
    manifest["files"]["style.css"] = json!({});
    for i in 0..257 {
        let name = format!("icons/{i}.png");
        manifest["files"][&name] = json!({});
        manifest["appearance"]["resources"]
            .as_array_mut()
            .unwrap()
            .push(json!(name));
        manifest["appearance"]["icons"][format!("icon-{i}")] = json!(name);
    }
    display(&manifest, &BTreeMap::new())?;
    manifest["appearance"]["icons"]["unlisted"] = json!("extra.png");
    assert!(display(&manifest, &BTreeMap::new()).is_err());
    println!("THEME_DIRECTORY resources=258 icons=257 undeclared=rejected");
    Ok(())
}
fn safe_svg(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(|s| {
        let source = s.to_lowercase();
        source.contains("<svg")
            && ![
                "<!",
                "<script",
                "foreignobject",
                "javascript:",
                "href=",
                "onload",
                "onerror",
            ]
            .iter()
            .any(|v| source.contains(v))
    })
}
fn views(m: &Value, ops: &BTreeMap<String, Operation>) -> Result<()> {
    let views = array(m, "views");
    require(
        if views.is_empty() {
            m["defaultViewKey"].is_null()
        } else {
            views.iter().any(|v| v["key"] == m["defaultViewKey"])
        },
        DECL,
    )?;
    for v in views {
        require(v["kind"] == "component", UNSUP)?;
        require(
            shape(
                v,
                "key kind title preferredWidth preferredHeight maxInstances role hosts iconKey",
                "menus operations environments bento targetViewKey entitySourceKey minWidth minHeight",
            ) && names(&v["title"])
                && instance(&v["maxInstances"])
                && plugin_key(string(v, "iconKey"))
                && string(v, "iconKey").len() <= 64
                && ["preferredHeight", "preferredWidth"]
                    .iter()
                    .all(|k| v[k].as_f64().is_some_and(preferences::valid_panel_fraction))
                && ["minWidth", "minHeight"].iter().all(|k| {
                    v.get(k)
                        .is_none_or(|n| matches!(n.as_u64(), Some(1..=16_384)))
                }),
            DECL,
        )?;
        env(v)?;
        let hosts = strings(&v["hosts"], 2)?;
        let primary = v["role"] == "primary";
        require(
            !hosts.is_empty()
                && hosts.iter().all(|h| {
                    h == "desktopCanvas"
                        || if primary {
                            h == "mobilePage"
                        } else {
                            h == "mobileBento"
                        }
                })
                && if primary {
                    v.get("targetViewKey").is_none()
                        && v.get("bento").is_none()
                        && v.get("entitySourceKey").is_none()
                } else {
                    v["role"] == "secondary"
                        && views
                            .iter()
                            .any(|t| t["role"] == "primary" && t["key"] == v["targetViewKey"])
                        && v.get("bento").is_some() == hosts.iter().any(|h| h == "mobileBento")
                },
            DECL,
        )?;
        if let Some(list) = v.get("operations") {
            require(
                strings(list, 128)?.iter().all(|op| ops.contains_key(op)),
                DECL,
            )?
        }
        if v.get("menus").is_some() {
            unique(v, "menus", 32)?
        }
        if v.get("menus").is_some() {
            unique(v, "menus", 32)?
        }
        for menu in array(v, "menus") {
            require(
                shape(menu, "key title operationKey", "group")
                    && names(&menu["title"])
                    && ops.contains_key(string(menu, "operationKey"))
                    && menu
                        .get("group")
                        .is_none_or(|_| plugin_key(string(menu, "group"))),
                DECL,
            )?
        }
    }
    semantic_intents(m)?;
    if m.get("entitySources").is_some() {
        unique(m, "entitySources", 8)?
    }
    if let Some(v) = m.get("entitySourceIntents") {
        require(strings(v, 16)?.iter().all(|i| plugin_key(i)), DECL)?
    }
    for s in array(m, "entitySources") {
        let b = &s["binding"];
        let intents = s
            .get("intents")
            .map(|values| strings(values, 8))
            .transpose()?
            .unwrap_or_default();
        let count = intents.len() + semantic_intents(s)?;
        require(
            shape(
                s,
                "key name binding",
                "intents semanticIntents describeOperation open",
            ) && names(&s["name"])
                && (1..=8).contains(&count)
                && intents.iter().all(|i| plugin_key(i)),
            DECL,
        )?;
        match string(b, "kind") {
            "files" => {
                let entries = strings(&b["extensions"], 8)?;
                require(
                    shape(b, "kind extensions", "")
                        && !entries.is_empty()
                        && entries.iter().all(|e| {
                            plugin_key(e)
                                && e.len() <= 16
                                && e.bytes().all(|b| b.is_ascii_alphanumeric())
                        }),
                    DECL,
                )?
            }
            "records" => require(
                shape(b, "kind typeKey", "")
                    && plugin_key(string(b, "typeKey"))
                    && string(b, "typeKey").len() <= 126,
                DECL,
            )?,
            _ => return Err(DECL),
        }
        if s.get("describeOperation").is_some() {
            require(
                ops.get(string(s, "describeOperation"))
                    .is_some_and(|o| o.descriptor.domain_operation_key == "read"),
                DECL,
            )?
        }
        if let Some(o) = s.get("open") {
            require(
                shape(o, "viewKey operationKey", "focus")
                    && views.iter().any(|v| v["key"] == o["viewKey"])
                    && ops.get(string(o, "operationKey")).is_some_and(|op| {
                        op.descriptor.domain_operation_key
                            == if o["focus"] == true { "read" } else { "write" }
                    }),
                DECL,
            )?
        }
    }
    Ok(())
}
