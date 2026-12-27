use super::*;
use reeflat_contract::account::{IssuerKey, KeyStatus};

pub(super) fn binding(h: &Host, account: &str) -> AccountBinding {
    AccountBinding {
        account_id: account.into(),
        device_id: h.device.clone(),
        data_space_id: h.space.clone(),
    }
}
fn key_hint(token: &str) -> AccountResult<String> {
    let (payload, _) = token.split_once('.').ok_or(UNCERTAIN)?;
    if token.len() > 16384 {
        return Err(UNCERTAIN);
    }
    let claims =
        wire::decode_value(&B64.decode(payload).map_err(|_| UNCERTAIN)?).map_err(|_| UNCERTAIN)?;
    let kid = string(&claims, "keyId");
    if !reeflat_contract::trust::valid_trust_id(kid) {
        return Err(UNCERTAIN);
    }
    Ok(kid.into())
}
impl Flow<'_, '_> {
    pub(super) fn keys(&mut self, unknown: Option<&str>) -> AccountResult<KeyHistory> {
        let stored = self.c.vault.load(KEYS, "").map_err(|_| OFFLINE)?;
        let mut history = if stored.value.is_null() {
            if self.state.history.is_some() {
                return Err(OFFLINE);
            }
            KeyHistory::default()
        } else {
            let previous: KeyHistory =
                serde_json::from_value(stored.value.clone()).map_err(|_| OFFLINE)?;
            previous
                .validate(self.state.history.as_ref())
                .map_err(|_| OFFLINE)?;
            self.state.history = Some(previous.clone());
            previous
        };
        let recent = |instant: Option<Instant>, age| {
            instant.is_some_and(|t| t.elapsed() < Duration::from_secs(age))
        };
        if let Some(kid) = unknown {
            if history.known(kid) || recent(self.state.unknown, 10) {
                return Ok(history);
            }
            self.state.unknown = Some(Instant::now());
        } else if recent(self.state.success, 30) || recent(self.state.attempt, 10) {
            return Ok(history);
        }
        self.state.attempt = Some(Instant::now());
        let response = self.request("entitlement-key", None, false)?;
        let ring: KeySet = serde_json::from_value(response).map_err(|_| PROTOCOL)?;
        history.rotate(ring).map_err(|_| PROTOCOL)?;
        self.c
            .vault
            .save(KEYS, "", &stored, json!(history), None)
            .map_err(|_| OFFLINE)?;
        self.state.history = Some(history.clone());
        self.state.success = Some(Instant::now());
        Ok(history)
    }
    pub(super) fn issue(&mut self) -> AccountResult<Value> {
        self.current(false)?;
        if !entitled(&self.stored.value) {
            return Err(ENTITLEMENT);
        }
        let device = self.h.device_registration(&self.c.vault);
        if self.request("devices", Some(device), true)? != json!({"bound":true}) {
            return Err(UNCERTAIN);
        }
        self.refresh_bound()
    }
    pub(super) fn pending(&mut self) -> bool {
        match self.h.setting("sync-v1-binding") {
            Ok(None) => false,
            Ok(Some(bound)) => {
                bound["accountId"] != self.stored.value["account"]["accountId"]
                    || !entitled(&self.stored.value)
                    || self.refresh_bound().is_err()
            }
            Err(_) => true,
        }
    }
    pub(super) fn renew_bound_proof(&mut self) -> AccountResult<Value> {
        self.current(false)?;
        if !entitled(&self.stored.value) {
            return Err(ENTITLEMENT);
        }
        self.refresh_bound()
    }
    fn refresh_bound(&mut self) -> AccountResult<Value> {
        let _ = self.keys(None);
        let v = self.request(
            "entitlements",
            Some(json!({"deviceId":self.h.device,"dataSpaceId":self.h.space})),
            true,
        )?;
        if !shape(&v, "token capability issuedAt", "") || v["capability"] != SYNC_CAPABILITY {
            return Err(UNCERTAIN);
        }
        let token = string(&v, "token");
        let kid = key_hint(token)?;
        let history = self.keys(Some(&kid))?;
        let key = history.anchor(&kid).ok_or(OFFLINE)?;
        if key.status == KeyStatus::Revoked {
            return Err(OFFLINE);
        }
        let claims = history
            .verify(
                token,
                &binding(self.h, string(&self.stored.value["account"], "accountId")),
                now(),
            )
            .map_err(|_| UNCERTAIN)?;
        if stamp(&v["issuedAt"]).ok() != Some(claims.issued_at) {
            return Err(UNCERTAIN);
        }
        Ok(
            json!({"token":token,"key":{"algorithm":key.algorithm,"keyId":kid,"publicKey":key.public_key}}),
        )
    }
    pub(super) fn prove(&mut self, request: &str) -> AccountResult<Value> {
        if self.stored.value.is_null() {
            return Err(AUTH);
        }
        if !entitled(&self.stored.value) {
            return Err(ENTITLEMENT);
        }
        let vault = &self.c.vault;
        let account = &self.stored.value["account"]["accountId"];
        if let Some(bound) = self.h.setting("sync-v1-binding").map_err(fault)?
            && bound["accountId"] != *account
        {
            return Err(STALE);
        }
        let public = vault.public_key().map_err(|_| OFFLINE)?;
        let prior = vault.load(PROOF, request).map_err(|_| OFFLINE)?;
        if !prior.value.is_null() {
            let outcome = self.project_proof(request, &prior.value)?;
            if outcome["accountId"] != *account || outcome["devicePublicKey"] != public {
                return Err(STALE);
            }
            *self.detail = Some(outcome.clone());
            return match string(&outcome, "outcome") {
                "confirmed" => Ok(outcome),
                "unknown" => Err(UNCERTAIN),
                _ => {
                    let code = string(&outcome, "error");
                    Err([AUTH, ENTITLEMENT, STALE, OFFLINE, PROTOCOL]
                        .into_iter()
                        .find(|e| e.code() == code)
                        .unwrap_or_else(|| api_error(code, 400)))
                }
            };
        }
        let mut record = json!({"requestId":request,"accountId":account,"deviceId":self.h.device,"dataSpaceId":self.h.space,"devicePublicKey":public,"sessionRevision":self.stored.revision,"createdAt":now(),"outcome":"unknown","error":null,"credential":null});
        let reserved = vault
            .save(
                PROOF,
                request,
                &prior,
                record.clone(),
                Some(&self.stored.revision),
            )
            .map_err(fault)?;
        *self.detail = Some(self.project_proof(request, &record)?);
        let issued = self.issue();
        match &issued {
            Ok(credential) => {
                record["credential"] = credential.clone();
                record["outcome"] = json!("confirmed")
            }
            Err(UNCERTAIN) => return Err(UNCERTAIN),
            Err(e) => {
                record["error"] = json!(e.code());
                record["outcome"] = json!("rejected")
            }
        }
        if self.h.closed.load(Ordering::Acquire) {
            return Err(UNCERTAIN);
        }
        vault
            .save(
                PROOF,
                request,
                &reserved,
                record.clone(),
                Some(&self.stored.revision),
            )
            .map_err(|_| UNCERTAIN)?;
        let outcome = self.project_proof(request, &record)?;
        *self.detail = Some(outcome.clone());
        issued?;
        Ok(outcome)
    }
    fn project_proof(&self, request: &str, v: &Value) -> AccountResult<Value> {
        if v.is_null() {
            return Ok(Value::Null);
        }
        let mut out = project(
            v,
            "requestId accountId deviceId dataSpaceId devicePublicKey createdAt outcome error",
        )?;
        validate(
            v["requestId"] == request
                && is_id(request)
                && v["deviceId"] == self.h.device
                && v["dataSpaceId"] == self.h.space
                && v["devicePublicKey"] == self.c.vault.public_key().map_err(fault)?
                && string(v, "sessionRevision").len() == 64
                && (0..=253402300799).contains(&number(v, "createdAt")),
        )?;
        let credential = &v["credential"];
        out["claims"] = match string(v, "outcome") {
            "confirmed" if v["error"].is_null() => {
                let key = &credential["key"];
                let mut history = KeyHistory::default();
                history
                    .rotate(KeySet {
                        min_generation: 1,
                        keys: vec![IssuerKey {
                            purpose: "account-entitlement".into(),
                            algorithm: string(key, "algorithm").into(),
                            key_id: string(key, "keyId").into(),
                            public_key: string(key, "publicKey").into(),
                            status: KeyStatus::Active,
                            generation: 1,
                        }],
                    })
                    .map_err(|_| OFFLINE)?;
                json!(
                    history
                        .verify(
                            string(credential, "token"),
                            &binding(self.h, string(v, "accountId")),
                            now()
                        )
                        .map_err(|_| OFFLINE)?
                )
            }
            "unknown" if credential.is_null() && v["error"].is_null() => Value::Null,
            "rejected" if credential.is_null() && v["error"].is_string() => Value::Null,
            _ => return Err(PROTOCOL),
        };
        Ok(out)
    }
    pub(super) fn outcome(&self, request: &str) -> AccountResult<Value> {
        self.project_proof(
            request,
            &self
                .c
                .vault
                .load(PROOF, request)
                .map_err(|_| OFFLINE)?
                .value,
        )
    }
    pub(super) fn proofs(&self) -> AccountResult<Value> {
        let requests = (|| -> Result<Vec<String>> {
            let s = self.h.root.inner.lock().unwrap();
            s.check()?;
            let mut query = s.db[0].prepare(
                "SELECT setting_key FROM app_settings WHERE scope=? ORDER BY setting_key LIMIT 65",
            )?;
            Ok(query
                .query_map([format!("{PROOF}:{}", self.h.device)], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })()
        .map_err(fault)?;
        validate(requests.len() <= 64)?;
        requests
            .iter()
            .map(|k| self.outcome(k))
            .collect::<AccountResult<_>>()
            .map(Value::Array)
    }
}
