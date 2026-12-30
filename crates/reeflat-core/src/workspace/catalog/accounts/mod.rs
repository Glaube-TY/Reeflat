use super::*;
use crate::account::{Binding as AccountBinding, KeyHistory, timestamp};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use reeflat_contract::account::{KeySet, SYNC_CAPABILITY};
mod checkout;
mod device_name;
mod directory;
pub(super) use directory::hub_timing;
mod http;

pub use http::AccountHttp;
mod vault;
use vault::*;
mod display;
use display::*;
mod independent;
mod operations;
mod proof;
#[cfg(test)]
mod tests;
type AccountResult<T> = std::result::Result<T, Failure>;
const AUTH: Failure = Failure::Account("authentication_required");
const ENTITLEMENT: Failure = Failure::Account("entitlement_required");
const OFFLINE: Failure = Failure::Account("capability_unavailable");
const PROTOCOL: Failure = Failure::Account("account_protocol_error");
const STALE: Failure = Failure::Account("conflict");
const UNCERTAIN: Failure = Failure::Account("unknown");
static ORIGIN: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(reeflat_contract::account::account_origin);
fn invalid() -> Failure {
    Failure::Cause("invalid_argument".into())
}
fn validate(valid: bool) -> AccountResult<()> {
    if valid { Ok(()) } else { Err(PROTOCOL) }
}
fn api_error(code: &str, status: u16) -> Failure {
    Failure::Api {
        code: code.into(),
        status,
        unknown: false,
    }
}
pub struct AccountRequest<'a> {
    pub path: &'a str,
    pub access: &'a str,
    pub installation: Option<&'a str>,
    pub body: Option<&'a [u8]>,
    pub timeout: Duration,
}
pub struct AccountResponse {
    pub status: u16,
    pub bytes: Vec<u8>,
    pub retry_after: Option<u32>,
}
pub trait AccountTransport: Send + Sync {
    fn send(&self, request: AccountRequest<'_>) -> std::io::Result<AccountResponse>;
}
pub fn sync_account_required(operation: &str) -> bool {
    operation
        .strip_prefix("platform.sync.")
        .is_some_and(|name| {
            !matches!(
                name,
                "hosting.read"
                    | "maintenance.read"
                    | "maintenance.change"
                    | "status.read"
                    | "connection.read"
                    | "connection.pause"
                    | "connection.check"
                    | "identity.read"
                    | "conflicts.list"
                    | "conflicts.version"
                    | "conflicts.outcome"
            )
        })
}
#[derive(Clone)]
pub struct SyncAccess {
    pub account_id: String,
    valid: Arc<AtomicBool>,
    mode_term: Arc<AtomicU64>,
    member_gen: Arc<AtomicU64>,
    expires: Option<i64>,
}
impl SyncAccess {
    pub fn current(&self) -> bool {
        self.valid.load(Ordering::Acquire) && self.expires.is_none_or(|at| now() < at)
    }
    fn observe(&self, fence: sync::HubFence) -> Result<()> {
        self.member_gen
            .fetch_max(fence.member_gen, Ordering::AcqRel);
        self.mode_term.fetch_max(fence.mode_term, Ordering::AcqRel);
        require(self.permits(fence), Error("hub_lease_expired"))
    }
    pub(super) fn permits(&self, fence: sync::HubFence) -> bool {
        self.current()
            && self.mode_term.load(Ordering::Acquire) == fence.mode_term
            && self.member_gen.load(Ordering::Acquire) == fence.member_gen
    }
}
struct Browser {
    secret: String,
    code: String,
    expires: i64,
    revision: String,
    manage: bool,
}
struct Limit {
    ticket: String,
    status: Value,
    revision: String,
    unclaimed: bool,
    request: String,
}
type AdmissionRefresh = std::sync::OnceLock<(Instant, AccountResult<String>)>;

#[derive(Default)]
struct State {
    admission_refresh: Option<(String, Arc<AdmissionRefresh>)>,
    token_refreshing: bool,
    browser: Option<Browser>,
    limit: Option<Limit>,
    history: Option<KeyHistory>,
    refreshed: Option<(Instant, String, AccountResult<Value>)>,
    unknown: Option<Instant>,
    attempt: Option<Instant>,
    success: Option<Instant>,
}
struct Client {
    transport: Arc<dyn AccountTransport>,
    vault: Vault,
    state: Mutex<State>,
}
pub(super) struct Accounts {
    client: Option<Client>,
    access: Mutex<Option<SyncAccess>>,
    generation: AtomicU64,
}
impl Host {
    pub(super) fn sync_guard(&self, operation: &str) -> AccountResult<Option<broker::Current>> {
        if !sync_account_required(operation) {
            return Ok(None);
        }
        let access = self.sync_access()?;
        Ok(Some(Arc::new(move |_| {
            if access.current() { Ok(()) } else { Err(AUTH) }
        })))
    }
    pub fn sync_access(&self) -> AccountResult<SyncAccess> {
        checked(!self.closed.load(Ordering::Acquire))?;
        let client = self.accounts.client.as_ref().ok_or(OFFLINE)?;
        let stored = client
            .session()
            .inspect_err(|_| self.accounts.invalidate())?;
        let session = &stored.value;
        if session.is_null() {
            self.accounts.invalidate();
            return Err(AUTH);
        }
        let access = self.accounts.access.lock().unwrap();
        let current = access.as_ref().ok_or(AUTH)?;
        if session["account"]["accountId"] != current.account_id {
            return Err(AUTH);
        }
        if !current.current() || !entitled(session) {
            return Err(ENTITLEMENT);
        }
        Ok(current.clone())
    }
}
impl Accounts {
    pub(super) fn notifications_available(&self) -> bool {
        self.client.is_none() || !self.notification_account().is_empty()
    }
    pub(super) fn notification_account(&self) -> String {
        self.access
            .lock()
            .unwrap()
            .as_ref()
            .map(|session| session.account_id.clone())
            .unwrap_or_default()
    }
    pub(super) fn new(
        root: &Arc<Root>,
        options: &Options,
        transport: Option<Arc<dyn AccountTransport>>,
    ) -> Self {
        let client = transport.and_then(|transport| {
            Vault::new(root, options).ok().map(|vault| Client {
                transport,
                vault,
                state: Mutex::default(),
            })
        });
        let accounts = Self {
            client,
            access: Mutex::default(),
            generation: AtomicU64::default(),
        };
        if let Some(c) = &accounts.client
            && let Ok(s) = c.session()
        {
            accounts.update(&s.value)
        }
        accounts
    }
    #[cfg(test)]
    pub(super) fn test_account(&self, account: &str) {
        self.update(&json!({"account":{"accountId":account}}));
    }
    pub(super) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
    pub(super) fn permits_sync_display(&self, account: &str) -> bool {
        self.access
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|access| access.current() && access.account_id == account)
    }
    pub(super) fn invalidate(&self) {
        self.update(&Value::Null)
    }
    fn update(&self, session: &Value) {
        let mut access = self.access.lock().unwrap();
        let id = string(&session["account"], "accountId");
        let allowed = entitled(session);
        let expires = expiry(session);
        if access
            .as_ref()
            .is_some_and(|a| a.account_id == id && a.current() == allowed && a.expires == expires)
        {
            return;
        }
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Some(old) = access.take() {
            old.valid.store(false, Ordering::Release)
        }
        if !id.is_empty() {
            *access = Some(SyncAccess {
                account_id: id.into(),
                valid: Arc::new(AtomicBool::new(allowed)),
                mode_term: Arc::default(),
                member_gen: Arc::default(),
                expires,
            })
        }
    }
    pub(super) fn invoke(&self, h: &Host, ctx: &Context, op: &str, bytes: &[u8]) -> CallEffect {
        let mut detail = None;
        let mut run = || -> AccountResult<Value> {
            let keys = match op {
                "login" | "register" => "email password",
                "portal" | "browser.start" | "wechat.start" => "action language",
                "code.send" => "action recipient",
                "code.verify" => "action recipient code password",
                "browser.poll" => "code",
                "login.replace" | "workspace-device.revoke" => "deviceId",
                "installation.name" => "mode",
                "installation.release" => "installationId",
                "identity.unlink" => "identityId",
                "profile.update" => "displayName expectedDisplayName",
                "entitlement.redeem" => "accountId code",
                "checkout.start" => "entitlementKey channelId offerRevision",
                "proof" | "proof.status" => "requestId",
                _ => "",
            };
            if bytes.len() > 8192 {
                return Err(invalid());
            }
            let mut input = wire::decode_value(bytes).map_err(|_| invalid())?;
            if !shape(
                &input,
                &format!("context {keys}"),
                if op == "checkout.start" {
                    "requestId"
                } else if matches!(op, "checkout.confirm" | "checkout.status") {
                    "checkoutId requestId"
                } else if op == "installation.name" {
                    "installationId expectedRevision displayName"
                } else if op == "installation.release" {
                    "confirmHub"
                } else {
                    ""
                },
            ) || !input.as_object().is_some_and(|o| {
                o.iter().all(|(key, value)| {
                    value.is_string()
                        || op == "installation.name"
                            && key == "expectedRevision"
                            && safe_revision(value)
                })
            }) || keys == "requestId" && !is_id(string(&input, "requestId"))
            {
                return Err(invalid());
            }
            let docker = h.options.backend == "docker";
            if op.starts_with("checkout.") && !h.checkout_allowed(ctx, op == "checkout.start") {
                return Err(fault(DENIED));
            }
            if docker
                && matches!(
                    op,
                    "identity.unlink" | "installation.release" | "workspace-device.revoke"
                )
                || op == "entitlement.redeem"
                    && !ctx.transport.is_empty()
                    && !(docker
                        && ctx.transport == "http"
                        && matches!(
                            h.options.frontend.as_str(),
                            "browser-desktop" | "browser-mobile"
                        ))
            {
                return Err(fault(DENIED));
            }
            if input["context"] != h.context {
                return Err(STALE);
            }
            input.as_object_mut().unwrap().remove("context");
            let Some(c) = &self.client else {
                return match op {
                    "status" => Ok(status(&Value::Null, false)),
                    "login.limit.status" => Ok(Value::Null),
                    _ => Err(OFFLINE),
                };
            };
            let requested = Instant::now();
            let mut state = SessionState::acquire(&c.state);
            ctx.check_current()?;
            if op == "refresh"
                && let Some((completed, revision, answer)) = &state.refreshed
                && *completed >= requested
                && c.session()?.revision == *revision
            {
                return answer.clone();
            }
            checked(!h.closed.load(Ordering::Acquire))?;
            let mut flow = Flow {
                h,
                c,
                ctx,
                detail: &mut detail,
                state: &mut state,
                stored: Stored::default(),
            };
            let answer = flow.call(op, input);
            if op == "refresh" {
                state.refreshed = Some((Instant::now(), c.session()?.revision, answer.clone()));
            }
            answer
        };
        match run() {
            Ok(result) => CallEffect::result(&result),
            Err(e) => {
                let mut effect = CallEffect::failure(e);
                effect.value = detail.and_then(|v| raw(&v).ok());
                effect
            }
        }
    }
}
struct SessionState<'a> {
    source: &'a Mutex<State>,
    guard: Option<std::sync::MutexGuard<'a, State>>,
}

impl<'a> SessionState<'a> {
    fn acquire(source: &'a Mutex<State>) -> Self {
        Self {
            source,
            guard: Some(source.lock().unwrap()),
        }
    }

    fn outbound<T>(&mut self, send: impl FnOnce() -> T) -> T {
        drop(self.guard.take());
        let result = send();
        self.guard = Some(self.source.lock().unwrap());
        result
    }
}

impl std::ops::Deref for SessionState<'_> {
    type Target = State;
    fn deref(&self) -> &State {
        self.guard.as_deref().unwrap()
    }
}

impl std::ops::DerefMut for SessionState<'_> {
    fn deref_mut(&mut self) -> &mut State {
        self.guard.as_deref_mut().unwrap()
    }
}

struct Flow<'a, 'lock> {
    h: &'a Host,
    c: &'a Client,
    ctx: &'a Context,
    detail: &'a mut Option<Value>,
    state: &'a mut SessionState<'lock>,
    stored: Stored,
}
fn decode_session(mut raw: Value) -> AccountResult<Value> {
    if raw.is_null() {
        return Ok(raw);
    }
    let profile = raw["account"].as_object_mut().ok_or(PROTOCOL)?;
    let id = profile.remove("id").ok_or(PROTOCOL)?;
    let email = profile.remove("email").ok_or(PROTOCOL)?;
    profile.insert("accountId".into(), id);
    profile.insert("emailLabel".into(), email);
    session(raw, None)
}
impl Client {
    fn session(&self) -> AccountResult<Stored> {
        let mut stored = self.vault.load(SESSION, "").map_err(|_| OFFLINE)?;
        stored.value = decode_session(stored.value)?;
        Ok(stored)
    }
}
impl Flow<'_, '_> {
    fn save(&mut self, session: Value) -> AccountResult<Value> {
        self.state.refreshed = None;
        let mut secret = session.clone();
        if !secret.is_null() {
            let profile = &mut secret["account"];
            let map = profile.as_object_mut().ok_or(PROTOCOL)?;
            let id = map.remove("accountId").ok_or(PROTOCOL)?;
            let email = map.remove("emailLabel").ok_or(PROTOCOL)?;
            map.insert("id".into(), id);
            map.insert("email".into(), email);
        }
        self.ctx.check_current()?;
        checked(!self.h.closed.load(Ordering::Acquire))?;
        self.stored = self
            .c
            .vault
            .save(SESSION, "", &self.stored, secret, None)
            .map_err(|_| {
                self.h.accounts.invalidate();
                UNCERTAIN
            })?;
        self.stored.value = session;
        self.h.accounts.update(&self.stored.value);
        Ok(status(&self.stored.value, true))
    }
    fn request(
        &mut self,
        path: &str,
        body: Option<Value>,
        authorized: bool,
    ) -> AccountResult<Value> {
        let access = if authorized {
            let token = string(&self.stored.value, "accessToken");
            if token.is_empty() {
                return Err(AUTH);
            }
            token
        } else {
            ""
        };
        let header = path.starts_with("hub/")
            || path.starts_with("checkout/")
            || matches!(
                path,
                "devices/restore"
                    | "sync/mode"
                    | "sync/mode/handover"
                    | "sync/mode/commit"
                    | "sync/mode/cancel"
                    | "sync/writer-proof"
                    | "signing-keys/challenge"
                    | "signing-keys/bind"
            )
            || path.starts_with("login/replace?")
            || path.starts_with("account/installations/release?")
            || matches!(
                path,
                "login/methods"
                    | "login"
                    | "register"
                    | "login/verify"
                    | "browser/poll"
                    | "login/replace"
                    | "login/claim"
                    | "account/identities/unlink"
                    | "account/installations/name"
                    | "account/installations/release"
                    | "account/workspace-devices/revoke"
            );
        self.ctx.check_current()?;
        checked(!self.h.closed.load(Ordering::Acquire))?;
        let encoded = if matches!(path, "logout" | "revoke") {
            Some(vec![])
        } else {
            body.as_ref()
                .map(encode)
                .transpose()
                .map_err(|_| PROTOCOL)?
        };
        let write = encoded.is_some();
        let failed = if write { UNCERTAIN } else { PROTOCOL };
        if encoded.as_ref().is_some_and(|v| v.len() > 32768) {
            return Err(PROTOCOL);
        }
        let timeout =
            Duration::from_secs(if path.starts_with("hub/") || path == "entitlement-key" {
                3
            } else {
                30
            });
        let begin = Instant::now();
        let trace = path.starts_with("hub/")
            || matches!(
                path,
                "entitlements"
                    | "devices"
                    | "account"
                    | "devices/restore"
                    | "sync/mode"
                    | "sync/writer-proof"
            );
        let transport = &self.c.transport;
        let request = AccountRequest {
            path: &format!("/api/reeflat/{path}"),
            access,
            installation: header.then_some(&self.c.vault.header),
            body: encoded.as_deref(),
            timeout,
        };
        let (response, received) = self.state.outbound(|| {
            let answer = transport.send(request);
            let received = Instant::now();
            if trace {
                hub_timing(path, "http", begin, Duration::ZERO);
            }
            (answer, received)
        });
        if trace {
            hub_timing(path, "relock", received, Duration::ZERO);
        }
        let AccountResponse {
            status: code,
            bytes,
            retry_after,
        } = response.map_err(|_| if write { UNCERTAIN } else { OFFLINE })?;
        if begin.elapsed() > timeout {
            return Err(if write { UNCERTAIN } else { OFFLINE });
        }
        if !(code == 401 && path.starts_with("hub/"))
            && self.c.session()?.revision != self.stored.revision
        {
            return Err(if write { UNCERTAIN } else { STALE });
        }
        if self.ctx.check_current().is_err() || self.h.closed.load(Ordering::Acquire) {
            return Err(if write { UNCERTAIN } else { fault(DENIED) });
        }
        if path == "login/claim" && matches!(code, 404 | 405) {
            return Ok(json!({"claimed":true}));
        }
        if path == "devices/restore" {
            if code != 200 {
                return Err(Failure::Account(match code {
                    400 => "device_restore_invalid",
                    401 => "device_restore_login",
                    403 => "entitlement_required",
                    404 => "device_restore_unsupported",
                    409 => "device_restore_denied",
                    429 => "device_restore_busy",
                    _ => "device_restore_unavailable",
                }));
            }
            if bytes.len() > 32768
                || wire::decode_value(&bytes).ok() != Some(json!({"restored":true}))
            {
                return Err(Failure::Account("device_restore_unavailable"));
            }
            hub_timing(path, "restored-200", begin, Duration::ZERO);
        }
        if bytes.is_empty() || bytes.len() > 1 << 20 {
            return Err(failed);
        }
        let response = wire::decode_value(&bytes).ok().filter(Value::is_object);
        if path.starts_with("checkout/") && code != 200 {
            let cause = response.ok_or(failed.clone())?;
            validate(shape(&cause, "error", ""))?;
            let error = string(&cause, "error");
            return match (code, error) {
                (401, "authentication_required") => Err(AUTH),
                (401, "device_revoked") => {
                    self.clear_checkout()?;
                    Err(Failure::Account("device_revoked"))
                }
                (400, "invalid_argument")
                | (404, "checkout_not_found")
                | (409, "request_conflict" | "membership_permanent" | "offer_changed")
                | (410, "ticket_unavailable")
                | (503, "checkout_unavailable" | "account_service_unavailable") => {
                    Err(api_error(error, code))
                }
                _ => Err(failed),
            };
        }
        if !(200..300).contains(&code) {
            let v = response.unwrap_or(Value::Null);
            let error = string(&v, "error");
            if path == "signing-keys/challenge" && code == 400 && error == "invalid_argument" {
                return Err(Failure::Account("key_challenge_rejected"));
            }
            if path == "devices" && code == 409 && error == "conflict" {
                hub_timing("devices", "binding-conflict-409", begin, Duration::ZERO);
                return Err(Failure::Account("device_binding_conflict"));
            }
            if code == 409 && error == "device_limit_reached" {
                self.state.limit = Some(
                    limit(&v, &self.stored.revision, path == "login/claim")
                        .map_err(|_| failed.clone())?,
                );
                self.h.accounts.invalidate();
                self.state.browser = None;
                return Err(Failure::DeviceLimit);
            }
            if write
                && (code >= 500 || code == 408 || code < 400)
                && !(code == 503
                    && path == "redemption/redeem"
                    && matches!(error, "account_service_unavailable" | "redemption_disabled"))
            {
                return Err(UNCERTAIN);
            }
            if path == "redemption/redeem"
                && code == 429
                && error == "redemption_rate_limited"
                && shape(&v, "error", "")
                && let Some(seconds @ 1..=86400) = retry_after
            {
                *self.detail = Some(json!({"retryAfter":seconds}));
            }
            if code == 401
                && matches!(
                    error,
                    "invalid_credentials" | "invalid_password" | "account_code_invalid"
                )
            {
                return Err(api_error(error, code));
            }
            if code == 401 && error == "device_revoked" {
                self.clear_checkout()?;
                return Err(Failure::Account("device_revoked"));
            }
            if code == 401 {
                return Err(AUTH);
            }
            return Err(api_error(
                if shape(&v, "error", "") {
                    error
                } else {
                    "request_failed"
                },
                code,
            ));
        }
        if bytes.len() > 32768
            && matches!(
                path,
                "login"
                    | "register"
                    | "login/verify"
                    | "login/replace"
                    | "token/refresh"
                    | "browser/poll"
            )
            || path == "entitlement-key" && bytes.len() > 65536
        {
            return Err(failed);
        }
        response.ok_or(failed)
    }
}
impl Host {
    pub(super) fn sync_credentials(&self, ctx: &Context, discover: bool) -> Result<Value> {
        self.sync_proof(ctx, discover, false)
    }
    pub(super) fn sync_proof(&self, ctx: &Context, discover: bool, renew: bool) -> Result<Value> {
        let access = self.sync_access().map_err(|_| DENIED)?;
        if discover && !renew {
            return self.hub_devices(ctx, &access);
        }
        let c = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let mut state = SessionState::acquire(&c.state);
        let stored = c.session().map_err(|_| DENIED)?;
        require(
            access.current() && stored.value["account"]["accountId"] == access.account_id,
            DENIED,
        )?;
        let mut flow = Flow {
            h: self,
            c,
            ctx,
            detail: &mut None,
            state: &mut state,
            stored,
        };
        if renew {
            return flow.renew_bound_proof().map_err(directory::failure);
        }
        flow.issue().map_err(directory::failure)
    }
}
pub(super) const JOURNAL: &str = "files/.platform/transfers/space-join.pending";
fn join_scope(g: &Generation) -> String {
    format!("space-join:{}:{}:{}", g.core_id, g.space_id, g.device_id)
}
impl Host {
    pub(super) fn adopt_empty(&self, ctx: &Context, target: &str, binding: Value) -> Result<()> {
        let device = id()?;
        require(
            target != self.space
                && is_id(target)
                && binding["role"] == "client"
                && is_id(string(&binding, "epoch"))
                && valid_digest(string(&binding, "serverKey")),
            INVALID,
        )?;
        sync::service_origin(string(&binding, "address"))?;
        self.queue_join(ctx, target, &device, &binding, || Ok(()))
    }

    fn queue_join(
        &self,
        ctx: &Context,
        target: &str,
        device: &str,
        binding: &Value,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        require(
            is_id(target) && is_id(device) && target != self.space && device != self.device,
            INVALID,
        )?;
        {
            let s = self.root.inner.lock().unwrap();
            require(
                super::synchronization::mode::empty(&s)? && !present(&s.path.join(JOURNAL))?,
                Error("space_not_empty"),
            )?;
        }
        let c = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let stored = c.session().map_err(|_| DENIED)?;
        require(
            stored.value["account"]["accountId"] == binding["accountId"] && entitled(&stored.value),
            DENIED,
        )?;
        let mut state = SessionState::acquire(&c.state);
        let mut flow = Flow {
            h: self,
            c,
            ctx,
            detail: &mut None,
            state: &mut state,
            stored,
        };
        let request = json!({"deviceId":device,"dataSpaceId":target,"platform":c.vault.platform,"displayName":c.vault.name});
        require(
            flow.request("devices", Some(request), true)
                .map_err(|_| UNAVAILABLE)?
                == json!({"bound":true}),
            DENIED,
        )?;
        drop(state);
        authorize()?;
        ctx.check_current().map_err(|_| DENIED)?;
        require(
            self.sync_access().map_err(directory::failure)?.account_id == binding["accountId"],
            DENIED,
        )?;
        let s = self.root.inner.lock().unwrap();
        require(
            super::synchronization::mode::empty(&s)?,
            Error("space_not_empty"),
        )?;
        let plan = json!({"SpaceID":target,"DeviceID":device,"Origin":&*ORIGIN,"Binding":binding});
        let sealed = s.secrets.protect(&join_scope(&s.g), &encode(&plan)?)?;
        require(sealed.len() <= 16384, INVALID)?;
        write_new(&s.path.join(JOURNAL), &sealed)
    }
}
pub(super) fn resume_join(root: &Arc<Root>, options: &Options) -> Result<()> {
    let s = root.inner.lock().unwrap();
    let journal = s.path.join(JOURNAL);
    if !present(&journal)? {
        return Ok(());
    }
    s.check()?;
    let sealed = read(&journal, 16384)?;
    let receipt = digest(&sealed);
    if s.g.join_receipt == receipt || !super::synchronization::mode::empty(&s)? {
        fs::remove_file(journal)?;
        return Ok(());
    }
    let old = s.g.clone();
    let plan = argument(&s.secrets.unprotect(&join_scope(&old), &sealed)?)?;
    let space = string(&plan, "SpaceID");
    let device = string(&plan, "DeviceID");
    let binding = &plan["Binding"];
    let bucket = binding["role"] == "bucket";
    require(
        plan["Origin"] == *ORIGIN
            && is_id(space)
            && is_id(device)
            && space != old.space_id
            && device != old.device_id
            && if bucket {
                binding["phase"] == "ready"
                    && binding["revoked"] == false
                    && binding["paused"] == false
                    && is_id(string(binding, "epoch"))
                    && is_id(string(binding, "incarnation"))
                    && valid_digest(string(binding, "slot"))
                    && !string(binding, "protected").is_empty()
            } else {
                binding["role"] == "client" && valid_digest(string(binding, "serverKey"))
            },
        DENIED,
    )?;
    let secrets = s.secrets.clone();
    let stage = Staging::new(journal.parent().ok_or(BAD)?)?;
    drop(s);
    let vault = Vault::new(root, options)?;
    let session = vault.load(SESSION, "")?;
    let decoded = decode_session(session.value.clone()).map_err(|_| DENIED)?;
    if decoded.is_null() || decoded["account"]["accountId"] != binding["accountId"] {
        fs::remove_file(journal)?;
        return Ok(());
    }
    let keys = if bucket {
        let keys = vault.load(KEYS, "")?.value;
        let history: KeyHistory = serde_json::from_value(keys.clone())?;
        history.validate(None).map_err(|_| DENIED)?;
        Some(keys)
    } else {
        None
    };
    let base = &stage.path;
    let g = Generation {
        device_id: device.into(),
        space_id: space.into(),
        generation: id()?,
        store_group_id: id()?,
        core_id: id()?,
        state_id: id()?,
        created_at: utc()?,
        join_receipt: receipt,
        ..old.clone()
    };
    fs::create_dir_all(g.directory(base))?;
    database::initialize(base, &g, false)?;
    require(
        vault.load(SESSION, "")?.revision == session.revision,
        CONFLICT,
    )?;
    let mut s = root.inner.lock().unwrap();
    s.check()?;
    require(
        old == s.g && super::synchronization::mode::empty(&s)? && read(&journal, 16384)? == sealed,
        CONFLICT,
    )?;
    {
        let candidate = database::connections(&g.directory(base), false)?;
        let scope = format!("device:{device}");
        vault.reseal(&candidate[0], &g, SESSION, &session.value, secrets.as_ref())?;
        let setting = if let Some(keys) = keys {
            vault.reseal(&candidate[0], &g, KEYS, &keys, secrets.as_ref())?;
            store_identity(&candidate[0], &g, secrets.as_ref(), &s.sync_key()?)?;
            "bucket-binding"
        } else {
            "sync-v1-binding"
        };
        candidate[0].execute(
            "INSERT INTO app_settings VALUES(?,?,?,?)",
            params![scope, setting, canonical(binding)?, now()],
        )?;
        for row in s.db[0].prepare("SELECT setting_key,value_json,updated_at FROM app_settings WHERE scope=? AND setting_key IN ('mobile-navigation','sidebar-widths')")?.query_map([format!("device:{}",old.device_id)],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?)))?{
 let (key,v,time)=row?;candidate[0].execute("INSERT INTO app_settings VALUES(?,?,?,?)",params![scope,key,v,time])?;
 }
    }

    PendingGeneration::prepare(&s.path, &stage, &g)?.publish(&mut s, || Ok(()))?;
    if bucket && options.backend == "windows" {
        WorkspaceIndex::open(&options.settings)?.remember(&s.path, &s.g.space_id)?;
    }
    drop(s);
    root.prepare_sync_identity()?;
    fs::remove_file(journal)?;
    Ok(())
}
struct PendingGeneration {
    generation: Generation,
    device: Box<dyn Send>,
    db: [Connection; 4],
    folder: Pin,
    identities: Vec<Identity>,
    fence: Vec<(u64, i64)>,
    inactive: Staging,
}
impl PendingGeneration {
    fn prepare(parent: &Path, stage: &Staging, g: &Generation) -> Result<Self> {
        let device = device_lock(&digest(format!("{}\n{}", g.space_id, g.device_id)))?;
        let inactive = stage.place_generation(parent, g)?;
        let dir = &inactive.path;
        let folder = Pin::new(dir)?;
        let identities = ROLES
            .map(|role| file_id(&dir.join(format!("{role}.sqlite"))))
            .into_iter()
            .collect::<Result<Vec<_>>>()?;
        let db = database::connections(dir, false)?;
        let fence = sync::fence(&db)?;
        for (index, connection) in db.iter().enumerate() {
            database::verify(connection, index, g)?;
        }
        folder.sync()?;
        Pin::new(dir.parent().ok_or(UNSAFE)?)?.sync()?;
        Ok(Self {
            generation: g.clone(),
            device,
            db,
            folder,
            identities,
            fence,
            inactive,
        })
    }
    fn publish(mut self, s: &mut Stores, current: impl FnOnce() -> Result<()>) -> Result<()> {
        s.check()?;
        let dir = self.generation.directory(&s.path);
        require(dir == self.inactive.path, CONFLICT)?;
        replace_checked(
            &s.path.join("reeflat.json"),
            &self.generation.sealed(s.secrets.as_ref())?,
            || {
                self.folder.verify()?;
                for (role, identity) in ROLES.iter().zip(&self.identities) {
                    require(
                        file_id(&dir.join(format!("{role}.sqlite")))? == *identity,
                        CHANGED,
                    )?;
                }
                require(sync::fence(&self.db)? == self.fence, CONFLICT)?;
                current()?;
                self.inactive.keep = true;
                Ok(())
            },
        )?;
        s.db = self.db;
        s.g = self.generation;
        s._device = self.device;
        s.folder = self.folder;
        s.identities = self.identities;
        s.changed();
        s.check()
    }
}
impl Accounts {
    pub(super) fn signing_history(&self) -> Result<KeyHistory> {
        let client = self.client.as_ref().ok_or(UNAVAILABLE)?;
        let history: KeyHistory = serde_json::from_value(client.vault.load(KEYS, "")?.value)?;
        history
            .validate(client.state.lock().unwrap().history.as_ref())
            .map_err(|_| DENIED)?;
        Ok(history)
    }
}
