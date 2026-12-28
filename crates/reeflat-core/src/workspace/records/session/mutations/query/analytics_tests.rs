use super::*;
use crate::workspace::tests::create;
use measurements::*;
#[test]
fn aggregate_signed_groups_and_indexed_range() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    declare_items(&root)?;
    seed(&root, 10000)?;
    let authority = ranked();
    let reader = root.record_session("notes", &id()?, true, false, &authority)?;
    let mut req = json!({"typeKey":"items","metrics":[{"as":"rows","op":"count"},{"as":"sum","op":"sum","field":"rank"},{"as":"n","op":"count","field":"rank"},{"as":"average","op":"avg","field":"rank"},{"as":"low","op":"min","field":"rank"},{"as":"high","op":"max","field":"rank"}],"groupBy":["rank"],"limit":9});
    let run = |v: &Value| reader.execute("data.aggregate", &encode(v)?);
    let expected: Vec<i64> = (1..=10000)
        .filter(|i| i % 17 != 0 && i % 31 != 0)
        .map(|i| i % 97)
        .collect();
    let sum = expected.iter().sum::<i64>();
    let mut page = run(&req)?;
    assert_eq!(
        page["totals"],
        json!({"rows":9412,"sum":sum,"n":expected.len(),"average":{"sum":sum,"count":expected.len()},"low":0,"high":96})
    );
    let mut total = 0;
    let mut pages = 0;
    while !page["groups"].is_null() {
        pages += 1;
        assert!(encode(&page)?.len() <= 15360);
        for group in page["groups"].as_array().ok_or(BAD)? {
            total += 1;
            let value = &group["key"]["rank"];
            let rows = if let Some(rank) = value.as_i64() {
                expected.iter().filter(|n| **n == rank).count()
            } else {
                9412 - expected.len()
            };
            assert_eq!(group["metrics"]["rows"], rows);
        }
        if page["nextCursor"].is_null() {
            break;
        }
        req["cursor"] = page["nextCursor"].clone();
        PAGE.take();
        page = run(&req)?;
        assert_eq!(PAGE.take().candidates, 0)
    }
    assert_eq!(total, 98);
    req["filters"] = json!([{"field":"rank","op":"gte","value":95}]);
    assert!(run(&req).is_err());
    req["cursor"] = Value::Null;
    let selected = run(&req)?;
    let cost = PAGE.take();
    assert!(cost.indexed);
    assert_eq!(
        cost.candidates,
        expected.iter().filter(|n| **n >= 95).count()
    );
    assert_eq!(selected["matched"], cost.candidates);
    println!(
        "AGGREGATE {}",
        json!({"groups":total,"pages":pages,"sourceRows":9412,"repeatScan":0,"rangeCandidates":cost.candidates})
    );
    for (key, value) in [
        ("maxRows", json!(1)),
        ("maxGroups", json!(1)),
        ("deleted", json!(1)),
        ("groupBy", json!(["unknown"])),
    ] {
        let mut bad = req.clone();
        bad[key] = value;
        assert!(run(&bad).is_err());
    }
    req["filters"][0]["value"] = json!(1000);
    let empty = run(&req)?;
    assert_eq!(
        empty["totals"],
        json!({"rows":0,"sum":null,"n":0,"average":null,"low":null,"high":null})
    );
    assert_eq!(empty["groups"], json!([]));
    Ok(())
}
#[test]
fn aggregate_money_calendar_and_overflow() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let authority = ranked();
    root.declare_records("notes",&encode(&json!({"format":1,"types":[{"key":"sales","idKey":"saleId","fields":{"amount":{"type":"integer","nullable":true,"minimum":-9007199254740991_i64,"maximum":9007199254740991_i64},"currency":{"type":"text","minLength":3,"maxLength":3,"nullable":false},"posted":{"type":"timestamp","nullable":false},"day":{"type":"text","minLength":10,"maxLength":10,"nullable":false}}}]}))?)?;
    let reader = root.record_session("notes", &id()?, true, true, &authority)?;
    for (day, when, amount, currency) in [
        (
            "2024-02-29",
            "2024-02-28T16:00:00.000Z",
            9007199254740991_i64,
            "CNY",
        ),
        ("2024-02-29", "2024-02-29T15:59:59.000Z", 2, "CNY"),
        ("2024-03-01", "2024-02-29T16:00:00.000Z", 3, "USD"),
        ("2021-01-01", "2021-01-01T00:00:00.000Z", 8, "USD"),
    ] {
        reader.execute("data.create",&encode(&json!({"typeKey":"sales","entityId":id()?,"requestId":id()?,"values":{"amount":amount,"currency":currency,"posted":when,"day":day}}))?)?;
    }
    let mut q = json!({"typeKey":"sales","metrics":[{"as":"amount","op":"sum","field":"amount"},{"as":"mean","op":"avg","field":"amount"}]});
    let run = |v: &Value| reader.execute("data.aggregate", &encode(v)?);
    assert!(run(&q).is_err());
    q["groupBy"] = json!(["currency"]);
    let all = run(&q)?;
    assert!(all["totals"].is_null());
    assert_eq!(
        all["groups"][0]["metrics"],
        json!({"amount":"9007199254740993","mean":{"sum":"9007199254740993","count":2}})
    );
    q["date"] = json!({"field":"posted","interval":"day","start":"2024-02-29","end":"2024-03-01"});
    assert!(run(&q).is_err());
    q["date"]["offsetMinutes"] = json!(480);
    assert_eq!(run(&q)?["matched"], 2);
    q["date"] = json!({"field":"day","interval":"week","start":"2021-01-01","end":"2021-01-02"});
    assert_eq!(run(&q)?["groups"][0]["key"]["day"], "2020-W53");
    let metric = serde_json::from_value(json!({"as":"s","op":"sum","field":"v"}))?;
    let mut acc = aggregate::Accumulator::default();
    acc.sum = i128::MAX;
    assert_eq!(
        acc.push(&metric, &json!({"v":1})),
        Err(Error("numeric_overflow"))
    );
    Ok(())
}
