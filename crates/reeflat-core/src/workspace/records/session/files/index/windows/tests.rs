use super::*;
use crate::workspace::tests::create;
use rusqlite::StatementStatus;

struct Reader;
impl Authority for Reader {
    fn current(&self) -> bool {
        true
    }
}

fn uid(number: i64) -> String {
    format!("01812345-0000-7000-8000-{number:012x}")
}

fn add(
    owner: &Session<'_>,
    stores: &Stores,
    number: i64,
    at: i64,
    name: String,
    mime: &str,
    content: &[u8],
) -> Result<()> {
    let file = uid(number);
    let c = Control {
        file: file.clone(),
        version: id()?,
        object: id()?,
        request: id()?,
        module_key: owner.module.clone(),
        extension: "json".to_owned(),
        expected_state: None,
        expected_revision: 0,
        content_deleted: false,
        size: content.len() as u64,
        content_hash: digest(content),
        mime: Some(mime.to_owned()),
        relative_path: name,
    };
    c.verify()?;
    let db = &stores.db[1];
    db.prepare_cached("INSERT INTO file_objects VALUES(?,?,?,?,?,?,?,NULL)")?
        .execute(params![
            c.object,
            c.content_hash,
            c.relative_object(),
            c.size,
            c.mime,
            at,
            at
        ])?;
    db.prepare_cached("INSERT INTO managed_files VALUES(1,?,?,NULL,?,?,?,?)")?
        .execute(params![
            at,
            at,
            file,
            c.module_key,
            c.extension,
            c.relative_path
        ])?;
    db.prepare_cached(
        "INSERT INTO managed_file_versions VALUES(1,?,?,NULL,?,?,?,NULL,?,?,NULL,0)",
    )?
    .execute(params![
        at,
        at,
        c.version,
        file,
        c.object,
        c.request,
        digest(canonical(&c.value())?)
    ])?;
    db.prepare_cached("INSERT INTO file_payloads VALUES(?,?)")?
        .execute(params![c.object, content])?;
    Ok(())
}

fn collect(owner: &Session<'_>, op: &str, mut query: Value) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    loop {
        let page = owner.execute(op, &encode(&query)?)?;
        if page["loading"] == true {
            assert!(page["items"].as_array().is_some_and(Vec::is_empty));
            assert!(!page["nextCursor"].is_null());
        }
        rows.extend(page["items"].as_array().unwrap().iter().cloned());
        if page["nextCursor"].is_null() {
            break;
        }
        assert_ne!(page["nextCursor"], query["cursor"]);
        query["cursor"] = page["nextCursor"].clone();
    }
    Ok(rows)
}

fn index(owner: &Session<'_>, filter: &Value) -> Result<(usize, i64)> {
    let mut passes = 0;
    let mut request = json!({"filter":filter});
    loop {
        passes += 1;
        let progress = owner.execute("files.index.rebuild", &encode(&request)?)?;
        if progress["complete"] == true {
            return Ok((passes, number(&progress, "indexed")));
        }
        assert!(passes < 2000);
        assert!(progress["nextCursor"].is_string());
        assert_ne!(progress["nextCursor"], request["cursor"]);
        request["cursor"] = progress["nextCursor"].clone();
    }
}

fn ids_of(rows: &[Value]) -> Vec<String> {
    rows.iter()
        .map(|row| string(row, "fileId").to_owned())
        .collect()
}

fn query_plan(root: &Root, kind: &str) -> Result<()> {
    let stores = root.inner.lock().unwrap();
    let db = &stores.db[2];
    let scope: String = db.query_row(
        "SELECT collection FROM record_index_rows WHERE collection GLOB ? LIMIT 1",
        [format!("file-view/{kind}/*")],
        |r| r.get(0),
    )?;
    let sql = "SELECT number_key,entity_id FROM record_index_rows INDEXED BY record_number_order WHERE collection=? AND field_id=? AND deleted=0 AND (number_key,entity_id)<(?,?) AND number_key>=? ORDER BY number_key DESC,entity_id DESC LIMIT ?";
    let args = params![scope, "order", i64::MAX, "~", 0, 7];
    let plan: String = db.query_row(&format!("EXPLAIN QUERY PLAN {sql}"), args, |r| r.get(3))?;
    assert!(
        plan.contains("SEARCH") && plan.contains("record_number_order"),
        "{plan}"
    );
    let mut stmt = db.prepare(sql)?;
    let count = stmt
        .query_map(args, |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .len();
    assert!(count <= 7);
    let scan = stmt.get_status(StatementStatus::FullscanStep);
    let sort = stmt.get_status(StatementStatus::Sort);
    assert_eq!((scan, sort), (0, 0));
    eprintln!(
        "DOCUMENT_PLAN {}",
        json!({"kind":kind,"plan":plan,"fullscan":scan,"sort":sort,"steps":stmt.get_status(StatementStatus::VmStep),"candidates":count})
    );
    Ok(())
}

#[test]
fn document_windows_timeline_month_and_literal_truth() -> Result<()> {
    let (_dir, _proof, root) = create()?;
    let owner = root.record_session("logbook", &id()?, true, true, &Reader)?;
    let mut truth = vec![];
    let mut expected = vec![];
    let mut previous = 0;
    let text_filter = json!({"mimes":["text/example"],"text":"body"});
    let fields =
        json!({"fields":["day","minutes","mood","body"],"mimes":["text/example"],"modulus":10000});
    let request = json!({"pathPrefix":"entries","filter":fields,"limit":6});
    for count in [0, 1, 5, 6, 7, 1000, 10000] {
        {
            let stores = root.inner.lock().unwrap();
            let tx = stores.db[1].unchecked_transaction()?;
            for n in previous..count {
                let day = 20240301 + n % 31;
                let minutes = n % 14;
                let text = if n % 13 == 0 {
                    "\n海岸\"\\🌊Very"
                } else {
                    "深蓝"
                };
                let entry = json!({"day":day,"minutes":minutes,"mood":if n%2==0{"blue"}else{"quiet"},"body":text});
                add(
                    &owner,
                    &stores,
                    n,
                    n,
                    format!("entries/{n:07}.json"),
                    "text/example",
                    &encode(&entry)?,
                )?;
                truth.push((day, minutes, uid(n)));
                if text.contains('海') {
                    expected.push(uid(n));
                }
            }
            tx.commit()?;
        }
        previous = count;
        truth.sort_by(|left, right| right.cmp(left));
        let all = collect(&owner, "files.list", request.clone())?;
        let wanted = truth.iter().map(|v| v.2.clone()).collect::<Vec<_>>();
        assert_eq!(ids_of(&all), wanted);
        let mut daily = request.clone();
        daily["filter"]["from"] = json!(20240303);
        daily["filter"]["through"] = json!(20240303);
        let single = collect(&owner, "files.list", daily)?;
        assert_eq!(
            ids_of(&single),
            truth
                .iter()
                .filter(|v| v.0 == 20240303)
                .map(|v| v.2.clone())
                .collect::<Vec<_>>()
        );
        let mut month = request.clone();
        month["filter"]["grouped"] = true.into();
        month["filter"]["from"] = json!(20240301);
        month["filter"]["through"] = json!(20240331);
        month["filter"]["samples"] = json!(2);
        let summary = owner.execute("files.list", &encode(&month)?)?;
        let groups = summary["groups"].as_array().unwrap();
        for group in groups {
            let total = group[1]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v[1].as_i64().unwrap())
                .sum::<i64>();
            assert_eq!(
                total,
                truth.iter().filter(|v| group[0] == v.0).count() as i64
            );
        }
        assert_eq!(groups.len(), (count as usize).min(31));
        let samples = summary["samples"].as_array().unwrap().len();
        assert!(samples <= 62 && encode(&summary)?.len() < 16384);
        let (passes, indexed) = index(&owner, &text_filter)?;
        assert_eq!(indexed, count);
        let lexical = |query: &str| {
            collect(
                &owner,
                "files.search",
                json!({"query":query,"literal":true,"limit":5,"filter":text_filter}),
            )
        };
        let hits = lexical("海")?;
        assert_eq!(
            ids_of(&hits),
            expected.iter().rev().cloned().collect::<Vec<_>>()
        );
        assert_eq!(ids_of(&lexical("岸\"\\🌊very")?), ids_of(&hits));
        assert!(lexical("mood")?.is_empty());
        eprintln!(
            "DOCUMENT_WINDOWS {}",
            json!({"rows":count,"days":groups.len(),"samples":samples,"timeline":all.len(),"exactDay":single.len(),"indexPasses":passes,"literalHits":hits.len(),"truth":true})
        );
    }
    query_plan(&root, "number")?;
    query_plan(&root, "content")?;
    let page = owner.execute("files.list", &encode(&request)?)?;
    let mut stale = request;
    stale["cursor"] = page["nextCursor"].clone();
    stale["filter"]["facet"] = json!("blue");
    assert_eq!(owner.execute("files.list", &encode(&stale)?), Err(CONFLICT));
    let before = root.inner.lock().unwrap().db[2].total_changes();
    let _ = index(&owner, &text_filter)?;
    assert_eq!(root.inner.lock().unwrap().db[2].total_changes(), before);
    Ok(())
}

#[test]
fn branch_created_window_tie_truth() -> Result<()> {
    let (_dir, _proof, root) = create()?;
    let owner = root.record_session("library", &id()?, true, true, &Reader)?;
    let mut expected = vec![];
    let mut titles = std::collections::HashMap::new();
    let second = 1_700_000_000;
    for (n, title) in [
        "Before", "札", "夜", "🌊", "A", "A", "Z", "a", "海上", "海", "海", "中", "\u{e000}", "🚢",
        "A", "First", "After",
    ]
    .into_iter()
    .enumerate()
    {
        let file = uid(n as i64);
        let at = second
            + match n {
                0 => -1,
                15 => 1,
                16 => 2,
                _ => 0,
            };
        add(
            &owner,
            &root.inner.lock().unwrap(),
            n as i64,
            at,
            format!("books/{file}.json"),
            "text/example",
            b"{}",
        )?;
        if at >= second && at < second + 2 {
            expected.push((at, title.encode_utf16().collect::<Vec<_>>(), file.clone()));
        }
        titles.insert(file, title);
    }
    expected.sort_unstable();
    let mut plan = json!({"parentId":"","limit":4,"mime":"text/example","fileExtension":"json","filter":{"kind":"created","mime":"text/example","createdFrom":stamp(second)?,"createdUntil":stamp(second+2)?}});
    let mut seen = vec![];
    let mut gaps = 0;
    let mut turns = 0;
    let mut first = None;
    loop {
        let page = owner.execute("files.index.branch", &encode(&plan)?)?;
        turns += 1;
        assert!(turns <= 12);
        let mut missing = page["missing"].as_array().unwrap().clone();
        if !missing.is_empty() {
            assert!(missing.len() <= 5);
            gaps += missing.len();
            for row in &mut missing {
                row["title"] = json!(titles[string(row, "fileId")]);
                row["tags"] = json!([]);
                row["branch"] = json!({"parentId":"","updated":stamp(second)?});
            }
            owner.execute("files.index.displays", &encode(&json!({"items":missing}))?)?;
        }
        let rows = page["items"].as_array().unwrap();
        assert!(rows.len() <= 4);
        for row in rows {
            seen.push(string(row, "fileId").to_owned());
        }
        if page["nextCursor"].is_null() {
            break;
        }
        assert_ne!(page["nextCursor"], plan["cursor"]);
        plan["cursor"] = page["nextCursor"].clone();
        if !rows.is_empty() {
            first.get_or_insert(plan.clone());
        }
    }
    assert_eq!(gaps, expected.len());
    assert_eq!(seen, expected.into_iter().map(|v| v.2).collect::<Vec<_>>());
    let mut stale = first.unwrap();
    stale["filter"]["createdUntil"] = json!(stamp(second + 1)?);
    assert_eq!(
        owner.execute("files.index.branch", &encode(&stale)?),
        Err(CONFLICT)
    );
    println!(
        "BRANCH_CREATED tie=14 matches={} hydrated={gaps} pages={turns} limit=4 signed=true utf16=true",
        seen.len()
    );
    Ok(())
}

#[test]
fn document_windows_references_filter_and_conflicts() -> Result<()> {
    let (_dir, _proof, root) = create()?;
    let owner = root.record_session("citations", &id()?, true, true, &Reader)?;
    let mut previous = 0;
    for count in [1000, 10000] {
        {
            let stores = root.inner.lock().unwrap();
            let tx = stores.db[1].unchecked_transaction()?;
            for n in previous..count {
                let target = uid(n);
                let link = n + 20000;
                let mime = if n % 2 == 0 {
                    "text/selected"
                } else {
                    "text/archived"
                };
                add(
                    &owner,
                    &stores,
                    n,
                    n / 7,
                    format!("objects/{target}.json"),
                    "text/input",
                    b"{}",
                )?;
                let body = json!({"title":if n==5||n==8{"Found 海"}else{"Wave"},"link":"example.org","serial":n});
                add(
                    &owner,
                    &stores,
                    link,
                    n / 3,
                    format!("pointers/{target}.json"),
                    mime,
                    &encode(&body)?,
                )?;
            }
            tx.commit()?;
        }
        previous = count;
        for parity in [0, 1] {
            let archived = parity == 1;
            let mut query = json!({"pathPrefix":"pointers","referenceMime":if archived{"text/archived"}else{"text/selected"},"fileMime":"text/input","fileExtension":"json","sortBy":if archived{"reference"}else{"created"},"sortOrder":"desc","filter":{"fields":["title","link"]}});
            query["filter"]["select"] = json!(["serial"]);
            let all = collect(&owner, "files.index.references", query.clone())?;
            let expected = (0..count)
                .rev()
                .filter(|n| n % 2 == parity)
                .map(uid)
                .collect::<Vec<_>>();
            assert_eq!(ids_of(&all), expected);
            query["filter"]["query"] = json!("FOUND 海");
            let matched = collect(&owner, "files.index.references", query.clone())?;
            let target = if archived { 5 } else { 8 };
            assert_eq!(ids_of(&matched), vec![uid(target)]);
            assert_eq!(matched[0]["reference"]["values"]["serial"], target);
            let link = uid(20000 + target);
            let before = root.inner.lock().unwrap().db[2].total_changes();
            root.inner.lock().unwrap().db[1]
                .execute("INSERT INTO file_conflicts VALUES(?)", [&link])?;
            let conflict = collect(&owner, "files.index.references", query.clone())?;
            assert_eq!(conflict[0]["reference"]["conflicted"], true);
            root.inner.lock().unwrap().db[1]
                .execute("DELETE FROM file_conflicts WHERE file_id=?", [link])?;
            assert_eq!(
                collect(&owner, "files.index.references", query)?[0]["reference"]["conflicted"],
                false
            );
            assert_eq!(root.inner.lock().unwrap().db[2].total_changes(), before);
            eprintln!(
                "REFERENCE_WINDOWS {}",
                json!({"rows":count,"archived":archived,"returned":all.len(),"beforeLimitHit":target,"independentConflict":true,"truth":true})
            );
        }
    }
    query_plan(&root, "references")
}

#[test]
fn document_windows_cross_block_resume_and_single_version_edit() -> Result<()> {
    let (_dir, _proof, root) = create()?;
    let owner = root.record_session("logbook", &id()?, true, true, &Reader)?;
    let filter = json!({"mimes":["text/example"],"text":"body"});
    let file = id()?;
    let mut text = "{\"day\":20240315,\"minutes\":88,\"mood\":null}\n".to_owned();
    text.push_str(&"x".repeat(65535 - text.len()));
    text.push_str("远航海岸🌊\\\"\n");
    text.push_str(&"y".repeat(1 << 20));
    let request = json!({"requestId":id()?,"fileId":file,"expectedRevision":0,"path":"entries/long.json","fileExtension":"json","mime":"text/example","totalBytes":text.len().to_string()});
    let stage = owner.stage_document(&request, text.as_bytes())?;
    owner.execute(
        "files.upload.commit",
        &encode(&json!({"requestId":stage["requestId"],"revision":stage["revision"]}))?,
    )?;
    let needle = json!({"literal":true,"query":"xx远航海岸🌊\\\"","filter":filter});
    let progress = owner.execute("files.index.rebuild", &encode(&json!({"filter":filter}))?)?;
    assert_eq!(progress["complete"], false);
    assert_eq!(
        owner.execute("files.search", &encode(&needle)?),
        Err(Error("plugin_index_not_ready"))
    );
    let (passes, indexed) = index(&owner, &filter)?;
    assert!(passes > 1);
    assert_eq!(indexed, 1);
    let hits = collect(&owner, "files.search", needle.clone())?;
    assert_eq!(ids_of(&hits), vec![file.clone()]);
    assert!(string(&hits[0], "snippet").contains(string(&needle, "query")));
    let before = root.inner.lock().unwrap().db[2].query_row(
        "SELECT count(*) FROM managed_file_search_fts WHERE file_id=?",
        [&file],
        |r| r.get::<_, i64>(0),
    )?;
    assert!(before > 1);
    let short = id()?;
    let mut write = json!({"requestId":id()?,"fileId":short,"expectedRevision":0,"path":"entries/short.json","fileExtension":"json","mime":"text/example","text":"{\"body\":\"春潮\"}"});
    owner.execute("files.write", &encode(&write)?)?;
    assert_eq!(index(&owner, &filter)?, (1, 2));
    let query = json!({"literal":true,"query":"春","filter":filter});
    assert_eq!(
        ids_of(&collect(&owner, "files.search", query.clone())?),
        vec![short.clone()]
    );
    let rows = || {
        root.inner.lock().unwrap().db[2].query_row(
            "SELECT group_concat(rowid) FROM managed_file_search_fts WHERE file_id=?",
            [&file],
            |r| r.get::<_, String>(0),
        )
    };
    let stable = rows()?;
    write["requestId"] = json!(id()?);
    write["expectedRevision"] = json!(1);
    write["text"] = json!("{\"body\":\"夏雨\"}");
    owner.execute("files.write", &encode(&write)?)?;
    assert_eq!(index(&owner, &filter)?, (1, 2));
    assert_eq!(stable, rows()?);
    assert!(collect(&owner, "files.search", query)?.is_empty());
    assert_eq!(
        ids_of(&collect(
            &owner,
            "files.search",
            json!({"literal":true,"query":"雨","filter":filter})
        )?),
        vec![short]
    );
    eprintln!(
        "DOCUMENT_EDIT {}",
        json!({"externalBytes":text.len(),"crossChunk":true,"firstInterrupted":true,"passes":passes,"unchangedChunks":before,"changed":1})
    );
    Ok(())
}
