use super::*;

fn all_pages(h: &Host, op: &str, mut request: Value) -> Result<Vec<Value>> {
    let mut items = Vec::new();
    let mut next = None;
    let mut previous = None;
    let mut ids = BTreeSet::new();
    loop {
        if let Some(cursor) = next.take() {
            request["cursor"] = cursor;
        }
        let page = call(h, op, request.clone())?;
        let rows = array(&page, "items");
        assert!(rows.len() <= 24);
        for row in rows {
            assert!(ids.insert(string(row, "id").to_owned()));
            assert!(row.get("credentialDigest").is_none() && row.get("messages").is_none());
        }
        if let Some(earlier) = previous.take() {
            let mut back = request.clone();
            back["cursor"] = page["previousCursor"].clone();
            assert_eq!(call(h, op, back)?["items"], earlier);
        }
        items.extend_from_slice(rows);
        if page["nextCursor"].is_null() {
            break;
        }
        next = Some(page["nextCursor"].clone());
        previous = Some(page["items"].clone());
    }
    Ok(items)
}

#[test]
fn agent_history_proof() -> Result<()> {
    let (_directory, h) = fixture("windows")?;
    let mut sessions = Vec::new();
    let mut folders = Vec::new();
    for i in 0..130 {
        let s = call(&h, "sessions.create", json!({}))?;
        let g = call(
            &h,
            "groups.create",
            json!({"name":format!("第{i}组"),"session":{"id":s["id"],"revision":0}}),
        )?;
        sessions.push(string(&s, "id").to_owned());
        folders.push(string(&g, "id").to_owned());
    }
    let sid = &sessions[0];
    let mid = id()?;
    h.providers.access(&h, &Context::default(), |s| {
        let mut session = s.session(sid)?;
        for i in 0..32 {
            let text = if i == 31 {
                "历史提示 Mixed"
            } else {
                "Earlier"
            };
            let key = if i == 31 { mid.clone() } else { id()? };
            s.save(
                &format!("message:{sid}:{i:016}"),
                &json!({"role":"user","id":key,"text":text}),
            )?;
        }
        session.message_count = 32;
        s.save(&format!("session:{sid}"), &session)
    })?;
    let query = json!({"window":true});
    let grouped = json!({"window":true,"grouped":true});
    let cursor = call(&h, "sessions.list", query.clone())?["nextCursor"].clone();
    let headers = all_pages(&h, "groups.list", query.clone())?;
    let ordered = all_pages(&h, "sessions.list", grouped.clone())?;
    assert_eq!(headers.len(), 130);
    assert_eq!(ordered.len(), 260);
    assert_eq!(all_pages(&h, "sessions.list", query)?.len(), 130);
    for pair in ordered.chunks_exact(2) {
        assert_eq!(pair[0]["id"], pair[1]["groupId"]);
        assert_eq!(pair[0]["count"], 1);
    }
    let folded = all_pages(
        &h,
        "sessions.list",
        json!({"window":true,"grouped":true,"folded":folders}),
    )?;
    assert_eq!(folded.len(), 130);
    let search = json!({"window":true,"query":"示 mixed"});
    let found = call(&h, "sessions.search", search.clone())?;
    assert_eq!(array(&found, "items").len(), 1);
    assert_eq!(found["items"][0]["id"], *sid);
    let changed = call(
        &h,
        "sessions.change",
        json!({"id":sid,"revision":1,"pinned":true,"title":"新标题","archived":true}),
    )?;
    assert_eq!(changed["revision"], 2);
    assert_eq!(
        call(&h, "sessions.list", json!({"cursor":cursor,"window":true})),
        Err(CONFLICT)
    );
    assert!(array(&call(&h, "sessions.search", search)?, "items").is_empty());
    let archive = call(
        &h,
        "sessions.search",
        json!({"window":true,"archived":true,"query":"新"}),
    )?;
    assert_eq!(archive["items"][0]["pinned"], true);
    let branch = id()?;
    let fork = |revision| {
        call(
            &h,
            "sessions.fork",
            json!({"id":sid,"revision":revision,"messageId":mid,"branchId":branch}),
        )
    };
    assert_eq!(fork(1), Err(CONFLICT));
    let created = fork(2)?;
    assert_eq!(created["messageCount"], 31);
    assert_eq!(created, fork(2)?);
    assert_eq!(
        call(&h, "draft.read", json!({"id":branch}))?["text"],
        "历史提示 Mixed"
    );
    println!(
        "F2_AI_HISTORY {}",
        json!({"sessions":sessions.len(),"groups":headers.len(),"groupedRows":ordered.len(),"foldedRows":folded.len(),"window":24,"branchCount":created["messageCount"],"stale":"conflict","fts":array(&found,"items").len()})
    );
    Ok(())
}

#[test]
fn agent_memory_proof() -> Result<()> {
    let (_directory, h) = fixture("windows")?;
    let original = format!("{} 专属山谷", "蓝色的海".repeat(1000));
    let first = call(&h, "memory.save", json!({"text":original,"enabled":true}))?;
    for i in 1..50 {
        call(
            &h,
            "memory.save",
            json!({"text":format!("Later {i}"),"enabled":true}),
        )?;
    }
    let mut keys = BTreeSet::new();
    let mut request = json!({"window":true});
    let mut pages = 0;
    loop {
        let page = call(&h, "memory.list", request.clone())?;
        assert_eq!(page["total"], 50);
        let rows = array(&page, "items");
        assert!(rows.len() <= 8);
        pages += 1;
        for row in rows {
            assert!(keys.insert(string(row, "id").to_owned()));
            assert!(string(row, "text").len() <= 1024);
            if row["id"] == first["id"] {
                assert_eq!(row["hasOriginal"], true);
            }
        }
        if page["nextCursor"].is_null() {
            break;
        }
        request["cursor"] = page["nextCursor"].clone();
    }
    assert_eq!(keys.len(), 50);
    assert_eq!(pages, 7);
    let detail = |revision| {
        call(
            &h,
            "memory.list",
            json!({"id":first["id"],"revision":revision}),
        )
    };
    assert_eq!(detail(0), Err(CONFLICT));
    assert_eq!(detail(1)?["text"], original);
    let ctx = Context::default();
    h.providers.access(&h, &ctx, |s| {
        let sid = string(&first, "id");
        let stored = s.read::<Value>(&format!("memory:{sid}"))?.ok_or(BAD)?;
        assert!(string(&stored, "text").len() <= 1024);
        let hash = string(&stored, "originalDigest");
        assert_eq!(
            s.read::<String>(&format!("memory-body:{sid}:{hash}"))?
                .as_ref(),
            Some(&original)
        );
        Ok(())
    })?;
    let recalled = h.providers.recall(&h, &ctx, "山谷")?;
    assert_eq!(recalled.len(), 6);
    assert!(recalled[0].contains("专属山谷"));
    assert!(recalled.iter().all(|summary| summary.len() <= 1024));
    println!(
        "F2_AI_MEMORY {}",
        json!({"count":keys.len(),"pages":pages,"original":original.len(),"summary":recalled[0].len(),"recalled":recalled.len()})
    );
    Ok(())
}
