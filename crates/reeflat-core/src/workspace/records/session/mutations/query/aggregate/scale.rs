use super::*;
use crate::workspace::tests::create;

thread_local! {
    static PLAN: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) fn observe(db: &Connection, sql: &str, args: &[rusqlite::types::Value]) -> Result<()> {
    let mut explain = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
    let steps = explain
        .query_map(rusqlite::params_from_iter(args), |row| row.get(3))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    PLAN.set(steps);
    Ok(())
}

#[test]
fn aggregate_late_match_and_disk_keyset() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    measurements::declare_items(&root)?;
    let last = 212501;
    measurements::seed(&root, last)?;
    {
        let stores = root.inner.lock().unwrap();
        let column = field("notes", "items", "rank");
        let entity = format!("01812345-0000-7000-8000-{last:012x}");
        let path = format!("$.\"{column}\".Value.Scalar");
        let state = &stores.db[1];
        state.execute(
            "UPDATE sparse_records SET payload=json_set(payload,?,'197000') WHERE entity_id=?",
            params![path, entity],
        )?;
        let ordinal: i64 = state.query_row(
            "SELECT count(*) FROM sparse_records WHERE collection=? AND deleted=0 AND entity_id<=?",
            params![collection("notes", "items"), entity],
            |row| row.get(0),
        )?;
        assert_eq!(ordinal, 200001);
    }
    let authority = measurements::ranked();
    let reader = root.record_session("notes", &id()?, true, false, &authority)?;
    let run = |request: &Value| reader.execute("data.aggregate", &encode(request)?);
    let mut request = json!({
        "typeKey":"items",
        "metrics":[{"as":"n","op":"count"},{"as":"mean","op":"avg","field":"rank"}],
        "filters":[{"field":"rank","op":"eq","value":197000}],
        "maxRows":1
    });
    measurements::PAGE.take();
    let result = run(&request)?;
    let cost = measurements::PAGE.take();
    let plan = PLAN.take();
    assert!(
        plan.iter()
            .any(|step| step.contains("SEARCH") && step.contains("record_number_order"))
    );
    assert!(cost.indexed);
    assert_eq!(cost.candidates, 1);
    assert_eq!(result["matched"], 1);
    assert_eq!(result["totals"]["mean"], json!({"sum":197000,"count":1}));
    request["filters"] = json!([{"field":"rank","op":"gte","value":80}]);
    assert_eq!(run(&request), Err(LIMIT));
    request.as_object_mut().unwrap().remove("maxRows");
    request["groupBy"] = json!(["itemId"]);
    request["limit"] = json!(128);
    request["date"] = json!({
        "field":"createdAt","start":"1960-01-01","end":"2025-01-01",
        "interval":"day","offsetMinutes":-420
    });
    let mut expected = (1..=last)
        .filter(|n| n % 17 != 0 && n % 31 != 0 && (n % 97 >= 80 || *n == last))
        .map(|n| {
            (
                format!("01812345-0000-7000-8000-{n:012x}"),
                if n == last { 197000 } else { n % 97 },
            )
        })
        .collect::<Vec<_>>();
    expected.reverse();
    let count = expected.len();
    let sum = expected.iter().map(|(_, n)| *n).sum::<i64>();
    let mut pages = 0;
    let mut bytes = 0;
    while !expected.is_empty() {
        measurements::PAGE.take();
        let page = run(&request)?;
        let visited = measurements::PAGE.take().candidates;
        if pages != 0 {
            assert_eq!(visited, 0);
        }
        assert_eq!(page["groupCount"], count);
        assert_eq!(page["totals"]["mean"], json!({"count":count,"sum":sum}));
        let frame = encode(&page)?.len();
        assert!(frame <= 15360);
        bytes += frame;
        let groups = page["groups"].as_array().ok_or(BAD)?;
        assert!(!groups.is_empty());
        for group in groups {
            let (key, amount) = expected.pop().ok_or(BAD)?;
            assert_eq!(group["key"], json!({"createdAt":"1969-12-31","itemId":key}));
            assert_eq!(
                group["metrics"],
                json!({"mean":{"sum":amount,"count":1},"n":1})
            );
        }
        pages += 1;
        assert_eq!(page["nextCursor"].is_null(), expected.is_empty());
        request["cursor"] = page["nextCursor"].clone();
        if pages == 1 {
            let mut forged = request.clone();
            forged["cursor"] = json!("A".repeat(44));
            assert_eq!(run(&forged), Err(CONFLICT));
        }
    }
    assert!(count > 4096 && bytes > 2097152);
    println!(
        "AGGREGATE_DISK {}",
        json!({
            "plan":plan,"firstMatchOrdinal":200001,"frequency":cost,
            "groups":count,"frames":pages,"bytes":bytes,"repeatScan":0,
            "years":65,"offsetMinutes":-420,"fullTruth":true,"limited":"error"
        })
    );
    Ok(())
}
