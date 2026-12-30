use super::*;
use ring::hmac;
use tools::Target;
const NO_APPROVAL: Error = Error("agent_approval_unavailable");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct External {
    token: String,
    call: Request,
    approval: Option<Approval>,
}
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    action: String,
    plugin_key: String,
    operation: String,
    input: Option<Value>,
    request_id: String,
    offset: usize,
}
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Approval {
    request_state: String,
    decision: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn secret(encoded: &str) -> Result<String> {
    require(
        encoded.len() == 64 && encoded.bytes().all(|c| c.is_ascii_hexdigit()),
        DENIED,
    )?;
    let mut raw = [0; 32];
    for (index, b) in raw.iter_mut().enumerate() {
        *b = u8::from_str_radix(&encoded[index * 2..index * 2 + 2], 16).map_err(|_| DENIED)?;
    }
    let hash = digest(raw.as_slice());
    raw.fill(0);
    std::hint::black_box(&raw);
    Ok(hash)
}
impl Store<'_> {
    fn scope_hash(&self) -> Result<String> {
        Ok(digest(format!(
            "{}\0{}",
            self.scope,
            self.path.to_str().ok_or(BAD)?
        )))
    }
    pub(super) fn credential(&self, op: &str, v: &Value) -> Result<Value> {
        if op == "external.revoke" {
            require(shape(v, "id", ""), INVALID)?;
            let mut session = self.session(string(v, "id"))?;
            require(session.external == Some(true), DENIED)?;
            session.credential_digest.clear();
            session.expires_at = None;
            self.save(&format!("session:{}", session.id), &session)?;
            return Ok(json!(true));
        }
        let title = string(v, "title");
        let mode = string(v, "mode");
        require(
            shape(v, "title mode", "")
                && title.trim() == title
                && !title.is_empty()
                && title.len() <= 120
                && !title.contains(['\0', '\r', '\n']),
            INVALID,
        )?;
        execution::rank(mode)?;
        let mut session = Conversation::new(id()?)?;
        session.title = title.into();
        session.approval_mode = mode.into();
        session.external = Some(true);
        session.expires_at = Some(now() + 86400);
        let scope = self.scope_hash()?;
        let mut raw = [0; 32];
        getrandom::fill(&mut raw).map_err(|_| UNAVAILABLE)?;
        session.credential_digest = format!("{scope}:{}", digest(raw.as_slice()));
        let token = format!("rf_agent_{}.{}", session.id, hex(&raw));
        raw.fill(0);
        std::hint::black_box(&raw);
        self.save(&format!("session:{}", session.id), &session)?;
        Ok(json!({"session":session.summary(),"token":token}))
    }
    pub(super) fn current_external(&self, sid: &str) -> Result<Conversation> {
        let row = self.session(sid).map_err(|_| DENIED)?;
        require(
            row.external == Some(true)
                && row.expires_at.is_some_and(|t| now() < t)
                && row.credential_digest.len() == 129
                && row
                    .credential_digest
                    .starts_with(&format!("{}:", self.scope_hash()?)),
            DENIED,
        )?;
        Ok(row)
    }
}
fn same(key: &hmac::Key, expected: &str, actual: &str) -> bool {
    hmac::verify(
        key,
        actual.as_bytes(),
        hmac::sign(key, expected.as_bytes()).as_ref(),
    )
    .is_ok()
}
pub(super) fn signed_state(h: &Host, p: &Value, expires: i64) -> String {
    let signature = hmac::sign(
        &h.approval_key,
        format!("{}.{expires}", string(p, "fingerprint")).as_bytes(),
    );
    format!("{expires}.{}", hex(signature.as_ref()))
}
pub(super) fn external_context(h: &Arc<Host>, ctx: &Context, sid: &str) -> Context {
    let owner = h.clone();
    let identity = sid.to_owned();
    ctx.child().with_current(Arc::new(move |_| {
        owner
            .providers
            .access(&owner, &Context::default(), |s| {
                s.current_external(&identity).map(|_| ())
            })
            .map_err(fault)
    }))
}
fn platform_input(schema: &Value, v: &Value) -> bool {
    if schema["type"].is_array() {
        return array(schema, "type")
            .iter()
            .any(|kind| platform_input(&json!({"type":kind}), v));
    }
    if schema["enum"].is_array() && !array(schema, "enum").contains(v) {
        return false;
    }
    match string(schema, "type") {
        "object" => v.as_object().is_some_and(|fields| {
            array(schema, "required")
                .iter()
                .all(|key| key.as_str().is_some_and(|k| fields.contains_key(k)))
                && fields.iter().all(|(k, value)| {
                    schema["properties"]
                        .get(k)
                        .map_or(schema["additionalProperties"] != false, |child| {
                            platform_input(child, value)
                        })
                })
        }),
        "array" => v.as_array().is_some_and(|items| {
            items.len() <= schema["maxItems"].as_u64().unwrap_or(u64::MAX) as usize
                && (schema["uniqueItems"] != true
                    || items
                        .iter()
                        .map(Value::as_str)
                        .collect::<BTreeSet<_>>()
                        .len()
                        == items.len())
                && items
                    .iter()
                    .all(|item| platform_input(&schema["items"], item))
        }),
        "string" if schema.get("pattern").is_some() => v.as_str().is_some_and(|s| {
            regex::Regex::new(string(schema, "pattern")).is_ok_and(|r| r.is_match(s))
        }),
        "string" if schema["format"] == "uuid" => v.as_str().is_some_and(is_id),
        "string" if schema.get("description").is_some() => v.is_string(),
        "" => schema.is_object(),
        _ => OperationSchema::decode(schema).is_ok_and(|s| s.accepts(v)),
    }
}
fn page(items: &[Value], offset: usize) -> Result<Value> {
    require(offset <= items.len(), INVALID)?;
    let end = (offset + 16).min(items.len());
    Ok(json!({"items":&items[offset..end],"nextOffset":(end<items.len()).then_some(end)}))
}
impl Providers {
    pub(super) fn external(
        &self,
        h: &Arc<Host>,
        ctx: &Context,
        external: External,
    ) -> Result<Value> {
        require(
            ctx.external_agent
                && matches!(ctx.transport.as_str(), "http" | "mcp")
                && !ctx.browser_session,
            DENIED,
        )?;
        let External {
            token,
            call,
            approval,
        } = external;
        let (sid, encoded) = token
            .strip_prefix("rf_agent_")
            .and_then(|s| s.split_once('.'))
            .ok_or(DENIED)?;
        let session = self.access(h, ctx, |s| s.current_external(sid))?;
        require(
            same(
                &h.approval_key,
                &session.credential_digest[65..],
                &secret(encoded)?,
            ),
            DENIED,
        )?;
        require(
            approval.is_none() || ctx.transport == "mcp" && call.action == "invoke",
            INVALID,
        )?;
        let answer = approval
            .as_ref()
            .filter(|a| !a.request_state.is_empty() || !a.decision.is_empty());
        if let Some(a) = answer {
            require(
                !a.request_state.is_empty()
                    && a.request_state.len() <= 128
                    && matches!(a.decision.as_str(), "approve" | "reject"),
                DENIED,
            )?
        }
        if call.action == "session" {
            return Ok(session.summary());
        }
        let ctx = &external_context(h, ctx, sid);
        if matches!(call.action.as_str(), "status" | "check") {
            return self.external_status(h, ctx, sid, &call);
        }
        let mut directory = grants::directory(h, ctx)?;
        let plugins = directory.as_array_mut().ok_or(BAD)?;
        plugins.retain(|p| p["grant"] != "none");
        if call.action == "catalog" && call.plugin_key.is_empty() {
            return page(plugins, call.offset);
        }
        let plugin = plugins
            .iter()
            .find(|p| p["key"] == call.plugin_key)
            .ok_or(DENIED)?;
        let target = Target::for_transport(h, &call.plugin_key, &ctx.transport)?;
        require(plugin["installationId"] == target.installation, DENIED)?;
        let mut operations = target.catalog(h)?;
        operations.retain(|op| op["effect"] != "write" || plugin["grant"] == "read-write");
        if call.action == "catalog" {
            return page(&operations, call.offset);
        }
        require(call.action == "invoke", INVALID)?;
        let input = call.input.filter(Value::is_object).ok_or(INVALID)?;
        let op = operations
            .iter()
            .find(|o| o["operation"] == call.operation)
            .ok_or(DENIED)?;
        if target.key == tools::PLATFORM {
            require(platform_input(&op["inputSchema"], &input), INVALID)?;
        }
        if op["effect"] == "read" || op["staging"] == true {
            require(answer.is_none(), INVALID)?;
            return target.invoke(h, ctx, &call.operation, &input, "");
        }
        let key = &call.request_id;
        let canonical = input.to_string();
        require(
            is_id(key) && canonical.len() <= 60000 && !canonical.contains(&token),
            INVALID,
        )?;
        let mut action = target.action(
            h,
            &call.operation,
            "plugin",
            input,
            &format!("{} / {}", call.plugin_key, call.operation),
        )?;
        action["id"] = json!(key);
        action["pluginName"] = plugin["name"].clone();
        self.with_decision(key, || {
            self.submit(h, ctx, &session, action, approval.as_ref())
        })
    }
    fn submit(
        &self,
        h: &Arc<Host>,
        ctx: &Context,
        session: &Conversation,
        action: Value,
        approval: Option<&Approval>,
    ) -> Result<Value> {
        let key = string(&action, "id");
        let sid = session.id.as_str();
        let answer = approval.filter(|a| !a.request_state.is_empty());
        let prior = self.access(h, ctx, |s| s.confirmation(key));
        let mut plan = match prior {
            Ok(mut p) => {
                require(p["sessionId"] == sid && p["transport"].is_string(), DENIED)?;
                let a = &p["actions"][0];
                require(
                    [
                        "pluginKey",
                        "installationId",
                        "packageDigest",
                        "operation",
                        "arguments",
                    ]
                    .iter()
                    .all(|k| a[*k] == action[*k]),
                    CONFLICT,
                )?;
                if let Some(reply) = answer {
                    require(p["transport"] == "mcp", DENIED)?;
                    let deadline = reply
                        .request_state
                        .split_once('.')
                        .and_then(|(expiry, _)| expiry.parse::<i64>().ok())
                        .ok_or(DENIED)?;
                    require(
                        deadline > now()
                            && same(
                                &h.approval_key,
                                &signed_state(h, &p, deadline),
                                &reply.request_state,
                            ),
                        DENIED,
                    )?;
                    if p["status"] == "pending" {
                        approval::decide(h, &mut p, &reply.decision, None)?;
                        self.access(h, ctx, |s| {
                            s.current_external(sid)?;
                            let previous = s.confirmation(key)?;
                            require(
                                previous["fingerprint"] == p["fingerprint"]
                                    && previous["status"] == "pending",
                                CONFLICT,
                            )?;
                            s.save(&format!("confirmation:{key}"), &p)
                        })?;
                        if reply.decision == "approve" {
                            self.apply(h, ctx, &mut p, false)?
                        }
                    }
                }
                p
            }
            Err(MISSING) => {
                require(answer.is_none(), DENIED)?;
                approval::target(h, &action, &ctx.transport)?;
                let automatic =
                    approval::automatic(&session.approval_mode, std::slice::from_ref(&action));
                require(automatic || approval.is_some(), NO_APPROVAL)?;
                let mut p = json!({"id":key,"sessionId":sid,"version":1,"runId":"","installationId":"","transport":ctx.transport,"actions":[action],"status":"pending"});
                if automatic {
                    p["automatic"] = json!(true);
                    approval::stage(h, &mut p, None)?
                }
                if !automatic {
                    p["expiresAt"] = json!(now() + 180);
                }
                self.access(h, ctx, |s| {
                    s.current_external(sid)?;
                    s.reserve_pending()?;
                    p["owner"] = json!(s.scope);
                    p["fingerprint"] = json!(approval::fingerprint(&p));
                    s.save(&format!("confirmation:{key}"), &p)
                })?;
                if automatic {
                    self.apply(h, ctx, &mut p, false)?
                }
                p
            }
            Err(e) => return Err(e),
        };
        if plan["status"] == "pending" {
            require(
                approval.is_some() && plan["transport"] == "mcp",
                NO_APPROVAL,
            )?;
            let a = &plan["actions"][0];
            let message = format!("{}\n{}", string(a, "title"), string(a, "preview"));
            plan["approvalPrompt"] = json!({"message":message,"requestState":signed_state(h,&plan,plan["expiresAt"].as_i64().unwrap_or_else(||now()+180))})
        }
        Ok(approval::public(plan))
    }
    fn external_status(
        &self,
        h: &Arc<Host>,
        ctx: &Context,
        sid: &str,
        call: &Request,
    ) -> Result<Value> {
        let key = &call.request_id;
        let mut p = self
            .access(h, ctx, |s| s.confirmation(key))
            .map_err(|_| DENIED)?;
        require(p["sessionId"] == sid && p["transport"].is_string(), DENIED)?;
        approval::target(h, &p["actions"][0], &ctx.transport)?;
        if call.action == "check" && matches!(string(&p, "status"), "working" | "unknown") {
            self.with_decision(key, || {
                p = self.access(h, ctx, |s| s.confirmation(key))?;
                require(p["sessionId"] == sid && p["transport"].is_string(), DENIED)?;
                let mut original = ctx.child();
                original.transport = string(&p, "transport").into();
                self.apply(h, &original, &mut p, true)
            })?;
        }
        Ok(approval::public(p))
    }
}
