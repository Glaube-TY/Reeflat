use super::*;
use reeflat_contract::{
    broker::{
        self, Broker, CallEffect, Context, Definition, Descriptor, Directory, Failure,
        Registration, Session,
    },
    schema::{AgentOperationPolicy, EnvironmentSupport, OperationSchema, plugin_key},
};
use serde_json::value::RawValue;
use std::sync::{
    Condvar, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Instant;
mod builtins;
mod package;
mod registry;
pub use builtins::builtin_packages;
pub use package::Package;
use package::*;
mod accounts;
mod agent;
mod synchronization;
pub use accounts::{
    AccountHttp, AccountRequest, AccountResponse, AccountTransport, SyncAccess,
    sync_account_required,
};
mod api;
mod background;
mod bridge;
mod datasets;
mod dialog_state;
mod dialog_text;
pub use dialog_state::RecoveredDialog;
mod dialogs;
mod document;
mod lifecycle;
mod notifications;
mod search;
mod views;
mod workbench;
pub use bridge::{exchange, suspend};
mod capabilities;
#[cfg(test)]
pub(super) mod tests;
use background::*;
pub use capabilities::{Platform, normalize_launcher_icon};
use views::*;
const UNAVAILABLE: Error = Error("capability_unavailable");
const MISSING: Error = Error("not_found");
const BUSY: Error = Error("plugin_busy");
const CANVAS_REQUIRED: Error = Error("workspace_canvas_required");
const LARGE: Error = Error("body_too_large");
fn string<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn number(v: &Value, k: &str) -> i64 {
    v[k].as_i64().unwrap_or_default()
}
fn array<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}
fn shape(v: &Value, required: &str, optional: &str) -> bool {
    v.as_object().is_some_and(|map| {
        required.split_whitespace().all(|k| map.contains_key(k))
            && map.keys().all(|k| {
                required
                    .split_whitespace()
                    .chain(optional.split_whitespace())
                    .any(|n| n == k)
            })
    })
}
fn raw(value: &Value) -> Result<Box<RawValue>> {
    RawValue::from_string(canonical(value)?).map_err(|_| INVALID)
}
fn policy(v: &Value) -> AgentOperationPolicy {
    AgentOperationPolicy {
        safety: string(v, "safety").into(),
        use_result: v["useResult"] == true,
        outcome: string(v, "outcome").into(),
        allocate: array(v, "allocate")
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        ..Default::default()
    }
}
fn fault(e: Error) -> Failure {
    match e {
        UNKNOWN
        | DENIED
        | MISSING
        | CONFLICT
        | CHANGED
        | UNSAFE
        | Error("system_action_pending" | "upgrade_required") => Failure::Storage(e.0),
        PACKAGE
        | DECL
        | UNSUP
        | Error("invalid_operation_schema" | "market_package_quota" | "entry_script_too_large") => {
            Failure::Contract(e.0)
        }
        _ => Failure::Cause(e.0.to_owned()),
    }
}
fn checked(current: bool) -> std::result::Result<(), Failure> {
    if current { Ok(()) } else { Err(fault(DENIED)) }
}
fn argument(bytes: &[u8]) -> Result<Value> {
    if bytes.len() > 2 << 20 {
        return Err(LARGE);
    }
    let mut outer = wire::decode_value(&[b"{\"value\":" as &[u8], bytes, b"}"].concat())
        .map_err(|_| INVALID)?;
    require(shape(&outer, "value", ""), INVALID)?;
    Ok(outer["value"].take())
}
fn unpack(effect: CallEffect) -> Result<Value> {
    if let Some(error) = effect.error {
        return Err(match error.code() {
            "conflict" => CONFLICT,
            "unknown" => UNKNOWN,
            "invalid_argument" => INVALID,
            "forbidden" => DENIED,
            "not_found" => MISSING,
            "plugin_busy" => BUSY,
            "workspace_canvas_required" => CANVAS_REQUIRED,
            "agent_approval_unavailable" => Error("agent_approval_unavailable"),
            "body_too_large" => LARGE,
            "cancelled" => Error("cancelled"),
            "plugin_outcome_unknown" => Error("plugin_outcome_unknown"),
            "execution_failed" => Error("execution_failed"),
            "execution_limit" => Error("execution_limit"),
            "external_change" => CHANGED,
            _ => UNAVAILABLE,
        });
    }
    effect
        .value
        .map_or(Ok(Value::Null), |v| argument(v.get().as_bytes()))
}
#[derive(Clone)]
pub struct Options {
    pub settings: PathBuf,
    pub installation: String,
    pub backend: String,
    pub frontend: String,
    pub capabilities: Vec<String>,
    pub platform: Option<Arc<dyn Platform>>,
    pub force_safe: bool,
}
#[derive(PartialEq)]
struct DifferenceExport {
    key: String,
    epoch: String,
    generation: String,
    identity: Identity,
    size: u64,
}
pub struct Host {
    approval_key: ring::hmac::Key,
    search_key: ring::hmac::Key,
    root: Arc<Root>,
    device: String,
    space: String,
    context: String,
    startup: Mutex<sync::Startup>,
    authority: Mutex<Option<(String, Arc<sync::SyncHub>)>>,
    lan: sync::bucket::Cache,
    hosted_pin: std::sync::OnceLock<String>,
    hub_revision: AtomicU64,
    channel: Mutex<Option<Arc<sync::Channel>>>,
    replica_lease: Mutex<Option<synchronization::ReplicaLease>>,
    window_queue: Mutex<sync::WindowQueue>,
    streaming: AtomicBool,
    hub_address: Mutex<String>,
    preparing_hub: AtomicBool,
    publishing: Mutex<()>,
    transfer_grant: Mutex<Option<(String, std::time::Instant)>>,
    pastes: Mutex<BTreeMap<String, (Instant, String, u64, u64, AttachmentWriter)>>,
    preview: Mutex<Option<(Value, sync::SyncKey, String)>>,
    difference_export: Mutex<Option<DifferenceExport>>,
    options: Options,
    accounts: accounts::Accounts,
    providers: agent::Providers,
    directory: Directory,
    controls: Mutex<Vec<Registration>>,
    bindings: Mutex<BTreeMap<String, Arc<Binding>>>,
    mutation: Mutex<()>,
    extension_control: Mutex<()>,
    market: lifecycle::Market,
    registry: Mutex<registry::Registry>,
    selections_pending: Mutex<lifecycle::PendingSelections>,
    archives: lifecycle::Archives,
    builtins: BTreeMap<String, Arc<Package>>,
    trusted: AtomicBool,
    closed: AtomicBool,
    safety: Mutex<lifecycle::Safety>,
    hub: Mutex<Hub>,
    wake: Condvar,
    content: Mutex<BTreeMap<String, u64>>,
    revision: AtomicU64,
    control_revision: AtomicU64,
    theme_revision: AtomicU64,
    sync_revision: AtomicU64,
    sync_contact: AtomicBool,
    reminders: Mutex<notifications::Reminders>,
    views: Mutex<Views>,
    dialog_deliveries: Mutex<std::collections::VecDeque<Arc<dialogs::DialogDelivery>>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    replication: Mutex<Option<std::thread::JoinHandle<()>>>,
    replication_started: AtomicBool,
    mounted: AtomicBool,
    listener_changed: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}
struct Binding {
    file_reader: std::sync::OnceLock<Arc<file_cache::Reader>>,
    activation: String,
    owner: Weak<Host>,
    package: Arc<Package>,
    installation: String,
    revision: i64,
    builtin: bool,
    active: AtomicBool,
    service: Option<reeflat_runner::Service>,
    registration: Mutex<Option<Registration>>,
    dependencies: Vec<Weak<Binding>>,
}
impl Binding {
    fn live(&self) -> bool {
        self.active.load(Ordering::Acquire)
            && self.owner.upgrade().is_some_and(|h| {
                !h.closed.load(Ordering::Acquire) && (self.builtin || h.permitted())
            })
            && self.service.as_ref().is_none_or(|s| !s.closed())
            && self.dependencies.iter().all(|d| {
                d.upgrade()
                    .is_some_and(|p| p.active.load(Ordering::Acquire))
            })
    }
    fn current(&self) -> bool {
        self.live() && self.owner.upgrade().is_some_and(|h| h.bound(self))
    }
    fn key(&self) -> &str {
        self.package.key()
    }
    fn close(&self) {
        self.active.store(false, Ordering::Release);
        if let Some(reader) = self.file_reader.get() {
            reader.close();
        }
        if let Some(host) = self.owner.upgrade() {
            host.root
                .file_cache
                .lock()
                .unwrap()
                .revoke(&self.installation);
            host.root
                .aggregate_pages
                .lock()
                .unwrap()
                .retain(|page| page.owner != self.key() && page.reader != self.key());
        }
        if let Some(reg) = self.registration.lock().unwrap().take() {
            reg.close()
        }
        if let Some(s) = &self.service {
            s.close()
        }
    }
    fn grant(&self, d: &Descriptor) -> bool {
        !d.api_contract_key.is_empty()
            && (self.key() == d.provider
                || array(&self.package.manifest, "apiDependencies")
                    .iter()
                    .any(|a| {
                        a["provider"] == d.provider
                            && a["apiContractKey"] == d.api_contract_key
                            && a["operationKey"] == d.domain_operation_key
                    }))
    }
}
#[derive(Clone)]
struct Caller {
    binding: Arc<Binding>,
    stack: Vec<String>,
    callback: bool,
    view: Option<Value>,
    file_reader: Option<Arc<file_cache::Reader>>,
    dialog_delivery: Option<Arc<dialogs::DialogDelivery>>,
}
impl Session for Caller {
    fn current(&self) -> std::result::Result<(), Failure> {
        checked(self.binding.current())
    }
    fn jobs_allowed(&self) -> bool {
        self.binding.live()
    }
    fn configuration_allowed(&self) -> bool {
        !array(&self.binding.package.manifest, "configuration").is_empty()
    }
    fn can_read(&self) -> bool {
        self.binding.live()
    }
    fn can_write(&self) -> bool {
        self.binding.live()
    }
}
fn caller(ctx: &Context) -> Result<&Caller> {
    let session = ctx.session().ok_or(DENIED)?;
    (session as &dyn std::any::Any)
        .downcast_ref::<Caller>()
        .ok_or(DENIED)
}
impl records::Authority for Binding {
    fn record_search(&self) -> &[Value] {
        array(&self.package.manifest, "recordSearch")
    }
    fn record_indexes(&self) -> &[Value] {
        array(&self.package.manifest, "recordIndexes")
    }
    fn record_index_kind(&self, key: &str, field: &str) -> &str {
        array(&self.package.manifest, "collections")
            .iter()
            .find(|entry| entry["key"] == key)
            .map_or("", |entry| {
                string(&entry["fields"]["properties"][field], "type")
            })
    }
    fn current(&self) -> bool {
        self.live()
    }
    fn reference(&self, intent: &str, fields: &Value, _creating: bool) -> bool {
        self.owner
            .upgrade()
            .is_some_and(|h| h.reference(self, intent, fields))
    }
    fn open(&self, path: &Path, hash: &str, size: u64) -> Result<()> {
        self.owner
            .upgrade()
            .and_then(|h| h.options.platform.clone())
            .ok_or(UNAVAILABLE)?
            .open_file(path, hash, size)
    }
}
impl Host {
    pub fn attachment_writer(&self, length: Option<u64>) -> Result<AttachmentWriter> {
        self.root.attachment_writer(length)
    }
    pub fn paste_attachment(&self, input: &Value) -> Result<Value> {
        use base64::Engine;
        let content = input["contentBase64"].as_str().ok_or(INVALID)?;
        require(!content.is_empty() && content.len() <= 699_052, INVALID)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(content)
            .map_err(|_| INVALID)?;
        self.paste_slice(
            "",
            input["upload"].as_str().ok_or(INVALID)?,
            input["size"].as_str().ok_or(INVALID)?,
            input["offset"].as_str().ok_or(INVALID)?,
            &bytes,
        )
    }
    pub fn paste_slice(
        &self,
        client: &str,
        upload: &str,
        size: &str,
        offset: &str,
        bytes: &[u8],
    ) -> Result<Value> {
        require(!bytes.is_empty() && bytes.len() <= 512 << 10, INVALID)?;
        let size = attachment_length(size).ok_or(INVALID)?;
        let offset = attachment_length(offset).ok_or(INVALID)?;
        let end = offset.checked_add(bytes.len() as u64).ok_or(INVALID)?;
        require(end <= size && !self.closed.load(Ordering::Acquire), INVALID)?;
        let mut writer = if offset == 0 {
            require(upload.is_empty(), INVALID)?;
            let writer = self.attachment_writer(Some(size))?;
            if let Some(shortage) = writer.shortage() {
                return Ok(shortage);
            }
            writer
        } else {
            let mut pastes = self.pastes.lock().unwrap();
            let (start, owner, expected, received, _) = pastes.get(upload).ok_or(DENIED)?;
            require(
                owner == client
                    && start.elapsed() < Duration::from_secs(300)
                    && *expected == size
                    && *received == offset,
                DENIED,
            )?;
            pastes.remove(upload).ok_or(DENIED)?.4
        };
        writer.append(bytes)?;
        if end == size {
            return writer.finish();
        }
        let token = id()?;
        let mut pastes = self.pastes.lock().unwrap();
        pastes.retain(|_, entry| entry.0.elapsed() < Duration::from_secs(300));
        require(pastes.len() < 32, Error("busy"))?;
        pastes.insert(
            token.clone(),
            (Instant::now(), client.to_owned(), size, end, writer),
        );
        Ok(json!({"upload":token,"offset":end.to_string()}))
    }
    pub fn open_attachment(
        &self,
        ticket: &str,
        name: &str,
        launch: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        self.root.open_attachment(ticket, name, launch)
    }
    pub fn take_attachment(&self, ticket: &str) -> Result<AttachmentReader> {
        self.root.take_attachment(ticket)
    }
    pub fn new(root: Arc<Root>, options: Options, builtins: Vec<Package>) -> Result<Arc<Self>> {
        Self::with_account(root, options, builtins, None)
    }
    pub fn with_account(
        root: Arc<Root>,
        options: Options,
        builtins: Vec<Package>,
        transport: Option<Arc<dyn AccountTransport>>,
    ) -> Result<Arc<Self>> {
        accounts::resume_join(&root, &options)?;
        let generation = root.generation();
        let device = generation.device_id;
        let space = generation.space_id;
        require(is_id(&options.installation), INVALID)?;
        let safety = lifecycle::Safety::begin(&root, &options)?;
        let mut bundled = BTreeMap::new();
        for p in builtins {
            compatible(&p.manifest)?;
            require(
                bundled.insert(p.key().to_string(), Arc::new(p)).is_none(),
                CONFLICT,
            )?
        }
        let mut directory = Directory::default();
        directory.update_gate = Some(Arc::new(root.gate.clone()));
        let accounts = accounts::Accounts::new(&root, &options, transport);
        let context = id()?;
        let mut search_secret = [0; 32];
        getrandom::fill(&mut search_secret).map_err(|_| UNAVAILABLE)?;
        let host = Arc::new(Self {
            approval_key: ring::hmac::Key::generate(
                ring::hmac::HMAC_SHA256,
                &ring::rand::SystemRandom::new(),
            )
            .map_err(|_| UNAVAILABLE)?,
            search_key: ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &search_secret),
            accounts,
            providers: agent::Providers::default(),
            root,
            device,
            space,
            startup: Mutex::new(sync::Startup::new(&id()?, &context)),
            context,
            options,
            directory,
            controls: Mutex::default(),
            bindings: Mutex::default(),
            mutation: Mutex::default(),
            extension_control: Mutex::default(),
            market: lifecycle::Market::default(),
            registry: Mutex::default(),
            builtins: bundled,
            trusted: AtomicBool::new(false),
            selections_pending: Default::default(),
            archives: Default::default(),
            closed: AtomicBool::new(false),
            authority: Mutex::default(),
            lan: Default::default(),
            hosted_pin: Default::default(),
            hub_revision: AtomicU64::default(),
            channel: Mutex::default(),
            replica_lease: Mutex::default(),
            window_queue: Mutex::default(),
            streaming: AtomicBool::new(false),
            hub_address: Mutex::default(),
            preparing_hub: AtomicBool::new(false),
            publishing: Mutex::default(),
            transfer_grant: Mutex::default(),
            pastes: Mutex::default(),
            preview: Mutex::default(),
            difference_export: Mutex::default(),
            safety: Mutex::new(safety),
            hub: Mutex::default(),
            wake: Condvar::new(),
            content: Mutex::default(),
            revision: AtomicU64::new(1),
            control_revision: AtomicU64::new(1),
            theme_revision: AtomicU64::new(1),
            sync_revision: AtomicU64::default(),
            sync_contact: AtomicBool::default(),
            reminders: Mutex::default(),
            views: Mutex::default(),
            dialog_deliveries: Mutex::default(),
            worker: Mutex::default(),
            replication: Mutex::default(),
            replication_started: AtomicBool::default(),
            mounted: AtomicBool::default(),
            listener_changed: Mutex::default(),
        });
        host.recover_notifications()?;
        host.register()?;
        host.root
            .listeners
            .lock()
            .unwrap()
            .push(Arc::downgrade(&host));
        host.load()?;
        host.root.inner.lock().unwrap().refresh_publication()?;
        host.start_worker()?;
        host.connect()?;
        Ok(host)
    }
    pub fn context(&self) -> &str {
        &self.context
    }
    pub fn appearance_seed(&self) -> Result<Value> {
        let settings = ApplicationSettings::open(&self.options.settings)?;
        let preferences = self.root.read_workbench()?;
        let safe_mode = self.options.force_safe || self.safety.lock().unwrap().safe();
        Ok(json!({
            "theme":preferences["preferences"]["globalThemeKey"],
            "mode":settings.appearance_mode(None)?,
            "language":settings.language(None)?,
            "safe":safe_mode || !self.trusted.load(Ordering::Acquire),
            "safeMode":safe_mode,
        }))
    }
    pub fn api(&self) -> Broker {
        self.directory.bind(
            None,
            Some(Arc::new(|d| {
                if !d.provider.is_empty() {
                    !d.api_contract_key.is_empty()
                } else {
                    d.operation_id.starts_with("platform.")
                        || matches!(
                            d.operation_id.as_str(),
                            "identity.allocate" | "system.status" | "system.environment"
                        )
                }
            })),
        )
    }
    fn scoped(&self, c: Caller) -> Broker {
        let b = c.binding.clone();
        self.directory.bind(
            Some(Arc::new(c)),
            Some(Arc::new(move |d| {
                if !d.provider.is_empty() {
                    return d.provider == b.key();
                }
                !d.operation_id.starts_with("platform.")
            })),
        )
    }
    fn binding(&self, key: &str) -> Result<Arc<Binding>> {
        let b = self
            .bindings
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .ok_or(UNAVAILABLE)?;
        require(b.current(), DENIED)?;
        Ok(b)
    }
    fn environment(&self, e: Option<&EnvironmentSupport>) -> bool {
        e.is_none_or(|env| {
            env.supports(
                &self.options.backend,
                &self.options.frontend,
                &self.options.capabilities,
            )
        })
    }
    fn register(self: &Arc<Self>) -> Result<()> {
        let items: Vec<Value> = serde_json::from_str(include_str!("operations.json"))?;
        let mut defs = vec![];
        for v in items {
            let name = string(&v, "operationId").to_owned();
            if !self.supported(&name) {
                continue;
            }
            let weak = Arc::downgrade(self);
            let external = name.starts_with("platform.")
                && !name.starts_with("platform.events.")
                && !name.starts_with("platform.account.");
            let assistant = name.starts_with("platform.agent.");
            let external_call = name == "platform.agent.external.call";
            let run_events = name == "platform.agent.run.events";
            let settings_access = matches!(
                name.as_str(),
                "platform.plugins.api-access.read"
                    | "platform.plugins.api-access.operations"
                    | "platform.plugins.api-access.configure"
                    | "platform.local-api.remote-address.read"
                    | "platform.local-api.remote-address.write"
            );
            let docker = self.options.backend == "docker";
            let extension_write = lifecycle::management_write(&name);
            let extension_management = extension_write
                || name.starts_with("platform.marketplace.")
                || matches!(
                    name.as_str(),
                    "platform.extensions.trust.status"
                        | "platform.extensions.usage"
                        | "platform.plugins.inspect"
                        | "platform.plugins.sync-status"
                );
            let mobile_sync_status = name == "platform.sync.status.read";
            let browser_observation = matches!(
                name.as_str(),
                "platform.safety.read" | "platform.workspaces.pending"
            );
            let browser_workbench = self.options.backend == "docker"
                && (assistant
                    || browser_observation
                    || workbench::handles(&name)
                    || synchronization::browser_operation(&name)
                    || matches!(
                        name.as_str(),
                        "platform.workspaces.forget"
                            | "platform.workspaces.outcome"
                            | "platform.plugins.compatibility"
                            | "platform.plugins.list"
                            | "platform.plugins.resources.read"
                            | "platform.views.open"
                            | "platform.views.close"
                            | "platform.views.resource"
                            | "platform.views.describe"
                            | "platform.views.discover"
                            | "platform.views.invoke"
                            | "platform.views.interact"
                            | "platform.views.menu.open"
                            | "platform.views.menu.invoke"
                            | "platform.views.menu.close"
                            | "platform.views.navigation.claim"
                            | "platform.views.navigation.complete"
                            | "platform.dialogs.read"
                            | "platform.dialogs.edit"
                            | "platform.dialogs.submit"
                            | "platform.dialogs.ack"
                    ));
            let browser_center = self.options.backend == "docker"
                && name.starts_with("platform.notifications.")
                && !name.ends_with(".configure");
            let d = Descriptor {
                available: Some(Arc::new(move |ctx| {
                    if extension_management {
                        return lifecycle::allowed(ctx, docker, extension_write);
                    }
                    if settings_access {
                        return ctx.session().is_none()
                            && !ctx.external_agent
                            && (ctx.transport.is_empty()
                                || docker
                                    && ctx.browser_session
                                    && ctx.transport == "http"
                                    && ctx.view_client.is_some());
                    }
                    if external_call && !ctx.transport.is_empty() {
                        return ctx.external_agent
                            && !ctx.browser_session
                            && ctx.session().is_none()
                            && matches!(ctx.transport.as_str(), "http" | "mcp");
                    }
                    if assistant
                        && (ctx.session().is_some()
                            || !matches!(ctx.transport.as_str(), "" | "http"))
                    {
                        return false;
                    }
                    !external
                        || ctx.transport.is_empty()
                        || browser_workbench
                            && ctx.browser_session
                            && (!browser_observation
                                || !ctx.external_agent && ctx.transport == "http")
                            && (!mobile_sync_status
                                || !ctx.browser_desktop
                                    && !ctx.external_agent
                                    && ctx.transport == "http")
                            && ctx.session().is_none()
                            && (ctx.view_client.is_some() || run_events)
                        || browser_center && ctx.browser_session && ctx.session().is_none()
                })),
                watchable: v["watchable"] == true,
                operation_id: name.clone(),
                domain_operation_key: string(&v, "domainOperationKey").into(),
                description: string(&v, "description").into(),
                input_schema: v.get("inputSchema").map(raw).transpose()?,
                output_schema: v.get("outputSchema").map(raw).transpose()?,
                agent: v.get("agent").map(policy),
                ..Default::default()
            };
            let write = d.domain_operation_key == "write";
            defs.push(Definition {
                descriptor: d,
                call: Arc::new(move |ctx, input| {
                    let Some(h) = weak.upgrade() else {
                        return CallEffect::failure(fault(DENIED));
                    };
                    let bytes = input.map_or(&[][..], |v| v.get().as_bytes());
                    if let Some(operation) = name.strip_prefix("platform.account.") {
                        let access = h.accounts.generation();
                        let response = h.accounts.invoke(&h, ctx, operation, bytes);
                        let _ = h.reconcile_replication();
                        if h.sync_revision.load(Ordering::Acquire) != 0
                            && access != h.accounts.generation()
                        {
                            h.signal_sync_revision();
                        }
                        return response;
                    }
                    let guard = match h.sync_guard(&name) {
                        Ok(guard) => guard,
                        Err(e) => return CallEffect::failure(e),
                    };
                    let guarded;
                    let ctx = if let Some(check) = guard.clone() {
                        guarded = ctx.clone().with_current(check);
                        &guarded
                    } else {
                        ctx
                    };
                    let result = h.route(ctx, &name, bytes);
                    if write && name.starts_with("platform.sync.") {
                        let _ = h.reconcile_replication();
                    }
                    if write && name.starts_with("platform.local-api.") {
                        h.listener_changed();
                    }
                    match result {
                        Ok(mut response) => {
                            if let Some(check) = guard {
                                let delegated = response.current.take();
                                response.current = Some(Arc::new(move |ctx| {
                                    check(ctx)?;
                                    if let Some(inner) = &delegated {
                                        inner(ctx)?;
                                    }
                                    Ok(())
                                }))
                            }
                            response.may_write |= write;
                            if response.may_write
                                && response.error.is_none()
                                && !name.starts_with("data.import.")
                                && !matches!(
                                    name.as_str(),
                                    "files.pending" | "files.upload.state" | "files.upload.read"
                                )
                                && (name == "platform.plugins.configuration.write"
                                    || matches!(
                                        name.split_once('.').map(|v| v.0),
                                        Some("config" | "files" | "data" | "jobs")
                                    ))
                            {
                                if let Ok(source) = caller(ctx) {
                                    h.invalidate(source.binding.key())
                                } else if name == "platform.plugins.configuration.write" {
                                    h.invalidate(string(
                                        &argument(bytes).unwrap_or_default(),
                                        "key",
                                    ))
                                } else {
                                    h.changed()
                                }
                            }
                            response
                        }
                        Err(e) => CallEffect::failure(fault(e)),
                    }
                }),
            });
        }
        let weak = Arc::downgrade(self);
        let check: broker::Current = Arc::new(move |_| {
            checked(weak.upgrade().is_some_and(|h| {
                !h.closed.load(Ordering::Acquire) && h.root.inner.lock().unwrap().check().is_ok()
            }))
        });
        while !defs.is_empty() {
            let count = defs.len().min(128);
            let registration = self
                .directory
                .register(defs.drain(..count).collect(), Some(check.clone()))
                .map_err(|_| CONFLICT)?;
            self.controls.lock().unwrap().push(registration);
        }
        Ok(())
    }
    fn route(self: &Arc<Self>, ctx: &Context, op: &str, bytes: &[u8]) -> Result<CallEffect> {
        if let Some(operation) = op.strip_prefix("platform.agent.") {
            return self
                .providers
                .invoke(self, ctx, operation, bytes)
                .map(|value| CallEffect::result(&value));
        }
        if op.starts_with("platform.search.") {
            return self
                .search(ctx, op, bytes)
                .map(|value| CallEffect::result(&value));
        }
        if workbench::handles(op) {
            return self
                .workbench(ctx, op, bytes)
                .map(|value| CallEffect::result(&value));
        }
        if let Some(action) = op.strip_prefix("platform.dialogs.") {
            require(bytes.len() <= 190000, INVALID)?;
            return self.dialog_transport(ctx, action, &argument(bytes)?);
        }
        if op == "files.upload.dialog" {
            return self
                .upload_dialog(ctx, &argument(bytes)?)
                .map(|value| CallEffect::result(&value));
        }
        if op.starts_with("data.") || op.starts_with("files.") {
            let actor = caller(ctx)?;
            let b = &actor.binding;
            let session = self.root.record_session(
                b.key(),
                &b.installation,
                true,
                !ctx.read_only,
                b.as_ref(),
            )?;
            if op.starts_with("files.")
                && let Some(reader) = &actor.file_reader
            {
                let _ = session.file_reader.set(reader.clone());
            } else if matches!(
                op,
                "files.read.chunk" | "files.conflicts.read" | "files.upload.read"
            ) {
                let reader = b.file_reader.get_or_init(|| self.root.file_reader());
                let _ = session.file_reader.set(reader.clone());
            }
            let value = session.execute(op, bytes)?;
            if matches!(
                op,
                "data.import.advance" | "data.import.resume" | "data.import.cancel"
            ) && (value["state"] != "ready"
                || value["batches"] == 1
                || value["batches"]
                    .as_u64()
                    .is_some_and(|n| n > 0 && n.is_multiple_of(128)))
            {
                self.invalidate(b.key())
            }
            return Ok(CallEffect::result(&value));
        }
        if op.starts_with("platform.sync.")
            || op.starts_with("platform.settings.shared.")
            || op.starts_with("platform.local-api.remote-address.")
        {
            return self
                .synchronize(ctx, op, bytes)
                .map(|v| CallEffect::result(&v));
        }
        if op.starts_with("platform.backup.")
            || op.starts_with("platform.workspaces.")
            || op.starts_with("platform.storage.")
            || op.starts_with("platform.local-api.")
            || matches!(op, "system.status" | "system.environment")
        {
            let options = &self.options;
            let caps = self
                .client_capabilities(ctx)
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            return Services {
                root: &self.root,
                device: &self.device,
                catalog_context: &self.context,
                backend: &options.backend,
                frontend: if ctx.view_client.is_some() {
                    if ctx.browser_desktop {
                        "browser-desktop"
                    } else {
                        "browser-mobile"
                    }
                } else {
                    &options.frontend
                },
                capabilities: &caps,
                agent_request: ctx.agent_request.as_str(),
                external_transport: ctx.external_agent || !ctx.transport.is_empty(),
                resources: Some((&self.directory, self.as_ref())),
            }
            .call(ctx, op, bytes);
        }
        let v = argument(bytes)?;
        let result = match op {
            "identity.allocate" => {
                require(matches!(bytes, b"null" | b"{}"), INVALID)?;
                json!(id()?)
            }
            op if op.starts_with("platform.marketplace.") => self.marketplace(ctx, op, &v)?,
            "ui.dialog.open" => self.open_dialog(ctx, &v)?,
            op if op.starts_with("ui.view.") => self.panel(ctx, op, &v)?,
            "api.invoke" | "api.discover" => return self.delegate(ctx, op, &v),
            op if op.starts_with("datasets.") => self.dataset(ctx, op, &v)?,
            "config.read"
            | "platform.extensions.usage"
            | "config.write"
            | "platform.plugins.configuration.read"
            | "platform.plugins.configuration.write" => self.configuration(ctx, op, &v)?,
            op if op.starts_with("api.calendar.") || op.starts_with("entities.") => {
                self.entities(ctx, op, &v)?
            }
            op if op.starts_with("api.") => self.watch(ctx, op, &v)?,
            op if op.starts_with("platform.events.") => self.events(ctx, op, &v)?,
            op if op.starts_with("jobs.") => self.jobs(ctx, op, &v)?,
            op if op.starts_with("notifications.") || op.starts_with("platform.notifications.") => {
                self.notifications(ctx, op, &v)?
            }
            op if op.starts_with("platform.views.") => return self.view(ctx, op, &v),
            op if op.starts_with("system.")
                || op.starts_with("platform.system.")
                || op == "package.resources.read"
                || op == "platform.plugins.resources.read"
                || op.starts_with("platform.plugins.api-access.") =>
            {
                self.capability(ctx, op, &v)?
            }
            _ => self.manage(ctx, op, &v)?,
        };
        Ok(CallEffect::result(&result))
    }
    pub fn close(&self) {
        self.shutdown(true);
    }
    fn shutdown(&self, wait: bool) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.providers.stop_runs();
        let thread = {
            let mut slot = self.replication.lock().unwrap();
            self.lan.clear();
            self.mounted.store(false, Ordering::Release);
            slot.take()
        };
        if thread.is_some() {
            self.listener_changed();
        }
        if let Some(thread) = thread
            && thread.thread().id() != std::thread::current().id()
        {
            thread.thread().unpark();
            if wait {
                let _ = thread.join();
            }
        }
        for registration in self.controls.lock().unwrap().drain(..) {
            registration.close()
        }
        self.accounts.invalidate();
        self.disconnect();
        self.detach_all();
        self.safety.lock().unwrap().finish();
        self.wake.notify_all();
        if let Some(worker) = self.worker.lock().unwrap().take()
            && wait
            && worker.thread().id() != std::thread::current().id()
        {
            let _ = worker.join();
        }
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.shutdown(false)
    }
}
