use super::*;
use crate::workspace::tests::{create, save_timing};
use rusqlite::{
    StatementStatus,
    trace::{TraceEvent, TraceEventCodes},
};
use std::time::Instant;

pub(super) struct TimedRead<'a> {
    stores: std::sync::MutexGuard<'a, Stores>,
    _span: save_timing::Held,
}
impl std::ops::Deref for TimedRead<'_> {
    type Target = Stores;
    fn deref(&self) -> &Stores {
        &self.stores
    }
}
pub(super) fn read_lock(root: &Root) -> TimedRead<'_> {
    let start = Instant::now();
    let stores = root.inner.lock().unwrap();
    save_timing::record(0, start.elapsed());
    TimedRead {
        stores,
        _span: save_timing::Held(Instant::now()),
    }
}
#[derive(Default, Serialize, Debug)]
pub(super) struct Costs {
    sql: usize,
    sync_sql: usize,
    pub(super) candidates: usize,
    pub(super) indexed: bool,
    fullscan: i32,
    sorts: i32,
    steps: i32,
}
thread_local! {pub(super) static PAGE: std::cell::RefCell<Costs>=std::cell::RefCell::default();}
thread_local! {static PLANS: std::cell::RefCell<Option<Keys>>=std::cell::RefCell::default();}
pub(super) fn explain(db: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<()> {
    PLANS.with_borrow_mut(|plans| {
        if let Some(plans) = plans {
            let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            for detail in statement.query_map(args, |row| row.get::<_, String>(3))? {
                let detail = detail?;
                assert!(
                    !detail.contains("SCAN ") && !detail.contains("TEMP B-TREE"),
                    "{detail}"
                );
                plans.insert(detail);
            }
        }
        Ok(())
    })
}
pub(super) fn visited(count: usize, indexed: bool) {
    PAGE.with_borrow_mut(|p| {
        p.indexed = indexed;
        p.candidates += count
    })
}
pub(super) fn seek(stmt: &rusqlite::Statement<'_>) {
    PAGE.with_borrow_mut(|p| {
        p.fullscan += stmt.get_status(StatementStatus::FullscanStep);
        p.sorts += stmt.get_status(StatementStatus::Sort);
        p.steps += stmt.get_status(StatementStatus::VmStep);
    })
}
pub(super) fn observe(db: &Connection) {
    db.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT,
        Some(|event| {
            if let TraceEvent::Stmt(_, sql) = event {
                PAGE.with_borrow_mut(|p| {
                    p.sql += 1;
                    if [
                        "sync_outbox",
                        "sync_entity_clock",
                        "sync_inbox",
                        "hub_sync_checkpoint",
                    ]
                    .iter()
                    .any(|key| sql.contains(key))
                    {
                        p.sync_sql += 1
                    }
                })
            }
        }),
    )
}
pub(super) struct Reader(Vec<Value>);
impl Authority for Reader {
    fn current(&self) -> bool {
        true
    }
    fn record_indexes(&self) -> &[Value] {
        &self.0
    }
}
pub(super) fn ranked() -> Reader {
    Reader(vec![
        json!({"collection":"items","field":"rank","direction":"asc"}),
    ])
}
pub(super) fn declare_items(root: &Root) -> Result<()> {
    root.declare_records("notes",&encode(&json!({"format":1,"types":[{"key":"items","idKey":"itemId","fields":{"rank":{"type":"integer","nullable":true,"minimum":-1000000,"maximum":1000000}}}]}))?)
}
fn insert(reader: &Session<'_>, rank: Value) -> Result<String> {
    let entity = id()?;
    reader.execute(
        "data.create",
        &encode(
            &json!({"requestId":id()?,"entityId":entity,"typeKey":"items","values":{"rank":rank}}),
        )?,
    )?;
    Ok(entity)
}
#[test]
fn fixed_index_writes_and_reopens() -> Result<()> {
    let (parent, secrets, root) = create()?;
    declare_items(&root)?;
    let authority = ranked();
    let installation = id()?;
    let reader = root.record_session("notes", &installation, true, true, &authority)?;
    let first = insert(&reader, json!(10))?;
    insert(&reader, Value::Null)?;
    let request = encode(&json!({"typeKey":"items","orderBy":"rank","limit":2}))?;
    assert_eq!(reader.execute("data.list", &request)?["totalCount"], 2);
    assert!(PAGE.with_borrow(|p| p.indexed));
    insert(&reader, json!(2))?;
    let result = reader.execute("data.list", &request)?;
    assert_eq!(result["items"][1]["itemId"], first);
    assert_eq!(result["totalCount"], 3);
    assert!(PAGE.with_borrow(|p| p.indexed));
    insert(&reader, json!(-2))?;
    drop(root);
    let root = Root::open(
        &parent.path().join("active"),
        Intent::Resume { expected: "" },
        secrets,
    )?;
    let reader = root.record_session("notes", &installation, true, true, &authority)?;
    let result = reader.execute("data.list", &request)?;
    assert_eq!(result["items"][0]["rank"], -2);
    assert_eq!(result["totalCount"], 4);
    assert!(PAGE.with_borrow(|p| p.indexed));
    Ok(())
}

pub(super) fn seed(root: &Root, count: i64) -> Result<()> {
    population(root, count, false)
}
fn population(root: &Root, count: i64, varied: bool) -> Result<()> {
    let mut stores = root.inner.lock().unwrap();
    let tx = stores.db[1].transaction()?;
    let group = collection("notes", "items");
    let column = field("notes", "items", "rank");
    let origin = source("notes");
    tx.execute("CREATE TEMP TABLE population AS WITH RECURSIVE series(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM series WHERE n<?1) SELECT printf('01812345-0000-7000-8000-%012x',n) AS entity,n%17=0 AS deleted,CASE WHEN n%31=0 THEN NULL ELSE n%97 END AS rank FROM series",[count])?;
    tx.execute("INSERT INTO entity_ownerships SELECT entity,'module','notes','items',NULL,NULL FROM population",[])?;
    tx.execute(
        "INSERT INTO sparse_ids SELECT entity,'record',?,?,entity FROM population",
        params![origin, group],
    )?;
    let sample = Cell {
        head: id()?,
        value: Fact {
            kind: Kind::Integer,
            scalar: "1".into(),
            ..Default::default()
        },
    };
    tx.execute("INSERT INTO sparse_records SELECT entity,?1,deleted,'',1+?4*(rowid%7),1,1+?4*7,CASE WHEN deleted THEN 1+?4*7 END,CASE WHEN rank IS NULL THEN '{}' ELSE json_object(?2,json_set(?3,'$.Value.Scalar',cast(rank AS TEXT),'$.Head',entity)) END FROM population",params![group,column,body(&sample)?,varied])?;
    tx.execute("UPDATE sparse_clock SET revision=revision+?", [count])?;
    tx.execute("DROP TABLE population", [])?;
    tx.commit()?;
    stores.changed();
    observe(&stores.db[1]);
    Ok(())
}
fn wal(dir: &Path) -> [u64; 2] {
    ["state", "index"].map(|role| {
        dir.join(format!("{role}.sqlite-wal"))
            .metadata()
            .map_or(0, |m| m.len())
    })
}
fn sample_page(reader: &Session<'_>, request: &Value, label: &str, count: i64) -> Result<Value> {
    let dir = {
        let stores = reader.root.inner.lock().unwrap();
        stores.g.directory(&stores.path)
    };
    let before = wal(&dir);
    let raw = encode(request)?;
    let start = Instant::now();
    PAGE.take();
    let (page, timing) = save_timing::measure(|| reader.execute("data.list", &raw))?;
    let costs = PAGE.take();
    let after = wal(&dir);
    let indexed = !reader.authority.record_indexes().is_empty();
    println!(
        "PAGE_METRICS {}",
        json!({"n":count,"phase":label,"pid":std::process::id(),"us":start.elapsed().as_micros(),"waitUs":timing[0],"heldUs":timing[1],"costs":costs,"walBefore":before,"walAfter":after})
    );
    assert_eq!(costs.indexed, indexed);
    assert_eq!(costs.sync_sql, 0);
    if indexed {
        assert_eq!((costs.sorts, costs.fullscan), (0, 0));
        assert!(costs.candidates <= 65);
        if label != "build" {
            assert_eq!(before, after);
            assert!(costs.sql <= 32);
        }
    }
    Ok(page)
}
fn snapshot_size(root: &Root) -> Result<(String, u64)> {
    root.rotate_snapshots()?;
    let snapshots = root.snapshots()?.0;
    let id = snapshots[0].id.clone();
    let base = root.inner.lock().unwrap().path.clone();
    let size = base
        .join(crate::workspace::snapshots::SNAPSHOTS)
        .join(format!("{id}.zip"))
        .metadata()?
        .len();
    Ok((id, size))
}
#[test]
fn fixed_index_scale_parity() -> Result<()> {
    for n in [10000, 100000] {
        let (_parent, _secrets, root) = create()?;
        declare_items(&root)?;
        seed(&root, n)?;
        let authority = ranked();
        let scan = Reader(vec![]);
        let install = id()?;
        let reader = root.record_session("notes", &install, true, true, &authority)?;
        let baseline = root.record_session("notes", &install, true, true, &scan)?;
        let mut request = json!({"typeKey":"items","orderBy":"rank","limit":64,"descending":true});
        let initial = snapshot_size(&root)?;
        sample_page(&reader, &request, "build", n)?;
        assert_eq!(initial, snapshot_size(&root)?);
        let mut offset = 0;
        let mut middle = false;
        let mut previous = None;
        loop {
            let label = if offset == 0 {
                "first"
            } else if !middle && offset >= n / 2 {
                middle = true;
                "middle"
            } else {
                ""
            };
            let page = if label.is_empty() {
                reader.execute("data.list", &encode(&request)?)?
            } else {
                sample_page(&reader, &request, label, n)?
            };
            if !label.is_empty() || page["nextCursor"].is_null() {
                if label.is_empty() {
                    assert_eq!(page, sample_page(&reader, &request, "last", n)?);
                }
                assert_eq!(page, sample_page(&baseline, &request, "scan", n)?);
            }
            for row in page["items"].as_array().ok_or(BAD)? {
                let key = (
                    row["rank"].as_i64().unwrap_or(-1),
                    string(row, "itemId").to_owned(),
                );
                if let Some(prior) = previous {
                    assert!(prior > key)
                }
                previous = Some(key);
                offset += 1;
            }
            if page["nextCursor"].is_null() {
                break;
            }
            request["cursor"] = page["nextCursor"].clone();
        }
        assert_eq!(offset, n - n / 17);
        for (label, deleted, filters) in [
            (
                "empty",
                false,
                json!([{"field":"rank","op":"eq","value":999}]),
            ),
            (
                "equal",
                false,
                json!([{"field":"rank","op":"eq","value":2}]),
            ),
            (
                "range",
                false,
                json!([{"field":"rank","op":"gte","value":10},{"field":"rank","op":"lt","value":18}]),
            ),
            (
                "missing",
                true,
                json!([{"field":"rank","op":"eq","value":null}]),
            ),
            ("deleted", true, json!([])),
        ] {
            let query = json!({"typeKey":"items","orderBy":"rank","filters":filters,"deleted":deleted,"limit":64});
            let page = sample_page(&reader, &query, label, n)?;
            assert_eq!(page, sample_page(&baseline, &query, "scan", n)?);
            let fast = reader.record_page(&encode(&query)?)?;
            assert_eq!(fast["items"], page["items"]);
            assert!(fast.get("totalCount").is_none());
        }
        assert_eq!(initial, snapshot_size(&root)?);
        insert(&reader, json!(-10))?;
        let last = reader.execute("data.list", br#"{"typeKey":"items","orderBy":"rank"}"#)?;
        assert_eq!(last["items"][0]["rank"], -10);
        let next = snapshot_size(&root)?;
        assert_ne!(initial.0, next.0);
        println!(
            "PAGE_METRICS {}",
            json!({"n":n,"phase":"backup","before":initial.1,"after":next.1,"delta":next.1 as i64-initial.1 as i64,"readRotations":0,"visitedLive":offset})
        );
    }
    Ok(())
}

#[test]
fn ordered_window_scale_truth() -> Result<()> {
    let authority = ranked();
    for size in [0, 1, 31, 32, 33, 1_000, 10_000, 100_000] {
        let (_parent, _secrets, root) = create()?;
        declare_items(&root)?;
        if size > 0 {
            population(&root, size, true)?;
        }
        let install = id()?;
        let reader = root.record_session("notes", &install, true, true, &authority)?;
        let maximum = if size < 1000 { 99 } else { 4 };
        for (descending, grouped, deleted) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (true, false, true),
        ] {
            let mut request = json!({"typeKey":"items","window":true,"orderBy":"rank","limit":32,
                "descending":descending,"deleted":deleted,"grouped":grouped,
                "anyFilters":[[{"field":"rank","op":"eq","value":null}],[{"field":"rank","op":"lt","value":maximum}],[{"field":"rank","op":"eq","value":1}]]});
            let mut expected = (1i64..=size)
                .filter(|n| (*n % 17 == 0) == deleted && (*n % 31 == 0 || *n % 97 < maximum))
                .map(|n| {
                    let null = n % 31 == 0;
                    let rank = if null { 0 } else { n % 97 };
                    let position = if grouped { n % 7 } else { 0 };
                    (
                        null,
                        if descending { -rank } else { rank },
                        position,
                        if descending { -n } else { n },
                    )
                })
                .collect::<Vec<_>>();
            expected.sort_unstable();
            let expected = expected
                .into_iter()
                .map(|v| format!("01812345-0000-7000-8000-{:012x}", v.3.abs()))
                .collect::<Vec<_>>();
            let mut seen = Vec::new();
            let mut max_fetch = 0;
            let mut pages = 0;
            let mut prior = Value::Null;
            let mut initial = Value::Null;
            let mut maximum_steps = 0;
            loop {
                PAGE.take();
                PLANS.replace((pages < 2).then(Keys::new));
                let page = reader.execute("data.list", &encode(&request)?)?;
                let costs = PAGE.take();
                let plans = PLANS.take();
                assert!(costs.indexed && costs.candidates <= 33);
                assert!(costs.steps < 8000, "ordered seek steps={}", costs.steps);
                assert_eq!((costs.fullscan, costs.sorts), (0, 0));
                assert!(page.get("totalCount").is_none());
                assert_eq!(page["previousCursor"].is_null(), pages == 0);
                if pages == 0 {
                    initial = json!({"costs":costs,"plans":plans});
                } else if pages == 1 {
                    let mut reverse = request.clone();
                    reverse["cursor"] = page["previousCursor"].clone();
                    let previous = reader.execute("data.list", &encode(&reverse)?)?;
                    assert_eq!(previous["items"], prior);
                    assert!(previous["previousCursor"].is_null());
                    assert_eq!(previous["nextCursor"], request["cursor"]);
                }
                max_fetch = max_fetch.max(costs.candidates);
                maximum_steps = maximum_steps.max(costs.steps);
                seen.extend(
                    page["items"]
                        .as_array()
                        .ok_or(BAD)?
                        .iter()
                        .map(|row| string(row, "itemId").to_owned()),
                );
                pages += 1;
                if page["nextCursor"].is_null() {
                    break;
                }
                assert!(pages <= expected.len());
                prior = page["items"].clone();
                request["cursor"] = page["nextCursor"].clone();
            }
            assert_eq!(seen, expected);
            if !expected.is_empty() {
                let middle = expected.len() / 2;
                request.as_object_mut().ok_or(ARG)?.remove("cursor");
                request["around"] = json!(expected[middle]);
                let page = reader.execute("data.list", &encode(&request)?)?;
                assert_eq!(page["items"][0]["itemId"], expected[middle]);
                assert_eq!(page["previousCursor"].is_string(), middle > 0);
                if middle > 0 {
                    request.as_object_mut().ok_or(ARG)?.remove("around");
                    request["cursor"] = page["previousCursor"].clone();
                    let previous = reader.execute("data.list", &encode(&request)?)?;
                    let items = previous["items"].as_array().ok_or(BAD)?;
                    assert_eq!(items.last().ok_or(BAD)?["itemId"], expected[middle - 1]);
                    request["descending"] = json!(!descending);
                    assert!(reader.execute("data.list", &encode(&request)?).is_err());
                }
            }
            println!(
                "ORDERED_WINDOW {}",
                json!({"size":size,"descending":descending,"grouped":grouped,"deleted":deleted,"matches":seen.len(),"pages":pages,"maxFetch":max_fetch,"maxSteps":maximum_steps,"first":initial})
            );
        }
        if size >= 1000 {
            let rare = insert(&reader, json!(-42))?;
            let request = json!({"typeKey":"items","window":true,"orderBy":"createdAt","limit":32,
                "anyFilters":[[{"field":"rank","op":"eq","value":-42}],[{"field":"rank","op":"lt","value":0}]]});
            PAGE.take();
            PLANS.replace(Some(Keys::new()));
            let page = reader.execute("data.list", &encode(&request)?)?;
            let costs = PAGE.take();
            let plans = PLANS.take();
            assert_eq!(page["items"][0]["itemId"], rare);
            assert_eq!((costs.candidates, costs.fullscan, costs.sorts), (1, 0, 0));
            assert!(costs.steps < 512);
            println!(
                "ORDERED_SPARSE {}",
                json!({"size":size,"costs":costs,"plans":plans,"matched":1})
            );
        }
    }
    Ok(())
}

#[test]
fn fixed_index_each_mutation_rollback_replay_and_recovery() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let authority = ranked();
    let installation = id()?;
    declare_items(&root)?;
    let reader = root.record_session("notes", &installation, true, true, &authority)?;
    let entity = insert(&reader, json!(7))?;
    let query = |expected: Value, deleted: bool| -> Result<()> {
        PAGE.take();
        let result = reader.execute(
            "data.list",
            &encode(&json!({"typeKey":"items","orderBy":"rank","deleted":deleted}))?,
        )?;
        assert_eq!(result["items"][0]["rank"], expected);
        assert!(PAGE.take().indexed);
        let stores = root.inner.lock().unwrap();
        assert_eq!(
            stores.db[1].query_row("SELECT count(*) FROM record_changes", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        Ok(())
    };
    query(json!(7), false)?;
    reader.execute("data.update",&encode(&json!({"typeKey":"items","entityId":entity,"requestId":id()?,"expectedRevision":1,"values":{"rank":11}}))?)?;
    query(json!(11), false)?;
    let get = reader.execute(
        "data.get",
        &encode(&json!({"typeKey":"items","entityId":entity,"withHeads":true}))?,
    )?;
    reader.execute("data.patch",&encode(&json!({"typeKey":"items","entityId":entity,"requestId":id()?,"values":{"rank":9},"readHeads":get["readHeads"]}))?)?;
    query(json!(9), false)?;
    for (op, rev) in [("data.delete", 3), ("data.restore", 4)] {
        reader.execute(op,&encode(&json!({"typeKey":"items","entityId":entity,"expectedRevision":rev,"requestId":id()?}))?)?;
        query(json!(9), rev == 3)?;
    }
    let request = encode(
        &json!({"requestId":id()?,"mutations":[{"operation":"update","entityId":entity,"expectedRevision":5,"typeKey":"items","values":{"rank":10}},{"operation":"create","typeKey":"items","entityId":id()?,"expectedRevision":0,"values":{"rank":12}}]}),
    )?;
    reader.execute("data.commit", &request)?;
    query(json!(10), false)?;
    reader.execute("data.commit", &request)?;
    query(json!(10), false)?;
    let apply = |commit: bool, rev: i64, rank: i64| -> Result<()> {
        let stores = root.inner.lock().unwrap();
        let tx = stores.db[1].unchecked_transaction()?;
        let mut image =
            Stores::migration_record(&tx, "notes", &json!({"entityId":entity,"typeKey":"items"}))?;
        image["revision"] = json!(rev);
        image["rank"] = json!(rank);
        let mut projection = json!({"deleted":false,"fields":{}});
        for (name, value) in image.as_object().ok_or(BAD)? {
            projection["fields"][name] = json!({"value":value});
        }
        for _ in 0..2 {
            apply_replica(&tx, &mut None, "notes", "items", &entity, &projection)?;
        }
        if commit {
            tx.commit()?
        } else {
            tx.rollback()?
        }
        Ok(())
    };
    apply(false, 7, 3)?;
    query(json!(10), false)?;
    apply(true, 7, 3)?;
    query(json!(3), false)?;
    apply(true, 8, -5)?;
    let archive = parent.path().join("gap.reeflat-backup");
    root.create_backup(&archive)?;
    let target = parent.path().join("recovered");
    drop(root);
    restore_backup(&archive, &target, secrets.as_ref())?;
    let restored = Root::open(&target, Intent::Resume { expected: "" }, secrets.clone())?;
    let reader = restored.record_session("notes", &installation, true, true, &authority)?;
    let search = encode(
        &json!({"typeKey":"items","orderBy":"rank","filters":[{"field":"rank","op":"eq","value":-5}]}),
    )?;
    let result = reader.record_page(&search)?;
    assert_eq!(result["items"][0]["itemId"], entity);
    assert!(PAGE.take().indexed);
    restored.inner.lock().unwrap().db[2]
        .execute("DELETE FROM record_index_rows WHERE entity_id=?", [&entity])?;
    drop(restored);
    let reopened = Root::open(&target, Intent::Resume { expected: "" }, secrets)?;
    let reader = reopened.record_session("notes", &installation, true, true, &authority)?;
    assert_eq!(reader.record_page(&search)?["items"], result["items"]);
    assert!(PAGE.take().indexed);
    Ok(())
}
#[test]
fn fixed_index_text_time_and_null_seek() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let mut authority = ranked();
    authority
        .0
        .push(json!({"collection":"items","field":"title","direction":"desc"}));
    root.declare_records("notes",&encode(&json!({"format":1,"types":[{"key":"items","idKey":"itemId","fields":{"rank":{"type":"timestamp","nullable":true},"title":{"type":"text","nullable":false,"minLength":1,"maxLength":64}}}]}))?)?;
    let installation = id()?;
    let reader = root.record_session("notes", &installation, true, true, &authority)?;
    let plain = Reader(vec![]);
    let legacy = root.record_session("notes", &installation, true, true, &plain)?;
    for (n, name) in ["Z", "甲", "乙", "Alpha", "alpha"].iter().enumerate() {
        reader.execute("data.create",&encode(&json!({"entityId":id()?,"requestId":id()?,"typeKey":"items","values":{"title":name,"rank":if n<2{None}else{Some(stamp(n as i64)?)}}}))?)?;
    }
    for order in ["title", "rank"] {
        for descending in [true, false] {
            let mut query =
                json!({"typeKey":"items","limit":1,"orderBy":order,"descending":descending});
            for n in 0..5 {
                let request = encode(&query)?;
                let page = reader.execute("data.list", &request)?;
                assert!(PAGE.take().indexed);
                assert_eq!(page, legacy.execute("data.list", &request)?);
                assert_eq!(page["nextCursor"].is_null(), n == 4);
                query["cursor"] = page["nextCursor"].clone()
            }
        }
    }
    Ok(())
}

#[test]
fn fixed_index_progress_under_unrelated_writes() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    declare_items(&root)?;
    seed(&root, 10000)?;
    let authority = ranked();
    let installation = id()?;
    let reader = root.record_session("notes", &installation, true, true, &authority)?;
    let writer = root.record_session("ledger", &id()?, true, true, &authority)?;
    let done = std::sync::atomic::AtomicBool::new(false);
    let barrier = std::sync::Barrier::new(2);
    let mut request = json!({"typeKey":"items","orderBy":"rank","limit":64});
    let (result, writes) = std::thread::scope(|scope| -> Result<_> {
        let worker=scope.spawn(||->Result<usize>{
            barrier.wait();
            let mut written=0;
            while !done.load(std::sync::atomic::Ordering::Acquire) && written<100{
                writer.execute("data.create",&encode(&json!({"requestId":id()?,"entityId":id()?,"typeKey":"entries","values":{"name":"entry"}}))?)?;
                written+=1;
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(written)
        });
        barrier.wait();
        let first = reader.record_page(&encode(&request)?);
        done.store(true, std::sync::atomic::Ordering::Release);
        Ok((first?, worker.join().unwrap()?))
    })?;
    assert!(writes > 0 && PAGE.take().indexed);
    println!("independent commits during 10000 row build: {writes}");
    request["cursor"] = result["nextCursor"].clone();
    let second = reader.record_page(&encode(&request)?)?;
    assert_ne!(result["items"], second["items"]);
    assert!(PAGE.take().indexed);
    Ok(())
}
#[test]
fn oversized_item_never_returns_a_stalled_page() -> Result<()> {
    let (_parent, _secrets, root) = create()?;
    let authority = Reader(vec![]);
    let reader = root.record_session("notes", &id()?, true, true, &authority)?;
    let entity = id()?;
    for i in 0..4 {
        let mut command =
            json!({"entityId":entity,"typeKey":"items","requestId":id()?,"values":{}});
        for k in 0..8 {
            command["values"][format!("field{i}{k}{}", "x".repeat(120))] = json!("a".repeat(365));
        }
        let op = if i == 0 {
            "data.create"
        } else {
            command["expectedRevision"] = json!(i);
            "data.update"
        };
        reader.execute(op, &encode(&command)?)?;
    }
    let query = br#"{"typeKey":"items","limit":1}"#;
    assert_eq!(reader.record_page(query), Err(LIMIT));
    assert_eq!(reader.execute("data.list", query), Err(LIMIT));
    Ok(())
}
