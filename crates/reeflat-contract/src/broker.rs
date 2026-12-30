use crate::{
    identity::{is_id, ordered_id},
    schema::{AgentOperationPolicy, EnvironmentSupport, operation_id},
    wire::{self, FRAME, INVALID},
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

const SEARCH: &str = "platform.search.query";
const UNAVAILABLE: &str = "capability_unavailable";
const FORBIDDEN: &str = "forbidden";
pub const MAX_REGISTRATION_OPERATIONS: usize = 128;

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    Storage(&'static str),
    Account(&'static str),
    DeviceLimit,
    Api {
        code: String,
        status: u16,
        unknown: bool,
    },
    Contract(&'static str),
    Cause(String),
    Cancelled,
    Joined(Vec<Self>),
}
impl Failure {
    fn candidate(&self) -> (u8, &str) {
        match self {
            Self::Joined(errors) => errors
                .iter()
                .map(Self::candidate)
                .min_by_key(|pair| pair.0)
                .unwrap_or((255, "internal_error")),
            Self::Storage("unknown") | Self::Account("unknown") => (0, "unknown"),
            Self::DeviceLimit => (1, "device_limit_reached"),
            Self::Api { unknown: true, .. } => (0, "unknown"),
            Self::Api { code, .. }
                if matches!(
                    code.as_str(),
                    "invalid_credentials"
                        | "invalid_email"
                        | "invalid_password"
                        | "account_exists"
                        | "rate_limited"
                        | "entitlement_required"
                        | "device_limit_reached"
                        | "device_not_found"
                        | "data_space_mismatch"
                        | "account_busy"
                        | "account_code_invalid"
                        | "account_not_registered"
                        | "account_unavailable"
                        | "account_identity_conflict"
                        | "account_login_expired"
                        | "account_email_unavailable"
                        | "account_sms_unavailable"
                        | "account_wechat_unavailable"
                        | "device_replacement_expired"
                        | "device_upgrade_required"
                        | "invalid_argument"
                        | "membership_permanent"
                        | "checkout_not_found"
                        | "checkout_unavailable"
                        | "request_conflict"
                        | "offer_changed"
                        | "ticket_unavailable"
                        | "membership_expiry_out_of_range"
                        | "redemption_code_unavailable"
                        | "redemption_rate_limited"
                        | "offline_hub_confirmation_required"
                        | "current_hub_online"
                        | "authentication_required"
                        | "installation_name_conflict"
                        | "installation_not_found"
                        | "account_profile_conflict"
                        | "account_display_name_invalid"
                        | "hub_selection_changed"
                        | "redemption_disabled"
                        | "account_service_unavailable"
                ) =>
            {
                (2, code)
            }
            Self::Api { status: 401, .. } => (3, "authentication_required"),
            Self::Api { .. } => (6, UNAVAILABLE),
            Self::Account(code) => priority(
                code,
                3,
                &[
                    "authentication_required",
                    "entitlement_required",
                    "conflict",
                    UNAVAILABLE,
                    "device_revoked",
                    "account_protocol_error",
                ],
            ),
            Self::Storage(code) => priority(
                code,
                8,
                &[
                    FORBIDDEN,
                    "not_found",
                    "conflict",
                    "external_change",
                    "unsafe_path",
                    "system_action_pending",
                    "upgrade_required",
                ],
            ),
            Self::Cause(code)
                if matches!(
                    code.as_str(),
                    "invalid_sync_configuration"
                        | "sync_key_unavailable"
                        | "sync_object_integrity"
                        | "bucket_page_too_large"
                        | "peer_unreachable"
                        | "device_revoked"
                        | "sync_password_mismatch"
                        | "sync_old_password_mismatch"
                        | "missing_attachment"
                        | "device_binding_conflict"
                        | "device_restore_invalid"
                        | "device_restore_login"
                        | "device_restore_unsupported"
                        | "device_restore_denied"
                        | "device_restore_busy"
                        | "device_restore_unavailable"
                        | "membership_permanent"
                        | "checkout_not_found"
                        | "checkout_unavailable"
                        | "request_conflict"
                        | "offer_changed"
                        | "ticket_unavailable"
                        | "hub_selection_changed"
                        | "entitlement_required"
                        | "authentication_required"
                        | "device_limit_reached"
                        | "installation_name_conflict"
                        | "current_hub_online"
                        | "account_busy"
                        | "rate_limited"
                        | "hub_not_found"
                        | "hub_lease_expired"
                        | "space_not_empty"
                        | "sync_incomplete"
                        | "sync_switch_pending"
                        | "sync_switch_unsettled"
                        | "cancelled"
                        | "invalid_argument"
                        | "capability_unavailable"
                        | "not_found"
                        | "conflict"
                        | "forbidden"
                        | "body_too_large"
                        | "plugin_outcome_unknown"
                        | "execution_failed"
                        | "execution_limit"
                        | "plugin_storage_quota_exceeded"
                        | "agent_model_unavailable"
                        | "plugin_busy"
                        | "workspace_canvas_required"
                        | "plugin_index_not_ready"
                        | "plugin_ui_unavailable"
                        | "marketplace_unconfigured"
                        | "marketplace_offline"
                        | "marketplace_expired"
                        | "marketplace_rollback"
                        | "unverified_marketplace_release"
                        | "revoked_marketplace_release"
                        | "protected_input_quota_exceeded"
                        | "grant_limit"
                        | "system_action_pending"
                        | "port_unavailable"
                        | "hub_device_unavailable"
                        | "hub_unreachable"
                        | "hub_error"
                        | "hub_invalid_response"
                        | "hub_protocol_required"
                        | "identity_mismatch"
                        | "agent_approval_unavailable"
                        | "agent_context_limit"
                        | "agent_reference_unavailable"
                        | "agent_note_reference_target_mismatch"
                        | "agent_approval_pending"
                        | "agent_loop_detected"
                        | "tool_timeout"
                        | "model_first_response_timeout"
                        | "model_stream_idle"
                        | "model_request_timeout"
                        | "model_stream_interrupted"
                        | "model_invalid_response"
                        | "model_output_incomplete"
                        | "model_rate_limited"
                        | "model_provider_failed"
                        | "model_authorization_failed"
                        | "model_connection_failed"
                ) =>
            {
                (15, code)
            }
            Self::Contract(code) => priority(
                code,
                16,
                &[
                    "invalid_plugin_package",
                    "unsupported_plugin_declaration",
                    "invalid_operation_schema",
                    "invalid_plugin_declaration",
                ],
            ),
            Self::Cancelled => (20, "cancelled"),
            _ => (255, "internal_error"),
        }
    }
    pub fn code(&self) -> &str {
        self.candidate().1
    }
}
fn priority(code: &'static str, start: u8, codes: &[&str]) -> (u8, &'static str) {
    codes
        .iter()
        .position(|item| *item == code)
        .map_or((255, "internal_error"), |i| (start + i as u8, code))
}
#[test]
fn sync_failures_keep_public_codes() {
    for code in [
        "hub_selection_changed",
        "membership_permanent",
        "checkout_not_found",
        "checkout_unavailable",
        "request_conflict",
        "offer_changed",
        "ticket_unavailable",
        "entitlement_required",
        "authentication_required",
        "device_limit_reached",
        "installation_name_conflict",
        "current_hub_online",
    ] {
        assert_eq!(
            Failure::Api {
                code: code.into(),
                status: 409,
                unknown: false
            }
            .code(),
            code
        );
        assert_eq!(Failure::Cause(code.into()).code(), code);
    }
    for code in [
        "invalid_sync_configuration",
        "sync_key_unavailable",
        "sync_object_integrity",
        "bucket_page_too_large",
        "peer_unreachable",
    ] {
        assert_eq!(error_code(Some(&Failure::Cause(code.into()))), code);
    }
}
pub fn error_code(failure: Option<&Failure>) -> &str {
    failure.map_or("", Failure::code)
}

pub type Current = Arc<dyn Fn(&Context) -> Result<(), Failure> + Send + Sync>;
pub type Available = Arc<dyn Fn(&Context) -> bool + Send + Sync>;
pub type Permit = Arc<dyn Fn(&Descriptor) -> bool + Send + Sync>;
pub type Call = Arc<dyn Fn(&Context, Option<&RawValue>) -> CallEffect + Send + Sync>;
pub trait Session: Send + Sync + std::any::Any {
    fn current(&self) -> Result<(), Failure>;
    fn jobs_allowed(&self) -> bool;
    fn configuration_allowed(&self) -> bool;
    fn can_read(&self) -> bool;
    fn can_write(&self) -> bool;
}
pub trait UpdateGate: Send + Sync {
    fn enter(&self, context: &Context, interruptible: bool) -> Option<(Context, Box<dyn Send>)>;
}

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Descriptor {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub watchable: bool,
    #[serde(skip)]
    pub available: Option<Available>,
    #[serde(skip)]
    pub workbench_collection: Option<Available>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environments: Option<EnvironmentSupport>,
    pub operation_id: String,
    pub domain_operation_key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub operation_key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub api_contract_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub transports: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentOperationPolicy>,
}
impl Descriptor {
    fn available(&self, ctx: &Context) -> bool {
        self.available.as_ref().is_none_or(|check| check(ctx))
    }
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub transport: String,
    pub format: i64,
    pub id: String,
    pub operation_id: String,
    pub input: Option<Box<RawValue>>,
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Response {
    pub id: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub code: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub saved_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub space_id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub system_receipts: Vec<SystemReceipt>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub system_delivery: String,
}
impl Response {
    fn error(id: String, code: &str) -> Self {
        Self {
            id,
            code: code.into(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemReceipt {
    pub installation_id: String,
    pub request_id: String,
}
#[derive(Default)]
struct Delivery {
    invocation: String,
    receipts: Vec<SystemReceipt>,
}

#[derive(Clone, Default)]
pub struct Context {
    pub external_agent: bool,
    pub agent_request: String,
    pub agent_provider: Option<String>,
    pub view_client: Option<String>,
    pub browser_session: bool,
    pub secure_browser: bool,
    pub extension_admin: Option<Current>,
    pub browser_desktop: bool,
    pub transport: String,
    pub read_only: bool,
    pub system_dispatch: Option<Current>,
    current: Vec<Current>,
    view: bool,
    search: Option<(String, String)>,
    frame_id: String,
    delivery: Option<Arc<Mutex<Delivery>>>,
    cancelled: Arc<AtomicBool>,
    parents: Vec<Arc<AtomicBool>>,
    session: Option<Arc<dyn Session>>,
}
impl Context {
    pub fn child(&self) -> Self {
        let mut context = self.clone();
        context.parents.push(self.cancelled.clone());
        context.cancelled = Arc::default();
        context
    }
    pub fn with_current(mut self, guard: Current) -> Self {
        self.current.push(guard);
        self
    }
    pub fn with_view_query(mut self) -> Self {
        self.view = true;
        self.read_only = true;
        self
    }
    pub fn with_search_query(mut self, kind: &str, type_key: &str) -> Self {
        self.search = Some((kind.into(), type_key.into()));
        self.read_only = true;
        self
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release)
    }
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
            || self.parents.iter().any(|flag| flag.load(Ordering::Acquire))
    }
    pub fn check_current(&self) -> Result<(), Failure> {
        if self.cancelled() {
            return Err(Failure::Cancelled);
        }
        let errors: Vec<_> = self
            .current
            .iter()
            .filter_map(|guard| guard(self).err())
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(Failure::Joined(errors))
        }
    }
    pub fn check_system_dispatch(&self) -> Result<(), Failure> {
        self.check_current()?;
        if let Some(prepare) = &self.system_dispatch {
            prepare(self)?
        }
        Ok(())
    }
    pub fn session(&self) -> Option<&dyn Session> {
        self.session.as_deref()
    }
    pub fn request_frame_id(&self) -> &str {
        &self.frame_id
    }
    fn with_delivery(&self) -> Self {
        let mut next = self.clone();
        next.delivery.get_or_insert_with(Default::default);
        next
    }
    pub fn system_invocation(&self) -> Result<String, Failure> {
        let mut delivery = self
            .delivery
            .as_ref()
            .ok_or(Failure::Cancelled)?
            .lock()
            .unwrap();
        if delivery.invocation.is_empty() {
            delivery.invocation = ordered_id().map_err(|_| Failure::Cause(String::new()))?
        }
        Ok(delivery.invocation.clone())
    }
    pub fn add_system_receipt(&self, receipt: SystemReceipt) {
        if let Some(d) = &self.delivery {
            d.lock().unwrap().receipts.push(receipt)
        }
    }
    pub fn system_receipts(&self) -> Vec<SystemReceipt> {
        self.delivery
            .as_ref()
            .map(|d| d.lock().unwrap().receipts.clone())
            .unwrap_or_default()
    }
}

#[derive(Default)]
pub struct CallEffect {
    pub value: Option<Box<RawValue>>,
    pub may_write: bool,
    pub current: Option<Current>,
    pub error: Option<Failure>,
}
impl CallEffect {
    pub fn result<T: Serialize>(value: &T) -> Self {
        match wire::to_json(value).and_then(|bytes| {
            let encoded = String::from_utf8(bytes).map_err(|_| INVALID)?;
            RawValue::from_string(encoded).map_err(|_| INVALID)
        }) {
            Ok(raw) => Self {
                value: Some(raw),
                ..Self::default()
            },
            Err(_) => Self::failure(Failure::Cause(String::new())),
        }
    }
    pub fn failure(error: Failure) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }
}
pub struct Definition {
    pub descriptor: Descriptor,
    pub call: Call,
}
struct Group {
    active: AtomicBool,
    current: Option<Current>,
}
impl Group {
    fn check(&self, context: &Context) -> Result<(), Failure> {
        if !self.active.load(Ordering::Acquire) {
            return Err(Failure::Storage(FORBIDDEN));
        }
        self.current.as_ref().map_or(Ok(()), |guard| guard(context))
    }
}
struct Registered {
    definition: Definition,
    group: Arc<Group>,
}
type Operations = Arc<RwLock<BTreeMap<String, Arc<Registered>>>>;
#[derive(Clone, Default)]
pub struct Directory {
    operations: Operations,
    pub update_gate: Option<Arc<dyn UpdateGate>>,
}
pub struct Registration {
    operations: Operations,
    group: Arc<Group>,
}
impl Registration {
    pub fn close(&self) {
        if self.group.active.swap(false, Ordering::AcqRel) {
            self.operations
                .write()
                .unwrap()
                .retain(|_, op| !Arc::ptr_eq(&self.group, &op.group));
        }
    }
}
impl Directory {
    pub fn register(
        &self,
        definitions: Vec<Definition>,
        current: Option<Current>,
    ) -> Result<Registration, Failure> {
        if !(1..=MAX_REGISTRATION_OPERATIONS).contains(&definitions.len()) {
            return Err(Failure::Cause(INVALID.into()));
        }
        let mut ops = self.operations.write().unwrap();
        let mut seen = BTreeSet::new();
        for definition in &definitions {
            let descriptor = &definition.descriptor;
            let id = &descriptor.operation_id;
            if !operation_id(id)
                || !matches!(descriptor.domain_operation_key.as_str(), "read" | "write")
                || ops.contains_key(id)
                || !seen.insert(id)
            {
                return Err(Failure::Storage("conflict"));
            }
        }
        let group = Arc::new(Group {
            active: AtomicBool::new(true),
            current,
        });
        for definition in definitions {
            ops.insert(
                definition.descriptor.operation_id.clone(),
                Arc::new(Registered {
                    definition,
                    group: group.clone(),
                }),
            );
        }
        Ok(Registration {
            operations: self.operations.clone(),
            group,
        })
    }
    pub fn bind(&self, session: Option<Arc<dyn Session>>, permit: Option<Permit>) -> Broker {
        Broker {
            directory: self.clone(),
            session,
            permit,
        }
    }
}
pub struct Broker {
    directory: Directory,
    session: Option<Arc<dyn Session>>,
    permit: Option<Permit>,
}
impl Broker {
    fn current(&self, ctx: &Context) -> Result<(), Failure> {
        if let Some(session) = &self.session {
            session.current()?
        }
        ctx.check_current()
    }
    fn allowed(&self, ctx: &Context, descriptor: &Descriptor) -> bool {
        let read = descriptor.domain_operation_key == "read";
        if self
            .permit
            .as_ref()
            .is_none_or(|permit| !permit(descriptor))
            || ctx.read_only && !read
        {
            return false;
        }
        let id = descriptor.operation_id.as_str();
        let local = descriptor.provider.is_empty();
        if local
            && ctx.view
            && !matches!(
                id,
                "ui.view.context"
                    | "ui.view.state.read"
                    | "identity.allocate"
                    | "system.status"
                    | "system.environment"
                    | "data.get"
                    | "data.list"
                    | "data.attachment.read"
                    | "config.read"
                    | "files.list"
                    | "files.lookup"
                    | "files.recent"
                    | "files.read"
                    | "files.read.chunk"
                    | "files.search"
                    | "files.index.filtered"
                    | "files.index.branch"
                    | "files.index.references"
                    | "files.index.summaries"
                    | "files.conflicts.list"
                    | "files.conflicts.versions"
                    | "files.conflicts.read"
                    | "files.conflicts.outcome"
                    | "entities.list"
                    | "entities.resolve"
                    | "entities.describe"
                    | "api.discover"
                    | "api.invoke"
                    | "api.calendar.sources"
                    | "api.calendar.items"
            )
        {
            return false;
        }
        if let Some((kind, _)) = &ctx.search {
            return local
                && read
                && match kind.as_str() {
                    "records" => matches!(id, "data.get" | "data.list"),
                    "files" => matches!(
                        id,
                        "files.list"
                            | "files.lookup"
                            | "files.read"
                            | "files.read.chunk"
                            | "files.index.filtered"
                            | "files.index.summaries"
                            | "files.search"
                    ),
                    _ => false,
                }
                && self.session.as_ref().is_some_and(|s| s.can_read());
        }
        if !local {
            return ctx.transport.is_empty()
                || !descriptor.api_contract_key.is_empty()
                    && (descriptor.transports.contains(&ctx.transport)
                        || self.session.is_none()
                            && !ctx.view
                            && descriptor
                                .workbench_collection
                                .as_ref()
                                .is_some_and(|allow| allow(ctx)));
        }
        match id.split_once('.').map(|pair| pair.0) {
            Some("jobs") => self.session.as_ref().is_some_and(|s| s.jobs_allowed()),
            Some("config") => self
                .session
                .as_ref()
                .is_some_and(|s| s.configuration_allowed()),
            Some("files" | "data") => {
                let Some(session) = &self.session else {
                    return false;
                };
                if read {
                    return session.can_read();
                }
                session.can_write()
                    && (!(matches!(
                        id,
                        "files.upload.read" | "files.edit.prepare" | "files.candidate.capture"
                    ) || id.starts_with("files.conflicts."))
                        || session.can_read())
            }
            _ => true,
        }
    }
    pub fn discover(&self, ctx: &Context) -> Vec<Descriptor> {
        if self.current(ctx).is_err() {
            return Vec::new();
        }
        let ops: Vec<_> = self
            .directory
            .operations
            .read()
            .unwrap()
            .values()
            .cloned()
            .collect();
        let mut valid = BTreeMap::new();
        let mut result = Vec::new();
        for op in ops {
            let descriptor = &op.definition.descriptor;
            if descriptor.available(ctx)
                && self.allowed(ctx, descriptor)
                && *valid
                    .entry(Arc::as_ptr(&op.group))
                    .or_insert_with(|| op.group.check(ctx).is_ok())
            {
                result.push(descriptor.clone())
            }
        }
        if self.current(ctx).is_err() {
            result.clear()
        }
        result
    }
    pub fn invoke(&self, ctx: &Context, id: &str, input: Option<&RawValue>) -> CallEffect {
        self.dispatch(ctx, id, input)
            .unwrap_or_else(CallEffect::failure)
    }
    fn dispatch(
        &self,
        context: &Context,
        id: &str,
        input: Option<&RawValue>,
    ) -> Result<CallEffect, Failure> {
        let (mut ctx, _guard) = if let Some(gate) = &self.directory.update_gate {
            let (entered, guard) = gate
                .enter(context, matches!(id, SEARCH | "platform.events.next"))
                .ok_or(Failure::Storage("conflict"))?;
            (entered.with_delivery(), Some(guard))
        } else {
            (context.with_delivery(), None)
        };
        if !operation_id(id) {
            return Err(Failure::Cause(INVALID.into()));
        }
        self.current(&ctx)?;
        let op = self
            .directory
            .operations
            .read()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| Failure::Cause(UNAVAILABLE.into()))?;
        let descriptor = &op.definition.descriptor;
        if !descriptor.available(&ctx) {
            return Err(Failure::Cause(UNAVAILABLE.into()));
        }
        if !self.allowed(&ctx, descriptor) {
            return Err(Failure::Storage(FORBIDDEN));
        }
        if let Some((kind, key)) = &ctx.search
            && kind == "records"
        {
            #[derive(Deserialize)]
            struct Selector {
                #[serde(rename = "typeKey", alias = "TypeKey", default)]
                type_key: String,
            }
            if input
                .and_then(|v| serde_json::from_str::<Selector>(v.get()).ok())
                .is_none_or(|s| s.type_key != *key)
            {
                return Err(Failure::Storage(FORBIDDEN));
            }
        }
        op.group.check(&ctx)?;
        ctx.session = self.session.clone();
        let mut effect = (op.definition.call)(&ctx, input);
        if effect.error.is_some() {
            return Ok(effect);
        }
        let delegated = effect
            .current
            .take()
            .is_none_or(|guard| guard(&ctx).is_ok());
        let current = self.current(&ctx).is_ok();
        let registered = op.group.check(&ctx).is_ok();
        if !current
            || !registered
            || !delegated
            || !self.allowed(&ctx, descriptor)
            || !descriptor.available(&ctx)
        {
            return Err(Failure::Storage(
                if effect.may_write || descriptor.domain_operation_key == "write" {
                    "unknown"
                } else {
                    FORBIDDEN
                },
            ));
        }
        Ok(effect)
    }
    pub fn handle_frame(&self, context: &Context, source: &[u8]) -> Response {
        let ctx = context.with_delivery();
        let mut response = self.frame(&ctx, source).unwrap_or_else(|e| *e);
        response.system_receipts = ctx.system_receipts();
        response
    }
    fn frame(&self, context: &Context, source: &[u8]) -> Result<Response, Box<Response>> {
        if source.len() > 3 * FRAME {
            return Err(Box::new(Response::error(String::new(), "body_too_large")));
        }
        if source.len() > FRAME {
            let header = Request::read(source, true)?;
            if header.id.len() > 64 || header.operation_id.len() > 128 {
                return Err(invalid());
            }
            return Err(Box::new(Response::error(header.id, "body_too_large")));
        }
        let request = Request::read(source, false)?;
        let id = request.id;
        let operation = &request.operation_id;
        let mut ctx = context.clone();
        if request.format != 1
            || !(1..=64).contains(&id.len())
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !operation_id(operation)
            || !matches!(request.transport.as_str(), "" | "http" | "mcp")
            || !ctx.transport.is_empty()
                && !request.transport.is_empty()
                && ctx.transport != request.transport
        {
            return Ok(Response::error(id, INVALID));
        }
        if ctx.transport.is_empty() {
            ctx.transport = request.transport
        }
        ctx.frame_id = id.clone();
        let input = request.input.as_deref();
        let result = if operation == "platform.operations.discover" {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Empty {}
            if input.is_none_or(|raw| wire::decode::<Empty>(raw.get().as_bytes()).is_err()) {
                return Ok(Response::error(id, INVALID));
            }
            CallEffect::result(&self.discover(&ctx))
        } else {
            self.invoke(&ctx, operation, input)
        };
        if operation == SEARCH && ctx.cancelled() {
            return Ok(Response::error(id, "cancelled"));
        }
        Ok(Response {
            id,
            ok: result.error.is_none(),
            result: result.value,
            code: error_code(result.error.as_ref()).into(),
            ..Response::default()
        })
    }
}
fn invalid() -> Box<Response> {
    Box::new(Response::error(String::new(), INVALID))
}
struct RequestFields {
    header: bool,
}
impl<'de> serde::de::Visitor<'de> for RequestFields {
    type Value = (Request, bool);
    fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("request")
    }
    fn visit_map<M: serde::de::MapAccess<'de>>(
        self,
        mut fields: M,
    ) -> Result<Self::Value, M::Error> {
        let mut request = Request::default();
        let mut valid = true;
        while let Some((key, value)) = fields.next_entry::<String, &'de RawValue>()? {
            let raw = value.get();
            let parsed = match key.to_ascii_lowercase().as_str() {
                "id" if raw != "null" => serde_json::from_str(raw).map(|id| request.id = id),
                "operationid" if raw != "null" => {
                    serde_json::from_str(raw).map(|id| request.operation_id = id)
                }
                _ if self.header => Ok(()),
                "input" => {
                    request.input = Some(value.to_owned());
                    Ok(())
                }
                "transport" if raw != "null" => {
                    serde_json::from_str(raw).map(|s| request.transport = s)
                }
                "format" if raw != "null" => raw
                    .parse::<i64>()
                    .map(|n| request.format = n)
                    .map_err(serde::de::Error::custom),
                "id" | "operationid" | "transport" | "format" => Ok(()),
                _ => {
                    valid = false;
                    Ok(())
                }
            };
            valid &= parsed.is_ok();
        }
        Ok((request, valid))
    }
}
impl<'de> Deserialize<'de> for Request {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        let (request, valid) = decoder.deserialize_map(RequestFields { header: false })?;
        valid
            .then_some(request)
            .ok_or_else(|| serde::de::Error::custom(INVALID))
    }
}
impl Request {
    fn read(source: &[u8], header: bool) -> Result<Self, Box<Response>> {
        if !header {
            wire::check_frame(source, FRAME, 65536).map_err(|_| invalid())?;
        }
        let mut decoder = serde_json::Deserializer::from_slice(source);
        let (request, valid) =
            serde::Deserializer::deserialize_map(&mut decoder, RequestFields { header })
                .map_err(|_| invalid())?;
        decoder.end().map_err(|_| invalid())?;
        if valid {
            Ok(request)
        } else if header {
            Err(invalid())
        } else {
            Err(Box::new(Response::error(request.id, INVALID)))
        }
    }
}

#[derive(Default)]
pub struct SearchCalls {
    active: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
}
pub struct SearchCall<'a> {
    calls: &'a SearchCalls,
    pub context: Context,
    pub id: String,
}
impl Drop for SearchCall<'_> {
    fn drop(&mut self) {
        if !self.id.is_empty() {
            self.calls.active.lock().unwrap().remove(&self.id);
            self.context.cancel()
        }
    }
}
impl SearchCalls {
    pub fn begin(&self, ctx: &Context, packet: &[u8]) -> Result<SearchCall<'_>, String> {
        if packet.len() <= FRAME
            && packet.windows(SEARCH.len()).any(|w| w == SEARCH.as_bytes())
            && let Ok(request) = Request::read(packet, false)
            && request.operation_id == SEARCH
            && request.format == 1
        {
            let mut active = self.active.lock().unwrap();
            let id = request.id;
            if !is_id(&id) || active.len() >= 32 || active.contains_key(&id) {
                return Err(id);
            }
            let context = ctx.child();
            active.insert(id.clone(), context.cancelled.clone());
            return Ok(SearchCall {
                calls: self,
                context,
                id,
            });
        }
        Ok(SearchCall {
            calls: self,
            context: ctx.clone(),
            id: String::new(),
        })
    }
    pub fn cancel(&self, id: &str) -> bool {
        if let Some(flag) = self.active.lock().unwrap().get(id) {
            flag.store(true, Ordering::Release);
            true
        } else {
            false
        }
    }
}
