use super::*;
use std::collections::VecDeque;
mod jobs;
type Slot = (String, i64);
struct Watch {
    id: String,
    source: Arc<Binding>,
    target: Arc<Binding>,
    request: Value,
    events: bool,
    queue: VecDeque<Value>,
    last: Value,
    revision: u64,
    sequence: i64,
    closed: bool,
}
#[derive(Clone)]
struct Subscription {
    binding: Option<Arc<Binding>>,
    sync_revision: u64,
    entities: VecDeque<Value>,
    waiting: Arc<Mutex<()>>,
    transport: String,
    client: Option<String>,
    request: Value,
    last: Instant,
    sequence: i64,
    revision: u64,
    value: Value,
}
#[derive(Default)]
pub(super) struct Hub {
    slots: BTreeMap<Slot, Watch>,
    subscriptions: BTreeMap<String, Subscription>,
    intervals: BTreeMap<(String, String), Instant>,
    pub issues: BTreeMap<String, String>,
    pub activation_errors: BTreeMap<String, String>,
    jobs: BTreeMap<String, i64>,
}
impl Hub {
    pub fn release_client(&mut self, client: &str) {
        self.subscriptions
            .retain(|_, s| s.client.as_deref() != Some(client))
    }
    pub fn revoke_external(&mut self) {
        self.subscriptions.retain(|_, s| s.transport.is_empty())
    }
    pub fn reset(&mut self) {
        self.slots.clear();
        self.subscriptions.clear();
        self.intervals.clear();
        self.jobs.clear()
    }
    pub fn reset_instance(&mut self, binding: &Arc<Binding>) {
        self.slots.retain(|_, w| !Arc::ptr_eq(&w.source, binding));
    }
    pub fn retire(&mut self, key: &str) {
        self.slots.retain(|_, w| {
            if w.target.key() == key {
                w.closed = true;
                w.queue.clear();
            }
            w.source.key() != key
        });
        self.subscriptions
            .retain(|_, s| s.binding.as_ref().is_none_or(|b| b.key() != key));
        self.jobs.remove(key);
        self.intervals.retain(|(k, _), _| k != key)
    }
    fn expire(&mut self, now: Instant) {
        self.subscriptions
            .retain(|_, s| now.duration_since(s.last) <= Duration::from_secs(120))
    }
}
impl Host {
    pub fn resources_in_use(&self) -> (usize, usize, usize, usize, usize) {
        let views = self.views.lock().unwrap().len();
        let h = self.hub.lock().unwrap();
        (
            views,
            h.slots.len(),
            h.subscriptions.len(),
            h.jobs.len(),
            h.intervals.len(),
        )
    }
    pub(super) fn controls_changed(&self) {
        self.control_revision.fetch_add(1, Ordering::AcqRel);
        self.changed()
    }
    pub(super) fn changed(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        self.wake.notify_all()
    }
    pub(super) fn start_worker(self: &Arc<Self>) -> Result<()> {
        let weak = Arc::downgrade(self);
        *self.worker.lock().unwrap() = Some(
            std::thread::Builder::new()
                .name("plugin-jobs".into())
                .spawn(move || {
                    let mut next = Instant::now();
                    while let Some(host) = weak.upgrade() {
                        if host.closed.load(Ordering::Acquire) {
                            break;
                        }
                        if Instant::now() >= next {
                            if let Ok(mut pool) = host.root.file_cache.try_lock() {
                                pool.expire();
                            }
                            host.archives.expire();
                            let _ = host.notification_tick();
                            next = Instant::now()
                                + if host.notification_pending() {
                                    Duration::from_millis(100)
                                } else {
                                    Duration::from_secs(1)
                                };
                        }
                        if host.tick() {
                            continue;
                        }
                        let guard = host.hub.lock().unwrap();
                        let _wait = host.wake.wait_timeout(guard, Duration::from_millis(100));
                    }
                })?,
        );
        Ok(())
    }
    fn tick(self: &Arc<Self>) -> bool {
        let pending = std::mem::take(&mut *self.selections_pending.lock().unwrap());
        if pending.full {
            let _ = self.shared_applied();
        } else if !pending.files.is_empty() {
            let _ = self.reconcile_changes(pending.files);
        }
        if self.dialog_tick() {
            return true;
        }
        let _ = self.safety.lock().unwrap().timeout(Instant::now());
        let revision = self.revision.load(Ordering::Acquire);
        let next = {
            let mut h = self.hub.lock().unwrap();
            h.expire(Instant::now());
            h.slots
                .iter_mut()
                .find(|(_, w)| {
                    !w.source.service.as_ref().is_some_and(|s| s.busy())
                        && (w.closed || !w.queue.is_empty() || !w.events && w.revision != revision)
                })
                .map(|(key, w)| {
                    w.revision = revision;
                    (
                        key.clone(),
                        w.id.clone(),
                        w.source.clone(),
                        w.target.clone(),
                        w.request.clone(),
                        w.closed,
                        w.queue.pop_front(),
                    )
                })
        };
        if let Some((slot, id, source, target, request, closed, payload)) = next {
            let mut context = Context::default();
            context.read_only = true;
            let actor = Caller {
                binding: source.clone(),
                stack: vec![source.key().into()],
                callback: true,
                view: None,
                file_reader: None,
                dialog_delivery: None,
            };
            let event = payload.is_some();
            let projection = if closed {
                Ok(Value::Null)
            } else if let Some(payload) = payload {
                Ok(payload)
            } else {
                self.project(&source, &target, &request)
            };
            let (message, closed) = {
                let mut h = self.hub.lock().unwrap();
                let Some(w) = h.slots.get_mut(&slot).filter(|w| w.id == id) else {
                    return true;
                };
                if !source.live() {
                    h.slots.remove(&slot);
                    return true;
                }
                let unavailable = !target.live() || projection.is_err();
                let closed = w.closed || unavailable;
                let value = projection.unwrap_or(Value::Null);
                if !closed
                    && !event
                    && (w.last == value || self.revision.load(Ordering::Acquire) != revision)
                {
                    return true;
                }
                w.last = value.clone();
                w.sequence += 1;
                let seq = w.sequence;
                let message = if closed {
                    h.slots.remove(&slot);
                    let code = if unavailable {
                        "capability_unavailable"
                    } else {
                        "plugin_event_overflow"
                    };
                    json!({"subscriptionId":id,"sequence":seq,"kind":"closed","code":code})
                } else {
                    json!({"subscriptionId":id,"sequence":seq,"kind":if event{"event"}else{"changed"},"value":value})
                };
                (message, closed)
            };
            if self
                .guest(
                    &context,
                    actor,
                    if closed { "notice" } else { "watch" },
                    &slot.1.to_string(),
                    &message,
                )
                .is_err()
            {
                let mut h = self.hub.lock().unwrap();
                if h.slots.get(&slot).is_some_and(|w| w.id == id) {
                    h.slots.remove(&slot);
                }
            }
            return true;
        }
        self.run_due()
    }
    fn project(
        &self,
        source: &Arc<Binding>,
        target: &Arc<Binding>,
        request: &Value,
    ) -> Result<Value> {
        require(source.current() && target.current(), DENIED)?;
        let mut ctx = Context::default();
        ctx.read_only = true;
        let actor = Caller {
            binding: source.clone(),
            stack: vec![source.key().into()],
            callback: false,
            view: None,
            file_reader: None,
            dialog_delivery: None,
        };
        let mut args = request.clone();
        let map = args.as_object_mut().ok_or(INVALID)?;
        map.remove("slot");
        map.remove("subscriptionId");
        let effect = self
            .scoped(actor)
            .invoke(&ctx, "api.invoke", Some(&raw(&args)?));
        let value = unpack(effect)?;
        require(canonical(&value)?.len() <= 15872, LARGE)?;
        require(source.current() && target.current(), DENIED)?;
        Ok(value)
    }
    pub(super) fn watch(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        let actor = caller(ctx)?;
        let source = &actor.binding;
        require(canonical(v)?.len() <= 15872, LARGE)?;
        if op == "api.event.publish" {
            require(
                shape(v, "apiContractKey operationKey value", "")
                    && plugin_key(string(v, "apiContractKey")),
                INVALID,
            )?;
            let o = source
                .package
                .operations
                .get(string(v, "operationKey"))
                .ok_or(DENIED)?;
            require(
                o.descriptor.watchable && o.descriptor.api_contract_key == v["apiContractKey"],
                DENIED,
            )?;
            require(o.output.accepts(&v["value"]), INVALID)?;
            require(canonical(&v["value"])?.len() <= 8192, LARGE)?;
            let mut hub = self.hub.lock().unwrap();
            for w in hub.slots.values_mut().filter(|w| {
                w.events
                    && !w.closed
                    && Arc::ptr_eq(&w.target, source)
                    && w.request["operationId"] == o.descriptor.operation_id
            }) {
                if w.queue.len() == 8 {
                    w.closed = true;
                    w.queue.clear()
                } else {
                    w.queue.push_back(v["value"].clone())
                }
            }
            self.wake.notify_all();
            return Ok(Value::Null);
        }
        let slot = v["slot"]
            .as_i64()
            .filter(|n| (0..16).contains(n))
            .ok_or(INVALID)?;
        let id = string(v, "subscriptionId");
        require(is_id(id), INVALID)?;
        let key = (source.installation.clone(), slot);
        if matches!(op, "api.unwatch" | "api.watch.current") {
            require(shape(v, "slot subscriptionId", ""), INVALID)?;
            let mut h = self.hub.lock().unwrap();
            let current = h.slots.get(&key).is_some_and(|w| {
                w.id == id && !w.closed && w.target.live() && Arc::ptr_eq(&w.source, source)
            });
            if op == "api.unwatch" {
                if h.slots.get(&key).is_some_and(|w| w.id == id) {
                    h.slots.remove(&key);
                }
            } else {
                require(current, UNAVAILABLE)?
            }
            return Ok(json!(true));
        }
        require(!actor.callback, DENIED)?;
        let target = self.binding(string(v, "provider"))?;
        let domain = op == "api.domain.watch";
        if domain {
            require(shape(v, "slot subscriptionId provider", ""), INVALID)?;
            require(
                self.source_allowed(source, &target, true, true)
                    && actor.stack.len() < 8
                    && !actor.stack.iter().any(|k| k == target.key()),
                DENIED,
            )?;
        } else {
            require(
                shape(
                    v,
                    "slot subscriptionId provider apiContractKey operationId input",
                    "",
                ),
                INVALID,
            )?;
            let operation = target
                .package
                .operations
                .values()
                .find(|o| o.descriptor.operation_id == v["operationId"])
                .ok_or(DENIED)?;
            require(
                operation.descriptor.watchable
                    && operation.descriptor.api_contract_key == v["apiContractKey"]
                    && source.grant(&operation.descriptor),
                DENIED,
            )?;
        }
        let revision = self.revision.load(Ordering::Acquire);
        let events = domain || op == "api.event.watch";
        let initial = if events {
            Value::Null
        } else {
            self.project(source, &target, v)?
        };
        let mut h = self.hub.lock().unwrap();
        require(h.slots.len() < 256, UNAVAILABLE)?;
        require(!h.slots.contains_key(&key), CONFLICT)?;
        require(source.live() && target.live(), DENIED)?;
        h.slots.insert(
            key,
            Watch {
                id: id.into(),
                source: source.clone(),
                target,
                request: v.clone(),
                events,
                queue: VecDeque::new(),
                last: initial.clone(),
                revision,
                sequence: 0,
                closed: false,
            },
        );
        Ok(json!({"value":initial}))
    }
    fn snapshot(&self, ctx: &Context, v: &Value) -> Result<(Option<Arc<Binding>>, Value)> {
        if v["operationId"] == "platform.events.entities" {
            require(
                matches!(
                    self.options.frontend.as_str(),
                    "desktop" | "mobile" | "web" | "browser-desktop" | "browser-mobile"
                ),
                DENIED,
            )?;
            return Ok((None, json!([])));
        }
        let mut ctx = ctx.clone();
        ctx.read_only = true;
        let operation = string(v, "operationId");
        let api = self.api();
        let desc = api
            .discover(&ctx)
            .into_iter()
            .find(|d| d.operation_id == operation && d.watchable && !d.api_contract_key.is_empty())
            .ok_or(DENIED)?;
        let b = self.binding(&desc.provider)?;
        let result = unpack(api.invoke(&ctx, operation, Some(&raw(&v["input"])?)))?;
        require(b.current(), DENIED)?;
        require(canonical(&result)?.len() <= 15360, LARGE)?;
        Ok((Some(b), result))
    }
    pub(super) fn events(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        if op == "platform.events.subscribe" {
            require(
                shape(v, "operationId input", "") && canonical(v)?.len() <= 15360,
                INVALID,
            )?;
            let revision = self.revision.load(Ordering::Acquire);
            let (binding, value) = self.snapshot(ctx, v)?;
            let id = id()?;
            let mut h = self.hub.lock().unwrap();
            h.expire(Instant::now());
            require(
                h.subscriptions.len() < 128
                    && h.subscriptions
                        .values()
                        .filter(|s| {
                            s.transport == ctx.transport
                                && s.client == ctx.view_client
                                && s.binding.is_some() == binding.is_some()
                        })
                        .count()
                        < 8,
                BUSY,
            )?;
            require(binding.as_ref().is_none_or(|b| b.live()), DENIED)?;
            h.subscriptions.insert(
                id.clone(),
                Subscription {
                    binding,
                    sync_revision: 0,
                    entities: VecDeque::new(),
                    waiting: Arc::default(),
                    transport: ctx.transport.clone(),
                    client: ctx.view_client.clone(),
                    request: v.clone(),
                    last: Instant::now(),
                    sequence: 0,
                    revision,
                    value: value.clone(),
                },
            );
            return Ok(json!({"subscriptionId":id,"sequence":0,"kind":"snapshot","value":value}));
        }
        let id = string(v, "subscriptionId");
        require(is_id(id), INVALID)?;
        if op == "platform.events.close" {
            require(shape(v, "subscriptionId", ""), INVALID)?;
            let mut h = self.hub.lock().unwrap();
            require(
                h.subscriptions
                    .get(id)
                    .is_none_or(|s| s.transport == ctx.transport && s.client == ctx.view_client),
                DENIED,
            )?;
            h.subscriptions.remove(id);
            self.wake.notify_all();
            return Ok(json!(true));
        }
        require(
            shape(v, "subscriptionId afterSequence", "waitMs surfaceIds"),
            INVALID,
        )?;
        let surfaces = v
            .get("surfaceIds")
            .map(|ids| {
                ids.as_array()
                    .filter(|list| {
                        list.len() <= 32 && list.iter().all(|id| id.as_str().is_some_and(is_id))
                    })
                    .ok_or(INVALID)
            })
            .transpose()?;
        let wait = v
            .get("waitMs")
            .map_or(Some(10000), Value::as_u64)
            .filter(|w| *w <= 10000)
            .ok_or(INVALID)?;
        let after = v["afterSequence"].as_i64().ok_or(INVALID)?;
        let waiting = {
            let hub = self.hub.lock().unwrap();
            let sub = hub.subscriptions.get(id).ok_or(MISSING)?;
            require(
                sub.transport == ctx.transport && sub.client == ctx.view_client,
                DENIED,
            )?;
            sub.waiting.clone()
        };
        let _reading = waiting.try_lock().map_err(|_| CONFLICT)?;
        let deadline = Instant::now() + Duration::from_millis(wait);
        loop {
            ctx.check_current().map_err(|_| Error("cancelled"))?;
            let mut h = self.hub.lock().unwrap();
            h.expire(Instant::now());
            let s = h.subscriptions.get_mut(id).ok_or(MISSING)?;
            require(
                s.transport == ctx.transport
                    && s.client == ctx.view_client
                    && s.binding.as_ref().is_none_or(|b| b.live()),
                DENIED,
            )?;
            require(
                wait == 0 || s.binding.is_none() || self.options.frontend != "mobile",
                UNAVAILABLE,
            )?;
            require(surfaces.is_none() || s.binding.is_none(), DENIED)?;
            require((0..=s.sequence).contains(&after), CONFLICT)?;
            s.last = Instant::now();
            if s.binding.is_none() && after == s.sequence && !s.entities.is_empty() {
                s.value = Value::Array(s.entities.drain(..s.entities.len().min(24)).collect());
                s.sequence += 1
            }
            let revision = self.revision.load(Ordering::Acquire);
            if s.binding.is_some() && s.revision != revision {
                let previous = s.clone();
                drop(h);
                let (b, value) = match self.snapshot(ctx, &previous.request) {
                    Ok(pair) => pair,
                    Err(e) => {
                        self.hub.lock().unwrap().subscriptions.remove(id);
                        return Err(e);
                    }
                };
                require(
                    b.zip(previous.binding)
                        .is_some_and(|(a, b)| Arc::ptr_eq(&a, &b)),
                    DENIED,
                )?;
                let mut h = self.hub.lock().unwrap();
                let s = h.subscriptions.get_mut(id).ok_or(MISSING)?;
                if s.revision == previous.revision
                    && revision == self.revision.load(Ordering::Acquire)
                {
                    s.revision = revision;
                    if value != s.value {
                        s.sequence += 1;
                        s.value = value
                    }
                }
                continue;
            }
            let shell = surfaces.is_some()
                && s.binding.is_none()
                && ctx.session().is_none()
                && !ctx.external_agent
                && (ctx.transport.is_empty()
                    || ctx.browser_session && ctx.transport == "http" && ctx.view_client.is_some());
            let stamp = if shell {
                self.sync_revision.load(Ordering::Acquire)
            } else {
                0
            };
            let notify = stamp != 0 && stamp != s.sync_revision;
            if notify || s.sequence > after || Instant::now() >= deadline {
                let changed = s.sequence > after;
                let mut response = json!({"subscriptionId":id,"sequence":s.sequence,"kind":if changed{"changed"}else{"idle"},"value":if changed{s.value.clone()}else{Value::Null}});
                drop(h);
                if shell {
                    response["notificationRevision"] = json!(self.notification_revision());
                    response["themeRevision"] =
                        json!(self.theme_revision.load(Ordering::Acquire).to_string());
                    response["themeSafe"] = json!(self.options.force_safe || !self.permitted());
                }
                if notify && let Ok(summary) = self.sync_summary() {
                    ctx.check_current().map_err(|_| DENIED)?;
                    let mut subscriptions = self.hub.lock().unwrap();
                    let current = subscriptions.subscriptions.get_mut(id).ok_or(MISSING)?;
                    if self.sync_revision.load(Ordering::Acquire) == stamp {
                        current.sync_revision = stamp;
                        response["syncRevision"] = json!(stamp.to_string());
                        response["syncNotice"] = summary;
                    }
                }
                if let Some(ids) = surfaces {
                    let revision = self.control_revision.load(Ordering::Acquire);
                    let access = self.accounts.generation();
                    let mounted = self.views.lock().unwrap();
                    response["controlVersion"] =
                        json!(format!("{}:{revision}:{access}", mounted.generation));
                    let views = mounted.controls(ctx, ids);
                    drop(mounted);
                    response["controls"] =
                        Value::Array(views.iter().map(|v| v.control(self)).collect());
                    response["accessGeneration"] = json!(access);
                }
                return Ok(response);
            }
            let _wait = self.wake.wait_timeout(
                h,
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(100)),
            );
        }
    }
}
impl Root {
    pub(crate) fn generation_replaced(&self) {
        self.committed(&[json!({"domain":"platform","type":"generation"})])
    }
    pub(crate) fn committed(&self, changes: &[Value]) {
        if changes.is_empty() {
            return;
        }
        let hosts = {
            let mut listeners = self.listeners.lock().unwrap();
            listeners.retain(|weak| weak.strong_count() > 0);
            listeners
                .iter()
                .filter_map(std::sync::Weak::upgrade)
                .collect::<Vec<_>>()
        };
        let selections = changes
            .iter()
            .any(|change| change["domain"] == "platform" && change["type"] == "managed-file");
        for host in hosts {
            let generation = changes
                .iter()
                .any(|change| change["domain"] == "platform" && change["type"] == "generation");
            if selections || generation {
                host.selections_pending.lock().unwrap().queue(changes);
                host.wake.notify_all();
            }
            if generation {
                let mut domains = host
                    .bindings
                    .lock()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect::<BTreeSet<_>>();
                domains.extend(host.content.lock().unwrap().keys().cloned());
                domains.insert("platform".into());
                let invalidations = domains
                    .into_iter()
                    .map(|domain| json!({"domain":domain}))
                    .collect::<Vec<_>>();
                host.notify_content(&invalidations, "sync");
            } else {
                host.notify_content(changes, "sync")
            }
        }
    }
}
impl Host {
    pub(crate) fn content_revision(&self, domain: &str) -> u64 {
        self.content
            .lock()
            .unwrap()
            .get(domain)
            .copied()
            .unwrap_or(0)
    }
    pub(super) fn invalidate(&self, domain: &str) {
        self.notify_content(&[json!({"domain":domain})], "local")
    }
    fn notify_content(&self, changes: &[Value], origin: &str) {
        if origin == "local"
            && self.replication_mounted()
            && let Some(worker) = self.replication.lock().unwrap().as_ref()
        {
            worker.thread().unpark();
        }
        let mut versions = self.content.lock().unwrap();
        let mut events = Vec::new();
        for change in changes {
            let domain = string(change, "domain");
            if !plugin_key(domain) {
                continue;
            }
            let version = versions.entry(domain.to_owned()).or_default();
            *version += 1;
            let entity = string(change, "entityId");
            let kind = if entity.is_empty() {
                "query.changed"
            } else {
                "entity.changed"
            };
            events.push(json!({"kind":kind,"spaceId":self.space,"domain":domain,"type":string(change,"type"),"entityId":entity,"revision":*version,"queryVersion":version.to_string(),"origin":origin,"requestId":string(change,"requestId"),"serverSeq":change["serverSeq"].as_u64().unwrap_or_default()}));
        }
        drop(versions);
        if !events.is_empty() {
            let _ = self.publish_entities(&events);
        }
    }
    pub fn publish_entities(&self, changes: &[Value]) -> Result<()> {
        for event in changes {
            require(
                shape(
                    event,
                    "kind spaceId domain type entityId revision queryVersion origin requestId serverSeq",
                    "workspaceId",
                ) && event["spaceId"] == self.space
                    && matches!(string(event, "kind"), "query.changed" | "entity.changed")
                    && event["revision"].is_u64()
                    && event["serverSeq"].is_u64()
                    && plugin_key(string(event, "domain")),
                INVALID,
            )?
        }
        let mut h = self.hub.lock().unwrap();
        for watch in h
            .slots
            .values_mut()
            .filter(|w| !w.closed && w.events && w.request.get("operationId").is_none())
        {
            if let Some(event) = changes
                .iter()
                .rev()
                .find(|e| e["domain"] == watch.target.key())
            {
                watch.queue.clear();
                watch
                    .queue
                    .push_back(json!({"domain":watch.target.key(),"revision":event["revision"]}))
            }
        }
        for sub in h.subscriptions.values_mut().filter(|s| s.binding.is_none()) {
            let mut positions = BTreeMap::new();
            let mut domains = BTreeMap::new();
            let mut merged = VecDeque::<Value>::new();
            for e in sub.entities.iter().chain(changes) {
                let domain = string(e, "domain");
                let key = (domain, string(e, "type"), string(e, "entityId"));
                let (last, sequence) = domains.entry(domain).or_insert((e, 0));
                if e["revision"].as_u64().unwrap_or_default()
                    >= last["revision"].as_u64().unwrap_or_default()
                {
                    *last = e;
                }
                *sequence = (*sequence).max(e["serverSeq"].as_u64().unwrap_or_default());
                let index = *positions.entry(key).or_insert(merged.len());
                if index == merged.len() {
                    merged.push_back(e.clone())
                } else {
                    let previous = &mut merged[index];
                    let sequence = previous["serverSeq"]
                        .as_u64()
                        .unwrap_or_default()
                        .max(e["serverSeq"].as_u64().unwrap_or_default());
                    if e["revision"].as_u64().unwrap_or_default()
                        >= previous["revision"].as_u64().unwrap_or_default()
                    {
                        *previous = e.clone();
                    }
                    previous["serverSeq"] = json!(sequence);
                }
            }
            if merged.len() > 256 {
                merged = domains
                    .into_values()
                    .map(|(e, sequence)| {
                        let mut event = e.clone();
                        event["serverSeq"] = json!(sequence);
                        event["kind"] = json!("query.changed");
                        event["entityId"] = json!("");
                        event["type"] = json!("");
                        event.as_object_mut().unwrap().remove("workspaceId");
                        event
                    })
                    .collect()
            }
            if merged.len() > 256 || merged.iter().any(|e| e["kind"] == "resync") {
                merged = VecDeque::from([
                    json!({"kind":"resync","domain":"platform","type":"","entityId":"","origin":"local","revision":0,"serverSeq":0}),
                ])
            }
            sub.entities = merged
        }
        drop(h);
        self.changed();
        Ok(())
    }
}
#[cfg(test)]
impl Host {
    pub(super) fn verify_limits(
        &self,
        provider: &Arc<Binding>,
        consumer: &Arc<Binding>,
    ) -> Result<()> {
        let mut hub = self.hub.lock().unwrap();
        let clock = Instant::now();
        for age in [119, 121] {
            hub.subscriptions.insert(
                age.to_string(),
                Subscription {
                    binding: None,
                    sync_revision: 0,
                    entities: VecDeque::new(),
                    waiting: Arc::default(),
                    transport: String::new(),
                    client: None,
                    request: Value::Null,
                    last: clock - Duration::from_secs(age),
                    sequence: 0,
                    revision: 0,
                    value: Value::Null,
                },
            );
        }
        hub.expire(clock);
        assert!(hub.subscriptions.contains_key("119") && !hub.subscriptions.contains_key("121"));
        hub.subscriptions.clear();
        for k in 0..255 {
            let slot = (format!("{k}"), k % 16);
            hub.slots.insert(
                slot,
                Watch {
                    id: id()?,
                    source: consumer.clone(),
                    target: provider.clone(),
                    request: Value::Null,
                    events: true,
                    queue: VecDeque::new(),
                    last: Value::Null,
                    revision: 0,
                    sequence: 0,
                    closed: false,
                },
            );
        }
        drop(hub);
        let scoped = |binding: &Arc<Binding>| {
            self.scoped(Caller {
                binding: binding.clone(),
                stack: vec![binding.key().into()],
                callback: false,
                view: None,
                file_reader: None,
                dialog_delivery: None,
            })
        };
        let request = |slot: i64| json!({"provider":"provider","apiContractKey":"sample","operationId":"provider/read","slot":slot,"input":null,"subscriptionId":id().unwrap()});
        let invoke = |op: &str, v: &Value| {
            scoped(consumer)
                .invoke(&Context::default(), op, Some(&raw(v).unwrap()))
                .error
                .map(|e| e.code().to_string())
        };
        let last = request(15);
        for index in [-1, 16] {
            assert_eq!(
                invoke("api.event.watch", &request(index)).as_deref(),
                Some("invalid_argument")
            )
        }
        assert_eq!(invoke("api.event.watch", &last), None);
        assert_eq!(self.resources_in_use().1, 256);
        assert_eq!(
            invoke("api.event.watch", &request(0)).as_deref(),
            Some("capability_unavailable")
        );
        assert_eq!(
            invoke(
                "api.unwatch",
                &json!({"slot":15,"subscriptionId":last["subscriptionId"]})
            ),
            None
        );
        self.hub.lock().unwrap().slots.clear();
        for n in [8192, 8193] {
            let args =
                json!({"apiContractKey":"sample","operationKey":"read","value":"a".repeat(n-2)});
            let result = scoped(provider).invoke(
                &Context::default(),
                "api.event.publish",
                Some(&raw(&args)?),
            );
            assert_eq!(result.error.is_some(), n > 8192)
        }
        let handle_id = id()?;
        let waits = [-1, 0, 10000, 10001].map(|wait| {
            self.events(
                &Context::default(),
                "platform.events.next",
                &json!({"subscriptionId":handle_id,"afterSequence":0,"waitMs":wait}),
            )
            .unwrap_err()
            .0
        });
        println!("WAIT {}", json!(waits));
        assert_eq!(
            waits,
            [
                "invalid_argument",
                "not_found",
                "not_found",
                "invalid_argument"
            ]
        );
        Ok(())
    }
}
