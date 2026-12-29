use super::*;

#[test]
fn accounting_desktop_view_reads_new_ledger() -> Result<()> {
    let native = Arc::new(AttachmentViewer(AtomicU64::new(0)));
    with_platform(Some(native), |host, api, _, _| {
        let bank = account(host, "CNY", 300)?;
        let panel = desktop_view(host, api, "accounting")?;
        let read = |operation: &str, input| view_call(api, &panel, operation, input);
        assert_eq!(read("accounting/prepare", json!({}))?["pending"], false);
        let accounts = read("accounting/accounts", json!({}))?;
        assert_eq!(accounts["items"][0]["accountId"], bank);
        let assets = read("accounting/assets", json!({}))?;
        assert_eq!(assets["items"][0]["sum"], "300");
        for operation in ["accounting/totals", "accounting/entries"] {
            let page = read(operation, json!({"month":"2026-12"}))?;
            assert!(array(&page, "items").is_empty());
        }
        Ok(())
    })
}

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
        assert_eq!(load()?["totalCount"], 1);
        let huge = json!([id()?, "还".repeat(25000), "cash", "KRW", 0, false]);
        write(5, &pack(json!([row, huge])))?;
        let rejected = invoke(host, "accounting", "prepare", json!({}))?;
        assert_eq!(rejected["batch"]["rejected"], 2);
        assert_eq!(load(), Err(INVALID));
        write(6, &valid)?;
        assert_eq!(load()?["totalCount"], 1);
        Ok(())
    })
}

#[test]
fn accounting_cold_index_and_totals() -> Result<()> {
    with_services(|host, _, _, _| {
        let binding = host.binding("accounting")?;
        let session = host.root.record_session(
            "accounting",
            &binding.installation,
            true,
            true,
            binding.as_ref(),
        )?;
        let bank = account(host, "CNY", 0)?;
        let items=(0..3904).map(|index| Ok((id()?,json!({"accountId":bank,"day":"2026-03-08","kind":"expense","amountMinor":index+1,"currency":"CNY","targetId":null,"memo":null,"category":"Travel"})))).collect::<Result<Vec<_>>>()?;
        session.seed_json_members("entries", &items)?;
        let send = |key: &str| invoke(host, "accounting", key, json!({"month":"2026-03"}));
        let first = send("entries")?;
        assert_eq!(first["totalCount"], 3904);
        assert!(array(&first, "items").len() <= 12);
        assert_eq!(first, send("entries")?);
        let exact = send("totals")?;
        assert_eq!(exact["items"][0]["sum"], (3904_i64 * 3905 / 2).to_string());
        let db = host.root.inner.lock().unwrap();
        let plan=db.db[1].prepare("EXPLAIN QUERY PLAN SELECT r.id FROM file_value_rows r INDEXED BY file_value_order WHERE module=? AND group_key=? AND sort_key>=? AND sort_key<? AND (sort_key,id)<(?,?) ORDER BY sort_key DESC,id DESC LIMIT 13")?
            .query_map(["accounting","entries","2026-03-01","2026-04-01","2026-03-08",&items[0].0],|row|row.get::<_,String>(3))?.collect::<rusqlite::Result<Vec<_>>>()?;
        assert!(
            plan.iter()
                .any(|row| row.contains("SEARCH") && row.contains("file_value_order"))
        );
        assert!(
            plan.iter()
                .all(|row| !row.contains("SCAN") && !row.contains("TEMP B-TREE"))
        );
        println!(
            "ACCOUNTING_COLD {}",
            json!({"files":3904,"coldAndHotEqual":true,"total":exact["items"][0],"plan":plan})
        );
        Ok(())
    })
}

#[test]
fn accounting_streaming_projection() -> Result<()> {
    with_services(|host, _, _, _| {
        let send = |key: &str, input| invoke(host, "accounting", key, input);
        let mut accounts = vec![];
        let mut schedules = vec![];
        let mut entries = vec![];
        let mut totals = BTreeMap::<(String, String), i128>::new();
        for n in 0..24 {
            let code = if n % 2 == 0 { "CNY" } else { "JPY" };
            let account = id()?;
            accounts.push(json!([
                account,
                format!("Bank {n}"),
                "bank",
                code,
                0,
                false
            ]));
            schedules.push(json!([
                id()?,
                format!("Plan {n}"),
                "2026-03-05",
                "monthly",
                true,
                "income",
                5,
                account,
                code,
                null,
                "Salary"
            ]));
        }
        for n in 0..20003 {
            let account = &accounts[n % 24];
            let day = if n % 3 == 0 {
                "2026-03-08"
            } else {
                "2026-03-09"
            };
            let amount = if n % 2 == 0 { 101 } else { 303 };
            let code = account[3].as_str().unwrap();
            *totals.entry((code.into(), day.into())).or_default() += amount;
            entries.push(json!([
                id()?,
                account[0],
                day,
                "expense",
                amount,
                code,
                null,
                "餐饮",
                "quoted \"海边\" ☕"
            ]));
        }
        let file = id()?;
        let packed = json!({"format":1,"entries":entries,"accounts":accounts,"schedules":schedules,"budgets":[]});
        let source = serde_json::to_string_pretty(&packed).unwrap();
        assert!(source.len() > 1 << 20);
        let upload_result = upload(
            host,
            "accounting",
            json!({"fileId":file,"path":format!("imports/{file}.json"),"expectedRevision":0,"fileExtension":"json","mime":"application/json"}),
            &source,
        )?;
        let mut batches = 0;
        let mut rows = 0;
        loop {
            let reply = send("prepare", json!({}))?;
            let batch = &reply["batch"];
            assert_eq!(batch["sourceHash"], upload_result["contentHash"]);
            assert_eq!(batch["requestId"], upload_result["requestId"]);
            let done = batch["rows"].as_u64().unwrap();
            assert!(done >= rows && done - rows <= 256);
            rows = done;
            batches += 1;
            if batches == 3 {
                let s = host.root.inner.lock().unwrap();
                s.db[1].execute("DELETE FROM file_value_seen WHERE module='accounting'", [])?;
                rows = 0;
            }
            if reply["pending"] == false {
                break;
            }
            assert!(batches < 500);
        }
        assert_eq!(rows, 20003 + 48);
        let cold = send("entries", json!({"month":"2026-03"}))?;
        let hot = send("entries", json!({"month":"2026-03"}))?;
        assert_eq!(cold, hot);
        assert_eq!(hot["totalCount"], 20003);
        let first = array(&hot, "items");
        let following = send(
            "entries",
            json!({"month":"2026-03","cursor":hot["nextCursor"]}),
        )?;
        let mut expected = entries
            .iter()
            .map(|row| (&row[2], &row[0]))
            .collect::<Vec<_>>();
        expected.sort_by_key(|(day, id)| {
            std::cmp::Reverse((day.as_str().unwrap(), id.as_str().unwrap()))
        });
        for (n, row) in first.iter().chain(array(&following, "items")).enumerate() {
            assert_eq!(expected[n], (&row["day"], &row["entryId"]));
        }
        assert_eq!(
            send(
                "entries",
                json!({"month":"2026-03","cursor":following["previousCursor"]})
            )?["items"],
            hot["items"]
        );
        assert_eq!(
            send(
                "entries",
                json!({"month":"2026-04","cursor":hot["nextCursor"]})
            ),
            Err(CONFLICT)
        );
        let mut actual = BTreeMap::new();
        let aggregate = send("totals", json!({"month":"2026-03","bucket":"day"}))?;
        for item in array(&aggregate, "items") {
            let fields = array(item, "keys");
            actual.insert(
                (
                    fields[0].as_str().unwrap().to_string(),
                    fields[2].as_str().unwrap().to_string(),
                ),
                string(item, "sum").parse::<i128>().unwrap(),
            );
        }
        assert_eq!(actual, totals);
        for key in ["accounts", "schedules"] {
            let page = send(key, json!({}))?;
            assert_eq!(page["totalCount"], 24);
            let second = send(key, json!({"cursor":page["nextCursor"]}))?;
            assert_eq!(
                array(&page, "items").len() + array(&second, "items").len(),
                24
            );
        }
        let row = &first[0];
        let item = &row["entryId"];
        send(
            "save-entry",
            json!({"accountId":row["accountId"],"entryId":item,"requestId":id()?,"expectedRevision":1,"expectedVersionId":row["versionId"],
            "amountMinor":20,"kind":"expense","category":"Travel","day":"2026-03-10"}),
        )?;
        let edited = send("entries", json!({"category":"Travel"}))?;
        assert_eq!(edited["totalCount"], 1);
        assert_eq!(edited["items"][0]["revision"], 2);
        send(
            "remove-entry",
            json!({"entryId":item,"requestId":id()?,"expectedRevision":2,"expectedVersionId":edited["items"][0]["versionId"]}),
        )?;
        assert_eq!(send("entries", json!({}))?["totalCount"], 20002);
        println!(
            "ACCOUNTING_PROJECTION {}",
            json!({"sourceBytes":source.len(),"batches":batches,"rows":rows,"firstPage":first.len(),"buckets":aggregate["items"],"accounts":24,"schedules":24,"overrides":2})
        );
        Ok(())
    })
}
