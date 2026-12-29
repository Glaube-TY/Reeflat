use super::{dialog_state::*, *};
use reeflat_contract::dialog::Prompt;

const UI_UNAVAILABLE: Error = Error("plugin_ui_unavailable");

#[derive(Clone)]
enum Phase {
    Waiting,
    Queued,
    Completed(String),
}
pub(super) struct DialogPresentation {
    _slot: Arc<()>,
    id: String,
    preview: Option<DialogEditor>,
    prompt: Value,
    phase: Phase,
}
pub(super) struct DialogDelivery {
    surface: Arc<Surface>,
    request: String,
    input_open: AtomicBool,
}
impl DialogPresentation {
    pub fn id(&self) -> &str {
        &self.id
    }
}
impl Surface {
    fn dialog_owner(&self) -> DialogOwner {
        let mount = string(&self.description, "mount");
        let desktop = mount == "desktop";
        DialogOwner {
            installation: self.binding.installation.clone(),
            module: self.binding.key().into(),
            workspace: if desktop {
                string(&self.description, "workspaceId")
            } else {
                mount
            }
            .into(),
            panel: string(
                &self.description,
                if desktop { "panelId" } else { "cardId" },
            )
            .into(),
            view: string(&self.description, "viewKey").into(),
            package: self.binding.package.digest.clone(),
        }
    }
    fn dialog_live(&self) -> bool {
        self.alive.load(Ordering::Acquire) && self.binding.live()
    }
    fn dialog_panel(&self, stores: &Stores) -> Result<bool> {
        if self.description["mount"] != "desktop" {
            return Ok(true);
        }
        Ok(stores.db[1]
            .prepare(&format!(
                "SELECT 1{PANEL_SCOPE} AND p.panel_id=? AND p.module_key=? AND p.view_key=?"
            ))?
            .exists(params![
                string(&self.description, "workspaceId"),
                string(&self.description, "panelId"),
                self.binding.key(),
                string(&self.description, "viewKey")
            ])?)
    }
    fn allows_dialog(&self, ctx: &Context) -> bool {
        self.dialogs_enabled
            && self.client == ctx.view_client
            && self.dialog_live()
            && self.binding.current()
            && self.binding.owner.upgrade().is_some_and(|host| {
                let stores = host.root.inner.lock().unwrap();
                stores.check().is_ok() && self.dialog_panel(&stores).unwrap_or(false)
            })
    }
}
fn protected_chunk(value: &Value) -> Result<Box<RawValue>> {
    let encoded = value
        .as_str()
        .filter(|source| source.len() <= 90000)
        .ok_or(INVALID)?;
    let decoded = STANDARD.decode(encoded).map_err(|_| INVALID)?;
    require(
        decoded.len() <= 65536 && STANDARD.encode(&decoded) == encoded,
        INVALID,
    )?;
    serde_json::from_slice(&decoded).map_err(|_| INVALID)
}
fn required_offset(value: &Value, name: &str) -> Result<u64> {
    let Some(number) = value.get(name) else {
        return Ok(0);
    };
    match number.as_str() {
        Some(text) => attachment_length(text).ok_or(INVALID),
        None => number
            .as_u64()
            .filter(|v| *v <= wire::SAFE as u64)
            .ok_or(INVALID),
    }
}
fn length(value: u64) -> Value {
    if value > wire::SAFE as u64 {
        json!(value.to_string())
    } else {
        json!(value)
    }
}
impl Host {
    pub fn retained_dialogs(
        &self,
        module: &str,
        installation: &str,
    ) -> Result<Vec<RecoveredDialog>> {
        require(plugin_key(module) && is_id(installation), INVALID)?;
        let record = self.previous(module).ok_or(DENIED)?;
        require(record["installationId"] == installation, DENIED)?;
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let db = &stores.db[3];
        let mut query = db.prepare("SELECT draft_id,workspace_id,panel_id,view_key,package_digest FROM plugin_dialog_drafts WHERE installation_id=? AND module_key=? ORDER BY updated_at DESC,draft_id LIMIT 129")?;
        let rows = query
            .query_map(params![installation, module], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    DialogOwner {
                        installation: installation.into(),
                        module: module.into(),
                        workspace: row.get(1)?,
                        panel: row.get(2)?,
                        view: row.get(3)?,
                        package: row.get(4)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        require(rows.len() <= 128, BAD)?;
        rows.into_iter()
            .map(|(request, owner)| DialogDraft::read(db, &request, &owner)?.recovered())
            .collect()
    }
    fn dialog_surface(&self, ctx: &Context, key: &str) -> Result<Arc<Surface>> {
        require(is_id(key), INVALID)?;
        let surface = self.views.lock().unwrap().surface(key).ok_or(MISSING)?;
        ctx.check_current().map_err(|_| DENIED)?;
        require(surface.allows_dialog(ctx), DENIED)?;
        Ok(surface)
    }
    pub(super) fn open_dialog(&self, ctx: &Context, input: &Value) -> Result<Value> {
        let actor = caller(ctx)?;
        let view = actor.view.as_ref().ok_or(UI_UNAVAILABLE)?;
        let surface = self.dialog_surface(ctx, string(view, "surfaceId"))?;
        require(
            Arc::ptr_eq(&actor.binding, &surface.binding),
            UI_UNAVAILABLE,
        )?;
        let read_only = ctx.read_only || surface.description["readOnly"] == true;
        require(
            !read_only || surface.description["mount"] != "mobileBento",
            UI_UNAVAILABLE,
        )?;
        require(
            shape(
                input,
                "prompt resultOperation context",
                "completionOperation",
            ) && plugin_key(string(input, "resultOperation"))
                && input
                    .get("completionOperation")
                    .is_none_or(Value::is_string),
            INVALID,
        )?;
        let result_key = string(input, "resultOperation");
        let completion_key = string(input, "completionOperation");
        let result = surface
            .binding
            .package
            .operations
            .get(result_key)
            .ok_or(DENIED)?;
        require(
            !read_only || result.descriptor.domain_operation_key == "read",
            DENIED,
        )?;
        if !completion_key.is_empty() {
            let completion = surface
                .binding
                .package
                .operations
                .get(completion_key)
                .ok_or(DENIED)?;
            require(
                completion_key != result_key
                    && (!read_only || completion.descriptor.domain_operation_key == "read"),
                DENIED,
            )?;
        }
        let prompt = Prompt::parse(&encode(&input["prompt"])?).ok_or(INVALID)?;
        let mut initial = if let Some(source) = prompt.as_value().get("source") {
            let binding = &surface.binding;
            let session = self.root.record_session(
                binding.key(),
                &binding.installation,
                true,
                false,
                binding.as_ref(),
            )?;
            Some(DialogEditor::create(&self.root, |append| {
                session.visit_dialog(source, append)
            })?)
        } else {
            None
        };
        let preview = if string(prompt.as_value(), "kind") == "markdown" {
            initial.take()
        } else {
            None
        };
        let request = id()?;
        let mut draft = DialogDraft::new(
            request.clone(),
            surface.dialog_owner(),
            prompt,
            input,
            read_only,
            initial,
        )?;
        for confirmed in [true, false] {
            require(result.input.accepts(&draft.callback(confirmed)?), INVALID)?;
        }
        let slot = self
            .views
            .lock()
            .unwrap()
            .reserve_dialog(string(view, "surfaceId"), surface.client.as_deref())?;
        let mut shown = surface.dialogs.lock().unwrap();
        let active = shown
            .iter()
            .rev()
            .find(|item| !matches!(item.phase, Phase::Completed(_)));
        if let Some(active) = active {
            require(
                actor.dialog_delivery.as_ref().is_some_and(|callback| {
                    Arc::ptr_eq(&callback.surface, &surface)
                        && callback.request == active.id
                        && matches!(active.phase, Phase::Queued)
                }),
                CONFLICT,
            )?;
        }
        require(shown.len() < 2, UI_UNAVAILABLE)?;
        {
            let stores = self.root.inner.lock().unwrap();
            stores.check()?;
            let tx = stores.db[3].unchecked_transaction()?;
            draft.insert(&tx)?;
            require(
                surface.dialog_live() && surface.dialog_panel(&stores)?,
                DENIED,
            )?;
            if let Some(editor) = &mut draft.editor {
                editor.retain();
            }
            tx.commit().map_err(|_| UNKNOWN)?;
        }
        require(surface.allows_dialog(ctx), UNKNOWN)?;
        shown.push(DialogPresentation {
            _slot: slot,
            id: request.clone(),
            preview,
            prompt: draft.prompt.as_value().clone(),
            phase: Phase::Waiting,
        });
        self.controls_changed();
        Ok(json!({"requestId":request}))
    }
    pub(super) fn dialog_transport(
        &self,
        ctx: &Context,
        action: &str,
        input: &Value,
    ) -> Result<CallEffect> {
        let allowed = match action {
            "read" => "revision part offset",
            "edit" => "revision start end insertBase64 titleBase64 valuesBase64",
            "submit" => "revision confirmed",
            "ack" => "",
            _ => return Err(UNAVAILABLE),
        };
        let request = string(input, "requestId");
        require(
            shape(input, "surfaceId requestId", allowed) && is_id(request),
            INVALID,
        )?;
        let surface = self.dialog_surface(ctx, string(input, "surfaceId"))?;
        let guard_surface = surface.clone();
        let guard: broker::Current = Arc::new(move |ctx| checked(guard_surface.allows_dialog(ctx)));
        let mut shown = surface.dialogs.lock().unwrap();
        let index = shown
            .iter()
            .position(|item| item.id == request)
            .ok_or(DENIED)?;
        let presentation = &mut shown[index];
        let read_only = ctx.read_only || surface.description["readOnly"] == true;
        let mut queued = false;
        let value = if action == "ack" {
            require(matches!(presentation.phase, Phase::Completed(_)), CONFLICT)?;
            shown.remove(index);
            self.controls_changed();
            Value::Null
        } else if let Phase::Completed(code) = &presentation.phase {
            require(
                action == "read" && string(input, "part").is_empty(),
                CONFLICT,
            )?;
            json!({"requestId":request,"completed":true,"code":code})
        } else {
            let stores = self.root.inner.lock().unwrap();
            stores.check()?;
            let store = &stores.db[3];
            let draft = DialogDraft::read(store, request, &surface.dialog_owner());
            let part = string(input, "part");
            if matches!(presentation.phase, Phase::Queued) && action == "read" && part.is_empty() {
                json!({"requestId":request,"revision":0,"phase":"submitting","prompt":presentation.prompt,
                    "readOnly":true,"textBytes":0,"valuesBytes":0,"completed":false})
            } else {
                let mut draft = draft?;
                let revision = input["revision"].as_i64().unwrap_or_default();
                if action == "read" {
                    let text = draft.editor.as_ref().or(presentation.preview.as_ref());
                    if part.is_empty() {
                        json!({"requestId":request,"revision":draft.revision,"phase":draft.phase,"prompt":draft.prompt.as_value(),
                            "readOnly":draft.body.read_only,"textEncoding":"utf16le","textBytes":length(text.map_or(0,DialogEditor::length)),"valuesBytes":draft.values().len(),"completed":false})
                    } else {
                        require(revision == draft.revision, CONFLICT)?;
                        let offset = required_offset(input, "offset")?;
                        let (total, chunk) = match part {
                            "text" => {
                                let editor = text.ok_or(INVALID)?;
                                let base = stores.path.clone();
                                drop(stores);
                                let chunk = editor.wire(&base, offset)?;
                                let stores = self.root.inner.lock().unwrap();
                                stores.check()?;
                                require(
                                    surface.dialog_live()
                                        && surface.dialog_panel(&stores)?
                                        && DialogDraft::read(
                                            &stores.db[3],
                                            request,
                                            &surface.dialog_owner(),
                                        )?
                                        .revision
                                            == revision,
                                    CONFLICT,
                                )?;
                                (editor.length(), chunk)
                            }
                            "values" => {
                                let body = draft.values();
                                require(offset <= body.len() as u64, INVALID)?;
                                let start = offset as usize;
                                (
                                    body.len() as u64,
                                    body[start..(start + 49152).min(body.len())].to_vec(),
                                )
                            }
                            _ => return Err(INVALID),
                        };
                        json!({"offset":length(offset),"totalBytes":length(total),"contentBase64":STANDARD.encode(chunk)})
                    }
                } else {
                    require(
                        matches!(presentation.phase, Phase::Waiting)
                            && draft.phase == "waiting"
                            && revision == draft.revision,
                        CONFLICT,
                    )?;
                    let base = stores.path.clone();
                    drop(stores);
                    if action == "edit" {
                        require(!read_only && !draft.body.read_only, DENIED)?;
                        if let Some(encoded) = input.get("valuesBase64") {
                            require(
                                !input.as_object().is_some_and(|fields| {
                                    fields.contains_key("insertBase64")
                                        || fields.contains_key("titleBase64")
                                }) && required_offset(input, "start")? == 0
                                    && required_offset(input, "end")? == 0,
                                INVALID,
                            )?;
                            draft.edit_form(protected_chunk(encoded)?)?;
                        } else {
                            let insert = protected_chunk(&input["insertBase64"])?;
                            let title =
                                input.get("titleBase64").map(protected_chunk).transpose()?;
                            draft.edit_text(
                                &base,
                                required_offset(input, "start")?,
                                required_offset(input, "end")?,
                                &insert,
                                title,
                            )?;
                        }
                    }
                    let stores = self.root.inner.lock().unwrap();
                    stores.check()?;
                    require(stores.path == base, DENIED)?;
                    let tx = stores.db[3].unchecked_transaction()?;
                    if action == "edit" {
                        draft.update(&tx, "waiting", None, true)?;
                    } else {
                        let choice = input["confirmed"].as_bool().ok_or(INVALID)?;
                        let shape = draft.callback(choice)?;
                        let operation = surface
                            .binding
                            .package
                            .operations
                            .get(&draft.body.result_operation)
                            .ok_or(DENIED)?;
                        require(operation.input.accepts(&shape), INVALID)?;
                        require(
                            !read_only || operation.descriptor.domain_operation_key == "read",
                            DENIED,
                        )?;
                        draft.update(&tx, "submitting", Some(choice), false)?;
                        queued = true;
                    }
                    require(
                        surface.dialog_live() && surface.dialog_panel(&stores)?,
                        DENIED,
                    )?;
                    tx.commit().map_err(|_| UNKNOWN)?;
                    if queued {
                        presentation.phase = Phase::Queued;
                        self.dialog_deliveries.lock().unwrap().push_back(Arc::new(
                            DialogDelivery {
                                surface: surface.clone(),
                                request: request.into(),
                                input_open: AtomicBool::new(false),
                            },
                        ));
                        self.wake.notify_all();
                        Value::Null
                    } else {
                        json!({"revision":draft.revision})
                    }
                }
            }
        };
        let mut response = CallEffect::result(&value);
        response.current = Some(guard);
        Ok(response)
    }
    pub(super) fn dialog_tick(self: &Arc<Self>) -> bool {
        let callback = {
            let mut queue = self.dialog_deliveries.lock().unwrap();
            let Some(index) = queue.iter().position(|task| {
                !task
                    .surface
                    .binding
                    .service
                    .as_ref()
                    .is_some_and(|service| service.busy())
            }) else {
                return false;
            };
            queue.remove(index).unwrap()
        };
        let outcome = self.deliver_dialog(&callback);
        if outcome.is_err() {
            let _ = self.finish_dialog(&callback, "unknown");
        }
        let mut shown = callback.surface.dialogs.lock().unwrap();
        if let Some(item) = shown.iter_mut().find(|item| item.id == callback.request) {
            item.phase =
                Phase::Completed(outcome.err().map_or(String::new(), |error| error.0.into()));
        }
        self.controls_changed();
        true
    }
    fn finish_dialog(&self, callback: &DialogDelivery, phase: &str) -> Result<()> {
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let db = &stores.db[3];
        let mut draft = DialogDraft::read(db, &callback.request, &callback.surface.dialog_owner())?;
        let tx = db.unchecked_transaction()?;
        draft.update(&tx, phase, None, false)?;
        let release = phase == "delivered"
            && draft.body.confirmed == Some(true)
            && draft.body.completion_operation.is_some();
        if phase == "delivered" {
            require(
                callback.surface.dialog_live() && callback.surface.dialog_panel(&stores)?,
                DENIED,
            )?;
            if release {
                draft.release(&tx)?;
            }
        }
        tx.commit().map_err(|_| UNKNOWN)?;
        if release && let Some(editor) = draft.editor {
            let base = stores.path.clone();
            drop(stores);
            editor.remove(&base);
        }
        Ok(())
    }
    fn deliver_dialog(self: &Arc<Self>, callback: &Arc<DialogDelivery>) -> Result<()> {
        let surface = &callback.surface;
        let mut ctx = Context::default();
        ctx.view_client = surface.client.clone();
        let guard = surface.clone();
        let ctx = ctx.with_current(Arc::new(move |ctx| checked(guard.allows_dialog(ctx))));
        ctx.check_current().map_err(|_| DENIED)?;
        let (body, confirmed, value, editor) = {
            let stores = self.root.inner.lock().unwrap();
            stores.check()?;
            let draft =
                DialogDraft::read(&stores.db[3], &callback.request, &surface.dialog_owner())?;
            require(draft.phase == "submitting", CONFLICT)?;
            let choice = draft.body.confirmed.ok_or(BAD)?;
            (
                draft.body.clone(),
                choice,
                draft.callback(choice)?,
                draft.editor.is_some(),
            )
        };
        let mut ctx = ctx;
        ctx.read_only = body.read_only;
        let actor = Caller {
            binding: surface.binding.clone(),
            stack: vec![],
            callback: false,
            view: Some(surface.description.clone()),
            file_reader: Some(surface.file_reader.clone()),
            dialog_delivery: Some(callback.clone()),
        };
        let provider = actor.binding.key().to_owned();
        let broker = self.directory.bind(
            Some(Arc::new(actor)),
            Some(Arc::new(move |entry| entry.provider == provider)),
        );
        let result = format!("{}/{}", surface.binding.key(), body.result_operation);
        let result_input = raw(&value)?;
        callback
            .input_open
            .store(confirmed && editor && !body.read_only, Ordering::Release);
        let answer = broker.invoke(&ctx, &result, Some(&result_input));
        callback.input_open.store(false, Ordering::Release);
        let answer = unpack(answer)?;
        ctx.check_current().map_err(|_| UNKNOWN)?;
        if let Some(completion) = body.completion_operation.filter(|_| confirmed) {
            let operation = format!("{}/{completion}", surface.binding.key());
            unpack(broker.invoke(&ctx, &operation, Some(&raw(&answer)?))).map_err(|_| UNKNOWN)?;
            ctx.check_current().map_err(|_| UNKNOWN)?;
        }
        self.finish_dialog(callback, "delivered")
            .map_err(|_| UNKNOWN)
    }
    pub(super) fn upload_dialog(&self, ctx: &Context, input: &Value) -> Result<Value> {
        let actor = caller(ctx)?;
        let callback = actor.dialog_delivery.as_ref().ok_or(DENIED)?;
        let surface = &callback.surface;
        let active = || {
            callback.input_open.load(Ordering::Acquire) && surface.dialog_live() && !ctx.cancelled()
        };
        require(
            !ctx.read_only && Arc::ptr_eq(&actor.binding, &surface.binding) && active(),
            DENIED,
        )?;
        ctx.check_current().map_err(|_| DENIED)?;
        require(
            shape(
                input,
                "fileId requestId expectedRevision input",
                "fileExtension mime expectedState prefixEdits",
            ),
            INVALID,
        )?;
        let owner = surface.dialog_owner();
        let (base, source, editor) = {
            let stores = self.root.inner.lock().unwrap();
            stores.check()?;
            let draft = DialogDraft::read(&stores.db[3], &callback.request, &owner)?;
            require(
                draft.phase == "submitting"
                    && draft.body.confirmed == Some(true)
                    && !draft.body.read_only,
                DENIED,
            )?;
            let source = draft
                .prompt
                .as_value()
                .get("source")
                .cloned()
                .ok_or(DENIED)?;
            let editor = draft.editor.ok_or(DENIED)?;
            require(
                input["input"] == editor.reference(&callback.request),
                DENIED,
            )?;
            (stores.path.clone(), source, editor)
        };
        let text = editor.plain(&base)?;
        let binding = &actor.binding;
        self.root
            .record_session(
                binding.key(),
                &binding.installation,
                true,
                true,
                binding.as_ref(),
            )?
            .prepare_dialog_upload(input, &source, text, |db| {
                let draft = DialogDraft::read(db, &callback.request, &owner)?;
                let editor = draft.editor.as_ref().ok_or(DENIED)?;
                require(
                    active()
                        && draft.phase == "submitting"
                        && draft.body.confirmed == Some(true)
                        && !draft.body.read_only
                        && input["input"] == editor.reference(&callback.request),
                    DENIED,
                )
            })
    }
}
