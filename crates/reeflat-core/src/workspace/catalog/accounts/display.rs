use super::*;
#[path = "checkout_display.rs"]
pub(super) mod payment;
pub(super) fn valid_name(v: &str) -> bool {
    !v.trim().is_empty() && v.chars().count() <= 128 && !v.chars().any(|c| c < ' ' || c == '\x7f')
}
pub(super) fn text_ok(s: &str, max: usize) -> bool {
    !s.is_empty() && !s.contains('\0') && s.encode_utf16().count() <= max
}
pub(super) fn stamp(v: &Value) -> AccountResult<i64> {
    let t = v.as_str().ok_or(PROTOCOL)?;
    validate(t.len() <= 64)?;
    timestamp(t).map_err(|_| PROTOCOL)
}
fn masked(s: &str, n: usize) -> bool {
    s.strip_prefix("•••").is_some_and(|v| {
        v.len() == n
            && v.bytes().all(|b| {
                b.is_ascii_digit() || n == 4 && (b.is_ascii_alphabetic() || b"-_".contains(&b))
            })
    })
}
fn membership(v: &Value) -> bool {
    match string(v, "membership") {
        "permanent" | "none" => v["membershipState"] == v["membership"] && v["expiresAt"].is_null(),
        "term" => {
            if v["expiresAt"].is_null() {
                v["membershipState"] == "term_expired"
            } else {
                matches!(string(v, "membershipState"), "term_active" | "term_expired")
                    && stamp(&v["expiresAt"]).is_ok()
            }
        }
        _ => false,
    }
}
pub(super) fn expiry(s: &Value) -> Option<i64> {
    stamp(&s["account"]["expiresAt"]).ok()
}
pub(super) fn entitled(s: &Value) -> bool {
    array(s, "entitlements")
        .iter()
        .any(|v| v == SYNC_CAPABILITY)
        && s["account"]["membershipState"] != "term_expired"
        && expiry(s).is_none_or(|v| v > now())
}
fn entitlements(v: &Value) -> AccountResult<Value> {
    let names = v.as_array().ok_or(PROTOCOL)?;
    validate(names.len() <= 128)?;
    let mut seen = BTreeSet::new();
    for name in names {
        let key = name.as_str().ok_or(PROTOCOL)?;
        validate(text_ok(key, 128) && seen.insert(key))?
    }
    Ok(json!(seen))
}
pub(super) fn session(mut v: Value, old: Option<&Value>) -> AccountResult<Value> {
    let profile = "accountId emailLabel membership membershipState expiresAt";
    let info = "account entitlements redemptionAvailable";
    let credentials = "accessToken accessExpiresAt refreshToken refreshExpiresAt";
    if let Some(previous) = old {
        v = project(&v, info)?;
        v["account"] = project(&v["account"], profile)?;
        if v["account"]["accountId"] != previous["account"]["accountId"] {
            return Err(STALE);
        }
        for k in credentials.split_whitespace() {
            v[k] = previous[k].clone()
        }
    }
    validate(
        shape(&v, &format!("{info} {credentials}"), "") && v["redemptionAvailable"].is_boolean(),
    )?;
    let p = &v["account"];
    let email = p["emailLabel"].as_str().ok_or(PROTOCOL)?;
    validate(
        shape(p, profile, "")
            && text_ok(string(p, "accountId"), 128)
            && (email.is_empty() || text_ok(email, 320) && email.starts_with("•••@"))
            && membership(p),
    )?;
    for key in ["accessToken", "refreshToken"] {
        let token = string(&v, key);
        let value = token.trim_end_matches('=');
        validate(
            !value.is_empty()
                && token.len() <= 4096
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._~+/-".contains(&b)),
        )?;
    }
    stamp(&v["accessExpiresAt"])?;
    stamp(&v["refreshExpiresAt"])?;
    v["entitlements"] = entitlements(&v["entitlements"])?;
    Ok(v)
}
pub(super) fn status(s: &Value, supported: bool) -> Value {
    let mut response = json!({"supported":supported,"signedIn":!s.is_null(),"account":s["account"],"entitlements":array(s,"entitlements"),"redemptionAvailable":s["redemptionAvailable"]==true});
    if supported {
        response["portal"] = json!(format!(
            "{}/api/reeflat/portal?action=register&lang=zh",
            &*ORIGIN
        ))
    }
    response
}
pub(super) fn project(v: &Value, fields: &str) -> AccountResult<Value> {
    let mut result = json!({});
    for k in fields.split_whitespace() {
        result[k] = v.get(k).ok_or(PROTOCOL)?.clone()
    }
    Ok(result)
}
fn rows(v: &Value, k: &str, max: usize) -> AccountResult<Vec<Value>> {
    let items = v[k].as_array().ok_or(PROTOCOL)?;
    validate(items.len() <= max)?;
    Ok(items.clone())
}
pub(super) fn installation_id(id: &str) -> bool {
    id.len() == 43
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
pub(super) fn limit(v: &Value, revision: &str, unclaimed: bool) -> AccountResult<Limit> {
    let ticket = string(v, "ticket");
    let devices = rows(v, "devices", 4096)?;
    validate(
        shape(v, "error ticket devices limit", "")
            && (1..=devices.len() as i64).contains(&number(v, "limit"))
            && (1..=7044).contains(&ticket.len())
            && ticket
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
    )?;
    let mut seen = BTreeSet::new();
    for d in &devices {
        let platform = string(d, "platform");
        validate(
            shape(
                d,
                "id displayName platform lastSeenAt currentHub online",
                "",
            ) && d["currentHub"].is_boolean()
                && d["online"].is_boolean()
                && valid_name(string(d, "displayName"))
                && (1..=30).contains(&platform.len())
                && platform
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && B64.decode(string(d, "id")).is_ok_and(|v| v.len() == 32)
                && seen.insert(string(d, "id")),
        )?;
        stamp(&d["lastSeenAt"])?;
    }
    Ok(Limit {
        ticket: ticket.into(),
        status: project(v, "limit devices")?,
        revision: revision.into(),
        unclaimed,
        request: String::new(),
    })
}
pub(super) fn profile(value: Value) -> AccountResult<Value> {
    let digits = string(&value, "accountNo").as_bytes();
    validate(
        shape(&value, "displayName accountNo", "")
            && display_name(&value)
            && digits.len() == 10
            && digits[0] != b'0'
            && digits.iter().all(u8::is_ascii_digit),
    )?;
    Ok(value)
}

pub(super) fn safe_revision(value: &Value) -> bool {
    value
        .as_u64()
        .is_some_and(|revision| revision <= 9_007_199_254_740_991)
}

pub(super) fn named(value: &Value, source: &str, revision: &str) -> bool {
    valid_name(string(value, "displayName"))
        && matches!(string(value, source), "auto" | "manual")
        && safe_revision(&value[revision])
}

pub(super) fn devices(v: &Value) -> AccountResult<Value> {
    let flags = &v["truncated"];
    validate(
        shape(
            v,
            "seatLimit installations sessions workspaceDevices truncated",
            "",
        ) && safe_revision(&v["seatLimit"])
            && number(v, "seatLimit") > 0
            && shape(flags, "sessions workspaceDevices", ""),
    )?;
    for key in ["sessions", "workspaceDevices"] {
        validate(
            flags[key].is_boolean()
                && array(v, key).len() <= 100
                && (flags[key] != true || array(v, key).len() == 100),
        )?;
    }
    for key in ["installations", "sessions", "workspaceDevices"] {
        let mut seen = BTreeSet::new();
        let mut current = false;
        for row in v[key].as_array().ok_or(PROTOCOL)? {
            let id = string(row, "installationId");
            validate(
                row["current"].is_boolean()
                    && (installation_id(id)
                        || key != "installations" && row["installationId"].is_null()),
            )?;
            stamp(&row["lastActiveAt"])?;
            if key != "workspaceDevices" && row["current"] == true {
                validate(!current)?;
                current = true;
            }
            if key != "sessions" {
                validate(
                    matches!(
                        string(row, "platform"),
                        "windows"
                            | "android"
                            | "linux"
                            | "macos"
                            | "docker"
                            | "web"
                            | "ios"
                            | "other"
                    ) && valid_name(string(row, "displayName")),
                )?;
            }
            validate(match key {
                "installations" => {
                    shape(
                        row,
                        "installationId platform displayName nameSource nameRevision currentHub online lastActiveAt current",
                        "",
                    ) && named(row, "nameSource", "nameRevision")
                        && row["currentHub"].is_boolean()
                        && row["online"].is_boolean()
                        && seen.insert(id)
                }
                "sessions" => shape(row, "installationId lastActiveAt current", ""),
                _ => {
                    shape(
                        row,
                        "deviceId installationId platform displayName lastActiveAt current",
                        "",
                    ) && is_id(string(row, "deviceId"))
                        && seen.insert(string(row, "deviceId"))
                }
            })?;
        }
    }
    Ok(v.clone())
}
pub(super) fn methods(v: &Value, account: &Value) -> AccountResult<Value> {
    let mut actions = json!({});
    for (i,key) in "passwordSignIn emailCodeSignIn register recover phoneSignIn wechatSignIn bindEmail bindPhone bindWechat unbindEmail unbindPhone unbindWechat".split_whitespace().enumerate(){
    if i>=6&&v["actions"].get(key).is_none(){continue}
    validate(v["actions"][key].is_boolean())?;
    actions[key]=v["actions"][key].clone()
 }
    let signed = !account.is_null();
    let mut out = json!({"email":actions["emailCodeSignIn"],"phone":actions["phoneSignIn"],"wechat":actions["wechatSignIn"],"actions":actions,"linked":null});
    validate(
        ["linked", "summary"]
            .iter()
            .all(|k| v.get(k).is_some_and(|v| v.is_null() != signed)),
    )?;
    if signed {
        let mut summary = project(
            &v["summary"],
            "accountId displayName membership expiresAt membershipState entitlements installation session workspaceDevices",
        )?;
        validate(
            summary["accountId"] == account["accountId"]
                && membership(&summary)
                && display_name(&summary),
        )?;
        entitlements(&summary["entitlements"])?;
        if summary["installation"] != "associated" {
            summary["installation"] = json!("unknown")
        }
        if summary["session"] != "active" {
            summary["session"] = json!("unknown")
        }
        summary["workspaceDevices"] = json!("unknown");
        out["summary"] = summary;
        let linked = project(&v["linked"], "email phone wechat")?;
        validate(
            linked["wechat"].is_boolean()
                && linked["email"]
                    .as_str()
                    .is_some_and(|s| s.is_empty() || s.len() <= 320 && s.starts_with("•••@"))
                && linked["phone"]
                    .as_str()
                    .is_some_and(|s| s.is_empty() || masked(s, 2)),
        )?;
        out["linked"] = linked;
    }
    let mut identities = vec![];
    let mut seen = BTreeSet::new();
    for row in rows(v, "identities", if signed { 32 } else { 0 })? {
        let identity = project(
            &row,
            "identityId provider label verified verifiedAt canUnbind",
        )?;
        let id = string(&identity, "identityId");
        validate(
            is_id(id)
                && seen.insert(id.to_owned())
                && identity["verified"].is_boolean()
                && identity["canUnbind"].is_boolean(),
        )?;
        if !identity["verifiedAt"].is_null() {
            stamp(&identity["verifiedAt"])?;
        }
        let label = string(&identity, "label");
        validate(match string(&identity, "provider") {
            "email" => text_ok(label, 320) && label.starts_with("•••@"),
            "phone" => masked(label, 2),
            "wechat" => label == "WeChat",
            _ => continue,
        })?;
        identities.push(identity)
    }
    out["identities"] = json!(identities);
    Ok(out)
}
pub(super) fn display_name(v: &Value) -> bool {
    v["displayName"]
        .as_str()
        .is_some_and(|s| s.trim() == s && s.chars().count() <= 24)
}
pub(super) fn term(kind: &str, end: &Value) -> bool {
    match kind {
        "permanent" => end.is_null(),
        "term" => stamp(end).is_ok(),
        _ => false,
    }
}
pub(super) fn grants(v: &Value, id: &str) -> AccountResult<Value> {
    validate(
        shape(v, "accountId effectiveAccess grants redemptions", "")
            && shape(&v["effectiveAccess"], "selfHostedSync officialCloudHub", "")
            && v["accountId"] == id
            && is_id(id),
    )?;
    let mut result = json!({"effectiveAccess":{}});
    for key in ["selfHostedSync", "officialCloudHub"] {
        let cover = &v["effectiveAccess"][key];
        validate(if key == "officialCloudHub" {
            shape(cover, "state endsAt purchasable", "") && cover["purchasable"] == false
        } else {
            shape(cover, "state endsAt", "")
        })?;
        let row = project(cover, "state endsAt")?;
        validate(match string(&row, "state") {
            "none" | "permanent" => row["endsAt"].is_null(),
            "term_active" | "term_expired" => stamp(&row["endsAt"]).is_ok(),
            _ => false,
        })?;
        result["effectiveAccess"][key] = row;
    }
    for key in ["grants", "redemptions"] {
        let mut list = vec![];
        for row in rows(v, key, if key == "grants" { usize::MAX } else { 30 })? {
            let grant = key == "grants";
            let record = project(
                &row,
                if grant {
                    "grantId entitlementKey grantType startsAt endsAt status sourceType"
                } else {
                    "redemptionId entitlementKey grantType redeemedAt status"
                },
            )?;
            validate(
                record.as_object().map(|fields| fields.len())
                    == row.as_object().map(|fields| fields.len()),
            )?;
            if grant {
                validate(
                    matches!(
                        string(&record, "entitlementKey"),
                        "self_hosted_sync" | "official_cloud_hub"
                    ) && is_id(string(&record, "grantId"))
                        && term(string(&record, "grantType"), &record["endsAt"])
                        && matches!(string(&record, "status"), "active" | "expired" | "revoked")
                        && matches!(
                            string(&record, "sourceType"),
                            "redemption" | "admin_grant" | "migration_backfill" | "payment"
                        ),
                )?;
                stamp(&record["startsAt"])?;
            } else {
                validate(
                    is_id(string(&record, "redemptionId"))
                        && matches!(string(&record, "grantType"), "term" | "permanent")
                        && record["status"] == "redeemed",
                )?;
                stamp(&record["redeemedAt"])?;
            }
            if matches!(
                string(&record, "entitlementKey"),
                "self_hosted_sync" | "official_cloud_hub"
            ) {
                list.push(record)
            }
        }
        result[key] = json!(list)
    }
    Ok(result)
}
