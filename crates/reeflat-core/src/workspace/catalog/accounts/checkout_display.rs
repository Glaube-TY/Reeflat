use super::*;
use base64::engine::general_purpose::STANDARD;

pub(crate) fn identifier(text: &str, version: u8) -> bool {
    text.len() == 36
        && text.as_bytes()[14] == version
        && b"89ab".contains(&text.as_bytes()[19])
        && text.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}
pub(crate) fn revision(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
fn utc(v: &Value) -> AccountResult<i64> {
    let s = v.as_str().ok_or(PROTOCOL)?;
    validate(
        s.len() == 24 && s.as_bytes()[10] == b'T' && s.as_bytes()[19] == b'.' && s.ends_with('Z'),
    )?;
    let ms = s
        .get(20..23)
        .ok_or(PROTOCOL)?
        .parse::<i64>()
        .map_err(|_| PROTOCOL)?;
    Ok(stamp(v)? * 1000 + ms)
}
fn optional_time(v: &Value) -> AccountResult<()> {
    if !v.is_null() {
        utc(v)?;
    }
    Ok(())
}
fn coverage(v: &Value) -> AccountResult<()> {
    validate(
        shape(v, "state endsAt", "")
            && matches!(
                string(v, "state"),
                "none" | "term_active" | "term_expired" | "permanent"
            ),
    )?;
    optional_time(&v["endsAt"])
}
fn purchase(v: &Value, optional: bool) -> AccountResult<()> {
    validate(
        identifier(string(v, "checkoutId"), b'7')
            && (optional && v["paymentStatus"].is_null()
                || matches!(
                    string(v, "paymentStatus"),
                    "paid" | "refunded" | "review_required"
                ))
            && (optional && v["grantStatus"].is_null()
                || matches!(string(v, "grantStatus"), "granted" | "pending" | "revoked")),
    )
}
pub(crate) fn offer(v: &Value, owner: &str) -> AccountResult<()> {
    validate(
        shape(
            v,
            "accountId entitlementKey coverage offerRevision channels activeIntent recentPurchase",
            "",
        ) && v["accountId"] == owner
            && v["entitlementKey"] == "self_hosted_sync"
            && (v["offerRevision"].is_null() || revision(&v["offerRevision"]))
            && (v["channels"] == json!([])
                || v["channels"]
                    == json!([{"channelId":"vibe_pay","name":"支付宝","currency":"CNY","amountMinor":6800,"billingMode":"one_time"}])),
    )?;
    coverage(&v["coverage"])?;
    let recent = &v["recentPurchase"];
    if !recent.is_null() {
        validate(shape(
            recent,
            "checkoutId paymentStatus grantStatus paidAt refundedAt",
            "",
        ))?;
        purchase(recent, false)?;
        optional_time(&recent["paidAt"])?;
        optional_time(&recent["refundedAt"])?;
    }
    if !v["activeIntent"].is_null() {
        status(&v["activeIntent"], owner, false)?;
    }
    Ok(())
}
pub(crate) fn status(v: &Value, owner: &str, start: bool) -> AccountResult<()> {
    validate(
        shape(
            v,
            "accountId checkoutId revision state expiresAt paymentStatus grantStatus coverage nextCheckAfter serverTime reason",
            if start { "action" } else { "" },
        ) && v["accountId"] == owner
            && safe_revision(&v["revision"])
            && number(v, "revision") > 0
            && (v["nextCheckAfter"].is_null()
                || safe_revision(&v["nextCheckAfter"]) && number(v, "nextCheckAfter") > 0)
            && matches!(
                string(v, "state"),
                "reconciling"
                    | "pending_action"
                    | "confirmed"
                    | "expired"
                    | "closed"
                    | "review_required"
            )
            && (v["reason"].is_null()
                || matches!(
                    string(v, "reason"),
                    "offer_unverified"
                        | "existing_entitlement"
                        | "decision_unverified"
                        | "creation_unknown"
                        | "coverage_changed"
                        | "account_unavailable"
                        | "creation_cancelled"
                        | "verification_unknown"
                        | "payment_conflict"
                        | "entitlement_unverified"
                        | "payment_unverified"
                        | "refunded"
                )),
    )?;
    coverage(&v["coverage"])?;
    purchase(v, true)?;
    optional_time(&v["expiresAt"])?;
    let time = utc(&v["serverTime"])?;
    if let Some(action) = v.get("action") {
        let ticket = string(action, "launchTicket");
        let png = string(action, "qrPngBase64");
        let expiry = utc(&action["ticketExpiresAt"])?;
        validate(
            v["state"] == "pending_action"
                && v["paymentStatus"].is_null()
                && shape(action, "launchTicket ticketExpiresAt qrPngBase64", "")
                && ticket.len() == 43
                && ticket
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                && expiry > time
                && expiry <= time + 120000
                && expiry <= utc(&v["expiresAt"])?
                && png.len() <= 87384,
        )?;
        let bytes = STANDARD.decode(png).map_err(|_| PROTOCOL)?;
        validate(
            bytes.len() <= 65536
                && bytes.starts_with(
                    b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x02\x00\x00\x00\x02\x00",
                )
                && !bytes.windows(4).any(|name| name == b"acTL"),
        )?;
    }
    Ok(())
}
