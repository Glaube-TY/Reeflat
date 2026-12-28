use super::*;
use crate::workspace::tests::create;
use std::sync::atomic::{AtomicIsize, Ordering as Seq};
struct Search {
    declarations: Vec<Value>,
    calls: AtomicIsize,
}
impl Search {
    fn new() -> Self {
        Self {
            declarations: vec![json!({"collection":"items","fields":["title","body"]})],
            calls: AtomicIsize::new(1000000),
        }
    }
}
impl Authority for Search {
    fn current(&self) -> bool {
        self.calls.fetch_sub(1, Seq::SeqCst) > 0
    }
    fn record_search(&self) -> &[Value] {
        &self.declarations
    }
}
fn query(reader: &Session<'_>, term: &str) -> Result<Value> {
    reader.execute(
        "data.search",
        &encode(&json!({"typeKey":"items","query":term}))?,
    )
}
fn add(reader: &Session<'_>, title: &str, text: &str) -> Result<String> {
    let entity = id()?;
    reader.execute("data.create",&encode(&json!({"requestId":id()?,"typeKey":"items","entityId":entity,"values":{"title":title,"body":text}}))?)?;
    Ok(entity)
}
#[test]
fn search_gold_and_replay() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let scope = Search::new();
    let installation = id()?;
    let reader = root.record_session("notes", &installation, true, true, &scope)?;
    let mut ids = Vec::new();
    for (title, text) in [
        ("周末去图书馆", ""),
        ("今天看书", ""),
        ("书", "馆"),
        ("图 书馆", ""),
        ("ＲｅｅｆＬａｔ２０２６ 笔记", ""),
        ("Reef-Flat", ""),
        ("中文SQL99", ""),
        ("书柜", ""),
        ("OR *", ""),
        ("苏州园林", ""),
    ] {
        ids.push(add(&reader, title, text)?);
    }
    let mut count = 0;
    for (term, expected) in [
        ("书", vec![0, 1, 2, 3, 7]),
        ("书馆", vec![0, 3]),
        ("图书馆", vec![0]),
        ("reef", vec![4, 5]),
        ("flat", vec![5]),
        ("reef-Flat", vec![5]),
        ("中文sql", vec![6]),
        ("笔记", vec![4]),
        ("苏州", vec![9]),
        ("园林", vec![9]),
        ("OR *", vec![8]),
        ("无匹配", vec![]),
        ("\" OR * NOT (", vec![]),
    ] {
        let page = query(&reader, term)?;
        let mut found = page["items"]
            .as_array()
            .ok_or(BAD)?
            .iter()
            .map(|row| ids.iter().position(|id| row["entityId"] == *id).unwrap())
            .collect::<Vec<_>>();
        found.sort_unstable();
        assert_eq!(found, expected, "{term}");
        count += found.len();
    }
    println!(
        "SEARCH_GOLD {}",
        json!({"found":count,"expected":17,"extras":0,"missed":0})
    );
    let update = |revision: i64, title: &str, deleted: bool| -> Result<()> {
        let stores = root.inner.lock().unwrap();
        let tx = stores.db[1].unchecked_transaction()?;
        let mut image =
            Stores::migration_record(&tx, "notes", &json!({"entityId":ids[9],"typeKey":"items"}))?;
        image["revision"] = json!(revision);
        image["title"] = json!(title);
        let mut state = json!({"deleted":deleted,"fields":{}});
        for (name, value) in image.as_object().ok_or(BAD)? {
            state["fields"][name] = json!({"value":value});
        }
        apply_replica(&tx, &mut None, "notes", "items", &ids[9], &state)?;
        tx.commit()?;
        Ok(())
    };
    update(2, "南方新题", false)?;
    assert_eq!(query(&reader, "园林")?["items"], json!([]));
    assert_eq!(query(&reader, "新题")?["items"][0]["entityId"], ids[9]);
    update(3, "南方新题", true)?;
    assert_eq!(query(&reader, "新题")?["items"], json!([]));
    let missing = add(&reader, "恢复缺口", "")?;
    drop(root);
    let reopened = Root::open(
        &parent.path().join("active"),
        Intent::Resume { expected: "" },
        secrets,
    )?;
    let reader = reopened.record_session("notes", &installation, true, true, &scope)?;
    assert_eq!(query(&reader, "缺口")?["items"][0]["entityId"], missing);
    scope.calls.store(0, Seq::SeqCst);
    assert_eq!(query(&reader, "书"), Err(DENY));
    Ok(())
}

thread_local! {pub(super) static INDEX_WRITES:std::cell::Cell<(u64,u64)>=const{std::cell::Cell::new((0,0))};}
fn corpus(root: &Root, reader: &Session<'_>, size: i64) -> Result<usize> {
    let original = add(reader, "常见文字 Reef2026", "")?;
    let group = collection("notes", "items");
    let title = field("notes", "items", "title");
    let stores = root.inner.lock().unwrap();
    let tx = stores.db[1].unchecked_transaction()?;
    let sample = load_row(&tx, &group, &original)?.ok_or(BAD)?;
    let template = body(sample.cells.get(&title).ok_or(BAD)?)?;
    tx.execute("CREATE TEMP TABLE documents AS WITH RECURSIVE sequence(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM sequence WHERE n<?) SELECT printf('01822345-0000-7000-8000-%012x',n) AS entity, '常见文字 Reef2026 '||n||CASE WHEN n%1000=0 THEN ' 星河' ELSE '' END AS title FROM sequence",[size])?;
    tx.execute("INSERT INTO entity_ownerships SELECT entity,'module','notes','items',NULL,NULL FROM documents",[])?;
    tx.execute(
        "INSERT INTO sparse_ids SELECT entity,'record',?,?,entity FROM documents",
        params![source("notes"), group],
    )?;
    let mut bytes: usize = tx.query_row(
        "SELECT sum(length(cast(title as blob))) FROM documents",
        [],
        |r| r.get(0),
    )?;
    bytes += "常见文字 Reef2026".len();
    tx.execute("INSERT INTO sparse_records SELECT entity,?1,0,'',1,1,1,NULL,json_object(?2,json_set(?3,'$.Value.Scalar',json_quote(title)||'','$.Head',entity)) FROM documents",params![group,title,template])?;
    tx.execute("DROP TABLE documents", [])?;
    for (length, tail) in [(100000, "远海"), (500000, "落日")] {
        let text = format!("{}{tail}", "潮".repeat(length - 2));
        bytes += text.len();
        let entity = id()?;
        tx.execute(
            "INSERT INTO entity_ownerships VALUES(?,'module','notes','items',NULL,NULL)",
            [&entity],
        )?;
        tx.execute(
            "INSERT INTO sparse_ids VALUES(?,'record',?,?,?)",
            params![entity, source("notes"), group, created(&entity)],
        )?;
        tx.execute("INSERT INTO sparse_records VALUES(?1,?2,0,'',1,1,1,NULL,json_object(?3,json_set(?4,'$.Value.Scalar',?5,'$.Head',?1)))",params![entity,group,title,template,canonical(&json!(text))?])?;
    }
    tx.execute("UPDATE sparse_clock SET revision=revision+?", [size + 2])?;
    tx.commit()?;
    Ok(bytes)
}
#[test]
fn search_scale_cold_hot_recheck_and_resume() -> Result<()> {
    use std::time::Instant;
    for n in [10000, 100000] {
        let (_parent, _secrets, root) = create()?;
        let mut authority = Search::new();
        authority.declarations[0]["fields"] = json!(["title"]);
        let reader = root.record_session("notes", &id()?, true, true, &authority)?;
        let bytes = corpus(&root, &reader, n)?;
        let dir = {
            let stores = root.inner.lock().unwrap();
            stores.g.directory(&stores.path)
        };
        let allocated = || -> Result<i64> {
            Ok(root.inner.lock().unwrap().db[2].query_row(
                "SELECT page_count*page_size FROM pragma_page_count,pragma_page_size",
                [],
                |r| r.get(0),
            )?)
        };
        let wal = || {
            dir.join("index.sqlite-wal")
                .metadata()
                .map_or(0, |m| m.len())
        };
        let before = allocated()?;
        let previous = wal();
        if n == 10000 {
            authority.calls.store(5, Seq::SeqCst);
            assert_eq!(query(&reader, "星河"), Err(DENY));
            let stores = root.inner.lock().unwrap();
            assert!(
                stores.db[2]
                    .prepare(
                        "SELECT 1 FROM record_index_heads WHERE analyzer>0 AND status='building'"
                    )?
                    .exists([])?
            );
            authority.calls.store(1000000, Seq::SeqCst);
        }
        let start = Instant::now();
        let mut req = json!({"typeKey":"items","query":"星河","limit":64});
        let run = |request: &Value| reader.execute("data.search", &encode(request)?);
        let mut page = run(&req)?;
        let cold = start.elapsed();
        let (writes, batches) = INDEX_WRITES.take();
        let built = wal();
        let growth = allocated()? - before;
        let mut ids = Keys::new();
        let mut checked = 0;
        loop {
            checked += page["checked"].as_i64().ok_or(BAD)?;
            for record in page["items"].as_array().ok_or(BAD)? {
                assert!(ids.insert(string(record, "entityId").to_owned()))
            }
            if page["nextCursor"].is_null() {
                break;
            }
            req["cursor"] = page["nextCursor"].clone();
            page = run(&req)?;
        }
        let truth: Keys = (1..=n / 1000)
            .map(|i| format!("01822345-0000-7000-8000-{:012x}", i * 1000))
            .collect();
        assert_eq!(ids, truth);
        let mut timings = Vec::new();
        for _ in 0..24 {
            let start = Instant::now();
            let hot = query(&reader, "常")?;
            timings.push(start.elapsed().as_micros());
            assert_eq!(hot["status"], "more");
            assert_eq!(hot["checked"], 25);
        }
        timings.sort_unstable();
        let mut broad = json!({"typeKey":"items","query":"常 见"});
        let empty = run(&broad)?;
        assert_eq!(empty["status"], "budget");
        assert_eq!(empty["checked"], 256);
        assert_eq!(empty["items"], json!([]));
        broad["cursor"] = empty["nextCursor"].clone();
        assert_ne!(run(&broad)?["nextCursor"], broad["cursor"]);
        broad["query"] = json!("潮");
        assert!(run(&broad).is_err());
        for tail in ["远海", "落日"] {
            assert_eq!(
                query(&reader, tail)?["items"].as_array().ok_or(BAD)?.len(),
                1
            )
        }
        assert_eq!(wal(), built);
        println!(
            "SEARCH_SCALE {}",
            json!({"shortRows":n+1,"longChars":[100000,500000],"bytes":bytes,"indexBytes":growth,"ratio":growth as f64/bytes as f64,"walBefore":previous,"walAfter":built,"hotWalGrowth":0,"coldUs":cold.as_micros(),"hotP50Us":timings[11],"hotP95Us":timings[22],"hotMaxUs":timings[23],"expected":truth.len(),"found":ids.len(),"checked":checked,"falseHits":0,"writes":writes,"batches":batches,"cancelled":n==10000,"highFrequencyBudget":256})
        );
    }
    Ok(())
}
