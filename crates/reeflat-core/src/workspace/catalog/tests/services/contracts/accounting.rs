use super::*;

#[test]
fn accounting_balances_and_schedules() -> Result<()> {
    with_services(|host, api, _, _| {
        let send = |key: &str, input| invoke(host, "accounting", key, input);
        let balance = |account: &str| {
            send(
                "statement-balance",
                json!({"accountId":account,"day":"2026-04-30"}),
            )
        };
        let bank = account(host, "JPY", -100)?;
        for code in [
            "CNY", "USD", "HKD", "TWD", "EUR", "GBP", "KRW", "SGD", "AUD", "CAD",
        ] {
            let other = account(host, code, 1_000_000_000_000)?;
            let row = balance(&other)?;
            assert_eq!(row["balanceMinor"], "1000000000000");
            assert_eq!(row["currency"], code);
            assert_eq!(
                send(
                    "save-entry",
                    json!({"accountId":bank,"entryId":id()?,"targetId":other,"expectedRevision":0,"requestId":id()?,"day":"2026-04-05","kind":"transfer","amountMinor":1})
                ),
                Err(INVALID)
            );
        }
        assert_eq!(account(host, "USD", 1_000_000_000_001), Err(INVALID));
        let rows = send("accounts", json!({}))?;
        assert_eq!(rows["totalCount"], 11);
        let bank_row = array(&rows, "items")
            .iter()
            .find(|r| r["accountId"] == bank)
            .unwrap();
        let empty = account(host, "EUR", 0)?;
        let updated = send("accounts", json!({}))?;
        let old = array(&updated, "items")
            .iter()
            .find(|row| row["accountId"] == empty)
            .unwrap();
        let archive = || {
            send(
                "save-account",
                json!({"accountId":empty,"requestId":id()?,"expectedRevision":1,"expectedVersionId":old["versionId"],"kind":"bank","currency":"EUR","name":"Closed","openingMinor":0,"archived":true}),
            )
        };
        assert_eq!(archive()?["outcome"], "confirmed");
        assert_eq!(archive(), Err(CONFLICT));
        let updated = send("accounts", json!({}))?;
        let closed = array(&updated, "items")
            .iter()
            .find(|row| row["accountId"] == empty)
            .unwrap();
        assert_eq!(closed["name"], "Closed");
        assert_eq!(closed["archived"], true);
        let mut entry = expense(&bank)?;
        send("save-entry", entry.clone())?;
        assert_eq!(balance(&bank)?["balanceMinor"], "-420");
        assert_eq!(
            send("outcome", json!({"requestId":entry["requestId"]}))?["outcome"],
            "confirmed"
        );
        let revision = host.content_revision("accounting");
        assert_eq!(send("pending", json!({}))?, json!([]));
        assert_eq!(host.content_revision("accounting"), revision);
        let entries = send("entries", json!({"month":"2026-04"}))?;
        entry["expectedRevision"] = json!(1);
        entry["expectedVersionId"] = entries["items"][0]["versionId"].clone();
        entry["requestId"] = json!(id()?);
        entry["amountMinor"] = json!(300);
        send("save-entry", entry.clone())?;
        let mut refund = expense(&bank)?;
        refund["kind"] = json!("refund");
        refund["refundOf"] = entry["entryId"].clone();
        refund["amountMinor"] = json!(50);
        send("save-entry", refund)?;
        assert_eq!(
            send("refund-balance", json!({"entryId":entry["entryId"]}))?[0]["amountMinor"],
            250
        );
        let refunds = send("entries", json!({"kind":"refund"}))?;
        let row = &refunds["items"][0];
        send(
            "remove-entry",
            json!({"entryId":row["entryId"],"requestId":id()?,"expectedRevision":1,"expectedVersionId":row["versionId"]}),
        )?;
        let reconcile = |amount: i32| {
            send(
                "reconcile",
                json!({"accountId":bank,"day":"2026-04-08","amountMinor":amount,"requestId":id()?,"expectedRevision":1,"expectedVersionId":bank_row["versionId"]}),
            )
        };
        assert_eq!(reconcile(0)?["reason"], "statement_mismatch");
        assert_eq!(reconcile(-400)?["outcome"], "confirmed");
        assert_eq!(
            send("save-entry", expense(&bank)?)?["reason"],
            "statement_locked"
        );
        let budget = id()?;
        send(
            "save-budget",
            json!({"budgetId":budget,"requestId":id()?,"expectedRevision":0,"month":"2026-04","currency":"JPY","amountMinor":2000}),
        )?;
        assert_eq!(send("budgets", json!({}))?["items"][0]["budgetId"], budget);
        let schedule = id()?;
        send(
            "save-schedule",
            json!({"scheduleId":schedule,"requestId":id()?,"expectedRevision":0,"name":"Monthly","day":"2026-04-11","frequency":"monthly","active":true,"kind":"income","accountId":bank,"amountMinor":800,"category":"Salary"}),
        )?;
        let plans = send("schedules", json!({}))?;
        let post = || {
            send(
                "post-schedule",
                json!({"scheduleId":schedule,"entryId":id()?,"requestId":id()?,"expectedRevision":1,"expectedVersionId":plans["items"][0]["versionId"],"day":"2026-04-11"}),
            )
        };
        assert_eq!(post()?["outcome"], "confirmed");
        assert_eq!(post(), Err(CONFLICT));
        assert_eq!(balance(&bank)?["balanceMinor"], "400");
        assert_eq!(send("calendar-items", range())?["items"], json!([]));
        enable_summary(host, api)?;
        let summary = send("calendar-items", range())?;
        assert_eq!(array(&summary, "items").len(), 2);
        for row in array(&summary, "items") {
            assert_eq!(row.as_object().unwrap().len(), 3);
            assert_eq!(row["start"], row["id"]);
            assert!(string(row, "title").contains('1'));
        }
        Ok(())
    })
}

fn upload(host: &Arc<Host>, plugin: &str, mut begin: Value, text: &str) -> Result<Value> {
    let request = id()?;
    begin["requestId"] = json!(request);
    begin["totalBytes"] = json!(text.len());
    let mut progress = file(host, plugin, "upload.begin", begin)?;
    for part in text.as_bytes().chunks(8192) {
        progress = file(
            host,
            plugin,
            "upload.append",
            json!({"requestId":request,"revision":progress["revision"],"offset":progress["receivedBytes"],"contentBase64":STANDARD.encode(part)}),
        )?;
    }
    assert_eq!(progress["ready"], true);
    file(
        host,
        plugin,
        "upload.commit",
        json!({"requestId":request,"revision":progress["revision"]}),
    )
}

#[test]
fn accounting_imports() -> Result<()> {
    with_services(|host, _, _, _| {
        let load = || invoke(host, "accounting", "accounts", json!({}));
        let import = id()?;
        let write = |revision: i32, text: &str| {
            let mut begin = json!({"fileId":import,"expectedRevision":revision,"mime":"application/json","fileExtension":"json"});
            if revision == 0 {
                begin["path"] = json!(format!("imports/{import}.json"));
            }
            upload(host, "accounting", begin, text)
        };
        let bank = id()?;
        let row = json!([bank, "Imported", "cash", "KRW", -5, false]);
        let pack = |accounts: Value| {
            json!({"format":1,"accounts":accounts,"entries":[],"schedules":[],"budgets":[]})
                .to_string()
        };
        let valid = pack(json!([row]));
        write(0, &(valid.clone() + &" ".repeat(9000)))?;
        let rows = load()?;
        assert_eq!(rows["items"][0]["accountId"], bank);
        assert_eq!(rows["items"][0]["openingMinor"], -5);
        write(1, "{broken")?;
        assert_eq!(load(), Err(INVALID));
        assert_eq!(
            file(
                host,
                "accounting",
                "read.chunk",
                json!({"fileId":import,"revision":1,"offset":0})
            ),
            Err(MISSING)
        );
        write(2, &pack(json!([row, row])))?;
        assert_eq!(load(), Err(INVALID));
        write(3, &pack(json!(vec![Value::Null; 20001])))?;
        assert_eq!(load(), Err(INVALID));
        let stored = write(4, &(valid.clone() + &" ".repeat(1_048_577 - valid.len())))?;
        assert_eq!(stored["size"], 1_048_577);
        assert_eq!(load(), Err(INVALID));
        write(5, &valid)?;
        assert_eq!(load()?["totalCount"], 1);
        Ok(())
    })
}
