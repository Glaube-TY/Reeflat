fn purchase_input() -> Value {
    json!({"channelId":"vibe_pay","entitlementKey":"self_hosted_sync","offerRevision":"a".repeat(64)})
}
fn payment_status() -> Value {
    json!({"accountId":SPACE,"checkoutId":DEVICE,"revision":1,"state":"pending_action","expiresAt":"2030-01-01T00:03:00.000Z","paymentStatus":null,"grantStatus":null,"coverage":{"state":"none","endsAt":null},"nextCheckAfter":3,"serverTime":"2030-01-01T00:00:00.000Z","reason":null})
}
fn checkout_offer() -> Value {
    json!({"accountId":SPACE,"entitlementKey":"self_hosted_sync","offerRevision":"a".repeat(64),"coverage":{"state":"none","endsAt":null},"activeIntent":null,"recentPurchase":null,"channels":[{"channelId":"vibe_pay","name":"支付宝","currency":"CNY","amountMinor":6800,"billingMode":"one_time"}]})
}
#[test]
fn checkout_display_is_bound_and_closed() {
    let mut v = payment_status();
    let mut image = vec![0u8; 65536];
    image[..24]
        .copy_from_slice(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x02\x00\x00\x00\x02\x00");
    let b64 = base64::engine::general_purpose::STANDARD;
    v["action"] = json!({"qrPngBase64":b64.encode(&image),"launchTicket":"_".repeat(43),"ticketExpiresAt":"2030-01-01T00:01:00.000Z"});
    assert!(payment::status(&v, SPACE, true).is_ok());
    assert!(payment::status(&v, SPACE, false).is_err());
    assert!(payment::status(&v, DEVICE, true).is_err());
    for key in [
        "serverTime",
        "state",
        "revision",
        "nextCheckAfter",
        "reason",
        "paymentStatus",
        "grantStatus",
        "unexpected",
    ] {
        let mut wrong = v.clone();
        wrong[key] = json!(0);
        assert!(payment::status(&wrong, SPACE, true).is_err());
    }
    image.push(0);
    for (key, invalid) in [
        ("launchTicket", "+".repeat(43)),
        ("launchTicket", "a".repeat(44)),
        ("qrPngBase64", b64.encode(&image)),
        ("qrPngBase64", b64.encode([0; 30])),
        ("ticketExpiresAt", "2030-01-01T00:02:00.001Z".into()),
    ] {
        let mut wrong = v.clone();
        wrong["action"][key] = json!(invalid);
        assert!(payment::status(&wrong, SPACE, true).is_err());
    }
    let mut offer = checkout_offer();
    offer["activeIntent"] = v;
    assert!(payment::offer(&offer, SPACE).is_err());
    offer["activeIntent"] = payment_status();
    assert!(payment::offer(&offer, SPACE).is_ok());
    offer["channels"][0]["amountMinor"] = json!(1);
    assert!(payment::offer(&offer, SPACE).is_err());
}
#[test]
fn checkout_request_survives_interruption_and_clears_on_exit() -> Result<()> {
    let (parent, _secrets, root) = create()?;
    let service = Arc::new(Service::default());
    let h = start(root, &parent.path().join("settings"), service.clone())?;
    let vault = &h.accounts.client.as_ref().unwrap().vault;
    let pending = || vault.load(CHECKOUT, "").unwrap().value;
    assert!(matches!(invoke(&h, "checkout.offer", json!({})), Err(AUTH)));
    service.ok("login", login());
    call(&h, "login", credentials());
    for input in [
        json!({}),
        json!({"requestId":SPACE}),
        json!({"checkoutId":DEVICE,"requestId":SPACE}),
    ] {
        assert!(invoke(&h, "checkout.confirm", input).is_err());
    }
    service.reply("checkout/start", 0, Value::Null);
    assert!(invoke(&h, "checkout.start", purchase_input()).is_err());
    let first = pending();
    assert!(payment::identifier(string(&first, "requestId"), b'4'));
    service.ok("checkout/offer", checkout_offer());
    assert_eq!(
        call(&h, "checkout.offer", json!({}))["pendingRequest"],
        first
    );
    service.ok("checkout/start", payment_status());
    call(&h, "checkout.start", purchase_input());
    assert_eq!(
        service.requests.lock().unwrap().as_slice(),
        [string(&first, "requestId"); 2]
    );
    assert_eq!(pending()["checkoutId"], DEVICE);
    for (status, error) in [
        (401, "authentication_required"),
        (404, "checkout_not_found"),
        (409, "request_conflict"),
        (410, "ticket_unavailable"),
        (503, "checkout_unavailable"),
    ] {
        service.reply("checkout/confirm", status, json!({"error":error}));
        assert_eq!(
            invoke(&h, "checkout.confirm", json!({"checkoutId":DEVICE}))
                .unwrap_err()
                .code(),
            error
        );
        assert_eq!(pending()["checkoutId"], DEVICE);
    }
    let mut response = payment_status();
    response["state"] = json!("confirmed");
    response["paymentStatus"] = json!("paid");
    response["grantStatus"] = json!("granted");
    service.ok("checkout/confirm", response);
    call(&h, "checkout.confirm", json!({"checkoutId":DEVICE}));
    assert!(pending().is_null());
    service.ok("checkout/start", payment_status());
    call(&h, "checkout.start", purchase_input());
    service.reply("checkout/confirm", 401, json!({"error":"device_revoked"}));
    assert!(invoke(&h, "checkout.confirm", json!({"checkoutId":DEVICE})).is_err());
    assert!(pending().is_null());
    for op in ["login", "logout"] {
        service.ok("checkout/start", payment_status());
        call(&h, "checkout.start", purchase_input());
        if op == "login" {
            let mut switched = login();
            switched["account"]["accountId"] = json!(DEVICE);
            service.ok("login", switched);
            call(&h, "login", credentials());
            assert!(pending().is_null());
            service.ok("login", login());
            call(&h, "login", credentials());
        } else {
            service.ok("logout", json!({"revoked":true}));
            call(&h, "logout", json!({}));
            assert!(pending().is_null());
        }
    }
    Ok(())
}
