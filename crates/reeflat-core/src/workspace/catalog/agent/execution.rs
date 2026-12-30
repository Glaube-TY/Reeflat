use super::*;
use meter::Plan;
const AWAITING_RECEIPT: &str = r#"{"status":"approval-required"}"#;
#[derive(Default)]
pub(super) struct Live {
    active: BTreeMap<String, Arc<Run>>,
    finished: BTreeMap<String, Arc<Run>>,
}
pub(super) struct Run {
    pub key: String,
    pub sid: String,
    pub mode: String,
    ctx: Context,
    view: Mutex<Value>,
}
pub(super) fn rank(mode: &str) -> Result<u8> {
    match mode {
        "request" => Ok(1),
        "assisted" => Ok(2),
        "full-access" => Ok(3),
        _ => Err(INVALID),
    }
}
pub(super) fn redact(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        text.to_owned()
    } else {
        text.replace(secret, "[redacted]")
    }
}
fn resolve_steps(snap: &mut Value, plan: &Value) {
    if let Some(steps) = snap.get_mut("steps").and_then(Value::as_array_mut) {
        for step in steps
            .iter_mut()
            .filter(|s| s["result"] == "approval-required")
        {
            step["result"] = plan["status"].clone();
            if plan["status"] != "completed" {
                step["state"] = json!("failed")
            }
        }
    }
}
fn event(v: &mut Value, kind: &str) {
    let seq = number(&v["snapshot"], "sequence") + 1;
    v["snapshot"]["sequence"] = json!(seq);
    let mut row = json!({"kind":kind,"seq":seq});
    if kind == "trace"
        && let Some(step) = array(&v["snapshot"], "steps").last()
    {
        row["stepId"] = step["id"].clone()
    }
    let events = v["events"].as_array_mut().unwrap();
    events.push(row);
    if events.len() > 96 {
        events.drain(..events.len() - 64);
    }
}
pub(super) fn stop_reason(state: &str, error: &str) -> &'static str {
    match (state, error) {
        ("completed", _) => "stop",
        ("cancelled", _) => "cancelled",
        ("awaiting-confirmation", _) => "",
        (_, "model_rate_limited" | "model_output_incomplete") => "limit",
        (
            _,
            "model_stream_interrupted"
            | "model_stream_idle"
            | "model_request_timeout"
            | "model_first_response_timeout"
            | "model_connection_failed",
        ) => "disconnect",
        (_, reason) if reason.starts_with("model_") => "provider",
        _ => "denied",
    }
}
impl Run {
    fn snapshot(&self) -> Value {
        self.view.lock().unwrap()["snapshot"].clone()
    }
    fn emit(&self, h: &Host, text: &str) -> Result<()> {
        if text.is_empty() || self.ctx.cancelled() {
            return Ok(());
        }
        let mut clean = text
            .chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\r' | '\t'))
            .collect::<String>();
        if clean.is_empty() {
            return Ok(());
        }
        let mut view = self.view.lock().unwrap();
        let current = view["snapshot"]["text"].as_str().ok_or(BAD)?;
        if current.len() + clean.len() <= stream::PART {
            if let Value::String(content) = &mut view["snapshot"]["text"] {
                content.push_str(&clean)
            }
            event(&mut view, "delta");
            return Ok(());
        }
        clean.insert_str(0, current);
        let mut snapshot = view["snapshot"].clone();
        drop(view);
        if string(&snapshot, "textKey").is_empty() {
            snapshot["textKey"] = json!(id()?)
        }
        h.providers
            .access(h, &self.ctx, |store| {
                let tx = store.db.unchecked_transaction()?;
                let key = string(&snapshot, "textKey");
                let mut parts = number(&snapshot, "textParts");
                let mut remaining = clean.as_str();
                while remaining.len() > stream::PART {
                    let prefix = clip(remaining, stream::PART);
                    store.save(&format!("agent-part:{key}:{parts:016}"), &prefix)?;
                    parts += 1;
                    remaining = &remaining[prefix.len()..];
                }
                snapshot["textParts"] = json!(parts);
                snapshot["text"] = json!(remaining);
                store.save(&format!("run:{}", self.key), &snapshot)?;
                tx.commit()?;
                Ok(())
            })
            .map_err(|_| Error("agent_storage_failed"))?;
        let mut view = self.view.lock().unwrap();
        view["snapshot"] = snapshot;
        event(&mut view, "delta");
        Ok(())
    }
    fn start_step(&self, name: &str, input: &Value) -> Result<()> {
        let mut v = self.view.lock().unwrap();
        let snap = &mut v["snapshot"];
        if snap.get("steps").is_none() {
            snap["steps"] = json!([])
        }
        let steps = snap["steps"].as_array_mut().ok_or(BAD)?;
        require(steps.len() < 256, Error("agent_loop_detected"))?;
        let mut step = json!({"id":(steps.len()+1).to_string(),"kind":"tool","tool":name,"state":"running","count":0,"startedAtMs":now_ms()});
        let size = input.as_object().ok_or(INVALID)?.len();
        if size > 0 {
            step["argumentCount"] = json!(size)
        }
        steps.push(step);
        snap["tool"] = json!(name);
        event(&mut v, "trace");
        Ok(())
    }
    fn finish_step(&self, name: &str, result: &Value, secret: &str) -> Result<()> {
        let mut view = self.view.lock().unwrap();
        let snap = &mut view["snapshot"];
        let step = snap["steps"]
            .as_array_mut()
            .and_then(|a| a.last_mut())
            .ok_or(BAD)?;
        let status = string(result, "status");
        let failed = result["error"].is_string()
            || matches!(status, "failed" | "unknown" | "rejected" | "partial");
        step["state"] = json!(if failed { "failed" } else { "completed" });
        if result["error"].is_string() {
            step["errorCode"] = result["error"].clone()
        }
        if !status.is_empty() && (failed || matches!(status, "indexing" | "approval-required")) {
            step["result"] = json!(status)
        }
        step["durationMs"] = json!((now_ms() - number(step, "startedAtMs")).max(0));
        if matches!(
            name,
            "tasks_query"
                | "notes_read"
                | "notes_search"
                | "calendar_list_range"
                | "journal_list_range"
                | "journal_search"
                | "journal_read"
                | "capsules_list"
                | "capsules_read"
        ) && !failed
        {
            let rows = result
                .as_array()
                .or_else(|| result["items"].as_array())
                .map_or(std::slice::from_ref(result), Vec::as_slice);
            let key = name.split_once('_').ok_or(BAD)?.0;
            let mut refs = vec![];
            for row in rows.iter().take(16) {
                let Some(entity) = [
                    "entityId",
                    "docId",
                    "fileId",
                    "taskId",
                    "entryId",
                    "capsuleId",
                ]
                .iter()
                .map(|k| string(row, k))
                .find(|v| is_id(v)) else {
                    continue;
                };
                let source = ["title", "body", "preview", "sourceTitle"]
                    .iter()
                    .map(|k| string(row, k))
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                static PRIVATE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(
                    || {
                        regex::Regex::new(r"(?i)(?:[a-z]:[\\/]|\\\\|\bfile:|(?:^|[^\p{L}\p{N}:/])/(?:[^\s/])|\b(?:authorization|bearer|password|secret|api[ _-]?key|access[ _-]?token|private[ _-]?key)\b|\b(?:sk-|ghp_|github_pat_|AKIA[0-9A-Z]|eyJ[a-z0-9_-]*\.)|\b[a-z0-9_+-]{32,}\b|\b(?:files|database|plugins|themes)[\\/][^\s]+)").unwrap()
                    },
                );
                let title = references::title(&redact(source, secret), 180);
                let safe = if PRIVATE.is_match(&title) {
                    "••••"
                } else {
                    &title
                };
                refs.push(json!({"pluginKey":key,"entityId":entity,"title":safe}));
            }
            step["count"] = json!(rows.len());
            step["hasCount"] = json!(true);
            if !refs.is_empty() {
                step["references"] = json!(&refs[..refs.len().min(4)]);
                let mut saved = array(snap, "references").to_vec();
                for r in refs {
                    if saved.len() < 16
                        && !saved
                            .iter()
                            .any(|v| v["pluginKey"] == key && v["entityId"] == r["entityId"])
                    {
                        saved.push(r)
                    }
                }
                snap["references"] = json!(saved)
            }
        }
        snap.as_object_mut().ok_or(BAD)?.remove("tool");
        event(&mut view, "trace");
        Ok(())
    }
}
impl Store<'_> {
    fn checkpoint(&self, key: &str, state: &Value) -> Result<()> {
        let body = serde_json::to_vec(state)?;
        require(body.len() <= 256 * 65536, LARGE)?;
        let prefix = format!("run-resume:{key}:");
        self.remove_prefix(&prefix)?;
        for (i, chunk) in body.chunks(65536).enumerate() {
            let part = format!("{prefix}{i:03}");
            let protected = self
                .secrets
                .protect(&format!("{}:{part}", self.scope), chunk)?;
            self.save(&part,&json!({"bytes":B64.encode(protected),"count":body.len().div_ceil(65536),"index":i}))?
        }
        Ok(())
    }
    pub(super) fn recover(&self, key: &str) -> Result<Option<Value>> {
        let mut bytes = vec![];
        let mut count = 1;
        for i in 0..256 {
            let part = format!("run-resume:{key}:{i:03}");
            let Some(v) = self.read::<Value>(&part)? else {
                require(i == 0, BAD)?;
                return Ok(None);
            };
            if i == 0 {
                count = number(&v, "count")
            }
            require(
                (1..=256).contains(&count) && v["count"] == count && v["index"] == i,
                BAD,
            )?;
            let protected = B64.decode(string(&v, "bytes")).map_err(|_| BAD)?;
            let chunk = self
                .secrets
                .unprotect(&format!("{}:{part}", self.scope), &protected)?;
            require(chunk.len() <= 65536, BAD)?;
            bytes.extend_from_slice(&chunk);
            if i + 1 == count {
                break;
            }
        }
        let state: Value = serde_json::from_slice(&bytes)?;
        require(state["runId"] == key && state["request"].is_object(), BAD)?;
        Ok(Some(state))
    }
    fn append_message(&self, session: &mut Conversation, m: &Message) -> Result<()> {
        if session.message_count == 0 {
            for old in session.messages.drain(..) {
                self.save(
                    &format!("message:{}:{:016}", session.id, session.message_count),
                    &old,
                )?;
                session.message_count += 1
            }
        }
        self.save(
            &format!("message:{}:{:016}", session.id, session.message_count),
            m,
        )?;
        session.message_count += 1;
        Ok(())
    }
    fn save_reply(&self, snap: &mut Value, req: &Value) -> Result<()> {
        let sid = string(snap, "sessionId").to_owned();
        let mut session = self.session(&sid)?;
        require(snap["runId"] == session.run_id, CONFLICT)?;
        let regen = req["regenerate"].is_object();
        if regen && snap["state"] != "completed"
            || string(snap, "text").is_empty()
                && array(snap, "steps").is_empty()
                && snap["confirmationId"].is_null()
        {
            return Ok(());
        }
        let mut m = Message {
            role: "assistant".into(),
            text: string(snap, "text").into(),
            text_key: string(snap, "textKey").into(),
            text_parts: number(snap, "textParts") as usize,
            stop_reason: string(snap, "stopReason").into(),
            run_id: session.run_id.clone(),
            model_label: string(snap, "modelLabel").into(),
            duration_ms: snap["durationMs"].as_i64(),
            steps: array(snap, "steps").to_vec(),
            references: parse(json!(array(snap, "references")))?,
            ..Default::default()
        };
        let replace = snap["replyPosition"]
            .as_u64()
            .or_else(|| req["replace"].as_u64());
        if let Some(pos) = replace {
            let key = format!("message:{sid}:{pos:016}");
            let old: Message = self.read(&key)?.ok_or(CONFLICT)?;
            require(old.role == "assistant", CONFLICT)?;
            if regen {
                require(req["regenerate"]["messageId"] == old.id, CONFLICT)?;
                let version = old.version.max(1);
                self.save(&format!("reply-version:{sid}:{}:{version}", old.id), &old)?;
                m.version = version + 1;
                snap["replyVersion"] = json!(m.version)
            } else {
                require(old.run_id == session.run_id, CONFLICT)?;
                m.version = old.version
            }
            m.id = old.id;
            self.save(&key, &m)?;
            let state_key = format!("context-state:{sid}");
            if let Some(mut state) = self.read::<Value>(&state_key)? {
                if let Some(anchor) = state["anchorId"].as_str() {
                    let marker: Value = self
                        .read(&format!("context-marker:{sid}:{anchor}"))?
                        .ok_or(BAD)?;
                    if number(&marker, "before") > pos as i64 {
                        state = json!({})
                    }
                }
                if number(&state["checkpoint"], "before") > pos as i64 {
                    state.as_object_mut().ok_or(BAD)?.remove("checkpoint");
                }
                self.save(&state_key, &state)?
            }
        } else {
            m.id = id()?;
            snap["replyPosition"] = json!(session.message_count);
            self.append_message(&mut session, &m)?;
            self.save(&format!("session:{sid}"), &session)?
        }
        Ok(())
    }
}
impl Providers {
    pub(in crate::workspace::catalog) fn stop_runs(&self) {
        for run in self.live.lock().unwrap().active.values() {
            run.ctx.cancel()
        }
    }
    pub(super) fn active(&self, key: &str) -> bool {
        self.live.lock().unwrap().active.contains_key(key)
    }
    pub(super) fn execution(
        &self,
        h: &Arc<Host>,
        ctx: &Context,
        op: &str,
        mut req: Value,
    ) -> Result<Value> {
        let rid = string(&req, "runId");
        match op {
            "run.cancel" => {
                require(is_id(rid), INVALID)?;
                let live = self.live.lock().unwrap();
                if let Some(run) = live.active.get(rid) {
                    run.ctx.cancel();
                    return Ok(json!(true));
                }
                Ok(json!(false))
            }
            "run.events" => {
                let after = req["afterSeq"].as_i64().ok_or(INVALID)?;
                require(is_id(rid) && after >= 0, INVALID)?;
                let snap: Value =
                    self.access(h, ctx, |s| s.read(&format!("run:{rid}"))?.ok_or(MISSING))?;
                let live = self.live.lock().unwrap();
                if let Some(run) = live.active.get(rid).or_else(|| live.finished.get(rid)) {
                    let mut v = run.view.lock().unwrap().clone();
                    v["events"]
                        .as_array_mut()
                        .unwrap()
                        .retain(|e| number(e, "seq") > after);
                    if v["snapshot"]["state"] == "running" {
                        v["snapshot"]["durationMs"] =
                            json!((now_ms() - number(&v["snapshot"], "startedAtMs")).max(0))
                    }
                    return Ok(v);
                }
                drop(live);
                let mut snap = snap;
                if snap["state"] == "running" {
                    snap["state"] = json!("interrupted");
                    snap["resumable"] = json!(
                        self.access(h, ctx, |s| Ok(s.recover(rid).is_ok_and(|v| v.is_some())))?
                    )
                }
                Ok(json!({"snapshot":snap,"events":[]}))
            }
            "sessions.approval" => {
                let mode = string(&req, "mode");
                let level = rank(mode)?;
                rank(string(&req, "expected"))?;
                let _guard = self.admission.lock().unwrap();
                self.access(h, ctx, |s| {
                    let mut session = s.session(string(&req, "sessionId"))?;
                    require(session.external != Some(true), DENIED)?;
                    require(req["expected"] == session.approval_mode, CONFLICT)?;
                    if mode != session.approval_mode {
                        if let Some(active) = self.live.lock().unwrap().active.get(&session.run_id)
                            && level < rank(&active.mode)?
                        {
                            active.ctx.cancel()
                        }
                        session.approval_mode = mode.into();
                        s.save(&format!("session:{}", session.id), &session)?
                    }
                    Ok(session.summary())
                })
            }
            _ => {
                let resume = string(&req, "resumeRunId").to_owned();
                if !resume.is_empty() {
                    return self.resume(h, ctx, &req, None);
                }
                if req["useDraft"] == true {
                    let key = string(&req, "draftSessionId");
                    require(
                        (key.is_empty() || key == string(&req, "sessionId"))
                            && string(&req, "input").is_empty()
                            && req["regenerate"].is_null(),
                        INVALID,
                    )?;
                    let draft = self.access(h, ctx, |s| s.read_draft(key))?;
                    require(req["draftRevision"] == draft.revision, CONFLICT)?;
                    req["input"] = json!(draft.text);
                    req["context"] = json!(draft.references);
                    req["attachments"] = json!(draft.attachments);
                }
                let text = string(&req, "input").trim();
                let regen = req["regenerate"].is_object();
                let refs: Vec<Reference> = parse(json!(array(&req, "context")))?;
                let files: Vec<Attachment> = parse(json!(array(&req, "attachments")))?;
                require(
                    !text.contains('\0')
                        && tools::valid_refs(&refs)
                        && drafts::valid(&files)
                        && matches!(string(&req, "profile"), "" | "assistant" | "light")
                        && (-840..=840).contains(&number(&req, "offsetMinutes")),
                    INVALID,
                )?;
                require(
                    if regen {
                        text.is_empty()
                            && refs.is_empty()
                            && files.is_empty()
                            && req["draftRevision"].is_null()
                            && string(&req, "draftSessionId").is_empty()
                    } else {
                        (!text.is_empty() || !files.is_empty())
                            && (files.is_empty() || !req["draftRevision"].is_null())
                    },
                    INVALID,
                )?;
                let rid = if string(&req, "requestId").is_empty() {
                    id()?
                } else {
                    string(&req, "requestId").into()
                };
                require(is_id(&rid), INVALID)?;
                let (session, selection, model, option) = self.access(h, ctx, |s| {
                    let session = self.admit(s, &req)?;
                    let config = s.settings()?;
                    let mut choices = vec![];
                    if !req["selection"].is_null() {
                        let sel: Selection = parse(req["selection"].clone())?;
                        require(
                            !sel.model_id.is_empty() && string(&req, "modelId").is_empty(),
                            INVALID,
                        )?;
                        choices.push(sel)
                    } else if !string(&req, "modelId").is_empty() {
                        choices.push(Selection {
                            provider_id: string(&req, "modelId").into(),
                            ..Default::default()
                        })
                    } else {
                        choices.extend(session.selection.clone());
                        choices.extend(config.selection);
                        if !config.model_id.is_empty() {
                            choices.push(Selection {
                                provider_id: config.model_id,
                                ..Default::default()
                            })
                        }
                    }
                    let mut error = INVALID;
                    for choice in choices {
                        let saved = match s.model(&choice.provider_id) {
                            Ok(v) => v,
                            Err(e @ (MISSING | INVALID)) => {
                                error = e;
                                continue;
                            }
                            Err(e) => return Err(e),
                        };
                        let model = saved.model.public(&Windows::new());
                        let Ok(sel) = model.choose(choice) else {
                            error = INVALID;
                            continue;
                        };
                        let option = model
                            .models
                            .iter()
                            .find(|m| m.id == sel.model_id)
                            .ok_or(INVALID)?
                            .clone();
                        return Ok((session, sel, model, option));
                    }
                    Err(error)
                })?;
                let mut session = session;
                if regen || !session.fork_source.is_empty() && session.run_id.is_empty() {
                    req["profile"] = json!("light")
                }
                let mut refs = refs;
                if regen {
                    let pos = req["regenerate"]["position"].as_u64().ok_or(INVALID)? as usize;
                    self.access(h, ctx, |s| {
                        session.load(s, 0, usize::MAX)?;
                        Ok(())
                    })?;
                    let m = session.messages.get(pos).ok_or(INVALID)?;
                    require(req["regenerate"]["messageId"] == m.id, CONFLICT)?;
                    let user = if m.role == "assistant" && pos > 0 {
                        req["replace"] = json!(pos);
                        pos - 1
                    } else {
                        require(
                            m.role == "user" && pos + 1 == session.messages.len(),
                            CONFLICT,
                        )?;
                        pos
                    };
                    require(session.messages[user].role == "user", CONFLICT)?;
                    refs = session.messages[user].context.clone();
                    req["context"] = json!(refs);
                    req["userPosition"] = json!(user);
                }
                let width = option.context_window.unwrap_or(128000) as usize;
                req["referencePrompt"] = json!(tools::references(
                    h,
                    ctx,
                    &refs,
                    &selection,
                    width.saturating_sub((width / 8).clamp(1, 4096))
                )?);
                req["selection"] = json!(selection);
                let label = if option.name.is_empty() {
                    option.id
                } else {
                    option.name
                };
                let snap = json!({"runId":rid,"sessionId":session.id,"state":"running","startedAtMs":now_ms(),"modelLabel":format!("{} · {label}",model.name),"sequence":0,"text":""});
                let _guard = self.admission.lock().unwrap();
                let (snapshot, recovery) = self.access(h, ctx, |s| {
                    let tx = s.db.unchecked_transaction()?;
                    let mut row = self.admit(s, &req)?;
                    require(
                        row.revision == session.revision
                            && row.run_id == session.run_id
                            && row.message_count == session.message_count
                            && s.model(&model.id)?.model.revision == model.revision,
                        CONFLICT,
                    )?;
                    require(!self.active(&row.run_id), BUSY)?;
                    require(s.read::<Value>(&format!("run:{rid}"))?.is_none(), CONFLICT)?;
                    require(!s.plans(&row.id)?.iter().any(approval::unresolved), PENDING)?;
                    let mut contents = Vec::new();
                    if let Some(revision) = req["draftRevision"].as_i64() {
                        let key = string(&req, "draftSessionId");
                        require(key.is_empty() || key == row.id, INVALID)?;
                        let draft = s.read_draft(key)?;
                        require(
                            draft.revision == revision
                                && draft.text == string(&req, "input")
                                && draft.references == refs
                                && draft.attachments == files,
                            CONFLICT,
                        )?;
                        s.save(
                            &format!("draft:{key}"),
                            &Draft {
                                revision: revision.checked_add(1).ok_or(INVALID)?,
                                session_id: key.into(),
                                ..Default::default()
                            },
                        )?;
                        s.remove_prefix(&format!("draft-body:{key}:"))?;
                        s.clear_upload(key)?;
                        contents = draft.attachment_contents
                    }
                    let mut snap = snap;
                    if regen {
                        snap["regenerateMessageId"] = req["regenerate"]["messageId"].clone()
                    } else {
                        let mut m = Message {
                            id: id()?,
                            role: "user".into(),
                            run_id: rid.clone(),
                            text: string(&req, "input").into(),
                            context: refs,
                            attachments: files,
                            attachment_contents: contents,
                            ..Default::default()
                        };
                        if row.title.is_empty() {
                            row.title = references::title(&m.text, 84);
                            if row.title.is_empty()
                                && let Some(file) = m.attachments.first()
                            {
                                row.title = clip(&file.name, 84).into()
                            }
                        }
                        m.split_text(s)?;
                        s.append_message(&mut row, &m)?;
                        req["userPosition"] = json!(row.message_count - 1);
                        req["input"] = json!("");
                    }
                    row.selection = Some(selection);
                    row.run_id = rid.clone();
                    row.updated_at = conversations::timestamp()?;
                    s.save(&format!("session:{}", row.id), &row)?;
                    let state =
                        json!({"runId":rid,"mode":row.approval_mode,"request":req,"messages":[]});
                    s.checkpoint(&rid, &state)?;
                    s.save(&format!("run:{rid}"), &snap)?;
                    tx.commit().map_err(|_| UNKNOWN)?;
                    Ok((snap, state))
                })?;
                self.launch(h, snapshot, recovery)
            }
        }
    }
    fn admit(&self, s: &Store<'_>, req: &Value) -> Result<Conversation> {
        require(self.live.lock().unwrap().active.len() < 4, BUSY)?;
        require(s.settings()?.enabled, DENIED)?;
        let row = s.session(string(req, "sessionId"))?;
        require(!row.archived && row.external != Some(true), DENIED)?;
        let mode = string(req, "expectedApproval");
        require(
            row.approval_mode == if mode.is_empty() { "request" } else { mode },
            CONFLICT,
        )?;
        Ok(row)
    }

    pub(super) fn continue_plan(&self, h: &Arc<Host>, ctx: &Context, p: &Value) -> Result<()> {
        let sid = string(p, "sessionId");
        let rid = string(p, "runId");
        let mode = self.access(h, ctx, |s| Ok(s.session(sid)?.approval_mode))?;
        let req = json!({"sessionId":sid,"resumeRunId":rid,"expectedApproval":mode});
        match self.resume(h, ctx, &req, Some(p)) {
            Ok(_) | Err(BUSY | CONFLICT | DENIED | MISSING | PENDING) => Ok(()),
            Err(e) => Err(e),
        }
    }
    fn resume(
        &self,
        h: &Arc<Host>,
        ctx: &Context,
        req: &Value,
        decision: Option<&Value>,
    ) -> Result<Value> {
        let rid = string(req, "resumeRunId");
        let sid = string(req, "sessionId");
        let token = string(req, "requestId");
        require(
            is_id(rid)
                && is_id(sid)
                && (decision.is_some() || is_id(token) && token != rid)
                && ["input", "modelId", "profile", "draftSessionId"]
                    .iter()
                    .all(|k| string(req, k).trim().is_empty())
                && ["selection", "regenerate", "draftRevision", "offsetMinutes"]
                    .iter()
                    .all(|k| req[*k].is_null())
                && array(req, "context").is_empty()
                && array(req, "attachments").is_empty(),
            INVALID,
        )?;
        if decision.is_none() {
            let plans = self.access(h, ctx, |s| {
                require(
                    self.admit(s, req)?.run_id == rid && !self.active(rid),
                    CONFLICT,
                )?;
                s.plans(sid)
            })?;
            for p in plans
                .iter()
                .filter(|p| p["runId"] == rid && approval::unresolved(p))
            {
                require(p["status"] != "pending", PENDING)?;
                let checked = self.confirmations(
                    h,
                    ctx,
                    "confirmations.check",
                    &json!({"confirmationId":p["id"]}),
                )?;
                require(!approval::unresolved(&checked), PENDING)?
            }
        }
        let _guard = self.admission.lock().unwrap();
        let (snapshot, state) = self.access(h, ctx, |s| {
            let tx = s.db.unchecked_transaction()?;
            let session = self.admit(s, req)?;
            require(session.run_id == rid && !self.active(rid), CONFLICT)?;
            let mut snap: Value = s.read(&format!("run:{rid}"))?.ok_or(MISSING)?;
            require(snap["sessionId"] == sid, CONFLICT)?;
            let mut state = s.recover(rid)?.ok_or(CONFLICT)?;
            require(state["request"]["sessionId"] == sid, BAD)?;
            if rank(&session.approval_mode)? < rank(string(&state, "mode"))? {
                state["mode"] = json!(session.approval_mode)
            }
            require(s.plans(sid)?.is_empty(), PENDING)?;
            let plans = s.run_plans(sid, rid)?;
            if let Some(p) = decision {
                require(
                    snap["confirmationId"] == p["id"] && snap["state"] == "awaiting-confirmation",
                    CONFLICT,
                )?;
            } else {
                require(
                    matches!(string(&snap, "state"), "running" | "interrupted")
                        || snap["resumable"] == true
                        || snap["state"] == "awaiting-confirmation"
                            && plans.iter().any(|p| p["id"] == snap["confirmationId"]),
                    CONFLICT,
                )?;
                let name = format!("resume-request:{rid}:{token}");
                require(s.read::<bool>(&name)?.is_none(), CONFLICT)?;
                s.save(&name, &true)?;
                snap["resumeRequestId"] = json!(token)
            }
            let selection: Selection = parse(state["request"]["selection"].clone())?;
            s.model(&selection.provider_id)?.model.choose(selection)?;
            for p in plans.into_iter().filter(|p| p["runId"] == rid) {
                let result = approval::receipt(&p);
                if snap["confirmationId"] == p["id"] {
                    resolve_steps(&mut snap, &p)
                }
                for a in array(&p, "actions") {
                    if let Some(call) = a["callId"].as_str() {
                        for msg in state["messages"].as_array_mut().ok_or(BAD)? {
                            if msg["tool_call_id"] == call && msg["content"] == AWAITING_RECEIPT {
                                msg["content"] = json!(result.to_string())
                            }
                        }
                    }
                }
            }
            snap.as_object_mut().ok_or(BAD)?.retain(|k, _| {
                !matches!(
                    k.as_str(),
                    "error"
                        | "confirmationId"
                        | "resumable"
                        | "stopReason"
                        | "textParts"
                        | "textKey"
                )
            });
            snap["text"] = json!(string(&state, "completedText"));
            if state["completedParts"]
                .as_u64()
                .is_some_and(|count| count > 0)
            {
                snap["textKey"] = state["completedKey"].clone();
                snap["textParts"] = state["completedParts"].clone();
            }
            snap["state"] = json!("running");
            snap["sequence"] = json!(number(&snap, "sequence") + 1);
            s.checkpoint(rid, &state)?;
            s.save(&format!("run:{rid}"), &snap)?;
            tx.commit().map_err(|_| UNKNOWN)?;
            Ok((snap, state))
        })?;
        self.launch(h, snapshot, state)
    }
    fn launch(&self, h: &Arc<Host>, snap: Value, state: Value) -> Result<Value> {
        let run = Arc::new(Run {
            key: string(&snap, "runId").into(),
            sid: string(&snap, "sessionId").into(),
            mode: string(&state, "mode").into(),
            ctx: Context::default(),
            view: Mutex::new(json!({"snapshot":snap,"events":[]})),
        });
        let mut live = self.live.lock().unwrap();
        let key = run.key.clone();
        if snap["sequence"] != 0 {
            run.view.lock().unwrap()["events"] = json!([{"seq":snap["sequence"],"kind":"state"}]);
        }
        live.finished.remove(&key);
        live.active.insert(key.clone(), run.clone());
        let host = h.clone();
        if std::thread::Builder::new()
            .name("agent-run".into())
            .spawn(move || {
                let status = run.execute(&host, state);
                run.finish(&host, status);
            })
            .is_err()
        {
            live.active.remove(&key);
            return Err(UNAVAILABLE);
        }
        Ok(snap)
    }
}
impl Run {
    fn finish(self: &Arc<Self>, h: &Host, result: Result<()>) {
        let mut view = self.view.lock().unwrap().clone();
        let snap = &mut view["snapshot"];
        let cancelled = self.ctx.cancelled() || h.closed.load(Ordering::Acquire);
        let waiting = !snap["confirmationId"].is_null();
        let mut keep = waiting;
        snap["state"] = json!(if cancelled {
            "cancelled"
        } else if waiting {
            "awaiting-confirmation"
        } else if let Err(e) = result {
            keep = matches!(
                e.0,
                "model_connection_failed"
                    | "model_first_response_timeout"
                    | "model_stream_idle"
                    | "model_stream_interrupted"
                    | "model_request_timeout"
            );
            if keep {
                snap["resumable"] = json!(true)
            }
            snap["error"] = json!(if e.0.starts_with("model_") || e.0.starts_with("agent_") {
                e.0
            } else {
                "execution_failed"
            });
            "failed"
        } else if string(snap, "text").trim().is_empty() && number(snap, "textParts") == 0 {
            snap["error"] = json!("execution_failed");
            "failed"
        } else {
            "completed"
        });
        snap["stopReason"] = json!(stop_reason(string(snap, "state"), string(snap, "error")));
        snap["durationMs"] = json!((now_ms() - number(snap, "startedAtMs")).max(0));
        snap.as_object_mut().unwrap().remove("tool");
        if let Some(steps) = snap.get_mut("steps").and_then(Value::as_array_mut) {
            for step in steps {
                if step["state"] == "running" {
                    step["state"] = json!("failed")
                }
            }
        }
        event(&mut view, "state");
        let snapshot = &mut view["snapshot"];
        let saved = h.providers.access(h, &Context::default(), |s| {
            let tx = s.db.unchecked_transaction()?;
            let recovery = s.recover(&self.key)?.ok_or(BAD)?;
            s.save_reply(snapshot, &recovery["request"])?;
            s.save(&format!("run:{}", self.key), snapshot)?;
            if !keep {
                s.remove_prefix(&format!("run-resume:{}:", self.key))?
            }
            tx.commit().map_err(|_| UNKNOWN)
        });
        if saved.is_err() {
            snapshot["state"] = json!("interrupted");
            snapshot["error"] = json!("agent_storage_failed");
            snapshot["stopReason"] = json!("denied")
        }
        let mut live = h.providers.live.lock().unwrap();
        *self.view.lock().unwrap() = view;
        live.active.remove(&self.key);
        if live.finished.len() >= 8 {
            live.finished.pop_first();
        }
        live.finished.insert(self.key.clone(), self.clone());
    }
    fn persist(&self, h: &Host, state: &Value) -> Result<()> {
        h.providers.access(h, &self.ctx, |s| {
            let tx = s.db.unchecked_transaction()?;
            require(s.session(&self.sid)?.run_id == self.key, CONFLICT)?;
            s.checkpoint(&self.key, state)?;
            s.save(&format!("run:{}", self.key), &self.snapshot())?;
            tx.commit().map_err(|_| UNKNOWN)
        })
    }
    fn tool_preamble(
        &self,
        h: &Host,
        prior: &Value,
        completed: &Value,
        codec: &codec::Codec,
        mut remaining: usize,
    ) -> Result<String> {
        let mut content = String::new();
        let first = number(prior, "completedParts");
        let last = number(completed, "textParts");
        let key = string(completed, "textKey");
        for index in first..=last {
            let piece: String = if index == last {
                string(completed, "text").to_owned()
            } else {
                h.providers.access(h, &self.ctx, |store| {
                    store
                        .read(&format!("agent-part:{key}:{index:016}"))?
                        .ok_or(BAD)
                })?
            };
            let delta = if index == first {
                piece
                    .strip_prefix(string(prior, "completedText"))
                    .ok_or(BAD)?
            } else {
                &piece
            };
            remaining = remaining.checked_sub(codec.count(delta)).ok_or(WINDOW)?;
            content.push_str(delta);
        }
        Ok(content)
    }
    fn execute(&self, h: &Arc<Host>, mut state: Value) -> Result<()> {
        let req = state["request"].clone();
        let mut plan = Plan::prepare(h, &self.ctx, &req, true)?;
        require(plan.session.run_id == self.key, CONFLICT)?;
        if array(&state, "messages").is_empty() {
            if number(&plan.usage, "usedTokens") * 5 >= plan.window() as i64 * 4 {
                match plan.compact(h, &self.ctx, &req, false) {
                    Ok(()) | Err(WINDOW | MODEL) => {}
                    Err(e) => return Err(e),
                }
            }
            state["messages"] = json!(plan.messages);
            state["sendRanges"] = plan.usage["sendRanges"].clone();
        }
        let codec = codec::codec(&plan.selection.model_id);

        loop {
            self.ctx.check_current().map_err(|_| DENIED)?;
            let messages = array(&state, "messages");
            let local = 3
                + number(&plan.usage, "toolTokens") as usize
                + messages.iter().map(|m| codec.message(m)).sum::<usize>();
            require(local <= plan.window(), WINDOW)?;
            let request = model_request(&plan, messages)?;
            let mut actual = 0;
            let mut pending = String::new();
            {
                let mut view = self.view.lock().unwrap();
                view["snapshot"]["sendRanges"] = state["sendRanges"].clone();
                let progress = &mut view["snapshot"]["modelProgress"];
                let count = number(progress, "requests") + 1;
                *progress = json!({"requests":count,"requestedAtMs":now_ms()});
            }
            let mut written = Ok(());
            let mut streamed = false;
            let reply = transport::exchange_model(
                h,
                &self.ctx,
                &plan.model,
                &plan.secret,
                Some(request),
                |delta, count| {
                    self.view.lock().unwrap()["snapshot"]["modelProgress"]["lastEventAtMs"] =
                        json!(now_ms());
                    actual = actual.max(count);
                    if !delta.is_empty() {
                        streamed = true;
                        pending.push_str(delta);
                        pending = redact(&pending, &plan.secret);
                        let len = (1..=pending.len().min(plan.secret.len().saturating_sub(1)))
                            .rev()
                            .find(|n| {
                                pending.is_char_boundary(pending.len() - n)
                                    && plan.secret.starts_with(&pending[pending.len() - n..])
                            })
                            .unwrap_or(0);
                        let end = pending.len() - len;
                        if written.is_ok() {
                            written = self.emit(h, &pending[..end]);
                        }
                        pending.drain(..end);
                    }
                },
            );
            written?;
            self.emit(h, &pending)?;
            let reply = reply?;
            if !streamed {
                self.emit(h, &redact(string(&reply, "content"), &plan.secret))?
            }
            if actual > 0 {
                plan.calibrate(h, &self.ctx, actual, local)?
            }
            let Some(calls) = reply["calls"].as_object().filter(|v| !v.is_empty()) else {
                return Ok(());
            };
            let completed = self.snapshot();
            let preamble =
                self.tool_preamble(h, &state, &completed, codec, plan.window() - local)?;
            state["completedText"] = completed["text"].clone();
            state["completedKey"] = completed["textKey"].clone();
            state["completedParts"] = completed["textParts"].clone();
            let mut actions = vec![];
            let mut call_ids = BTreeSet::new();
            let mut responses = vec![];
            let mut chat_calls = vec![];
            for (call_key, call) in calls {
                let name = string(call, "name");
                require(
                    name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                    INVALID,
                )?;
                let call_id = call["id"].as_str().unwrap_or(call_key);
                require(!call_id.is_empty() && call_ids.insert(call_id), INVALID)?;
                require(
                    plan.functions
                        .iter()
                        .any(|s| s.contains(&format!("\"name\":\"{name}\"")))
                        && tools::functions(h, !array(&req, "attachments").is_empty())?
                            .iter()
                            .any(|s| s.contains(&format!("\"name\":\"{name}\""))),
                    DENIED,
                )?;
                let args = string(call, "arguments");
                let input: Value = serde_json::from_str(args).map_err(|_| INVALID)?;
                require(
                    input.is_object()
                        && (plan.secret.is_empty()
                            || !call.to_string().contains(&plan.secret)
                                && !input.to_string().contains(&plan.secret)
                                && !call_id.contains(&plan.secret)),
                    DENIED,
                )?;
                let signature = digest(json!([name, input]).to_string());
                let count = if state["lastCall"] == signature {
                    number(&state, "repeats") + 1
                } else {
                    1
                };
                require(count < 5, Error("agent_loop_detected"))?;
                state["lastCall"] = json!(signature);
                state["repeats"] = json!(count);
                self.start_step(name, &input)?;
                let mut result = match tools::dispatch(h, &self.ctx, name, &input, &req) {
                    Ok(tools::Output::Reply(v)) => v,
                    Ok(tools::Output::Propose(mut items)) => {
                        if let Some(reply) = approval::previous(h, self, &items)? {
                            reply
                        } else {
                            for item in &mut items {
                                item["callId"] = json!(call_id)
                            }
                            actions.extend(items);
                            json!({"status":"approval-required"})
                        }
                    }
                    Err(e @ (DENIED | UNKNOWN | BUSY)) => return Err(e),
                    Err(e) => json!({"error":e.0}),
                };
                self.finish_step(name, &result, &plan.secret)?;
                let encoded = result.to_string();
                if encoded.len() > 10000 {
                    result = json!({"excerpt":clip(&encoded,9500),"truncated":true})
                }
                chat_calls.push(json!({"id":call_id,"type":"function","function":{"name":name,"arguments":args}}));
                responses.push(json!({"role":"tool","tool_call_id":call_id,"content":redact(&result.to_string(),&plan.secret)}));
            }
            let messages = state["messages"].as_array_mut().ok_or(BAD)?;
            messages.push(json!({"role":"assistant","content":preamble,"tool_calls":chat_calls}));
            messages.extend(responses);
            self.persist(h, &state)?;
            if !actions.is_empty() {
                let approval = h.providers.propose(h, &self.ctx, self, actions)?;
                let output = approval::receipt(&approval);
                for a in array(&approval, "actions") {
                    for m in state["messages"].as_array_mut().ok_or(BAD)? {
                        if !approval::unresolved(&approval)
                            && m["tool_call_id"] == a["callId"]
                            && m["content"] == AWAITING_RECEIPT
                        {
                            m["content"] = json!(redact(&output.to_string(), &plan.secret))
                        }
                    }
                }
                if approval::unresolved(&approval) {
                    let mut view = self.view.lock().unwrap();
                    view["snapshot"]["confirmationId"] = approval["id"].clone();
                    event(&mut view, "confirmation");
                    drop(view);
                    self.persist(h, &state)?;
                    return Ok(());
                }
                resolve_steps(&mut self.view.lock().unwrap()["snapshot"], &approval);
                self.persist(h, &state)?;
            }
        }
    }
}
fn model_request(plan: &Plan, messages: &[Value]) -> Result<protocol::Request> {
    let mut req = protocol::probe(&plan.model, &plan.selection);
    let responses = req.path == "/responses";
    let mut input = Vec::new();
    for m in messages {
        if responses {
            if m["role"] == "tool" {
                input.push(json!({"type":"function_call_output","call_id":m["tool_call_id"],"output":m["content"]}));
                continue;
            }
            if m["content"].is_array() {
                let parts=array(m,"content").iter().map(|p|if p["type"]=="image_url"{json!({"type":"input_image","image_url":p["image_url"]["url"],"detail":"auto"})}else{json!({"type":"input_text","text":p["text"]})}).collect::<Vec<_>>();
                input.push(json!({"role":m["role"],"content":parts}));
            } else if !string(m, "content").is_empty() {
                input.push(json!({"role":m["role"],"content":m["content"]}))
            }
            for call in array(m, "tool_calls") {
                input.push(json!({"type":"function_call","call_id":call["id"],"name":call["function"]["name"],"arguments":call["function"]["arguments"]}))
            }
        } else {
            input.push(m.clone())
        }
    }
    req.body[if responses { "input" } else { "messages" }] = Value::Array(input);
    req.body["stream"] = json!(true);
    if !plan.functions.is_empty() {
        let mut functions = vec![];
        for row in &plan.functions {
            let mut f: Value = serde_json::from_str(row)?;
            if !responses {
                f.as_object_mut().unwrap().remove("type");
                f = json!({"type":"function","function":f})
            }
            functions.push(f)
        }
        req.body["tools"] = Value::Array(functions);
    }
    Ok(req)
}
