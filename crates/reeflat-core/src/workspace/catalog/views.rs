use super::*;
struct Navigation {
    request: Value,
    claimed: bool,
    reply: std::sync::mpsc::Sender<Option<Arc<Surface>>>,
}
pub(super) struct Surface {
    pub(super) file_reader: Arc<file_cache::Reader>,
    pub(super) client: Option<String>,
    pub(super) binding: Arc<Binding>,
    pub(super) description: Value,
    declaration: Value,
    pub(super) alive: Arc<AtomicBool>,
    pub(super) dialogs_enabled: bool,
    pub(super) dialogs: Mutex<Vec<dialogs::DialogPresentation>>,
    menu: Mutex<Option<(String, Vec<Value>, Value)>>,
    navigation: Mutex<Option<Navigation>>,
}
impl Drop for Surface {
    fn drop(&mut self) {
        self.retire();
    }
}
impl Surface {
    fn retire(&self) {
        self.alive.store(false, Ordering::Release);
        self.file_reader.close();
    }
}
#[derive(Default)]
pub(super) struct Views {
    pub(super) generation: i64,
    mounted: BTreeMap<String, Arc<Surface>>,
    protected: BTreeMap<String, (Option<String>, Weak<()>)>,
}
impl Views {
    pub(super) fn reserve_dialog(
        &mut self,
        surface: &str,
        client: Option<&str>,
    ) -> Result<Arc<()>> {
        self.protected
            .retain(|_, (_, slot)| slot.strong_count() > 0);
        if let Some((_, active)) = self.protected.get(surface)
            && let Some(slot) = active.upgrade()
        {
            return Ok(slot);
        }
        require(
            self.protected.len() < 16
                && (client.is_none()
                    || self
                        .protected
                        .values()
                        .filter(|(owner, _)| owner.as_deref() == client)
                        .count()
                        < 8),
            Error("plugin_ui_unavailable"),
        )?;
        let slot = Arc::new(());
        self.protected.insert(
            surface.into(),
            (client.map(str::to_owned), Arc::downgrade(&slot)),
        );
        Ok(slot)
    }
    pub fn surface(&self, key: &str) -> Option<Arc<Surface>> {
        self.mounted.get(key).cloned()
    }
    pub(super) fn controls(&self, ctx: &Context, ids: &[Value]) -> Vec<Arc<Surface>> {
        ids.iter()
            .filter_map(|id| self.surface(id.as_str()?))
            .filter(|view| view.client == ctx.view_client && view.binding.live())
            .collect()
    }
    pub fn len(&self) -> usize {
        self.mounted.len()
    }
    pub fn clear(&mut self) {
        self.retire("")
    }
    pub fn retire(&mut self, key: &str) {
        self.generation += 1;
        self.mounted.retain(|_, s| {
            if key.is_empty() || s.binding.key() == key {
                s.retire();
                false
            } else {
                true
            }
        })
    }
}
impl Surface {
    fn sources(&self, h: &Host) -> (Vec<String>, String) {
        let b = &self.binding;
        let m = &b.package.manifest;
        let accepts = |key: &str| {
            array(&self.declaration, "operations")
                .iter()
                .any(|k| k == key)
                && b.package
                    .operations
                    .get(key)
                    .is_some_and(|op| op.descriptor.domain_operation_key == "read")
        };
        let calendar = accepts("sources") && accepts("source-items");
        let datasets = array(m, "requiredFeatures")
            .iter()
            .any(|f| f == "dataset-query@1");
        if !calendar
            && !datasets
            && ["apiDependencies", "entitySourceIntents", "semanticIntents"]
                .iter()
                .all(|key| array(m, key).is_empty())
        {
            return (Vec::new(), String::new());
        }
        let bindings = h.bindings.lock().unwrap().clone();
        let mut domains = Vec::new();
        let mut identities = String::new();
        for (key, provider) in bindings {
            if h.source_allowed(b, &provider, calendar, datasets) {
                identities.push_str(&provider.activation);
                domains.push(key)
            }
        }
        (domains, digest(identities.as_bytes()))
    }
    pub(super) fn control(&self, h: &Host) -> Value {
        let navigating = self.navigation.lock().unwrap().is_some();
        let dialog = !self.dialogs.lock().unwrap().is_empty();
        json!({"surfaceId": self.description["surfaceId"], "navigating": navigating, "dialog": dialog,"sourceRevision":self.sources(h).1})
    }
    fn describe(&self, h: &Host) -> Value {
        let mut d = self.description.clone();
        let (domains, revision) = self.sources(h);
        d["sourceDomains"] = json!(domains);
        d["sourceRevision"] = json!(revision);
        d["accessGeneration"] = json!(h.accounts.generation());
        d["contentRevision"] = json!(h.content_revision(self.binding.key()));
        if let Some(ticket) = &*self.navigation.lock().unwrap() {
            d["navigation"] = ticket.request.clone()
        }
        if let Some(dialog) = self.dialogs.lock().unwrap().first() {
            d["dialogRequestId"] = json!(dialog.id());
        }
        d
    }
    fn broker(&self, h: &Host, menu: bool) -> Broker {
        let b = self.binding.clone();
        let d = self.declaration.clone();
        let actor = Caller {
            binding: b.clone(),
            stack: vec![],
            callback: false,
            view: Some(self.description.clone()),
            file_reader: Some(self.file_reader.clone()),
            dialog_delivery: None,
        };
        h.directory.bind(
            Some(Arc::new(actor)),
            Some(Arc::new(move |op| {
                if menu {
                    return op.provider == b.key()
                        && array(&d, "menus")
                            .iter()
                            .any(|m| m["operationKey"] == op.operation_key);
                }
                if !op.provider.is_empty() {
                    return op.provider == b.key()
                        && !(b.builtin && op.operation_id == "launcher/launch-outcome")
                        && (!op.api_contract_key.is_empty()
                            || array(&d, "operations")
                                .iter()
                                .any(|k| k == &op.operation_key));
                }
                matches!(
                    op.operation_id.as_str(),
                    "identity.allocate"
                        | "system.status"
                        | "system.environment"
                        | "system.links.open"
                        | "ui.dialog.open"
                        | "ui.view.context"
                ) || ["files.", "data.", "config."]
                    .iter()
                    .any(|prefix| op.operation_id.starts_with(prefix))
            })),
        )
    }
}
impl Host {
    pub fn extension(&self, ctx: &Context, op: &str, input: &RawValue) -> CallEffect {
        if !op.starts_with("platform.views.") || !ctx.transport.is_empty() {
            return CallEffect::failure(fault(DENIED));
        }
        self.api().invoke(ctx, op, Some(input))
    }
    pub fn close_view_client(&self, client: &str) {
        self.archives.release_client(client);
        self.hub.lock().unwrap().release_client(client);
        self.wake.notify_all();
        let mut views = self.views.lock().unwrap();
        views.generation += 1;
        views.mounted.retain(|_, view| {
            if view.client.as_deref() == Some(client) {
                view.retire();
                false
            } else {
                true
            }
        })
    }
    pub fn suspend_views(&self) {
        self.views.lock().unwrap().clear()
    }
    fn mount(&self, ctx: &Context, v: &Value) -> Result<Value> {
        let mount = string(v, "mount");
        let (key, host) = match mount {
            "desktop" => {
                require(
                    shape(v, "key viewKey mount workspaceId panelId", "dialogs")
                        && is_id(string(v, "workspaceId"))
                        && is_id(string(v, "panelId")),
                    INVALID,
                )?;
                (string(v, "key"), "desktopCanvas")
            }
            "mobilePrimary" => {
                require(shape(v, "pluginKey viewKey mount", "dialogs"), INVALID)?;
                (string(v, "pluginKey"), "mobilePage")
            }
            "mobileBento" => {
                require(
                    shape(v, "pluginKey viewKey mount cardId", "dialogs")
                        && is_id(string(v, "cardId")),
                    INVALID,
                )?;
                (string(v, "pluginKey"), "mobileBento")
            }
            _ => return Err(INVALID),
        };
        require(
            plugin_key(key)
                && plugin_key(string(v, "viewKey"))
                && v.get("dialogs").is_none_or(Value::is_boolean),
            INVALID,
        )?;
        require(
            (mount != "desktop")
                == (ctx.view_client.is_some() && !ctx.browser_desktop
                    || matches!(self.options.frontend.as_str(), "mobile" | "android")),
            DENIED,
        )?;
        require(
            key != "files"
                || ctx.view_client.is_none()
                    && self.options.backend == "windows"
                    && self.options.frontend == "desktop"
                    && mount == "desktop",
            DENIED,
        )?;
        let b = self.binding(key)?;
        let mut declaration = array(&b.package.manifest, "views")
            .iter()
            .find(|d| d["key"] == v["viewKey"] && array(d, "hosts").iter().any(|h| h == host))
            .ok_or(DENIED)?
            .clone();
        if b.builtin && key == "welcome" && declaration["key"] == "main" {
            declaration["resources"] = json!([b.package.manifest["appIcon"]]);
        }
        require(
            self.environment(EnvironmentSupport::decode(&declaration["environments"]).as_ref()),
            UNAVAILABLE,
        )?;
        if mount == "desktop" {
            let stores = self.root.inner.lock().unwrap();
            stores.check()?;
            require(
                stores.db[1]
                    .prepare(&format!(
                        "SELECT 1{PANEL_SCOPE} AND p.panel_id=? AND p.module_key=? AND p.view_key=?"
                    ))?
                    .exists(params![
                        string(v, "workspaceId"),
                        string(v, "panelId"),
                        key,
                        string(v, "viewKey")
                    ])?,
                DENIED,
            )?;
        }
        let surface = id()?;
        let mut views = self.views.lock().unwrap();
        require(b.live(), DENIED)?;
        let limit = match mount {
            "desktop" => 32,
            "mobileBento" => 15,
            _ => 16,
        };
        let mut selected = views
            .mounted
            .values()
            .filter(|other| other.client == ctx.view_client);
        require(views.len() < 128 && selected.clone().count() < limit, BUSY)?;
        for (owner, limit) in [
            (false, &b.package.manifest["maxInstances"]),
            (true, &declaration["maxInstances"]),
        ] {
            if let Some(limit) = limit.as_u64() {
                require(
                    views
                        .mounted
                        .values()
                        .filter(|s| {
                            s.client == ctx.view_client
                                && (mount != "desktop"
                                    || s.description["workspaceId"] == v["workspaceId"])
                                && s.binding.key() == key
                                && (!owner || s.declaration["key"] == declaration["key"])
                        })
                        .count()
                        < (limit as usize),
                    BUSY,
                )?
            }
        }
        if mount == "desktop" || v["dialogs"] == true {
            require(
                !selected.any(|other| {
                    (mount == "desktop" || other.dialogs_enabled)
                        && other.binding.key() == key
                        && other.description["mount"] == mount
                        && other.description["viewKey"] == v["viewKey"]
                        && other.description["workspaceId"] == v["workspaceId"]
                        && other.description["panelId"] == v["panelId"]
                        && other.description["cardId"] == v["cardId"]
                }),
                CONFLICT,
            )?;
        }
        views.generation += 1;
        let mut d = json!({"surfaceId":surface,"sessionId":id()?,"generation":views.generation,"moduleKey":key,"viewKey":v["viewKey"],"mount":mount,"entry":"","kind":"component","hasContextMenu":!array(&declaration,"menus").is_empty(),"trustedBuiltin":b.builtin,"readOnly":ctx.read_only});
        for name in ["workspaceId", "panelId", "cardId"] {
            if let Some(value) = v.get(name) {
                d[name] = value.clone()
            }
        }
        d["deviceInspections"] = json!(
            b.package
                .operations
                .keys()
                .filter(|key| b.inspects_device_state(key))
                .collect::<Vec<_>>()
        );
        d["readOperations"] = json!(
            b.package
                .operations
                .values()
                .filter(|op| op.descriptor.domain_operation_key == "read")
                .map(|op| &op.descriptor.operation_key)
                .collect::<Vec<_>>()
        );
        d["viewScope"] = json!(digest(canonical(&json!([
            self.context,
            b.installation,
            b.revision,
            b.package.digest(),
            ctx.read_only,
            ctx.view_client,
        ]))?));
        let caps = self.client_capabilities(ctx);
        if !caps.is_empty() {
            d["clientCapabilities"] = json!(caps)
        }
        if let Some(r) = declaration.get("resources") {
            d["resources"] = r.clone()
        }
        let lease = Arc::new(Surface {
            file_reader: self.root.file_reader(),
            client: ctx.view_client.clone(),
            binding: b,
            description: d,
            declaration,
            alive: Arc::new(AtomicBool::new(true)),
            dialogs_enabled: v["dialogs"] == true,
            dialogs: Mutex::default(),
            menu: Mutex::default(),
            navigation: Mutex::default(),
        });
        let result = lease.describe(self);
        views.mounted.insert(surface, lease);
        Ok(result)
    }
    pub(super) fn navigate(
        &self,
        ctx: &Context,
        actor: &Caller,
        target: &Binding,
        source: &Value,
        entity: &str,
    ) -> Result<Value> {
        let origin = actor.view.as_ref().ok_or(DENIED)?;
        let open = &source["open"];
        let focus = open["focus"] == true;
        let desktop = origin["mount"] == "desktop";
        let (surface, existing) = {
            let views = self.views.lock().unwrap();
            let surface = views.surface(string(origin, "surfaceId")).ok_or(DENIED)?;
            require(
                surface.client == ctx.view_client
                    && surface.alive.load(Ordering::Acquire)
                    && Arc::ptr_eq(&surface.binding, &actor.binding),
                DENIED,
            )?;
            let existing = views
                .mounted
                .values()
                .find(|candidate| {
                    desktop
                        && !focus
                        && candidate.client == surface.client
                        && candidate.description["workspaceId"] == origin["workspaceId"]
                        && candidate.description["moduleKey"] == target.key()
                        && candidate.description["viewKey"] == open["viewKey"]
                        && candidate.description["mount"] == "desktop"
                        && candidate.description["readOnly"] != true
                        && candidate.alive.load(Ordering::Acquire)
                })
                .cloned();
            (surface, existing)
        };
        let navigated = existing.is_none();
        let destination = if let Some(existing) = existing {
            existing
        } else {
            let mut request =
                json!({"id":id()?,"moduleKey":target.key(),"viewKey":open["viewKey"]});
            if desktop {
                request["workspaceId"] = origin["workspaceId"].clone();
            }
            if focus {
                request["detail"] = json!({"operationKey":open["operationKey"],"entityId":entity});
            }
            self.navigation_reply(ctx, &surface, request)?
        };
        let current = || {
            surface.alive.load(Ordering::Acquire)
                && destination.alive.load(Ordering::Acquire)
                && std::ptr::eq(destination.binding.as_ref(), target)
                && target.current()
                && ctx.check_current().is_ok()
        };
        let description = &destination.description;
        let complete = || -> Result<Value> {
            require(current(), DENIED)?;
            self.check_entity(target, source, entity)?;
            if !focus {
                let input = json!({"surfaceId":description["surfaceId"],"operationId":format!("{}/{}",target.key(),string(open,"operationKey")),"input":{"id":entity}});
                unpack(self.view(ctx, "platform.views.invoke", &input)?)?;
            }
            require(current(), UNKNOWN)?;
            Ok(if desktop {
                json!({"panelId":description["panelId"]})
            } else {
                json!({"surfaceId":description["surfaceId"],"generation":description["generation"]})
            })
        };
        complete().map_err(|err| if navigated { UNKNOWN } else { err })
    }
    pub(super) fn navigation_reply(
        &self,
        ctx: &Context,
        surface: &Surface,
        request: Value,
    ) -> Result<Arc<Surface>> {
        let (reply, receiver) = std::sync::mpsc::channel();
        let focus = request.get("detail").is_some();
        let request_id = request["id"].clone();
        {
            let mut ticket = surface.navigation.lock().unwrap();
            require(ticket.is_none(), CONFLICT)?;
            *ticket = Some(Navigation {
                request,
                claimed: false,
                reply,
            });
        }
        self.controls_changed();
        let until = Instant::now() + Duration::from_secs(5);
        let unavailable = Error("plugin_ui_unavailable");
        while Instant::now() < until
            && surface.alive.load(Ordering::Acquire)
            && ctx.check_current().is_ok()
        {
            match receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(Some(target)) => return Ok(target),
                Ok(None) => return Err(if focus { unavailable } else { UNKNOWN }),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        let ticket = surface
            .navigation
            .lock()
            .unwrap()
            .take_if(|t| t.request["id"] == request_id);
        Err(if ticket.is_none_or(|t| t.claimed) {
            UNKNOWN
        } else {
            unavailable
        })
    }
    pub(super) fn view(&self, ctx: &Context, op: &str, v: &Value) -> Result<CallEffect> {
        if op == "platform.views.open" {
            return self.mount(ctx, v).map(|r| CallEffect::result(&r));
        }
        let surface = string(v, "surfaceId");
        require(is_id(surface), INVALID)?;
        let lease = self
            .views
            .lock()
            .unwrap()
            .mounted
            .get(surface)
            .cloned()
            .ok_or(MISSING)?;
        require(ctx.view_client == lease.client, DENIED)?;
        let alive = lease.alive.clone();
        let b = lease.binding.clone();
        require(b.current(), DENIED)?;
        let guard: broker::Current =
            Arc::new(move |_| checked(alive.load(Ordering::Acquire) && b.live()));
        let mut ctx = ctx.clone().with_current(guard.clone());
        ctx.check_current().map_err(|_| DENIED)?;
        ctx.read_only |= lease.description["readOnly"] == true;
        ctx.transport.clear();
        let bento = lease.description["mount"] == "mobileBento";
        let menu = op.starts_with("platform.views.menu.");
        let api = lease.broker(self, menu);
        let mut response = match op {
            "platform.views.close" => {
                require(shape(v, "surfaceId", ""), INVALID)?;
                lease.retire();
                let mut views = self.views.lock().unwrap();
                views.generation += 1;
                views.mounted.remove(surface);
                return Ok(CallEffect::result(&true));
            }
            "platform.views.describe" | "platform.views.discover" => {
                require(shape(v, "surfaceId", ""), INVALID)?;
                if op.ends_with("discover") {
                    if bento {
                        ctx = ctx.with_view_query();
                    }
                    CallEffect::result(&api.discover(&ctx))
                } else {
                    CallEffect::result(&lease.describe(self))
                }
            }
            "platform.views.resource" => {
                require(shape(v, "surfaceId path", "offset"), INVALID)?;
                let name = string(v, "path");
                require(
                    array(&lease.declaration, "resources").contains(&v["path"]),
                    DENIED,
                )?;
                let package = &lease.binding.package;
                let total = package.resource_size(name)?;
                let offset = v
                    .get("offset")
                    .map_or(Some(0), Value::as_u64)
                    .filter(|n| *n <= total)
                    .ok_or(INVALID)?;
                let end = offset.saturating_add(65536).min(total);
                let bytes = package.resource_range(name, offset, (end - offset) as usize)?;
                require(lease.binding.current(), DENIED)?;
                let mime = match name.rsplit('.').next() {
                    Some("svg") => "image/svg+xml",
                    Some("png") => "image/png",
                    Some("webp") => "image/webp",
                    Some("jpeg" | "jpg") => "image/jpeg",
                    _ => "application/octet-stream",
                };
                CallEffect::result(
                    &json!({"mime":mime,"offset":offset,"totalBytes":total,"nextOffset":(end<total).then_some(end),"contentBase64":STANDARD.encode(&bytes)}),
                )
            }
            "platform.views.invoke" | "platform.views.interact" => {
                let operation = string(v, "operationId");
                if op.ends_with("interact") {
                    require(
                        shape(v, "surfaceId operationId input generation", ""),
                        INVALID,
                    )?;
                    require(
                        v["generation"] == lease.description["generation"]
                            && lease.binding.builtin
                            && lease.description["mount"] == "mobileBento"
                            && !ctx.read_only
                            && array(&lease.declaration, "operations").iter().any(|k| {
                                operation
                                    == format!(
                                        "{}/{}",
                                        lease.binding.key(),
                                        k.as_str().unwrap_or_default()
                                    )
                            }),
                        DENIED,
                    )?
                } else {
                    require(shape(v, "surfaceId operationId input", ""), INVALID)?;
                    if bento {
                        ctx = ctx.with_view_query()
                    }
                }
                api.invoke(&ctx, operation, Some(&raw(&v["input"])?))
            }
            "platform.views.menu.open" => {
                let keys = array(v, "keys");
                require(
                    shape(v, "surfaceId keys input", "")
                        && (1..=32).contains(&keys.len())
                        && canonical(&v["input"])?.len() <= 14000,
                    INVALID,
                )?;
                let available = api.discover(&ctx);
                let mut items = vec![];
                for item in array(&lease.declaration, "menus")
                    .iter()
                    .filter(|m| keys.contains(&m["key"]))
                {
                    items.push(json!({"key":item["key"],"title":item["title"],"group":item["group"],"disabled":!available.iter().any(|d|d.operation_key==item["operationKey"])}))
                }
                require(items.len() == keys.len(), INVALID)?;
                let token = id()?;
                *lease.menu.lock().unwrap() =
                    Some((token.clone(), keys.to_vec(), v["input"].clone()));
                CallEffect::result(&json!({"id":token,"items":items}))
            }
            "platform.views.menu.invoke" | "platform.views.menu.close" => {
                let invoke = op.ends_with("invoke");
                require(
                    shape(
                        v,
                        if invoke {
                            "surfaceId id key"
                        } else {
                            "surfaceId id"
                        },
                        "",
                    ) && is_id(string(v, "id")),
                    INVALID,
                )?;
                let (_, keys, input) = lease
                    .menu
                    .lock()
                    .unwrap()
                    .take_if(|(id, _, _)| *id == v["id"])
                    .ok_or(MISSING)?;
                if !invoke {
                    CallEffect::result(&true)
                } else {
                    require(keys.contains(&v["key"]), DENIED)?;
                    let menu = array(&lease.declaration, "menus")
                        .iter()
                        .find(|m| m["key"] == v["key"])
                        .ok_or(DENIED)?;
                    let mut result = api.invoke(
                        &ctx,
                        &format!("{}/{}", lease.binding.key(), string(menu, "operationKey")),
                        Some(&raw(&input)?),
                    );
                    if result.error.is_none() {
                        result.value = Some(raw(&json!({"key":v["key"],"result":result.value}))?)
                    }
                    result
                }
            }
            "platform.views.navigation.claim" | "platform.views.navigation.complete" => {
                let claim = op.ends_with("claim");
                require(
                    shape(
                        v,
                        "surfaceId requestId",
                        if claim {
                            ""
                        } else {
                            "panelId targetSurfaceId targetGeneration failed"
                        },
                    ) && is_id(string(v, "requestId"))
                        && canonical(v)?.len() <= 1024,
                    INVALID,
                )?;
                let views = self.views.lock().unwrap();
                let mut ticket = lease.navigation.lock().unwrap();
                let active = ticket.as_mut().ok_or(MISSING)?;
                let request = &active.request;
                require(
                    request["id"] == v["requestId"] && active.claimed != claim,
                    CONFLICT,
                )?;
                if claim {
                    active.claimed = true;
                } else {
                    let desktop = lease.description["mount"] == "desktop";
                    let destination = if v["failed"] == true {
                        require(shape(v, "surfaceId requestId failed", ""), INVALID)?;
                        None
                    } else {
                        require(
                            v.get("failed").is_none_or(|f| f == false)
                                && if desktop {
                                    shape(v, "surfaceId requestId panelId", "failed")
                                        && is_id(string(v, "panelId"))
                                } else {
                                    shape(
                                        v,
                                        "surfaceId requestId targetSurfaceId targetGeneration",
                                        "failed",
                                    ) && is_id(string(v, "targetSurfaceId"))
                                },
                            INVALID,
                        )?;
                        let target = views
                            .mounted
                            .values()
                            .find(|s| {
                                s.client == lease.client
                                    && s.description["moduleKey"] == request["moduleKey"]
                                    && s.description["viewKey"] == request["viewKey"]
                                    && if desktop {
                                        s.description["mount"] == "desktop"
                                            && s.description["panelId"] == v["panelId"]
                                            && s.description["workspaceId"]
                                                == request["workspaceId"]
                                    } else {
                                        s.description["mount"] == "mobilePrimary"
                                            && s.description["surfaceId"] == v["targetSurfaceId"]
                                            && s.description["generation"] == v["targetGeneration"]
                                    }
                            })
                            .ok_or(DENIED)?;
                        require(
                            target.binding.live() && target.alive.load(Ordering::Acquire),
                            DENIED,
                        )?;
                        Some(target.clone())
                    };
                    active.reply.send(destination).map_err(|_| MISSING)?;
                    *ticket = None;
                }
                CallEffect::result(&true)
            }
            _ => return Err(UNAVAILABLE),
        };
        response.current = Some(guard);
        Ok(response)
    }
}
impl Host {
    pub(super) fn panel(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        let actor = caller(ctx)?;
        if op == "ui.view.context" {
            require(v.is_null(), INVALID)?;
            let source = actor.view.as_ref().ok_or(Error("plugin_ui_unavailable"))?;
            let mut identity = json!({});
            for name in ["mount", "viewKey", "workspaceId", "panelId", "cardId"] {
                if let Some(value) = source.get(name) {
                    identity[name] = value.clone()
                }
            }
            return Ok(identity);
        }
        let write = op.ends_with("write");
        require(
            shape(v, if write { "value state" } else { "" }, "panel"),
            INVALID,
        )?;
        let panel = if let Some(panel) = v.get("panel") {
            require(
                self.options.frontend != "mobile"
                    && ctx.view_client.is_none()
                    && capabilities::same_panel(actor, panel)
                    && shape(panel, "workspaceId panelId viewKey", ""),
                DENIED,
            )?;
            panel
        } else {
            actor.view.as_ref().ok_or(Error("plugin_ui_unavailable"))?
        };
        let mount = if matches!(string(panel, "mount"), "mobilePrimary" | "mobileBento") {
            PanelMount::Mobile {
                card: string(panel, "cardId"),
            }
        } else {
            PanelMount::Desktop {
                workspace: string(panel, "workspaceId"),
                panel: string(panel, "panelId"),
            }
        };
        let options = &self.options;
        let services = Services {
            root: &self.root,
            device: &self.device,
            catalog_context: &self.context,
            backend: &options.backend,
            frontend: &options.frontend,
            capabilities: &[],
            agent_request: "",
            external_transport: false,
            resources: Some((&self.directory, self)),
        };
        let bytes = encode(&v["value"])?;
        services.panel_preferences(
            ctx,
            actor.binding.key(),
            string(panel, "viewKey"),
            mount,
            write.then_some((string(v, "state"), &bytes)),
        )
    }
}
