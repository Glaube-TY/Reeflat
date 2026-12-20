use super::*;
pub(super) struct Surface {
    pub(super) client: Option<String>,
    pub(super) binding: Arc<Binding>,
    pub(super) description: Value,
    declaration: Value,
    pub(super) alive: Arc<AtomicBool>,
    pub(super) dialogs_enabled: bool,
    pub(super) dialogs: Mutex<Vec<dialogs::DialogPresentation>>,
    menu: Mutex<Option<(String, Vec<Value>, Value)>>,
    navigation: Mutex<Option<(Value, bool)>>,
}
impl Drop for Surface {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release)
    }
}
#[derive(Default)]
pub(super) struct Views {
    generation: i64,
    mounted: BTreeMap<String, Arc<Surface>>,
}
impl Views {
    pub fn surface(&self, key: &str) -> Option<Arc<Surface>> {
        self.mounted.get(key).cloned()
    }
    pub fn len(&self) -> usize {
        self.mounted.len()
    }
    pub fn clear(&mut self) {
        self.retire("")
    }
    pub fn retire(&mut self, key: &str) {
        self.mounted.retain(|_, s| {
            if key.is_empty() || s.binding.key() == key {
                s.alive.store(false, Ordering::Release);
                false
            } else {
                true
            }
        })
    }
}
impl Surface {
    fn describe(&self, h: &Host) -> Value {
        let mut d = self.description.clone();
        d["contentRevision"] = json!(h.revision.load(Ordering::Acquire));
        if let Some((v, _)) = &*self.navigation.lock().unwrap() {
            d["navigation"] = v.clone()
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
        self.hub.lock().unwrap().release_client(client);
        self.wake.notify_all();
        self.views.lock().unwrap().mounted.retain(|_, view| {
            if view.client.as_deref() == Some(client) {
                view.alive.store(false, Ordering::Release);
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
        if v["dialogs"] == true {
            let selected = views.mounted.values().filter(|other| other.dialogs_enabled);
            require(
                selected.clone().count() < if mount == "mobileBento" { 15 } else { 16 },
                UNAVAILABLE,
            )?;
            require(
                !selected.into_iter().any(|other| {
                    other.client == ctx.view_client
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
        if !self.options.capabilities.is_empty() {
            d["clientCapabilities"] = json!(self.options.capabilities)
        }
        if let Some(r) = declaration.get("resources") {
            d["resources"] = r.clone()
        }
        let lease = Arc::new(Surface {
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
        actor: &Caller,
        target: &str,
        view: &str,
        detail: Option<Value>,
    ) -> Result<Value> {
        let origin = actor.view.as_ref().ok_or(DENIED)?;
        let views = self.views.lock().unwrap();
        let surface = views
            .mounted
            .get(string(origin, "surfaceId"))
            .ok_or(DENIED)?;
        require(
            surface.alive.load(Ordering::Acquire) && Arc::ptr_eq(&surface.binding, &actor.binding),
            DENIED,
        )?;
        let mut request = json!({"id":id()?,"moduleKey":target,"viewKey":view});
        if let Some(w) = origin.get("workspaceId") {
            request["workspaceId"] = w.clone()
        }
        if let Some(v) = detail {
            request["detail"] = v
        }
        let mut ticket = surface.navigation.lock().unwrap();
        require(ticket.is_none(), BUSY)?;
        *ticket = Some((request, false));
        Ok(Value::Null)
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
        let menu = op.starts_with("platform.views.menu.");
        let api = lease.broker(self, menu);
        let mut response = match op {
            "platform.views.close" => {
                require(shape(v, "surfaceId", ""), INVALID)?;
                lease.alive.store(false, Ordering::Release);
                self.views.lock().unwrap().mounted.remove(surface);
                return Ok(CallEffect::result(&true));
            }
            "platform.views.describe" | "platform.views.discover" => {
                require(shape(v, "surfaceId", ""), INVALID)?;
                if op.ends_with("discover") {
                    CallEffect::result(&api.discover(&ctx.with_view_query()))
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
                let bytes = lease.binding.package.files.get(name).ok_or(MISSING)?;
                let offset = v
                    .get("offset")
                    .map_or(Some(0), Value::as_u64)
                    .filter(|n| *n <= bytes.len() as u64)
                    .ok_or(INVALID)? as usize;
                let end = (offset + 65536).min(bytes.len());
                let mime = match name.rsplit('.').next() {
                    Some("svg") => "image/svg+xml",
                    Some("png") => "image/png",
                    Some("webp") => "image/webp",
                    Some("jpeg" | "jpg") => "image/jpeg",
                    _ => "application/octet-stream",
                };
                CallEffect::result(
                    &json!({"mime":mime,"offset":offset,"totalBytes":bytes.len(),"nextOffset":(end<bytes.len()).then_some(end),"contentBase64":STANDARD.encode(&bytes[offset..end])}),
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
                    ctx = ctx.with_view_query()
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
                let (request, claimed) = ticket.as_mut().ok_or(MISSING)?;
                require(
                    request["id"] == v["requestId"] && *claimed != claim,
                    CONFLICT,
                )?;
                if claim {
                    *claimed = true
                } else {
                    if v["failed"] != true {
                        let target = views
                            .mounted
                            .values()
                            .find(|s| {
                                s.description["moduleKey"] == request["moduleKey"]
                                    && s.description["viewKey"] == request["viewKey"]
                                    && ((is_id(string(v, "panelId"))
                                        && s.description["panelId"] == v["panelId"]
                                        && s.description["workspaceId"] == request["workspaceId"])
                                        || (s.description["surfaceId"] == v["targetSurfaceId"]
                                            && s.description["generation"]
                                                == v["targetGeneration"]
                                            && s.description["mount"] == "mobilePrimary"))
                            })
                            .ok_or(DENIED)?;
                        require(target.binding.live(), DENIED)?
                    }
                    *ticket = None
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
