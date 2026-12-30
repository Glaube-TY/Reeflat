use super::*;

fn request_id() -> AccountResult<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| OFFLINE)?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let hex = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}
fn locate(input: &Value) -> AccountResult<(&str, &str)> {
    for (key, version) in [("requestId", b'4'), ("checkoutId", b'7')] {
        if shape(input, key, "") && payment::identifier(string(input, key), version) {
            return Ok((key, string(input, key)));
        }
    }
    Err(invalid())
}
impl Flow<'_, '_> {
    fn pending_checkout(&self) -> AccountResult<Stored> {
        let pending = self.c.vault.load(CHECKOUT, "").map_err(|_| OFFLINE)?;
        let v = &pending.value;
        if !v.is_null() {
            validate(
                shape(
                    v,
                    "accountId originKey requestId channelId offerRevision",
                    "checkoutId",
                ) && v["accountId"] == self.stored.value["account"]["accountId"]
                    && v["originKey"] == digest(&*ORIGIN)
                    && payment::identifier(string(v, "requestId"), b'4')
                    && v["channelId"] == "vibe_pay"
                    && payment::revision(&v["offerRevision"])
                    && (v.get("checkoutId").is_none()
                        || payment::identifier(string(v, "checkoutId"), b'7')),
            )?;
        }
        Ok(pending)
    }
    fn record_checkout(&self, previous: &Stored, next: Value) -> AccountResult<Stored> {
        self.c
            .vault
            .save(CHECKOUT, "", previous, next, Some(&self.stored.revision))
            .map_err(|_| STALE)
    }
    pub(super) fn clear_checkout(&self) -> AccountResult<()> {
        let previous = self.c.vault.load(CHECKOUT, "").map_err(|_| OFFLINE)?;
        if !previous.value.is_null() {
            self.record_checkout(&previous, Value::Null)?;
        }
        Ok(())
    }
    pub(super) fn checkout(&mut self, op: &str, mut input: Value) -> AccountResult<Value> {
        let owner = string(&self.stored.value["account"], "accountId").to_owned();
        if owner.is_empty() {
            return Err(AUTH);
        }
        if op == "checkout.offer" {
            let mut offer = self.request("checkout/offer", None, true)?;
            payment::offer(&offer, &owner)?;
            offer["pendingRequest"] = self.pending_checkout()?.value;
            return Ok(offer);
        }
        let start = op == "checkout.start";
        let mut pending = self.pending_checkout()?;
        let result = if start {
            if input["entitlementKey"] != "self_hosted_sync"
                || input["channelId"] != "vibe_pay"
                || !payment::revision(&input["offerRevision"])
                || input
                    .get("requestId")
                    .is_some_and(|_| !payment::identifier(string(&input, "requestId"), b'4'))
            {
                return Err(invalid());
            }
            if pending.value.is_null() {
                if input.get("requestId").is_none() {
                    input["requestId"] = json!(request_id()?);
                }
                let saved = json!({
                    "accountId":owner,"originKey":digest(&*ORIGIN),
                    "requestId":input["requestId"],"channelId":input["channelId"],
                    "offerRevision":input["offerRevision"]
                });
                pending = self.record_checkout(&pending, saved)?;
            } else {
                if input["offerRevision"] != pending.value["offerRevision"]
                    || input
                        .get("requestId")
                        .is_some_and(|id| id != &pending.value["requestId"])
                {
                    return Err(api_error("request_conflict", 409));
                }
                input["requestId"] = pending.value["requestId"].clone();
            }
            self.request("checkout/start", Some(input.clone()), true)
        } else {
            let (key, id) = locate(&input)?;
            if op == "checkout.status" {
                self.request(&format!("checkout/status?{key}={id}"), None, true)
            } else {
                self.request("checkout/confirm", Some(input.clone()), true)
            }
        };
        let relevant = !pending.value.is_null()
            && (input.get("requestId") == Some(&pending.value["requestId"])
                || input.get("checkoutId") == Some(&pending.value["checkoutId"]));
        if start
            && matches!(&result,Err(Failure::Api{code,..}) if matches!(code.as_str(),"offer_changed"|"membership_permanent"))
            && pending.value.get("checkoutId").is_none()
        {
            self.record_checkout(&pending, Value::Null)?;
        }
        let mut reply = result?;
        payment::status(&reply, &owner, start)?;
        validate(
            input
                .get("checkoutId")
                .is_none_or(|id| id == &reply["checkoutId"]),
        )?;
        if relevant {
            validate(
                pending
                    .value
                    .get("checkoutId")
                    .is_none_or(|id| id == &reply["checkoutId"]),
            )?;
            let closed = reply["state"] == "closed"
                || reply["state"] == "confirmed" && reply["grantStatus"] == "granted"
                || op == "checkout.confirm"
                    && reply["state"] == "expired"
                    && reply["paymentStatus"].is_null();
            if closed || pending.value.get("checkoutId").is_none() {
                let mut next = pending.value.clone();
                next["checkoutId"] = reply["checkoutId"].clone();
                self.record_checkout(&pending, if closed { Value::Null } else { next })?;
            }
        }
        if let Some(action) = reply.get_mut("action") {
            if self.c.vault.platform == "android" {
                let origin = url::Url::parse(&ORIGIN).map_err(|_| PROTOCOL)?;
                validate(
                    origin.scheme() == "https" && origin.origin().ascii_serialization() == *ORIGIN,
                )?;
                let launch = format!(
                    "{}/api/reeflat/checkout/launch#{}",
                    *ORIGIN,
                    string(action, "launchTicket")
                );
                *action = json!({"launchUrl":launch,"ticketExpiresAt":action["ticketExpiresAt"]});
            } else {
                *action = json!({"qrPngBase64":action["qrPngBase64"]});
            }
        }
        Ok(reply)
    }
}
