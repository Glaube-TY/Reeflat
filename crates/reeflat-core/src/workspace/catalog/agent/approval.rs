use super::*;
use tools::Target;
pub(super) fn unresolved(plan: &Value) -> bool {
    matches!(string(plan, "status"), "pending" | "working" | "unknown")
}
pub(super) fn public(mut plan: Value) -> Value {
    for action in plan["actions"].as_array_mut().unwrap() {
        action.as_object_mut().unwrap().retain(|k, _| {
            !matches!(
                k.as_str(),
                "arguments"
                    | "allocate"
                    | "allocated"
                    | "packageDigest"
                    | "inputFingerprint"
                    | "callId"
            )
        })
    }
    plan
}
pub(super) fn receipt(plan: &Value) -> Value {
    let actions = array(plan, "actions")
        .iter()
        .map(|action| {
            let result = action
                .get("result")
                .map(Value::to_string)
                .unwrap_or_default();
            json!({
                "title": string(action, "title"), "status": action["status"],
                "code": string(action, "code"), "entityId": string(action, "entityId"),
                "result": clip(&result, 1000)
            })
        })
        .collect::<Vec<_>>();
    json!({"status":plan["status"],"actions":actions})
}
fn identity(a: &Value) -> String {
    let mut fields = vec![
        "kind",
        "pluginKey",
        "installationId",
        "operation",
        "outcome",
        "arguments",
    ];
    if !matches!(string(a, "kind"), "broker" | "plugin") {
        fields.extend([
            "title",
            "planDay",
            "dueAt",
            "priority",
            "projectId",
            "mood",
            "source",
            "expectedRevision",
        ])
    }
    digest(json!(fields.iter().map(|k| &a[*k]).collect::<Vec<_>>()).to_string())
}
pub(super) fn previous(h: &Host, run: &Run, items: &[Value]) -> Result<Option<Value>> {
    let plans = h
        .providers
        .access(h, &Context::default(), |s| s.run_plans(&run.sid, &run.key))?;
    let mut matched = vec![];
    for item in items {
        let key = identity(item);
        for p in plans.iter().filter(|p| p["runId"] == run.key) {
            if let Some(a) = array(p, "actions").iter().find(|a| {
                a["status"] != "skipped" && a["requestId"].is_string() && identity(a) == key
            }) {
                require(!unresolved(p), PENDING)?;
                target(h, a, "")?;
                matched.push(a);
                break;
            }
        }
    }
    if matched.is_empty() {
        return Ok(None);
    }
    let mut prior = json!({"actions":matched});
    finish(&mut prior);
    let reply = receipt(&prior);
    Ok(Some(if matched.len() == items.len() {
        reply
    } else {
        json!({"status":"partial","receipt":reply.to_string(),"detail":"Through their original receipts, the matching actions are already recorded. Submit only new actions."})
    }))
}
pub(super) fn fingerprint(plan: &Value) -> String {
    let mut immutable = plan.clone();
    let fields = immutable.as_object_mut().unwrap();
    fields.remove("status");
    fields.remove("fingerprint");
    for a in immutable["actions"].as_array_mut().unwrap() {
        a.as_object_mut().unwrap().retain(|k, _| {
            !matches!(
                k.as_str(),
                "allocated"
                    | "inputFingerprint"
                    | "requestId"
                    | "entityId"
                    | "materialId"
                    | "sortKey"
                    | "status"
                    | "code"
                    | "result"
                    | "revision"
            )
        })
    }
    digest(immutable.to_string())
}
fn arguments(a: &Value) -> Value {
    let mut v = a["arguments"].clone();
    if let Some(allocated) = a["allocated"].as_object() {
        for (k, value) in allocated {
            v[k] = value.clone()
        }
    }
    if a["kind"] != "broker" {
        v["requestId"] = a["requestId"].clone()
    }
    match string(a, "kind") {
        "task" => {
            v["taskId"] = a["entityId"].clone();
            v["values"] = json!({"title":a["title"],"statusKey":"open","priorityKey":a["priority"],"sortKey":a["sortKey"],"startAt":null,"dueAt":a["dueAt"],"planDay":a["planDay"],"projectId":a["projectId"]})
        }
        "journal" => {
            v["entryId"] = a["entityId"].clone();
            v["revision"] = json!(0);
            v["versionId"] = Value::Null
        }
        "capsule" => {
            v["capsuleId"] = a["entityId"].clone();
            v["materialId"] = a["materialId"].clone()
        }
        _ => {}
    }
    v
}
fn input_hash(a: &Value) -> String {
    digest(json!([a["id"], a["requestId"], a["expectedRevision"], arguments(a)]).to_string())
}
fn validate(s: &Store<'_>, p: &Value, key: &str) -> Result<()> {
    require(
        p["id"] == key
            && is_id(key)
            && p["version"] == 1
            && p["owner"] == s.scope
            && match p.get("transport") {
                None => is_id(string(p, "runId")),
                Some(v) => {
                    matches!(v.as_str(), Some("http" | "mcp"))
                        && p["runId"] == ""
                        && array(p, "actions").len() == 1
                        && p["actions"][0]["id"] == key
                }
            }
            && is_id(string(p, "sessionId"))
            && (1..=8).contains(&array(p, "actions").len())
            && array(p, "actions")
                .iter()
                .all(|a| a.is_object() && a["arguments"].is_object() && is_id(string(a, "id"))),
        BAD,
    )?;
    require(p["fingerprint"] == fingerprint(p), BAD)?;
    for a in array(p, "actions") {
        if a.get("requestId").is_some()
            || a.get("entityId").is_some()
            || matches!(
                string(a, "status"),
                "unknown" | "ready" | "completed" | "created"
            )
        {
            require(
                is_id(string(a, "requestId"))
                    && (!matches!(string(a, "kind"), "task" | "journal" | "capsule")
                        || is_id(string(a, "entityId")))
                    && (a["kind"] != "capsule" || is_id(string(a, "materialId")))
                    && a["expectedRevision"] == 0
                    && a["inputFingerprint"] == input_hash(a),
                BAD,
            )?
        }
    }
    Ok(())
}
impl Store<'_> {
    fn audit_index(&self) -> Result<()> {
        self.shelf()?;
        let mut due = self
            .db
            .prepare("SELECT setting_key FROM agent_shelf WHERE scope=? AND deadline<=?")?;
        let names = due
            .query_map(params![self.scope, now()], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for name in names {
            let mut plan = self.confirmation(name.strip_prefix("confirmation:").ok_or(BAD)?)?;
            require(plan["status"] == "pending", BAD)?;
            plan["status"] = json!("expired");
            self.save(&name, &plan)?;
        }
        Ok(())
    }
    pub(super) fn reserve_pending(&self) -> Result<()> {
        self.audit_index()?;
        let count = self.db.query_row(
            "SELECT count(*) FROM agent_shelf WHERE scope=? AND active=1",
            [&self.scope],
            |r| r.get::<_, i64>(0),
        )?;
        require(count < 128, BUSY)
    }
    fn decisions(
        &self,
        sid: &str,
        selection: &str,
        run: &str,
        cursor: &str,
        limit: i64,
    ) -> Result<Vec<Value>> {
        require(sid.is_empty() || is_id(sid), INVALID)?;
        require(cursor.is_empty() || is_id(cursor), INVALID)?;
        self.audit_index()?;
        let before = if cursor.is_empty() {
            "confirmation;".into()
        } else {
            format!("confirmation:{cursor}")
        };
        let filter = if sid.is_empty() { "" } else { "AND sid=?3" };
        let sql = format!(
            "SELECT id FROM agent_shelf WHERE scope=?1 AND setting_key>='confirmation:' AND setting_key<?2 {filter} AND {selection} ORDER BY setting_key DESC LIMIT ?5"
        );
        let mut stmt = self.db.prepare(&sql)?;
        stmt.query_map(params![self.scope, before, sid, run, limit], |row| {
            row.get::<_, String>(0)
        })?
        .map(|key| self.confirmation(&key?))
        .collect()
    }
    pub(super) fn plans(&self, sid: &str) -> Result<Vec<Value>> {
        self.decisions(sid, "active=1", "", "", -1)
    }
    pub(super) fn run_plans(&self, sid: &str, run: &str) -> Result<Vec<Value>> {
        require(is_id(sid) && is_id(run), INVALID)?;
        self.decisions(sid, "rid=?4", run, "", -1)
    }
    fn confirmation_page(&self, input: &Value) -> Result<Value> {
        let sid = string(input, "sessionId");
        if let Some(runs) = input.get("runIds") {
            require(
                is_id(sid) && input.get("history").is_none() && input.get("cursor").is_none(),
                INVALID,
            )?;
            let ids: BTreeSet<String> = parse(runs.clone())?;
            require(ids.iter().all(|id| is_id(id)), INVALID)?;
            let rows = self.decisions(
                sid,
                "active=0 AND rid IN (SELECT value FROM json_each(?4))",
                &serde_json::to_string(&ids)?,
                "",
                -1,
            )?;
            return Ok(Value::Array(rows.into_iter().map(public).collect()));
        }
        if input["history"] == true {
            let mut rows = self.decisions(sid, "active=0", "", string(input, "cursor"), 25)?;
            let more = rows.len() > 24;
            rows.truncate(24);
            let next = more.then(|| string(rows.last().unwrap(), "id").to_owned());
            return Ok(
                json!({"items":rows.into_iter().map(public).collect::<Vec<_>>(),"nextCursor":next}),
            );
        }
        let mut rows = self.plans(sid)?;
        if !sid.is_empty() {
            rows.extend(self.decisions(sid, "active=0", "", "", 24)?);
        }
        Ok(Value::Array(rows.into_iter().map(public).collect()))
    }
    pub(super) fn confirmation(&self, key: &str) -> Result<Value> {
        require(is_id(key), INVALID)?;
        let plan = self.read(&format!("confirmation:{key}"))?.ok_or(MISSING)?;
        validate(self, &plan, key)?;
        Ok(plan)
    }
}
pub(super) fn target(h: &Host, a: &Value, transport: &str) -> Result<Target> {
    let t = Target::for_transport(h, string(a, "pluginKey"), transport)?;
    require(
        a["installationId"] == t.installation && a["packageDigest"] == t.digest,
        CONFLICT,
    )?;
    let op = string(a, "operation");
    let descriptor = t.descriptor(h, op)?;
    require(descriptor.domain_operation_key == "write", DENIED)?;
    let outcome = string(a, "outcome");
    if !outcome.is_empty() {
        let receipt = t.descriptor(h, outcome)?;
        require(
            outcome != op
                && (receipt.domain_operation_key == "read"
                    || descriptor
                        .agent
                        .as_ref()
                        .is_some_and(|d| d.outcome == outcome)
                    || matches!(
                        string(a, "kind"),
                        "journal" | "capsule" | "journal-attachment" | "task"
                    )),
            DENIED,
        )?;
    }
    Ok(t)
}
pub(super) fn stage(h: &Host, p: &mut Value, selected: Option<&Value>) -> Result<()> {
    let transport = string(p, "transport").to_owned();
    let mut chosen = BTreeSet::new();
    if let Some(v) = selected {
        for key in v.as_array().ok_or(INVALID)? {
            require(
                chosen.insert(key.as_str().ok_or(INVALID)?)
                    && array(p, "actions").iter().any(|a| a["id"] == *key),
                INVALID,
            )?;
        }
        require(!chosen.is_empty(), INVALID)?
    }
    for (index, a) in p["actions"]
        .as_array_mut()
        .ok_or(BAD)?
        .iter_mut()
        .enumerate()
    {
        if selected.is_some() && !chosen.contains(string(a, "id")) {
            a["status"] = json!("skipped");
            continue;
        }
        target(h, a, &transport)?;
        a["requestId"] = if a["kind"] == "plugin" && a["arguments"]["requestId"].is_string() {
            a["arguments"]["requestId"].clone()
        } else {
            json!(id()?)
        };
        if matches!(string(a, "kind"), "task" | "journal" | "capsule") {
            a["entityId"] = json!(id()?)
        }
        if a["kind"] == "capsule" {
            a["materialId"] = json!(id()?)
        }
        for field in array(a, "allocate").to_vec() {
            a["allocated"][field.as_str().ok_or(BAD)?] = json!(id()?)
        }
        a["sortKey"] = json!(
            time::OffsetDateTime::now_utc().unix_timestamp_nanos() as i64 / 1000 + index as i64
        );
        a["inputFingerprint"] = json!(input_hash(a));
        a["status"] = json!("ready")
    }
    p["status"] = json!("working");
    Ok(())
}
fn observe(a: &mut Value, v: &Value, receipt: bool) {
    let kind = string(a, "kind").to_owned();
    let state = if string(v, "outcome").is_empty() {
        string(v, "status")
    } else {
        string(v, "outcome")
    };
    if receipt {
        let known = matches!(
            (string(a, "pluginKey"), string(a, "outcome")),
            ("journal", "entry-outcome") | ("capsules", "capture-outcome")
        );
        if (!known || !string(v, "requestId").is_empty()) && v["requestId"] != a["requestId"] {
            return;
        }
    }
    if v["conflicted"] == true || matches!(state, "superseded" | "rejected") {
        a["status"] = json!("failed");
        a["code"] = json!(if state == "rejected" {
            "execution_failed"
        } else {
            "conflict"
        });
        return;
    }
    if receipt && !matches!(state, "confirmed" | "committed") {
        return;
    }
    a.as_object_mut().unwrap().remove("code");
    if matches!(kind.as_str(), "plugin" | "journal-attachment" | "broker") {
        if v.to_string().len() <= 32768 {
            a["result"] = v.clone()
        }
        if matches!(state, "unknown" | "pending") {
            return;
        }
        a["status"] = json!("completed");
        if a["pluginKey"] == "notes"
            && a["operation"] == "create"
            && is_id(string(&arguments(a), "noteId"))
        {
            a["entityId"] = arguments(a)["noteId"].clone();
            a["status"] = json!("created")
        }
        return;
    }
    let created = match kind.as_str() {
        "task" if receipt => {
            array(v, "result").len() == array(v, "mutations").len()
                && array(v, "mutations").iter().enumerate().any(|(i, m)| {
                    m["entityId"] == a["entityId"]
                        && m["typeKey"] == "task"
                        && m["operation"] == "create"
                        && v["result"][i] == 1
                })
        }
        "task" => v["taskId"] == a["entityId"] && v["revision"] == 1,
        "journal" => v["revision"] == 1 && (receipt || is_id(string(v, "versionId"))),
        "capsule" => receipt || v["capsuleId"] == a["entityId"] && state == "confirmed",
        _ => false,
    };
    if created {
        a["status"] = json!("created");
        a["revision"] = json!(1)
    }
}
fn reconcile(h: &Arc<Host>, ctx: &Context, a: &mut Value) -> Result<()> {
    let transport = if ctx.external_agent {
        ctx.transport.as_str()
    } else {
        ""
    };
    let t = target(h, a, transport)?;
    let op = string(a, "outcome");
    if op.is_empty() {
        return Ok(());
    }
    let d = t.descriptor(h, op)?;
    let schema: Value = serde_json::from_str(d.input_schema.as_ref().ok_or(BAD)?.get())?;
    let mut input = arguments(a);
    input
        .as_object_mut()
        .ok_or(BAD)?
        .retain(|k, _| k != "resume" && schema["properties"].get(k).is_some());
    if t.key == tools::PLATFORM {
        require(
            op == "platform.workspaces.outcome"
                && matches!(
                    string(a, "operation"),
                    "platform.workspaces.change" | "platform.workspaces.preferences"
                ),
            DENIED,
        )?;
        input = json!({"context":h.context,"requestId":a["requestId"]})
    }
    require(input["requestId"] == a["requestId"], DENIED)?;
    let result = t.invoke(h, ctx, op, &input, string(a, "requestId"))?;
    target(h, a, transport)?;
    observe(a, &result, true);
    Ok(())
}
fn finish(plan: &mut Value) {
    let actions = array(plan, "actions");
    let success = actions
        .iter()
        .filter(|a| matches!(string(a, "status"), "created" | "completed"))
        .count();
    plan["status"] = json!(if actions.iter().any(|a| a["status"] == "unknown") {
        "unknown"
    } else if success == 0 {
        "failed"
    } else if success == actions.len() {
        "completed"
    } else {
        "partial"
    })
}
pub(super) fn automatic(mode: &str, actions: &[Value]) -> bool {
    mode == "full-access" || mode == "assisted" && actions.iter().all(|a| a["safety"] == "routine")
}
pub(super) fn decide(
    h: &Host,
    plan: &mut Value,
    choice: &str,
    selected: Option<&Value>,
) -> Result<()> {
    if choice == "approve" {
        stage(h, plan, selected)
    } else {
        require(choice == "reject", INVALID)?;
        plan["status"] = json!("rejected");
        for a in plan["actions"].as_array_mut().ok_or(BAD)? {
            a["status"] = json!("skipped")
        }
        Ok(())
    }
}
impl Providers {
    pub(super) fn with_decision<T>(&self, key: &str, run: impl FnOnce() -> Result<T>) -> Result<T> {
        require(self.decisions.lock().unwrap().insert(key.into()), BUSY)?;
        let result = run();
        self.decisions.lock().unwrap().remove(key);
        result
    }
    pub(super) fn propose(
        &self,
        h: &Arc<Host>,
        ctx: &Context,
        run: &Run,
        actions: Vec<Value>,
    ) -> Result<Value> {
        ctx.check_current().map_err(|_| DENIED)?;
        let automatic = automatic(&run.mode, &actions);
        require((1..=8).contains(&actions.len()), INVALID)?;
        for a in &actions {
            target(h, a, "")?;
        }
        let mut p = json!({"id":id()?,"sessionId":run.sid,"runId":run.key,"version":1,"installationId":"","actions":actions,"status":"pending"});
        if automatic {
            p["automatic"] = json!(true);
            stage(h, &mut p, None)?
        }
        self.access(h, ctx, |s| {
            s.reserve_pending()?;
            require(s.session(&run.sid)?.run_id == run.key, CONFLICT)?;
            p["owner"] = json!(s.scope);
            p["fingerprint"] = json!(fingerprint(&p));
            s.save(&format!("confirmation:{}", string(&p, "id")), &p)
        })?;
        if automatic {
            self.apply(h, ctx, &mut p, false)?
        }
        Ok(p)
    }
    pub(super) fn apply(
        &self,
        h: &Arc<Host>,
        ctx: &Context,
        p: &mut Value,
        check: bool,
    ) -> Result<()> {
        let sid = string(p, "sessionId").to_owned();
        let transport = string(p, "transport").to_owned();
        let key = format!("confirmation:{}", string(p, "id"));
        let save = |plan: &Value| self.access(h, &Context::default(), |s| s.save(&key, &plan));
        for i in 0..array(p, "actions").len() {
            let action = &mut p["actions"][i];
            if check && action["status"] == "unknown" {
                reconcile(h, ctx, action)?;
                save(p)?;
                continue;
            }
            if action["status"] != "ready" {
                continue;
            }
            if check || ctx.cancelled() {
                action["status"] = json!("skipped");
                action["code"] = json!("not_submitted");
                continue;
            }
            let t = match target(h, action, &transport) {
                Ok(t) => t,
                Err(e) => {
                    action["status"] = json!("failed");
                    action["code"] = json!(e.0);
                    continue;
                }
            };
            action["status"] = json!("unknown");
            save(p)?;
            let a = &mut p["actions"][i];
            let result = if a["kind"] == "journal-attachment" {
                journal::attach(h, ctx, &t, &sid, a)
            } else {
                t.invoke(
                    h,
                    ctx,
                    string(a, "operation"),
                    &arguments(a),
                    string(a, "requestId"),
                )
            };
            match result {
                Ok(reply) if matches!(string(a, "kind"), "plugin" | "journal-attachment") => {
                    let detached = Context::default();
                    let receipt_ctx = if ctx.external_agent { ctx } else { &detached };
                    if let Err(e) = reconcile(h, receipt_ctx, a) {
                        a["code"] = json!(e.0)
                    }
                    drop(reply)
                }
                Ok(reply) => observe(a, &reply, false),
                Err(e) => {
                    a["code"] = json!(e.0);
                    if matches!(
                        e,
                        INVALID | CONFLICT | DENIED | MISSING | UNAVAILABLE | UNSAFE | LARGE
                    ) {
                        a["status"] = json!("failed")
                    }
                }
            }
            save(p)?;
        }
        finish(p);
        save(p)
    }
    pub(super) fn confirmations(
        &self,
        h: &Arc<Host>,
        ctx: &Context,
        op: &str,
        input: &Value,
    ) -> Result<Value> {
        if op == "confirmations.list" {
            return self.access(h, ctx, |s| s.confirmation_page(input));
        }
        let key = string(input, "confirmationId");
        let check = op == "confirmations.check";
        let choice = string(input, "decision");
        require(check || matches!(choice, "approve" | "reject"), INVALID)?;
        self.with_decision(key, || {
            let mut plan = self.access(h, ctx, |s| s.confirmation(key))?;
            let rid = string(&plan, "runId").to_owned();
            require(plan.get("transport").is_none(), DENIED)?;
            if check {
                if !matches!(string(&plan, "status"), "unknown" | "working") {
                    return Ok(public(plan));
                }
                require(!self.active(&rid), BUSY)?;
                self.apply(h, ctx, &mut plan, true)?;
            } else {
                if plan["status"] != "pending" {
                    return Ok(public(plan));
                }
                require(!self.active(&rid), BUSY)?;
                decide(h, &mut plan, choice, input.get("selectedActionIds"))?;
                self.access(h, ctx, |s| {
                    let sid = string(&plan, "sessionId");
                    let session = s.session(sid)?;
                    let snapshot: Value = s.read(&format!("run:{rid}"))?.ok_or(MISSING)?;
                    require(
                        session.external != Some(true)
                            && snapshot["sessionId"] == sid
                            && s.confirmation(key)?["status"] == "pending",
                        CONFLICT,
                    )?;
                    if choice == "approve" {
                        require(
                            session.run_id == rid
                                && !session.archived
                                && snapshot["confirmationId"] == key
                                && snapshot["state"] == "awaiting-confirmation"
                                && s.recover(&rid)?.is_some(),
                            BUSY,
                        )?;
                    }
                    s.save(&format!("confirmation:{key}"), &plan)
                })?;
                if choice == "approve" {
                    self.apply(h, ctx, &mut plan, false)?
                }
            }
            if !unresolved(&plan) && plan["automatic"] != true {
                self.continue_plan(h, ctx, &plan)?
            }
            Ok(public(plan))
        })
    }
}
