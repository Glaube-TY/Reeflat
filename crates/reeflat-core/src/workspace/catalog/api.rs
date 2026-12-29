use super::*;

impl Binding {
    pub(super) fn inspects_device_state(&self, operation: &str) -> bool {
        self.builtin
            && matches!(
                (self.key(), operation),
                ("journal", "draft") | ("accounting", "pending")
            )
    }
}

impl Host {
    pub(super) fn operation(
        self: &Arc<Self>,
        ctx: &Context,
        b: &Arc<Binding>,
        key: &str,
        input: Option<&RawValue>,
    ) -> Result<CallEffect> {
        require(
            b.key() != "files"
                || ctx.view_client.is_none()
                    && self.options.backend == "windows"
                    && self.options.frontend == "desktop",
            DENIED,
        )?;
        let op = b.package.operations.get(key).ok_or(UNAVAILABLE)?;
        let raw_input = input.ok_or(INVALID)?.get();
        require(raw_input.len() <= 16384, LARGE)?;
        let mut value = argument(raw_input.as_bytes())?;
        require(op.input.accepts(&value), INVALID)?;
        let source = caller(ctx).ok();
        let mut stack = source.map(|s| s.stack.clone()).unwrap_or_default();
        require(
            stack.len() < 8 && !stack.iter().any(|k| k == b.key()),
            UNAVAILABLE,
        )?;
        stack.push(b.key().into());
        let mut scoped = ctx.clone();
        scoped.transport.clear();
        let write = op.descriptor.domain_operation_key == "write";
        scoped.read_only |= !write;
        let actor = Caller {
            binding: b.clone(),
            stack,
            callback: false,
            view: source
                .filter(|s| Arc::ptr_eq(&s.binding, b))
                .and_then(|s| s.view.clone()),
            file_reader: source.and_then(|caller| caller.file_reader.clone()),
            dialog_delivery: source
                .filter(|s| Arc::ptr_eq(&s.binding, b))
                .and_then(|s| s.dialog_delivery.clone()),
        };
        let (result, importing) = if let Some((collection, action)) = &op.collection {
            value["typeKey"] = json!(collection);
            let session =
                self.root
                    .record_session(b.key(), &b.installation, true, write, b.as_ref())?;
            (
                session.execute(&format!("data.{action}"), &encode(&value)?)?,
                false,
            )
        } else {
            self.guest(&scoped, actor, "operation", key, &value)?
        };
        if !op.output.accepts(&result) {
            b.close();
            self.retire();
            return Err(if write {
                UNKNOWN
            } else {
                Error("execution_failed")
            });
        }
        let mut response = CallEffect::result(&result);
        response.may_write = write;
        if write && !importing && !b.inspects_device_state(key) {
            self.invalidate(b.key())
        }
        Ok(response)
    }
    pub(super) fn guest(
        self: &Arc<Self>,
        ctx: &Context,
        actor: Caller,
        mode: &str,
        key: &str,
        value: &Value,
    ) -> Result<(Value, bool)> {
        let b = &actor.binding;
        require(b.current(), DENIED)?;
        let service = b.service.as_ref().ok_or(UNAVAILABLE)?;
        let api = self.scoped(actor.clone());
        let launch = if mode == "operation"
            && key == "launch"
            && b.key() == "launcher"
            && b.builtin
            && value.get("panel").is_some()
        {
            let mut scoped = actor.clone();
            scoped.view = Some(self.launch_scope(ctx, &actor, value)?);
            Some(self.scoped(scoped))
        } else {
            None
        };
        let importing = AtomicBool::new(false);
        let callback = |method: &str, input: &str| {
            let failed = |code: &str| reeflat_runner::Reply {
                envelope: json!({"code":code}),
                may_write: false,
            };
            if !b.current() || ctx.check_current().is_err() {
                return failed("forbidden");
            }
            if method.contains('/')
                || actor.callback
                    && matches!(method, "api.watch" | "api.event.watch" | "api.domain.watch")
            {
                return failed("forbidden");
            }

            let Ok(request) = serde_json::from_str::<Box<RawValue>>(input) else {
                return failed("invalid_argument");
            };
            let bound = match method {
                "system.desktop.open"
                | "system.resources.open"
                | "system.links.open"
                | "system.applications.open"
                | "system.programs.open" => launch.as_ref().unwrap_or(&api),
                _ => &api,
            };
            let reply = bound.invoke(ctx, method, Some(&request));
            let may_write = reply.may_write;
            if may_write && method.starts_with("data.import.") {
                importing.store(true, Ordering::Relaxed);
            }
            let envelope = if let Some(e) = reply.error {
                json!({"code":if e.code()=="unknown"{"plugin_outcome_unknown"}else{e.code()}})
            } else {
                let result = reply.value.as_ref().map_or("null", |v| v.get());
                if result.len() > 16384 {
                    return failed(if may_write {
                        "plugin_outcome_unknown"
                    } else {
                        "body_too_large"
                    });
                }
                json!({"value":reply.value,"configurationChanged":method=="config.write","fileChanged":matches!(method,"files.write"|"files.upload.commit"|"files.delete"|"files.restore")})
            };
            reeflat_runner::Reply {
                envelope,
                may_write,
            }
        };
        let result = service.invoke_scoped(mode, key, value, callback, || {
            self.hub.lock().unwrap().reset_instance(b);
        });
        if service.closed() {
            self.retire()
        }
        if b.builtin
            && mode == "operation"
            && ctx.read_only
            && let Ok(request) = &result
            && request.get("deferCalendarRead").is_some()
            && shape(request, "deferCalendarRead", "")
        {
            let operation = b.package.operations.get(key).ok_or(UNAVAILABLE)?;
            require(
                operation.descriptor.domain_operation_key == "read" && b.current(),
                DENIED,
            )?;
            require(ctx.check_current().is_ok(), DENIED)?;
            let page = unpack(api.invoke(
                ctx,
                "api.calendar.items",
                Some(&raw(&request["deferCalendarRead"])?),
            ))?;
            require(b.current() && ctx.check_current().is_ok(), DENIED)?;
            require(encode(&page)?.len() <= 16384, LARGE)?;
            require(operation.output.accepts(&page), UNAVAILABLE)?;
            return Ok((page, false));
        }
        result
            .map(|value| (value, importing.load(Ordering::Relaxed)))
            .map_err(|e| match e {
                reeflat_runner::Rejection::Unknown => Error("plugin_outcome_unknown"),
                reeflat_runner::Rejection::Code(c) => match c.as_str() {
                    "conflict" => CONFLICT,
                    "invalid_argument" => INVALID,
                    "forbidden" => DENIED,
                    "not_found" => MISSING,
                    "body_too_large" => LARGE,
                    "plugin_outcome_unknown" => Error("plugin_outcome_unknown"),
                    "external_change" => CHANGED,
                    "insufficient_storage" => Error("insufficient_storage"),
                    "unknown" => UNKNOWN,
                    "grant_limit" => Error("grant_limit"),
                    "plugin_index_not_ready" => Error("plugin_index_not_ready"),
                    "protected_input_quota_exceeded" => Error("protected_input_quota_exceeded"),
                    "plugin_storage_quota_exceeded" => Error("plugin_storage_quota_exceeded"),
                    "system_action_pending" => Error("system_action_pending"),
                    _ => UNAVAILABLE,
                },
                reeflat_runner::Rejection::Fault(reeflat_runner::Failure::Busy) => BUSY,
                reeflat_runner::Rejection::Fault(
                    reeflat_runner::Failure::Deadline | reeflat_runner::Failure::Result,
                ) => Error("execution_limit"),
                _ => Error("execution_failed"),
            })
    }
    pub(super) fn delegate(&self, ctx: &Context, op: &str, v: &Value) -> Result<CallEffect> {
        let actor = caller(ctx)?.clone();
        let source = actor.binding.clone();
        let key = string(v, "provider");
        let api = string(v, "apiContractKey");
        require(
            shape(
                v,
                if op == "api.invoke" {
                    "provider apiContractKey operationId input"
                } else {
                    "provider apiContractKey"
                },
                "",
            ) && plugin_key(key)
                && plugin_key(api),
            INVALID,
        )?;
        require(canonical(v)?.len() <= 15872, LARGE)?;
        require(
            key == source.key()
                || array(&source.package.manifest, "apiDependencies")
                    .iter()
                    .any(|d| d["provider"] == key && d["apiContractKey"] == api),
            DENIED,
        )?;
        let provider = self.binding(key)?;
        let target = provider.clone();
        let contract = api.to_owned();
        let broker = self.directory.bind(
            Some(Arc::new(actor)),
            Some(Arc::new(move |d| {
                d.provider == target.key()
                    && d.api_contract_key == contract
                    && source.grant(d)
                    && target.live()
            })),
        );
        let mut descriptors = broker.discover(ctx);
        if let Some(owner) = &ctx.agent_provider {
            descriptors.retain(|d| {
                self.allows_plugin_api(&provider, &d.operation_key)
                    && (d.domain_operation_key != "write" || !ctx.read_only && owner == key)
            });
        }
        let mut result = if op == "api.invoke" {
            let id = string(v, "operationId");
            let d = descriptors
                .iter()
                .find(|d| d.operation_id == id)
                .ok_or(DENIED)?;
            let mut effect = broker.invoke(ctx, id, Some(&raw(&v["input"])?));
            effect.may_write |= d.domain_operation_key == "write";
            effect
        } else {
            CallEffect::result(&document(key, api, &descriptors))
        };
        result.current = Some(Arc::new(move |_| checked(provider.current())));
        Ok(result)
    }
}
fn document(key: &str, api: &str, items: &[Descriptor]) -> Value {
    let mut paths = json!({});
    let mut schemas = json!({});
    let mut watchable = vec![];
    for d in items {
        let name = &d.operation_key;
        let input = format!("Plugin_{key}_{name}_Input");
        let result = format!("Plugin_{key}_{name}_Result");
        schemas[&input] = json!({"type":"object","required":["input"],"properties":{"input":d.input_schema},"additionalProperties":false});
        schemas[&result] = json!(d.output_schema);
        paths[format!("/plugins/{key}/{name}")] = json!({"post":{"operationId":d.operation_id,"x-reeflat-domain-operation":d.domain_operation_key,"tags":[key],"summary":name,"requestBody":{"required":true,"content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{input}")}}}},"responses":{"200":{"description":"Successful response","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{result}")}}}}}}});
        if d.watchable {
            watchable.push(&d.operation_id)
        }
    }
    json!({"moduleKey":key,"domainKey":key,"apiContractKey":api,"watchableOperations":watchable,"api":{"openapi":"3.1.0","info":{"title":"Reeflat Application API","version":"1.0.0"},"tags":[{"name":key}],"paths":paths,"components":{"schemas":schemas}}})
}
