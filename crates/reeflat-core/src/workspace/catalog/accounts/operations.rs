use super::*;

fn accepted(reply: &Value, key: &str) -> AccountResult<()> {
    if shape(reply, key, "") && reply[key] == true {
        Ok(())
    } else {
        Err(UNCERTAIN)
    }
}
fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn browser_uri(uri: &str, secret: &str, wechat: bool) -> bool {
    if !wechat {
        return uri
            .strip_prefix(&format!("{}/api/reeflat/browser?launch=", *ORIGIN))
            .is_some_and(|s| hex(s, 64) && s != secret);
    }
    let Some(query) = uri
        .strip_prefix("https://open.weixin.qq.com/connect/qrconnect?")
        .and_then(|s| s.strip_suffix("#wechat_redirect"))
    else {
        return false;
    };
    let mut fields = BTreeMap::new();
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            return false;
        };
        if fields.insert(k, v).is_some() {
            return false;
        }
    }
    fields.len() == 7
        && fields
            .get("appid")
            .and_then(|v| v.strip_prefix("wx"))
            .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        && fields
            .get("state")
            .is_some_and(|v| hex(v, 64) && *v != secret)
        && fields.get("redirect_uri").is_some_and(|s| {
            s.replace("%3A", ":")
                .replace("%2F", "/")
                .replace("%3a", ":")
                .replace("%2f", "/")
                == format!("{}/api/reeflat/browser/wechat/frame-callback", *ORIGIN)
        })
        && [
            ("response_type", "code"),
            ("scope", "snsapi_login"),
            ("login_type", "jssdk"),
            ("self_redirect", "true"),
        ]
        .iter()
        .all(|(k, v)| fields.get(k) == Some(v))
}
impl Flow<'_, '_> {
    pub(super) fn refreshed(&mut self) -> AccountResult<Value> {
        if self.state.token_refreshing
            || self
                .state
                .admission_refresh
                .as_ref()
                .is_some_and(|(revision, flight)| {
                    revision == &self.stored.revision && flight.get().is_none()
                })
        {
            return Err(STALE);
        }
        if self.stored.value.is_null() {
            return Err(AUTH);
        }
        let refresh = json!({"refreshToken":self.stored.value["refreshToken"]});
        self.state.token_refreshing = true;
        let refreshed = self.request("token/refresh", Some(refresh), false);
        self.state.token_refreshing = false;
        let result = refreshed?;
        let next = session(result, None).map_err(|_| UNCERTAIN)?;
        if self.c.session()?.revision != self.stored.revision {
            return Err(STALE);
        }
        if next["account"]["accountId"] != self.stored.value["account"]["accountId"] {
            return Err(UNCERTAIN);
        }
        Ok(next)
    }
    fn renew(&mut self) -> AccountResult<()> {
        let next = self.refreshed();
        if matches!(next, Err(AUTH)) {
            self.save(Value::Null)?;
        }
        self.save(next?)?;
        Ok(())
    }
    fn claim(&mut self) -> AccountResult<()> {
        let mut result = self.request("login/claim", Some(json!({})), true);
        if matches!(result, Err(AUTH)) {
            self.renew()?;
            result = self.request("login/claim", Some(json!({})), true);
            if matches!(result, Err(AUTH)) {
                self.save(Value::Null)?;
            }
        }
        accepted(&result?, "claimed")
    }
    pub(super) fn current(&mut self, claim: bool) -> AccountResult<Value> {
        if claim {
            self.claim()?
        }
        let mut result = self.request("account", None, true);
        if matches!(result, Err(AUTH)) {
            if !claim {
                let next = self.refreshed()?;
                return self.save(next);
            }
            self.renew()?;
            self.claim()?;
            result = self.request("account", None, true)
        }
        let next = session(result?, Some(&self.stored.value))?;
        if !claim && next == self.stored.value {
            return Ok(status(&next, true));
        }
        self.save(next)
    }
    fn send(&mut self, path: &str, input: Value, signed: bool) -> AccountResult<Value> {
        let result = self.request(path, Some(input.clone()), signed);
        if !signed || !matches!(result, Err(AUTH)) {
            return result;
        }
        self.renew()?;
        self.claim()?;
        self.request(path, Some(input), true)
    }
    fn replace(&mut self, device: &str) -> AccountResult<Value> {
        let pending = self
            .state
            .limit
            .as_mut()
            .ok_or_else(|| api_error("device_replacement_expired", 400))?;
        let retry = !pending.request.is_empty();
        if pending.revision != self.stored.revision
            || !array(&pending.status, "devices")
                .iter()
                .any(|v| v["id"] == device)
            || retry && pending.status["pendingDeviceId"] != device
        {
            return Err(STALE);
        }
        if !retry {
            pending.request = id().map_err(fault)?;
            pending.status["pendingDeviceId"] = json!(device)
        }
        let unclaimed = pending.unclaimed;
        let body = json!({"deviceId":device,"requestId":pending.request,"ticket":pending.ticket});
        let offline = array(&pending.status, "devices")
            .iter()
            .any(|d| d["id"] == device && d["currentHub"] == true && d["online"] == false);
        let response = self.request(
            if offline {
                "login/replace?confirmHub=offline"
            } else {
                "login/replace"
            },
            Some(body),
            false,
        );
        match response {
            Ok(v) => {
                let saved = self.save(session(v, None).map_err(|_| UNCERTAIN)?)?;
                self.state.limit = None;
                Ok(saved)
            }
            Err(e) => {
                if matches!(e, AUTH)
                    || matches!(&e,Failure::Api{code,..} if code=="device_replacement_expired")
                {
                    if unclaimed && !self.stored.value.is_null() {
                        self.save(Value::Null)?;
                    }
                    self.state.limit = None;
                    self.h.accounts.update(&self.stored.value);
                } else if let Some(pending) = &mut self.state.limit {
                    pending.unclaimed = unclaimed;
                    if !retry && !matches!(e, UNCERTAIN) {
                        pending.request.clear();
                        pending
                            .status
                            .as_object_mut()
                            .unwrap()
                            .remove("pendingDeviceId");
                    }
                }
                Err(e)
            }
        }
    }
    pub(super) fn call(&mut self, op: &str, mut input: Value) -> AccountResult<Value> {
        let action = string(&input, "action");
        let language = string(&input, "language");
        let code = string(&input, "code");
        let request = string(&input, "requestId");
        match op {
            "portal" => {
                if !matches!(action, "register" | "forgot") || !matches!(language, "zh" | "en") {
                    return Err(invalid());
                }
                return Ok(
                    json!({"state":"client-required","uri":format!("{}/api/reeflat/portal?action={action}&lang={language}",*ORIGIN)}),
                );
            }
            "proofs" => return self.proofs(),
            "proof.status" => return self.outcome(request),
            "login.limit.status" => {
                return Ok(self
                    .state
                    .limit
                    .as_ref()
                    .map(|p| p.status.clone())
                    .unwrap_or_default());
            }
            _ => (),
        }
        self.stored = self
            .c
            .session()
            .inspect_err(|_| self.h.accounts.invalidate())?;
        let signed = !self.stored.value.is_null();
        if op == "login.replace" {
            return self.replace(string(&input, "deviceId"));
        }
        if op == "login.cancel"
            && let Some(p) = &self.state.limit
        {
            if !p.request.is_empty()
                || p.revision != self.stored.revision && (!p.unclaimed || signed)
            {
                return Err(STALE);
            }
            if p.unclaimed && signed {
                self.save(Value::Null)?;
            }
            self.state.limit = None;
        }
        if self.state.limit.is_some() {
            return if op == "status" {
                Ok(status(&Value::Null, true))
            } else {
                Err(Failure::DeviceLimit)
            };
        }
        let account = &self.stored.value["account"];
        match op {
            "status" | "login.cancel" => {
                self.h.accounts.update(&self.stored.value);
                let mut result = status(&self.stored.value, true);
                if signed {
                    result["suggestedName"] = json!(self.c.vault.name);
                }
                Ok(result)
            }
            "login" | "register" => {
                let email = string(&input, "email").trim();
                validate(text_ok(email, 320) && text_ok(string(&input, "password"), 1024))?;
                input["email"] = json!(email);
                let v = self.request(op, Some(input), false)?;
                self.save(session(v, None).map_err(|_| UNCERTAIN)?)
            }
            "methods" => methods(
                &self.request("login/methods", None, signed)?,
                &self.stored.value["account"],
            ),
            "code.send" | "code.verify" => {
                validate(text_ok(string(&input, "recipient").trim(), 254))?;
                if !(signed && matches!(action, "link-email" | "link-phone")
                    || !signed
                        && matches!(action, "register" | "recover" | "email-login" | "phone"))
                {
                    return Err(STALE);
                }
                if op == "code.send" {
                    let v = self.send("login/code", input, signed)?;
                    if !shape(&v, "retryAfter", "")
                        || !(1..=300).contains(&number(&v, "retryAfter"))
                    {
                        return Err(UNCERTAIN);
                    }
                    return Ok(v);
                }
                validate(
                    code.len() == 6
                        && code.bytes().all(|b| b.is_ascii_digit())
                        && string(&input, "password").len() <= 512,
                )?;
                let v = self.send("login/verify", input, signed)?;
                let next = if signed {
                    accepted(&v, "bound")?;
                    self.stored.value.clone()
                } else {
                    session(v, None).map_err(|_| UNCERTAIN)?
                };
                self.save(next)
            }
            "browser.start" | "wechat.start" => {
                if (action == "manage") != signed {
                    return Err(STALE);
                }
                if !matches!(action, "signin" | "manage") || !matches!(language, "zh" | "en") {
                    return Err(OFFLINE);
                }
                let wechat = op == "wechat.start";
                let v = self.send(
                    if wechat {
                        "browser/wechat/start"
                    } else {
                        "browser/start"
                    },
                    json!({"mode":action,"language":language}),
                    signed,
                )?;
                let secret = string(&v, "deviceCode");
                let display = string(&v, "code");
                let expires = stamp(&v["expiresAt"])?;
                validate(
                    shape(&v, "deviceCode code uri expiresAt", "")
                        && hex(secret, 64)
                        && display.len() == 8
                        && display
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
                        && browser_uri(string(&v, "uri"), secret, wechat)
                        && expires > now()
                        && expires <= now() + 360,
                )?;
                self.state.browser = Some(Browser {
                    secret: secret.into(),
                    code: display.into(),
                    expires,
                    revision: self.stored.revision.clone(),
                    manage: signed,
                });
                let mut result = project(&v, "uri code expiresAt")?;
                result["state"] = json!(if wechat {
                    "scan-required"
                } else {
                    "client-required"
                });
                Ok(result)
            }
            "browser.poll" => {
                let browser = self.state.browser.as_ref().ok_or(STALE)?;
                if browser.revision != self.stored.revision
                    || browser.code != code
                    || browser.manage != signed
                {
                    return Err(STALE);
                }
                if browser.expires <= now() {
                    return Err(api_error("account_login_expired", 410));
                }
                let v = self.request(
                    "browser/poll",
                    Some(json!({"deviceCode":browser.secret})),
                    signed,
                )?;
                if v == json!({"pending":true}) {
                    return Ok(v);
                }
                let next = if signed {
                    accepted(&v, "bound")?;
                    self.stored.value.clone()
                } else {
                    session(v, None)?
                };
                self.state.browser = None;
                self.save(next)
            }
            "profile.read" | "profile.update" => {
                let v = if op == "profile.read" {
                    self.request("profile", None, true)?
                } else {
                    if ["displayName", "expectedDisplayName"]
                        .iter()
                        .any(|k| string(&input, k).len() > 96)
                    {
                        return Err(invalid());
                    }
                    self.send("profile", input, true)?
                };
                if op == "profile.update" {
                    profile(v).map_err(|_| UNCERTAIN)
                } else {
                    profile(v)
                }
            }
            "devices.read" => {
                let mut overview = devices(&self.request(
                    &format!("account/devices?dataSpaceId={}", self.h.space),
                    None,
                    true,
                )?)?;
                overview["suggestedName"] = json!(self.c.vault.name);
                Ok(overview)
            }
            "installation.name" => {
                let target = match string(&input, "mode") {
                    "auto" if shape(&input, "mode", "") => {
                        input["displayName"] = json!(self.c.vault.name);
                        self.c.vault.installation.clone()
                    }
                    "manual" | "reset" => {
                        let manual = input["mode"] == "manual";
                        if !shape(
                            &input,
                            if manual {
                                "mode installationId expectedRevision displayName"
                            } else {
                                "mode installationId expectedRevision"
                            },
                            "",
                        ) || !installation_id(string(&input, "installationId"))
                            || !safe_revision(&input["expectedRevision"])
                        {
                            return Err(invalid());
                        }
                        if manual {
                            input["displayName"] = json!(
                                device_name::clean(string(&input, "displayName"))
                                    .ok_or_else(invalid)?
                            );
                        }
                        string(&input, "installationId").to_owned()
                    }
                    _ => return Err(invalid()),
                };
                let answer = self.send("account/installations/name", input, true)?;
                if !shape(&answer, "installationId displayName source revision", "")
                    || answer["installationId"] != target
                    || !named(&answer, "source", "revision")
                {
                    return Err(UNCERTAIN);
                }
                Ok(answer)
            }
            "checkout.offer" | "checkout.start" | "checkout.status" | "checkout.confirm" => {
                self.checkout(op, input)
            }
            "grants.read" => grants(
                &self.request("account/grants", None, true)?,
                string(&self.stored.value["account"], "accountId"),
            ),
            "identity.unlink" | "installation.release" | "workspace-device.revoke" => {
                let (path, key, valid) = match op {
                    "identity.unlink" => (
                        "account/identities/unlink",
                        "unlinked",
                        is_id(string(&input, "identityId")),
                    ),
                    "installation.release" => (
                        if input
                            .as_object_mut()
                            .and_then(|o| o.remove("confirmHub"))
                            .as_ref()
                            .and_then(Value::as_str)
                            == Some("offline")
                        {
                            "account/installations/release?confirmHub=offline"
                        } else {
                            "account/installations/release"
                        },
                        "released",
                        installation_id(string(&input, "installationId")),
                    ),
                    _ => {
                        input["dataSpaceId"] = json!(self.h.space);
                        (
                            "account/workspace-devices/revoke",
                            "revoked",
                            is_id(string(&input, "deviceId")),
                        )
                    }
                };
                validate(valid)?;
                accepted(&self.send(path, input, true)?, key)?;
                Ok(Value::Null)
            }
            "refresh" => {
                let mut reply = self.current(true)?;
                if entitled(&self.stored.value) {
                    reply["authorizationPending"] = json!(self.pending())
                }
                Ok(reply)
            }
            "logout" | "revoke" => {
                let previous = self.stored.value.clone();
                let saved = self.save(Value::Null)?;
                if signed {
                    self.stored.value = previous;
                    if stamp(&self.stored.value["accessExpiresAt"])? <= now() {
                        self.stored.value = match self.refreshed() {
                            Err(AUTH) => return Ok(saved),
                            other => other?,
                        }
                    }
                    match self.request(op, Some(json!({})), true) {
                        Err(AUTH) => (),
                        reply => accepted(&reply?, "revoked")?,
                    }
                }
                Ok(saved)
            }
            "entitlement.redeem" => {
                if !signed {
                    return Err(AUTH);
                }
                if input["accountId"] != account["accountId"] {
                    return Err(STALE);
                }
                if self.stored.value["redemptionAvailable"] != true {
                    return Err(api_error("redemption_disabled", 400));
                }
                let code = code.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
                if code.is_empty() || code.len() > 64 {
                    return Err(invalid());
                }
                if stamp(&self.stored.value["accessExpiresAt"])? <= now() {
                    self.renew()?;
                    self.claim()?
                }
                let v = self.request("redemption/redeem", Some(json!({"code":code})), true)?;
                let r = &v["redemption"];
                if !shape(
                    &v,
                    "account entitlements redemptionAvailable redemption",
                    "",
                ) || !shape(
                    &v["account"],
                    "accountId emailLabel membership expiresAt membershipState",
                    "",
                ) || !shape(r, "id membership expiresAtApplied redeemedAt replayed", "")
                    || !is_id(string(r, "id"))
                    || !r["replayed"].is_boolean()
                    || !term(string(r, "membership"), &r["expiresAtApplied"])
                    || stamp(&r["redeemedAt"]).is_err()
                {
                    return Err(UNCERTAIN);
                }
                let next = session(v.clone(), Some(&self.stored.value)).map_err(|_| UNCERTAIN)?;
                let Ok(saved) = self.save(next) else {
                    return Ok(json!({"redemption":r,"authorizationPending":false}));
                };
                Ok(json!({"status":saved,"redemption":r,"authorizationPending":self.pending()}))
            }
            "proof" => self.prove(request),
            _ => Err(invalid()),
        }
    }
}
