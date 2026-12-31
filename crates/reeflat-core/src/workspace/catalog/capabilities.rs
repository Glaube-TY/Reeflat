use super::*;
mod entities;
mod icons;
mod site;
pub use icons::normalize_launcher_icon;
mod programs;
mod resources;

pub(super) fn same_panel(actor: &Caller, panel: &Value) -> bool {
    actor.view.as_ref().is_none_or(|source| {
        ["panelId", "workspaceId", "viewKey"]
            .iter()
            .all(|k| source[*k] == panel[*k])
    })
}

fn link(raw: &str) -> Result<url::Url> {
    require(
        raw.len() <= 8192
            && raw.split_once("://").is_some_and(|(_, tail)| {
                !tail.starts_with(['/', '?', '#'])
                    && !tail
                        .split(['/', '?', '#'])
                        .next()
                        .unwrap_or("")
                        .contains('@')
            })
            && !raw.contains('\\')
            && !raw.chars().any(|c| c.is_whitespace() || c.is_control())
            && raw.split('%').skip(1).all(|s| {
                s.as_bytes()
                    .get(..2)
                    .is_some_and(|p| p.iter().all(u8::is_ascii_hexdigit))
            }),
        INVALID,
    )?;
    let url = url::Url::parse(raw).map_err(|_| INVALID)?;
    require(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some_and(|name| {
                !name.is_empty() && !name.starts_with('.') && !name.contains("..")
            })
            && url.username().is_empty()
            && url.password().is_none()
            && url.port() != Some(0),
        INVALID,
    )?;
    Ok(url)
}

impl Host {
    pub(super) fn checkout_allowed(&self, ctx: &Context, start: bool) -> bool {
        !ctx.external_agent
            && ctx.session().is_none()
            && (ctx.transport.is_empty() && self.options.backend != "docker"
                || self.options.backend == "docker"
                    && ctx.transport == "http"
                    && ctx.browser_session
                    && ctx.view_client.is_some()
                    && (!start || ctx.secure_browser))
    }
    fn client_links(&self, ctx: &Context) -> bool {
        ctx.view_client.is_some()
            || matches!(
                self.options.frontend.as_str(),
                "mobile" | "android" | "browser-desktop" | "browser-mobile"
            )
    }
    pub(super) fn client_capabilities(&self, ctx: &Context) -> &[String] {
        if self.client_links(ctx) {
            static CAPS: std::sync::LazyLock<[String; 3]> = std::sync::LazyLock::new(|| {
                [
                    "system.links.open",
                    "system.links.icon",
                    "system.icons.normalize",
                ]
                .map(String::from)
            });
            &*CAPS
        } else {
            &self.options.capabilities
        }
    }
}
pub(super) fn provider_addresses(host: &str, end: Instant) -> Result<Vec<std::net::IpAddr>> {
    site::resolve(host, end)
}
pub(super) fn provider_public(ip: &std::net::IpAddr) -> bool {
    icons::public(ip)
}
pub trait Platform: Send + Sync {
    fn device_name(&self) -> Option<&str> {
        None
    }
    fn provider_proxy(&self, _target: &str) -> Result<Option<String>> {
        Ok(None)
    }
    fn alarms(&self, _policy: &Value, _plan: &Value) -> Result<bool> {
        Ok(true)
    }
    fn notify(&self, _payload: &Value) -> Result<String> {
        Err(UNAVAILABLE)
    }
    fn supports(&self, operation: &str) -> bool;
    fn forget_directory(&self, _authorization: &str) {}
    fn select(&self, plugin: &str, purpose: &str) -> Result<Option<PathBuf>>;
    fn open_file(&self, path: &Path, hash: &str, size: u64) -> Result<()>;
    fn resolve(&self, host: &str, deadline: Instant) -> Result<Vec<std::net::IpAddr>> {
        site::resolve(host, deadline)
    }
    fn fetch(
        &self,
        url: &str,
        addresses: &[std::net::IpAddr],
        limit: usize,
        deadline: Instant,
    ) -> Result<(Vec<u8>, Option<String>)> {
        site::fetch(url, addresses, limit, deadline)
    }
    fn dispatch(&self, installation: &str, operation: &str, input: &Value) -> Result<Value>;
    fn interact(
        &self,
        installation: &str,
        op: &str,
        input: &Value,
        current: &(dyn Fn() -> bool + Sync),
    ) -> Result<Value> {
        require(current(), DENIED)?;
        if op == "system.resources.select" {
            return self
                .select(string(input, "plugin"), string(input, "slot"))
                .map(|path| json!(path));
        }
        self.dispatch(installation, op, input)
    }
}
fn interaction(
    platform: &dyn Platform,
    b: &Binding,
    op: &str,
    input: &Value,
    current: impl Fn() -> bool + Sync,
) -> Result<Value> {
    require(b.live() && current(), DENIED)?;
    let result = reeflat_runner::wait_for_interaction(|end| {
        let valid = || Instant::now() < end && b.live() && current();
        let reply = platform.interact(&b.installation, op, input, &valid);
        if valid() {
            reply
        } else {
            Err(if op.ends_with(".menu") {
                UNKNOWN
            } else {
                DENIED
            })
        }
    });
    result.unwrap_or(Err(if op.ends_with(".menu") {
        UNKNOWN
    } else {
        UNAVAILABLE
    }))
}
fn actor(binding: Arc<Binding>) -> Caller {
    Caller {
        binding,
        stack: vec![],
        callback: false,
        view: None,
        file_reader: None,
        dialog_delivery: None,
    }
}
fn authority(storage: &StorageBinding) -> Result<&Arc<Binding>> {
    (storage.session.as_ref() as &dyn std::any::Any)
        .downcast_ref::<Caller>()
        .map(|c| &c.binding)
        .ok_or(DENIED)
}
impl Resources for Host {
    fn binding(&self, key: &str) -> Option<StorageBinding> {
        let b = self.binding(key).ok()?;
        Some(StorageBinding {
            installation_id: b.installation.clone(),
            revision: b.revision,
            session: Arc::new(actor(b.clone())),
            current: Arc::new(move |_| checked(b.live())),
        })
    }
    fn select(&self, ctx: &Context, plugin: &str, purpose: &str) -> Result<Option<PathBuf>> {
        ctx.check_system_dispatch().map_err(|_| DENIED)?;
        self.options
            .platform
            .as_ref()
            .ok_or(UNAVAILABLE)?
            .select(plugin, purpose)
    }
    fn grant(
        &self,
        storage: &StorageBinding,
        path: &Path,
        export: bool,
        replace: &str,
    ) -> Result<Value> {
        let b = authority(storage)?;
        require(b.current(), DENIED)?;
        self.root
            .record_session(b.key(), &b.installation, true, true, b.as_ref())?
            .set_directory(path, export, (!replace.is_empty()).then_some(replace))
    }
    fn revoke(&self, storage: &StorageBinding, key: &str) -> Result<()> {
        let b = authority(storage)?;
        require(b.current(), DENIED)?;
        self.root
            .record_session(b.key(), &b.installation, true, true, b.as_ref())?
            .revoke_directory(key)
    }
}
impl Host {
    pub(super) fn supported(&self, name: &str) -> bool {
        if name.starts_with("platform.system.actions.")
            || name.starts_with("system.resources.")
            || matches!(
                name,
                "system.icons.normalize" | "system.links.icon" | "system.links.open"
            )
        {
            return true;
        }
        if matches!(
            name,
            "system.status"
                | "system.environment"
                | "system.files.open"
                | "system.files.open-outcome"
        ) {
            return true;
        }
        if name.starts_with("system.") || name.starts_with("platform.system.") {
            return self
                .options
                .platform
                .as_ref()
                .is_some_and(|p| p.supports(name));
        }
        true
    }
    pub(super) fn external(&self, ctx: &Context, b: &Binding, op: &str) -> bool {
        ctx.transport.is_empty() || self.allows_plugin_api(b, op)
    }
    pub(super) fn allows_plugin_api(&self, b: &Binding, op: &str) -> bool {
        match self.setting("plugin-api-access") {
            Ok(None) => true,
            Ok(Some(v)) => {
                v["enabled"] == true
                    && !array(&v, "disabledInstallationIds").contains(&json!(b.installation))
                    && !array(&v, "disabledOperations")
                        .contains(&json!(format!("{}/{op}", b.installation)))
            }
            Err(_) => false,
        }
    }
    fn access(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        require(
            ctx.session().is_none()
                && !ctx.external_agent
                && (!ctx.read_only || !op.ends_with("configure")),
            DENIED,
        )?;
        ctx.check_current().map_err(|_| DENIED)?;
        let mut directory = ctx.clone();
        directory.transport.clear();
        let key = string(v, "key");
        if op.ends_with("operations") {
            require(shape(v, "", "key"), INVALID)?;
            if !key.is_empty() {
                self.binding(key)?;
            }
            let mut list = vec![];
            for d in self.api().discover(&directory).iter().filter(|d| {
                d.provider == key
                    && if key.is_empty() {
                        d.agent.is_some()
                    } else {
                        !d.api_contract_key.is_empty()
                    }
            }) {
                let safety = if d.domain_operation_key == "read" {
                    "read"
                } else {
                    d.agent
                        .as_ref()
                        .map_or("high-impact", |a| a.safety.as_str())
                };
                list.push(json!({"key":if key.is_empty(){&d.operation_id}else{&d.operation_key},"description":d.description,"safety":safety}))
            }
            return Ok(json!(list));
        }
        let old = self.setting("plugin-api-access")?;
        let mut state = digest(old.as_ref().map(encode).transpose()?.unwrap_or_default());
        let mut next = old
            .clone()
            .unwrap_or_else(|| json!({"format":1,"enabled":true,"disabledInstallationIds":[]}));
        if op.ends_with("configure") {
            require(
                shape(
                    v,
                    "context state enabled",
                    "key operation installationId installationRevision",
                ) && v["enabled"].is_boolean(),
                INVALID,
            )?;
            require(
                v["context"] == self.context && v["state"] == state,
                CONFLICT,
            )?;
            let operation = string(v, "operation");
            if key.is_empty() && operation.is_empty() {
                next["enabled"] = v["enabled"].clone()
            } else {
                let (field, scope, add) = if key.is_empty() {
                    require(
                        self.api().discover(&directory).iter().any(|d| {
                            d.operation_id == operation
                                && d.provider.is_empty()
                                && d.agent.is_some()
                        }),
                        DENIED,
                    )?;
                    (
                        "platformOperations",
                        operation.to_owned(),
                        v["enabled"] == true,
                    )
                } else {
                    let b = self.binding(key)?;
                    require(
                        b.installation == v["installationId"]
                            && b.revision == v["installationRevision"],
                        CONFLICT,
                    )?;
                    if operation.is_empty() {
                        (
                            "disabledInstallationIds",
                            b.installation.clone(),
                            v["enabled"] == false,
                        )
                    } else {
                        require(
                            b.package
                                .operations
                                .get(operation)
                                .is_some_and(|o| !o.descriptor.api_contract_key.is_empty()),
                            DENIED,
                        )?;
                        (
                            "disabledOperations",
                            format!("{}/{operation}", b.installation),
                            v["enabled"] == false,
                        )
                    }
                };
                let mut values = array(&next, field).to_vec();
                values.retain(|v| v != &scope);
                if add {
                    values.push(json!(scope))
                }
                values.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
                next[field] = json!(values)
            }
            self.save("plugin-api-access", old.as_ref(), &next)?;
            state = digest(canonical(&next)?.into_bytes());
            self.hub.lock().unwrap().revoke_external();
        } else {
            require(shape(v, "", ""), INVALID)?
        }
        let mut plugins = vec![];
        for b in self.bindings.lock().unwrap().values() {
            let descriptors = b.package.descriptors();
            if descriptors.iter().all(|d| d.api_contract_key.is_empty()) {
                continue;
            }
            let external = descriptors.iter().any(|d| {
                d.transports
                    .iter()
                    .any(|t| matches!(t.as_str(), "http" | "mcp"))
            });
            plugins.push(json!({"key":b.key(),"name":b.package.manifest["name"],"installationId":b.installation,"installationRevision":b.revision,"enabled":!array(&next,"disabledInstallationIds").contains(&json!(b.installation)),"external":external}))
        }
        Ok(
            json!({"enabled":next["enabled"],"state":state,"context":self.context,"plugins":plugins,"disabledOperations":array(&next,"disabledOperations"),"platformOperations":array(&next,"platformOperations")}),
        )
    }
    pub(super) fn capability(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        if op.starts_with("platform.plugins.api-access.") {
            return self.access(ctx, op, v);
        }
        if op == "package.resources.read" {
            require(
                shape(v, "key offset length", "") && canonical(v)?.len() <= 1024,
                INVALID,
            )?;
            let binding = &caller(ctx)?.binding;
            require(binding.current(), DENIED)?;
            let package = &binding.package;
            let path = string(&package.manifest["resources"], string(v, "key"));
            require(!path.is_empty(), DENIED)?;
            let total = package.resource_size(path)?;
            let offset = v["offset"]
                .as_u64()
                .filter(|n| *n <= total)
                .ok_or(INVALID)?;
            let length = v["length"]
                .as_u64()
                .filter(|n| (1..=8192).contains(n))
                .ok_or(INVALID)?;
            let bytes =
                package.resource_range(path, offset, (total - offset).min(length) as usize)?;
            require(binding.current(), DENIED)?;
            return Ok(
                json!({"offset":offset,"totalBytes":total,"sha256":package.resource_digest(path)?,"base64":STANDARD.encode(bytes)}),
            );
        }
        if op == "platform.plugins.resources.read" {
            require(
                shape(
                    v,
                    "context key installationId installationRevision",
                    "path icon offset length",
                ) && canonical(v)?.len() <= 2048,
                INVALID,
            )?;
            let record = self.previous(string(v, "key")).ok_or(MISSING)?;
            require(
                v["context"] == self.context
                    && record["installationId"] == v["installationId"]
                    && record["revision"] == v["installationRevision"],
                CONFLICT,
            )?;
            require(
                record["installed"] == true && (record["source"] == "bundled" || self.permitted()),
                DENIED,
            )?;
            if record["origin"] == "marketplace" {
                self.admit_release(string(v, "key"), &record["proof"])?;
            }
            let p = self.package(&record)?;
            let appearance = &p.manifest["appearance"];
            let name = if let Some(icon) = v.get("icon") {
                require(v.get("path").is_none(), INVALID)?;
                string(&appearance["icons"], icon.as_str().ok_or(INVALID)?)
            } else {
                string(v, "path")
            };
            require(
                !name.is_empty()
                    && (p.manifest["appIcon"] == name
                        || self.binding(p.key()).is_ok()
                            && array(appearance, "resources").contains(&json!(name))),
                DENIED,
            )?;
            let mime = match name.rsplit('.').next() {
                Some("svg") => "image/svg+xml",
                Some("png") => "image/png",
                Some("webp") => "image/webp",
                Some("jpeg" | "jpg") => "image/jpeg",
                Some("css") => "text/css",
                Some("woff2") => "font/woff2",
                _ => return Err(INVALID),
            };
            let total = p.resource_size(name)?;
            let offset = v
                .get("offset")
                .map_or(Some(0), Value::as_u64)
                .filter(|n| *n <= total)
                .ok_or(INVALID)?;
            let length = v
                .get("length")
                .map_or(Some(192 << 10), Value::as_u64)
                .filter(|n| *n <= 192 << 10)
                .ok_or(INVALID)?;
            let count = (total - offset).min(length) as usize;
            let bytes = if count == 0 {
                Vec::new()
            } else {
                p.resource_range(name, offset, count)?
            };
            require(
                self.previous(p.key()).as_ref() == Some(&record)
                    && (p.manifest["appIcon"] == name || self.binding(p.key()).is_ok()),
                CONFLICT,
            )?;
            return Ok(
                json!({"mime":mime,"totalBytes":total,"sha256":p.resource_digest(name)?,"base64":STANDARD.encode(bytes)}),
            );
        }
        if op.starts_with("platform.system.actions.") || op.starts_with("system.resources.") {
            return self.resources(ctx, op, v);
        }
        if op == "system.icons.normalize" || op == "system.links.icon" {
            return self.icon(ctx, op, v);
        }
        if op == "system.launch.outcome" {
            let b = &caller(ctx)?.binding;
            require(
                b.builtin && b.key() == "launcher" && !self.client_links(ctx),
                DENIED,
            )?;
            return self.outcome(b, op, v);
        }
        if op == "system.files.open-outcome" {
            let b = &caller(ctx)?.binding;
            require(b.builtin && matches!(b.key(), "notes" | "tasks"), DENIED)?;
            return self.outcome(b, "system.files.open", v);
        }
        if self.client_links(ctx)
            && (op.starts_with("system.desktop.")
                || op.starts_with("system.programs.")
                || op.starts_with("system.applications.")
                || op == "system.links.open")
        {
            let actor = caller(ctx)?;
            require(
                op == "system.links.open"
                    && actor.binding.builtin
                    && actor.binding.key() == "launcher"
                    && actor.binding.current()
                    && !ctx.read_only
                    && actor
                        .view
                        .as_ref()
                        .is_some_and(|v| v["viewKey"] == "main" && v["mount"] != "mobileBento"),
                DENIED,
            )?;
            require(shape(v, "uri", ""), INVALID)?;
            link(string(v, "uri"))?;
            ctx.check_current().map_err(|_| DENIED)?;
            return Ok(json!({"state":"client-required","uri":v["uri"]}));
        }
        let platform = self
            .options
            .platform
            .as_ref()
            .filter(|p| p.supports(op) && self.options.capabilities.iter().any(|c| c == op))
            .ok_or(UNAVAILABLE)?;
        let actor = caller(ctx)?;
        let b = &actor.binding;
        require(b.current(), DENIED)?;
        let mut private;
        let args = if op.starts_with("system.programs.") {
            require(b.builtin && b.key() == "launcher", DENIED)?;
            if op == "system.programs.select" {
                v
            } else {
                let target = string(v, "targetId");
                require(is_id(target), INVALID)?;
                private = v.clone();
                private["program"] = self
                    .setting(&format!("program:{}:{target}", b.installation))?
                    .ok_or(DENIED)?;
                &private
            }
        } else {
            v
        };
        if op.ends_with(".open") || op.ends_with(".menu") {
            let identity = actor.view.as_ref().ok_or(Error("plugin_ui_unavailable"))?;
            let valid = match op {
                "system.files.open" => {
                    shape(v, "fileId revision name", "")
                        && is_id(string(v, "fileId"))
                        && number(v, "revision") > 0
                        && leaf(string(v, "name"))
                }
                "system.programs.open" | "system.programs.menu" => {
                    shape(v, "targetId", "") && is_id(string(v, "targetId"))
                }
                "system.desktop.open" | "system.desktop.menu" => {
                    shape(v, "entryKey", "")
                        && (1..=2048).contains(&string(v, "entryKey").encode_utf16().count())
                }
                "system.applications.open" => {
                    shape(v, "applicationKey", "")
                        && (1..=2048).contains(&string(v, "applicationKey").encode_utf16().count())
                }
                "system.links.open" => shape(v, "uri", "") && link(string(v, "uri")).is_ok(),
                _ => false,
            };
            require(valid, INVALID)?;
            let panel = resources::Panel {
                host: self,
                b,
                identity,
                slot: "",
            };
            let explicit = json!({"requestId":identity["nativeRequest"]});
            let request = if identity.get("nativeRequest").is_some() {
                &explicit
            } else {
                v
            };
            let current = || {
                ctx.check_current().is_ok()
                    && (b.key() != "launcher"
                        || resources::Panel {
                            host: self,
                            b,
                            identity,
                            slot: "root",
                        }
                        .grant(None)
                        .is_ok())
            };
            require(current(), DENIED)?;
            return self.dispatch_once(ctx, &panel, op, request, v.clone(), || {
                require(current(), DENIED)?;
                if op == "system.files.open" {
                    self.root
                        .record_session(b.key(), &b.installation, true, true, b.as_ref())?
                        .execute(op, &encode(v)?)
                } else {
                    if op.ends_with(".menu") {
                        interaction(platform.as_ref(), b, op, args, current)
                    } else {
                        platform.dispatch(&b.installation, op, args)
                    }
                }
            });
        }
        if op.ends_with(".select") {
            require(actor.view.is_some() && !ctx.read_only, DENIED)?;
            ctx.check_system_dispatch().map_err(|_| DENIED)?;
            if op == "system.programs.select" {
                let selected =
                    interaction(platform.as_ref(), b, op, v, || ctx.check_current().is_ok())?;
                return self.save_programs(ctx, b, &selected);
            }
        }
        platform.dispatch(&b.installation, op, args)
    }
}
