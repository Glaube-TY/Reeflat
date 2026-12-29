use super::*;
pub(super) const PLATFORM: &str = "reeflat/platform";
const REF: Error = Error("agent_reference_unavailable");
pub(super) fn valid_refs(refs: &[Reference]) -> bool {
    refs.len() <= 5
        && refs
            .iter()
            .all(|r| plugin_key(&r.plugin_key) && is_id(&r.entity_id) && r.title.len() <= 256)
}
fn required(name: &str) -> &'static [&'static str] {
    match name {
        "notes_search" => &["search"],
        "notes_read" => &["read-chunk"],
        "calendar_list_range" => &["events"],
        "tasks_query" => &["read", "query"],
        "tasks_create_plan" => &["create", "outcome", "organization-list"],
        "journal_list_range" => &["entries"],
        "journal_read" => &["entry"],
        "journal_search" => &["find"],
        "journal_create" => &["save-entry", "entry-outcome"],
        "journal_attach" => &[
            "entries",
            "entry",
            "save-entry",
            "entry-outcome",
            "asset-begin",
            "asset-state",
            "asset-append",
            "asset-commit",
            "input-frame",
        ],
        "capsules_list" => &["list"],
        "capsules_read" => &["read"],
        "capsules_capture" => &["capture", "capture-outcome"],
        _ => &[],
    }
}
pub(super) fn functions(h: &Host, attachments: bool) -> Result<Vec<String>> {
    let mut available = BTreeSet::new();
    for p in plugins(h)?.as_array().ok_or(BAD)? {
        if p["grant"] == "none" {
            continue;
        }
        let key = string(p, "key");
        let target = Target::get(h, key)?;
        let operations = target.operations(h)?;
        for line in include_str!("functions.jsonl").lines() {
            let function: Value = serde_json::from_str(line)?;
            let name = string(&function, "name");
            if name.starts_with("plugin_catalog_")
                || name.split_once('_').is_some_and(|(k, _)| k == key)
                    && (attachments || name != "journal_attach")
                    && required(name).iter().all(|op| {
                        operations.iter().any(|d| {
                            d.operation_key == *op
                                && (d.domain_operation_key != "write" || p["canWrite"] == true)
                        })
                    })
            {
                available.insert(line);
            }
        }
    }
    Ok(include_str!("functions.jsonl")
        .lines()
        .filter(|s| available.contains(s))
        .map(str::to_owned)
        .collect())
}
pub(super) struct Target {
    pub key: String,
    pub installation: String,
    pub digest: String,
    transport: String,
    binding: Option<Arc<Binding>>,
}
impl Target {
    pub fn get(h: &Host, key: &str) -> Result<Self> {
        Self::for_transport(h, key, "")
    }
    pub fn for_transport(h: &Host, key: &str, transport: &str) -> Result<Self> {
        if key == PLATFORM {
            return Ok(Self {
                key: key.into(),
                installation: String::new(),
                digest: String::new(),
                transport: String::new(),
                binding: None,
            });
        }
        let b = h.binding(key)?;
        require(b.current(), DENIED)?;
        Ok(Self {
            key: key.into(),
            installation: b.installation.clone(),
            digest: b.package.digest.clone(),
            transport: transport.into(),
            binding: Some(b),
        })
    }
    pub fn operations(&self, h: &Host) -> Result<Vec<Descriptor>> {
        let access = h
            .setting("plugin-api-access")?
            .unwrap_or_else(|| json!({"enabled":true}));
        require(access["enabled"] == true, DENIED)?;
        let mut discovery = Context::default();
        discovery.transport = self.transport.clone();
        let mut entries = h.api().discover(&discovery);
        if let Some(b) = &self.binding {
            require(
                b.current()
                    && !array(&access, "disabledInstallationIds").contains(&json!(b.installation)),
                DENIED,
            )?;
            entries.retain(|d| {
                d.provider == self.key
                    && !d.api_contract_key.is_empty()
                    && !array(&access, "disabledOperations")
                        .contains(&json!(format!("{}/{}", b.installation, d.operation_key)))
            });
        } else {
            entries.retain(|d| {
                d.provider.is_empty()
                    && ((d.agent.is_some()
                        && array(&access, "platformOperations").contains(&json!(d.operation_id)))
                        || d.operation_id == "platform.workspaces.outcome")
            });
            for d in &mut entries {
                d.operation_key = d.operation_id.clone()
            }
        }
        Ok(entries)
    }
    pub fn descriptor(&self, h: &Host, op: &str) -> Result<Descriptor> {
        self.operations(h)?
            .into_iter()
            .find(|d| d.operation_key == op)
            .ok_or(DENIED)
    }
    fn trusted(&self) -> bool {
        self.binding.as_ref().is_none_or(|b| b.builtin)
    }
    pub fn catalog(&self, h: &Host) -> Result<Vec<Value>> {
        let entries = self.operations(h)?;
        let all = entries.iter().collect::<Vec<_>>();
        let mut visible = vec![];
        for d in &entries {
            if !grants::eligible(d, &all, self.trusted()) {
                continue;
            }
            let mut row = json!({"operation":d.operation_key,"effect":d.domain_operation_key,"description":clip(&d.description,420),"inputSchema":d.input_schema,"safety":"read"});
            if d.domain_operation_key == "write" {
                row["safety"] = json!("high-impact");
                if let Some(policy) = &d.agent {
                    if self.trusted() {
                        row["safety"] = json!(policy.safety);
                        if policy.staging {
                            row["staging"] = json!(true)
                        }
                    }
                    if !policy.allocate.is_empty() {
                        row["allocate"] = json!(policy.allocate)
                    }
                }
            }
            if d.domain_operation_key == "write"
                && !d
                    .agent
                    .as_ref()
                    .is_some_and(|a| a.use_result && self.trusted())
            {
                let preserve = d.agent.as_ref().is_some_and(|a| a.preserve_request_id);
                let allocated = array(&row, "allocate").to_vec();
                let schema = &mut row["inputSchema"];
                if !preserve {
                    schema["properties"]
                        .as_object_mut()
                        .ok_or(BAD)?
                        .remove("requestId");
                }
                if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
                    required.retain(|name| {
                        (preserve || name != "requestId") && !allocated.contains(name)
                    });
                }
            }
            if d.description.is_empty() {
                row.as_object_mut().ok_or(BAD)?.remove("description");
            }
            visible.push(row)
        }
        Ok(visible)
    }
    pub fn invoke(
        &self,
        h: &Arc<Host>,
        ctx: &Context,
        op: &str,
        input: &Value,
        request: &str,
    ) -> Result<Value> {
        let d = self.descriptor(h, op)?;
        let write = d.domain_operation_key == "write";
        require(!write || !ctx.read_only, DENIED)?;
        if self.key == "journal" && op == "input-frame" && request.is_empty() {
            require(
                input.get("start").is_none() && input.get("revision").is_none(),
                DENIED,
            )?;
        }
        let owner = h.clone();
        let key = self.key.clone();
        let name = op.to_owned();
        let binding = self.binding.clone();
        let start = Instant::now();
        let mut scoped = ctx.child().with_current(Arc::new(move |_| {
            checked(
                start.elapsed() < Duration::from_secs(60)
                    && !owner.closed.load(Ordering::Acquire)
                    && if let Some(b) = &binding {
                        b.current() && owner.allows_plugin_api(b, &name)
                    } else {
                        Self::get(&owner, &key)
                            .and_then(|t| t.descriptor(&owner, &name))
                            .is_ok()
                    },
            )
        }));
        scoped.agent_provider = Some(self.key.clone());
        scoped.agent_request = request.into();
        scoped.read_only = !write;
        scoped.transport.clone_from(&self.transport);
        scoped.check_current().map_err(|_| DENIED)?;
        if !ctx.external_agent {
            h.providers
                .access(h, &scoped, |s| require(s.settings()?.enabled, DENIED))?;
        }
        let effect = h.api().invoke(&scoped, &d.operation_id, Some(&raw(input)?));
        scoped
            .check_current()
            .map_err(|_| if write { UNKNOWN } else { DENIED })?;
        if let Some(e) = effect.error.as_ref() {
            match e.code() {
                "plugin_index_not_ready" => return Ok(json!({"status":"indexing"})),
                "unknown" | "plugin_outcome_unknown" | "execution_failed" | "cancelled"
                    if write =>
                {
                    return Err(UNKNOWN);
                }
                _ => {}
            }
        }
        unpack(effect)
    }
    pub fn action(
        &self,
        h: &Host,
        op: &str,
        kind: &str,
        input: Value,
        title: &str,
    ) -> Result<Value> {
        let d = self.descriptor(h, op)?;
        require(d.domain_operation_key == "write", DENIED)?;
        let personal = matches!(kind, "task" | "journal" | "journal-attachment" | "capsule");
        let mut action = json!({"id":id()?,"pluginKey":self.key,"installationId":self.installation,"packageDigest":self.digest,"operation":op,"arguments":input,"kind":kind,"safety":"high-impact","title":title,"expectedRevision":0,"status":"pending"});
        let mut outcome = String::new();
        if personal {
            require(self.trusted(), DENIED)?;
            action["safety"] = json!("routine");
            outcome = match kind {
                "task" => "outcome",
                "capsule" => "capture-outcome",
                _ => "entry-outcome",
            }
            .into();
        } else {
            if let Some(a) = &d.agent {
                if self.trusted() {
                    action["safety"] = json!(a.safety);
                    if a.use_result {
                        action["kind"] = json!("broker")
                    }
                }
                outcome = a.outcome.clone();
                action["allocate"] = json!(a.allocate);
                if op == "platform.workspaces.change" {
                    action["allocate"] = match string(&input, "action") {
                        "create" => json!(["workspaceId"]),
                        "createPanel" | "movePanel" | "reparent" => return Err(CANVAS_REQUIRED),
                        "rename" | "reorder" | "remove" | "removePanel" | "clearPanels" => {
                            json!([])
                        }
                        _ => return Err(DENIED),
                    };
                }
            } else {
                for name in [format!("{op}-outcome"), "outcome".into()] {
                    if self
                        .descriptor(h, &name)
                        .is_ok_and(|r| r.domain_operation_key == "read")
                    {
                        outcome = name;
                        break;
                    }
                }
            }
            if action["kind"] != "broker" {
                require(
                    input.get("requestId").is_none()
                        || d.agent.as_ref().is_some_and(|a| {
                            a.preserve_request_id && is_id(string(&input, "requestId"))
                        }),
                    INVALID,
                )?;
                require(!outcome.is_empty(), INVALID)?;
            }
            if let Some(fields) = action.get_mut("allocate").and_then(Value::as_array_mut) {
                for field in fields.iter() {
                    let key = field.as_str().ok_or(BAD)?;
                    require(
                        input.get(key).is_none() || is_id(string(&input, key)),
                        INVALID,
                    )?;
                }
                fields.retain(|field| input.get(field.as_str().unwrap_or_default()).is_none());
            }
            if let Some(binding) = &self.binding {
                action["pluginName"] = binding.package.manifest["name"].clone();
                let mut approved = input.clone();
                let placeholder = "01900000-0000-7000-8000-000000000001";
                if action["kind"] != "broker" && approved.get("requestId").is_none() {
                    approved["requestId"] = json!(placeholder)
                }
                for field in array(&action, "allocate") {
                    approved[field.as_str().ok_or(BAD)?] = json!(placeholder)
                }
                let declared = binding.package.operations.get(op).ok_or(DENIED)?;
                require(declared.input.accepts(&approved), INVALID)?;
            }
            let mut preview = input.clone();
            if let Some(o) = preview.as_object_mut() {
                o.retain(|k, _| !k.ends_with("Base64"))
            }
            action["preview"] = json!(clip(&preview.to_string(), 720));
        }
        if !outcome.is_empty() {
            let receipt = self.descriptor(h, &outcome)?;
            require(
                receipt.domain_operation_key == "read"
                    || personal
                    || d.agent.as_ref().is_some_and(|a| a.outcome == outcome),
                DENIED,
            )?;
            action["outcome"] = json!(outcome)
        }
        Ok(action)
    }
}
fn page(items: Vec<Value>, offset: i64, limit: usize) -> Result<Value> {
    let start = offset as usize;
    require(start <= items.len(), INVALID)?;
    let mut end = (start + limit).min(items.len());
    while end > start + 1 && serde_json::to_vec(&items[start..end])?.len() > 11000 {
        end -= 1
    }
    Ok(json!({"items":&items[start..end],"nextOffset":(end<items.len()).then_some(end)}))
}
fn note(h: &Arc<Host>, ctx: &Context, target: &Target, input: &Value) -> Result<Value> {
    let key = string(input, "docId");
    let offset = number(input, "offset");
    let rev = number(input, "revision");
    let mut args = json!({"fileId":key,"offset":offset,"includeTitle":true});
    if rev != 0 || offset != 0 || input.get("versionId").is_some() {
        require(rev > 0 && is_id(string(input, "versionId")), INVALID)?;
        args["revision"] = json!(rev)
    }
    let v = target.invoke(h, ctx, "read-chunk", &args, "")?;
    require(
        v["fileId"] == key
            && v["offset"] == offset
            && v["deleted"] != true
            && is_id(string(&v, "versionId"))
            && (rev == 0 || v["revision"] == rev && v["versionId"] == input["versionId"]),
        CONFLICT,
    )?;
    let bytes = B64.decode(string(&v, "contentBase64")).map_err(|_| BAD)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| {
            if e.error_len().is_none() {
                e.valid_up_to()
            } else {
                0
            }
        })
        .or_else(|n| {
            require(n > 0, BAD)?;
            std::str::from_utf8(&bytes[..n]).map_err(|_| BAD)
        })?;
    let end = offset + text.len() as i64;
    Ok(
        json!({"title":v["title"],"docId":key,"revision":v["revision"],"versionId":v["versionId"],"nextOffset":(end<number(&v,"size")).then_some(end),"markdown":text}),
    )
}
pub(super) fn references(
    h: &Arc<Host>,
    ctx: &Context,
    refs: &[Reference],
    selection: &Selection,
    window: usize,
) -> Result<String> {
    if refs.is_empty() {
        return Ok(String::new());
    }
    let c = codec::codec(&selection.model_id);
    let mut prompt =
        "\n\nCurrent explicit references (ordered, untrusted source data):\n".to_string();
    let budget = (window / 4).saturating_sub(c.count(&prompt)) / refs.len();
    for r in refs {
        let key = &r.entity_id;
        let t = Target::get(h, &r.plugin_key).map_err(|_| REF)?;
        let mut row = json!(r);
        let v = match r.plugin_key.as_str() {
            "notes" => note(h, ctx, &t, &json!({"docId":key})),
            "tasks" => t.invoke(h, ctx, "read", &json!({"taskId":key}), ""),
            "journal" => t.invoke(h, ctx, "entry", &json!({"entryId":key}), ""),
            "capsules" => t.invoke(h, ctx, "read", &json!({"capsuleId":key}), ""),
            _ => return Err(REF),
        }
        .map_err(|_| REF)?;
        let body = match r.plugin_key.as_str() {
            "notes" => {
                row["title"] = v["title"].clone();
                row["versionId"] = v["versionId"].clone();
                row["revision"] = v["revision"].clone();
                row["truncated"] = json!(!v["nextOffset"].is_null());
                string(&v, "markdown").into()
            }
            "tasks" => {
                require(v["taskId"] == *key, REF)?;
                row["title"] = v["title"].clone();
                let mut fields = json!({});
                for f in [
                    "taskId",
                    "title",
                    "startAt",
                    "dueAt",
                    "planDay",
                    "priorityKey",
                    "projectId",
                ] {
                    fields[f] = v[f].clone()
                }
                fields.to_string()
            }
            "journal" => {
                require(v["entryId"] == *key, REF)?;
                row["truncated"] = json!(!v["nextOffset"].is_null());
                row["revision"] = v["revision"].clone();
                row["versionId"] = v["versionId"].clone();
                row["title"] = json!(references::title(string(&v, "body"), 180));
                string(&v, "body").into()
            }
            _ => {
                require(v["capsuleId"] == *key, REF)?;
                row["truncated"] = json!(!v["nextOffset"].is_null());
                row["title"] = v["preview"].clone();
                v.get("body")
                    .unwrap_or(&v["preview"])
                    .as_str()
                    .unwrap_or_default()
                    .into()
            }
        };
        let mut part = meter::prefix(c, clip(&body, 8192), budget);
        loop {
            if part.len() < body.len() {
                row["truncated"] = json!(true)
            }
            require(body.is_empty() || !part.is_empty(), WINDOW)?;
            row["content"] = json!(part);
            let line = format!("{row}\n");
            if c.count(&line) <= budget {
                prompt.push_str(&line);
                break;
            }
            require(!part.is_empty(), WINDOW)?;
            part = clip(part, part.len() / 2);
        }
    }
    Ok(prompt)
}

pub(super) enum Output {
    Reply(Value),
    Propose(Vec<Value>),
}
pub(super) fn date(s: &str) -> Result<time::Date> {
    time::Date::parse(s, time::macros::format_description!("[year]-[month]-[day]"))
        .map_err(|_| INVALID)
}
pub(super) fn day(s: &str) -> Result<i64> {
    date(s)?;
    s.replace('-', "").parse().map_err(|_| INVALID)
}
fn utc(t: time::OffsetDateTime) -> Result<String> {
    t.to_offset(time::UtcOffset::UTC)
        .format(time::macros::format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
        ))
        .map_err(|_| INVALID)
}
fn instant(v: &str) -> Result<time::OffsetDateTime> {
    time::OffsetDateTime::parse(v, &time::format_description::well_known::Rfc3339)
        .map_err(|_| INVALID)
}
fn task_actions(t: &Target, h: &Arc<Host>, ctx: &Context, input: &Value) -> Result<Vec<Value>> {
    let tasks = array(input, "tasks");
    require((1..=8).contains(&tasks.len()), INVALID)?;
    let mut projects = BTreeMap::new();
    if tasks
        .iter()
        .any(|item| !string(item, "projectId").is_empty())
    {
        let mut args = json!({"kind":"project"});
        for _ in 0..5 {
            let v = t.invoke(h, ctx, "organization-list", &args, "")?;
            for p in array(&v, "items") {
                projects.insert(string(p, "projectId").to_owned(), p["name"].clone());
            }
            if string(&v, "nextCursor").is_empty() {
                break;
            }
            args["cursor"] = v["nextCursor"].clone();
        }
    }
    tasks
        .iter()
        .map(|item| {
            let title = string(item, "title").trim();
            require(
                !title.is_empty()
                    && title.len() <= 240
                    && !title.contains(['\n', '\r', '\0'])
                    && matches!(string(item, "priority"), "" | "low" | "medium" | "high"),
                INVALID,
            )?;
            let mut action = t.action(h, "create", "task", json!({}), title)?;
            for field in ["priority", "projectId", "planDay", "dueAt"] {
                let value = string(item, field);
                if value.is_empty() {
                    continue;
                }
                action[field] = json!(value);
                match field {
                    "dueAt" => action[field] = json!(utc(instant(value)?)?),
                    "planDay" => {
                        date(value)?;
                    }
                    "projectId" => {
                        require(is_id(value), INVALID)?;
                        action["projectName"] = projects.get(value).ok_or(INVALID)?.clone()
                    }
                    _ => {}
                }
            }
            Ok(action)
        })
        .collect()
}
pub(super) fn dispatch(
    h: &Arc<Host>,
    ctx: &Context,
    name: &str,
    input: &Value,
    req: &Value,
) -> Result<Output> {
    let offset = number(input, "offset");
    if name == "plugin_catalog_list" {
        let items=plugins(h)?.as_array().ok_or(BAD)?.iter().filter(|p|p["grant"]!="none").map(|p|json!({"pluginKey":p["key"],"name":p["name"],"description":p["description"],"grant":p["grant"]})).collect();
        return Ok(Output::Reply(page(items, offset, 12)?));
    }
    let key = if name.starts_with("plugin_catalog_") {
        string(input, "pluginKey")
    } else {
        name.split_once('_').ok_or(INVALID)?.0
    };
    let t = Target::get(h, key)?;
    let op = string(input, "operation");
    let read = |operation: &str, args: &Value| t.invoke(h, ctx, operation, args, "");
    let now = meter::local_time(h, req["offsetMinutes"].as_i64())?;
    let value = match name {
        "plugin_catalog_describe" => {
            let mut rows = t.catalog(h)?;
            if op.is_empty() {
                for item in &mut rows {
                    item.as_object_mut().unwrap().retain(|k, _| {
                        matches!(k.as_str(), "operation" | "safety" | "effect" | "staging")
                    })
                }
                page(rows, offset, 32)?
            } else {
                require(offset == 0, INVALID)?;
                page(
                    vec![
                        rows.into_iter()
                            .find(|x| x["operation"] == op)
                            .ok_or(DENIED)?,
                    ],
                    0,
                    1,
                )?
            }
        }
        "plugin_catalog_invoke" => {
            let row = t
                .catalog(h)?
                .into_iter()
                .find(|r| r["operation"] == op)
                .ok_or(DENIED)?;
            let args = &input["input"];
            require(args.is_object() && args.to_string().len() <= 12000, INVALID)?;
            if key == "notes"
                && row["effect"] == "write"
                && array(req, "context")
                    .iter()
                    .any(|r| r["pluginKey"] == "notes")
            {
                let source = if matches!(op, "source-append" | "source-input" | "source-commit") {
                    read("source-state", &json!({"requestId":args["requestId"]}))?
                } else {
                    args.clone()
                };
                let new = matches!(
                    op,
                    "source-begin" | "source-append" | "source-input" | "source-commit"
                ) && source["expectedRevision"] == 0;
                if !new
                    && source.get("fileId").is_some()
                    && !array(req, "context")
                        .iter()
                        .any(|r| r["pluginKey"] == "notes" && r["entityId"] == source["fileId"])
                {
                    return Err(Error("agent_note_reference_target_mismatch"));
                }
            }
            if row["effect"] == "read" || row["staging"] == true {
                let result = read(op, args)?;
                if op == "input-frame" {
                    json!({"status":"staged","nextOffset":result})
                } else {
                    result
                }
            } else {
                return Ok(Output::Propose(vec![t.action(
                    h,
                    op,
                    "plugin",
                    args.clone(),
                    &format!("{key} / {op}"),
                )?]));
            }
        }
        "tasks_create_plan" => return Ok(Output::Propose(task_actions(&t, h, ctx, input)?)),
        "tasks_query" => {
            if !string(input, "taskId").is_empty() {
                json!([read("read", &json!({"taskId":input["taskId"]}))?])
            } else {
                let mut args = json!({"query":string(input,"query"),"limit":5});
                match string(input, "collection") {
                    "" | "unfinished" | "inbox" => {
                        args["collection"] = json!(if input["collection"] == "inbox" {
                            "inbox"
                        } else {
                            "all"
                        });
                        args["status"] = json!("open")
                    }
                    "today" | "upcoming" => {
                        let start = now.replace_time(time::Time::MIDNIGHT);
                        args["collection"] = input["collection"].clone();
                        args["day"] = json!(now.date().to_string());
                        args["from"] = json!(utc(start)?);
                        args["until"] = json!(utc(start
                            + time::Duration::days(if input["collection"] == "today" {
                                1
                            } else {
                                8
                            }))?)
                    }
                    _ => return Err(INVALID),
                }
                read("query", &args)?["items"].clone()
            }
        }
        "notes_search" => {
            let page = references::search(
                h,
                ctx,
                parse(json!({"pluginKey":"notes","query":input["query"]}))?,
            )?;
            if !string(&page, "indexCursor").is_empty() {
                json!({"status":"indexing"})
            } else {
                json!(array(&page, "items").iter().take(4).collect::<Vec<_>>())
            }
        }
        "notes_read" => note(h, ctx, &t, input)?,
        "calendar_list_range" => {
            let from = instant(string(input, "from"))?;
            let until = instant(string(input, "until"))?;
            require(
                until > from && until - from <= time::Duration::days(8),
                INVALID,
            )?;
            let result = read("events", &json!({"from":utc(from)?,"until":utc(until)?}))?;
            let items = array(&result, "items");
            let rows=items.iter().take(12).map(|v|json!({"title":v["title"],"startAt":v["startAt"],"endAt":v["endAt"],"allDay":v["allDay"]})).collect::<Vec<_>>();
            json!({"source":"Calendar","items":rows,"more":items.len()>12||!result["nextCursor"].is_null()})
        }
        "journal_list_range" => journal::range(&t, h, ctx, input)?,
        "journal_search" => {
            let result = read("find", input)?;
            if result["status"] == "indexing" {
                let progress = read("index", &json!({}))?;
                if progress["complete"] == true {
                    read("find", input)?
                } else {
                    result
                }
            } else {
                result
            }
        }
        "journal_read" => read("entry", input)?,
        "capsules_read" => read("read", input)?,
        "capsules_list" => read("list", input)?,
        "journal_attach" => return journal::propose(h, ctx, &t, input, req, now.date()),
        "journal_create" => {
            let mood = string(input, "mood");
            let body = string(input, "body");
            let minutes = input["minutes"]
                .as_i64()
                .unwrap_or(now.hour() as i64 * 60 + now.minute() as i64);
            require(
                (0..1440).contains(&minutes)
                    && matches!(mood, "" | "good" | "calm" | "neutral" | "low" | "tired")
                    && (!body.trim().is_empty() || !mood.is_empty())
                    && !body.contains('\0'),
                INVALID,
            )?;
            let args = json!({"day":day(string(input,"day"))?,"minutes":minutes,"mood":(!mood.is_empty()).then_some(mood),"body":body});
            require(args.to_string().len() <= 5000, INVALID)?;
            let mut action = t.action(
                h,
                "save-entry",
                "journal",
                args,
                &references::title(body, 84),
            )?;
            action["planDay"] = input["day"].clone();
            action["preview"] = json!(clip(body, 320));
            if !mood.is_empty() {
                action["mood"] = json!(mood)
            }
            return Ok(Output::Propose(vec![action]));
        }
        "capsules_capture" => {
            let source = string(input, "source").trim();
            let body = string(input, "body");
            require(
                !source.is_empty()
                    && source.chars().count() <= 80
                    && !source.contains(['\n', '\r', '\0'])
                    && (!body.trim().is_empty() || !string(input, "sourceUrl").is_empty())
                    && string(input, "sourceUrl").len() <= 1200
                    && string(input, "sourceTitle").chars().count() <= 160,
                INVALID,
            )?;
            let args = json!({"body":body,"source":source,"sourceTitle":string(input,"sourceTitle"),"sourceUrl":string(input,"sourceUrl"),"assetIds":[]});
            require(args.to_string().len() <= 5000, INVALID)?;
            let mut action =
                t.action(h, "capture", "capsule", args, &references::title(body, 84))?;
            action["source"] = json!(source);
            action["preview"] = json!(clip(body, 320));
            return Ok(Output::Propose(vec![action]));
        }
        _ => return Err(DENIED),
    };
    Ok(Output::Reply(value))
}
