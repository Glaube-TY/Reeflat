use super::*;
use crate::workspace::tests::create;

struct Writer;
impl Authority for Writer {
    fn current(&self) -> bool {
        true
    }
}
fn run(session: &Session<'_>, method: &str, v: Value) -> Result<Value> {
    session.execute(&format!("data.import.{method}"), &encode(&v)?)
}
fn begin(session: &Session<'_>, key: &str, chunk: &str, next: &str) -> Result<Value> {
    run(
        session,
        "start",
        json!({"jobId":key,"sourceHash":chunk_hash(chunk,next)?,"typeKey":"items"}),
    )
}
fn page(session: &Session<'_>) -> Result<Value> {
    session.execute("data.list", br#"{"typeKey":"items","limit":64}"#)
}
#[test]
fn import_terminal_receipts_do_not_charge_active_slots() -> Result<()> {
    let (_dir, _secrets, root) = create()?;
    let session = root.record_session("importer", &id()?, true, true, &Writer)?;
    let chunk = r#"[{"title":"已完成"}]"#;
    let mut archived = Vec::new();
    for index in 0..34 {
        let key = id()?;
        begin(&session, &key, chunk, "")?;
        let receipt = if index % 2 == 0 {
            run(
                &session,
                "advance",
                json!({"jobId":key,"offset":0,"chunk":chunk,"nextHash":""}),
            )?
        } else {
            run(&session, "cancel", json!({"jobId":key}))?
        };
        assert_eq!(
            receipt["state"],
            if index % 2 == 0 {
                "completed"
            } else {
                "cancelled"
            }
        );
        archived.push((key, receipt));
    }
    for _ in 0..16 {
        begin(&session, &id()?, chunk, "")?;
    }
    assert_eq!(begin(&session, &id()?, chunk, ""), Err(LIMIT));
    for (key, receipt) in archived {
        assert_eq!(begin(&session, &key, chunk, "")?, receipt);
        assert_eq!(run(&session, "status", json!({"jobId":key}))?, receipt);
        run(&session, "clear", json!({"jobId":key}))?;
        assert_eq!(run(&session, "status", json!({"jobId":key})), Err(MISS));
    }
    assert_eq!(page(&session)?["totalCount"], 17);
    println!("IMPORT completed=17 cancelled=17 active=16 readback=34 duplicates=0");
    Ok(())
}
#[test]
fn resume_batch_boundaries() -> Result<()> {
    for fault in ["prepared", "intent", "committed", "projected", "advanced"] {
        let (dir, secrets, root) = create()?;
        let installation = id()?;
        let key = id()?;
        let space = root.generation().space_id;
        let first = r#"[{"title":"甲"},{"title":"乙"}]"#;
        let last = r#"[{"title":"丙"}]"#;
        let next = chunk_hash(last, "")?;
        let request = json!({"jobId":key,"offset":0,"chunk":first,"nextHash":next});
        {
            let mut session =
                root.record_session("importer", &installation, true, true, &Writer)?;
            assert_eq!(begin(&session, &key, first, &next)?["state"], "ready");
            session.interrupt = Some(fault);
            assert_eq!(run(&session, "advance", request.clone()), Err(UNKNOWN));
        }
        drop(root);
        let root = Root::open(
            &dir.path().join("active"),
            Intent::Resume { expected: &space },
            secrets,
        )?;
        let session = root.record_session("importer", &installation, true, true, &Writer)?;
        let info = run(&session, "status", json!({"jobId":key}))?;
        if info["offset"] == 0 {
            assert_eq!(info["state"], "paused");
            assert_eq!(run(&session, "advance", request.clone())?["offset"], 2);
        } else {
            assert_eq!(info["offset"], 2)
        }
        assert_eq!(run(&session, "advance", request), Err(CONFLICT));
        let mut tail = json!({"jobId":key,"offset":2,"chunk":first,"nextHash":""});
        assert_eq!(run(&session, "advance", tail.clone()), Err(CHANGED));
        tail["chunk"] = json!(last);
        let mut interrupted =
            root.record_session("importer", &installation, true, true, &Writer)?;
        interrupted.interrupt = Some("advanced");
        assert_eq!(run(&interrupted, "advance", tail), Err(UNKNOWN));
        let done = run(&session, "resume", json!({"jobId":key}))?;
        assert_eq!(done["state"], "completed");
        assert_eq!(done["offset"], 3);
        let rows = page(&session)?;
        assert_eq!(rows["totalCount"], 3);
        let titles = rows["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| string(r, "title"))
            .collect::<BTreeSet<_>>();
        assert_eq!(titles, BTreeSet::from(["甲", "乙", "丙"]));
        assert_eq!(session.execute("data.pending", b"null")?, json!([]));
        println!("RECOVERY boundary={fault} rows=3 unique=3 slots=0 changed_source=rejected");
    }
    Ok(())
}
#[test]
fn failed_batch_and_cancel_preserve_committed_prefix() -> Result<()> {
    let (_dir, _secrets, root) = create()?;
    let mut session = root.record_session("importer", &id()?, true, true, &Writer)?;
    let key = id()?;
    let start = r#"[{"title":"第一页"}]"#;
    let tail = body(&json!([{"title":"x".repeat(6000)}]))?;
    let next = chunk_hash(&tail, "")?;
    begin(&session, &key, start, &next)?;
    run(
        &session,
        "advance",
        json!({"jobId":key,"offset":0,"chunk":start,"nextHash":next}),
    )?;
    let args = json!({"jobId":key,"offset":1,"chunk":tail,"nextHash":""});
    let job = json!({"jobId":key});
    let set_limit = |limit: i64| -> Result<i64> {
        let stores = root.inner.lock().unwrap();
        let db = &stores.db[1];
        let pages: i64 = db.query_row("PRAGMA page_count", [], |r| r.get(0))?;
        Ok(db.query_row(
            &format!(
                "PRAGMA max_page_count={}",
                if limit == 0 { pages } else { limit }
            ),
            [],
            |r| r.get(0),
        )?)
    };
    set_limit(0)?;
    let result = run(&session, "advance", args.clone())?;
    set_limit(2147483646)?;
    assert_eq!(result["state"], "paused");
    assert_eq!(result["error"], "insufficient_storage");
    assert_eq!(page(&session)?["totalCount"], 1);
    assert_eq!(run(&session, "clear", job.clone()), Err(CONFLICT));
    session.interrupt = Some("intent");
    assert_eq!(run(&session, "advance", args.clone()), Err(UNKNOWN));
    session.interrupt = None;
    let cancelled = run(&session, "cancel", job.clone())?;
    assert_eq!(cancelled["state"], "cancelled");
    assert_eq!(cancelled["offset"], 1);
    assert_eq!(run(&session, "advance", args), Err(CONFLICT));
    assert_eq!(session.execute("data.pending", b"null")?, json!([]));
    assert_eq!(page(&session)?["totalCount"], 1);
    run(&session, "clear", job.clone())?;
    assert_eq!(run(&session, "status", job), Err(MISS));
    println!("STORAGE sqlite_full=paused cancelled=true prefix=1 slots=0 cleared=true");
    Ok(())
}
