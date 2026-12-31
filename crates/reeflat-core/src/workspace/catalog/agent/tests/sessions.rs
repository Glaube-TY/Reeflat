use super::*;
use crate::workspace::catalog::tests::services::{view_call, with_services};

#[test]
fn external_metadata_and_group_rollback() -> Result<()> {
    let (_parent, h) = fixture("windows")?;
    let ctx = Context::default();
    let key = id()?;
    let message = id()?;
    h.providers.access(&h,&ctx,|s|{
        s.save(&format!("session:{key}"),&json!({"id":key,"external":true,"title":"Retained","credentialDigest":"protected","messages":[{"role":"user","id":message,"text":"Retained"}]}))?;
        let summaries:Vec<Value>=s.records("session:",128)?;
        assert!(summaries[0].get("messages").is_none()&&summaries[0].get("credentialDigest").is_none());
        Ok(())
    })?;
    assert_eq!(call(&h, "sessions.read", json!({"id":key})), Err(DENIED));
    assert_eq!(
        call(&h, "sessions.search", json!({"query":"Retained"}))?,
        json!([])
    );
    for (op, input) in [
        (
            "sessions.change",
            json!({"id":key,"revision":0,"archived":true}),
        ),
        (
            "sessions.fork",
            json!({"id":key,"messageId":message,"branchId":id()?}),
        ),
        ("draft.read", json!({"id":key})),
        (
            "groups.create",
            json!({"name":"Tide","session":{"id":key,"revision":0}}),
        ),
    ] {
        assert_eq!(call(&h, op, input), Err(DENIED))
    }
    let local = call(&h, "sessions.create", json!({}))?;
    assert_eq!(
        call(
            &h,
            "groups.create",
            json!({"name":"Tide","session":{"id":local["id"],"revision":1}})
        ),
        Err(CONFLICT)
    );
    assert_eq!(call(&h, "groups.list", json!({}))?, json!([]));
    Ok(())
}

#[test]
fn memory_device_cas_and_private_boundaries() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let secret = "界".repeat(6);
    call(
        &h,
        "models.save",
        json!({"baseUrl":"http://127.0.0.1:1/v1","name":"Fixture","proxyMode":"direct","modelId":"gpt-6-sol","apiKey":secret}),
    )?;
    for invalid in [secret + "!", String::new(), " ".into(), "a\0b".into()] {
        assert_eq!(
            call(
                &h,
                "memory.save",
                json!({"text":invalid,"enabled":true,"shared":true})
            ),
            Err(INVALID)
        );
    }
    let local = call(&h, "memory.save", json!({"text":"a","enabled":false}))?;
    let key = string(&local, "id");
    let files = h.platform_files()?;
    let setting = |v: &Value, state| files.memory_setting(key, v, state);
    let initial = setting(&Value::Null, None)?;
    assert!(initial["value"].is_null());
    assert!(files.memory_ids()?.is_empty());
    let name = format!("agent-memory-{key}");
    for (op, input) in [
        ("read", json!({"key":name,"defaultValue":null})),
        (
            "change",
            json!({"key":name,"value":true,"requestId":id()?,"state":initial["state"]}),
        ),
    ] {
        let result = h.api().invoke(
            &Context::default(),
            &format!("platform.settings.shared.{op}"),
            Some(&raw(&input)?),
        );
        assert_eq!(result.error.unwrap().code(), "forbidden")
    }
    assert!(files.shared_setting(&name, &Value::Null, None).is_err());
    let update = |revision, shared, state: &str| {
        call(
            &h,
            "memory.save",
            json!({"id":key,"text":"test","enabled":true,"revision":revision,"shared":shared,"sharedState":state}),
        )
    };
    let shared = update(1, true, "")?;
    assert_eq!(update(2, false, ""), Err(CONFLICT));
    assert_eq!(
        setting(&Value::Null, Some(string(&initial, "state"))),
        Err(CONFLICT)
    );
    let private = update(2, false, string(&shared, "sharedState"))?;
    assert_eq!(call(&h, "memory.list", json!({}))?, json!([private]));
    let withdrawn = setting(&Value::Null, None)?;
    assert!(withdrawn["value"].is_null());
    assert_ne!(initial["state"], withdrawn["state"]);
    assert_eq!(files.memory_ids()?.len(), 0);
    let active = update(3, true, "")?;
    assert_eq!(active["revision"], 4);
    let path = h
        .root
        .inner
        .lock()
        .unwrap()
        .path
        .join(format!("files/platform/settings/agent-memory/{key}.json"));
    let saved = fs::read(&path)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&saved)?["priorState"],
        withdrawn["state"]
    );
    fs::write(&path, "external")?;
    assert_eq!(
        setting(&Value::Null, Some(string(&active, "sharedState"))),
        Err(Error("external_change"))
    );
    assert_eq!(fs::read(&path)?, b"external");
    fs::write(&path, saved)?;
    call(
        &h,
        "memory.delete",
        json!({"id":key,"revision":4,"sharedState":active["sharedState"]}),
    )?;
    assert!(!path.exists());
    assert_eq!(call(&h, "memory.list", json!({}))?, json!([]));
    Ok(())
}

#[test]
fn paged_memory_enumeration_and_identity() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let files = h.platform_files()?;
    let mut keys = Vec::new();
    for i in 1..=141 {
        let key = id()?;
        let empty = files.memory_setting(&key, &Value::Null, None)?;
        files.memory_setting(
            &key,
            &json!({"format":1,"value":{"id":key,"text":"row","enabled":true,"revision":1}}),
            Some(string(&empty, "state")),
        )?;
        keys.push(key);
        if i == 21 || i == 140 {
            keys.sort();
            assert_eq!(files.memory_ids()?, keys)
        }
    }
    keys.sort();
    assert_eq!(files.memory_ids()?, keys);
    let (_second, other) = fixture("windows")?;
    let invalid = other.platform_files()?;
    let file = id()?;
    let path = format!("settings/agent-memory/{}.json", id()?);
    invalid.execute("files.write",&encode(&json!({"fileId":file,"path":path,"requestId":id()?,"expectedRevision":0,"fileExtension":"json","contentBase64":"e30="}))?)?;
    assert_eq!(invalid.memory_ids(), Err(BAD));
    Ok(())
}

#[test]
fn conversations_directory_and_results() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let api = h.api();
    let directory = api
        .discover(&Context::default())
        .into_iter()
        .filter(|d| d.operation_id.starts_with("platform.agent."))
        .collect::<Vec<_>>();
    assert_eq!(directory.len(), 40);
    assert_eq!(
        directory
            .iter()
            .filter(|d| d.domain_operation_key == "read")
            .count(),
        16
    );
    println!("Agent descriptors {}", json!(directory));
    for transport in ["http", "mcp", "view"] {
        let mut ctx = Context::default();
        if transport == "view" {
            ctx = ctx.with_view_query()
        } else {
            ctx.transport = transport.into()
        }
        assert!(
            !api.discover(&ctx)
                .iter()
                .any(|d| d.operation_id.starts_with("platform.agent."))
        );
        for d in &directory {
            assert!(
                api.invoke(&ctx, &d.operation_id, Some(&raw(&json!({}))?))
                    .error
                    .is_some()
            )
        }
    }
    let mut rows = Vec::new();
    let mut send = |op: &str, input: Value| {
        let reply = call(&h, op, input).unwrap_or_else(|e| json!({"error":e.0}));
        rows.push(json!({"op":op,"reply":reply}));
        reply
    };
    let session = send("sessions.create", json!({}));
    let sid = string(&session, "id");
    let group = send(
        "groups.create",
        json!({"name":"  Coast  ","session":{"id":sid,"revision":0}}),
    );
    let gid = string(&group, "id");
    send(
        "groups.update",
        json!({"id":gid,"name":"Tide","revision":0}),
    );
    send("groups.list", json!({}));
    send(
        "sessions.change",
        json!({"id":sid,"title":"  Sail  ","pinned":true,"revision":1}),
    );
    assert_eq!(
        send(
            "sessions.change",
            json!({"id":sid,"archived":true,"revision":1})
        )["error"],
        "conflict"
    );
    send("sessions.list", json!({}));
    send("sessions.search", json!({"query":"sAi"}));
    send("groups.delete", json!({"id":gid,"revision":1}));
    send("draft.read", json!({"id":sid}));
    send(
        "draft.save",
        json!({"sessionId":sid,"revision":0,"references":[],"text":"海"}),
    );
    let file = json!({"id":"01900000-0000-7000-8000-000000000001","name":"a.txt","mime":"text/plain","size":3});
    for (offset, body) in [
        (0, "YQ=="),
        (0, "YQ=="),
        (2, "Yw=="),
        (1, "YmM="),
        (1, "YmM="),
    ] {
        let result = send(
            "draft.attach",
            json!({"sessionId":sid,"revision":1,"attachment":file,"offset":offset,"contentBase64":body}),
        );
        if offset == 2 {
            assert_eq!(result["error"], "conflict")
        } else {
            assert_eq!(result["nextOffset"], if offset == 0 { 1 } else { 3 })
        }
    }
    send("draft.read", json!({"id":sid}));
    let local = send("memory.save", json!({"text":"  Sky  ","enabled":true}));
    let mid = string(&local, "id");
    let shared = send(
        "memory.save",
        json!({"id":mid,"text":"Sky","enabled":true,"revision":1,"shared":true}),
    );
    assert_eq!(send("memory.list", json!({})), json!([shared]));
    send(
        "memory.save",
        json!({"id":mid,"text":"Sea","enabled":false,"revision":2,"sharedState":shared["sharedState"]}),
    );
    assert_eq!(send("memory.delete", json!({"id":mid,"revision":3})), true);
    assert_eq!(send("memory.list", json!({})), json!([]));
    send(
        "references.search",
        json!({"pluginKey":"notes","query":"Tide"}),
    );
    send("references.search", json!({"pluginKey":"files","query":""}));
    let user = "01900000-0000-7000-8000-000000000002";
    let reply = "01900000-0000-7000-8000-000000000003";
    let branch = "01900000-0000-7000-8000-000000000004";
    let previous = json!({"id":reply,"role":"assistant","text":"Result","version":1});
    h.providers.access(&h,&Context::default(),|s|{
        s.save(&format!("session:{sid}"),&json!({"id":sid,"revision":3,"updatedAt":session["updatedAt"],"title":"Sail","pinned":true,"messages":[{"role":"user","id":user,"text":"Sea  breeze"},previous]}))?;
        s.save(&format!("reply-version:{sid}:{reply}:1"),&previous)
    })?;
    send("sessions.read", json!({"id":sid}));
    assert_eq!(
        send(
            "sessions.reply-version",
            json!({"sessionId":sid,"messageId":reply,"version":1})
        ),
        previous
    );
    assert_eq!(
        send(
            "sessions.fork",
            json!({"id":sid,"messageId":reply,"branchId":branch})
        )["title"],
        "Sea breeze"
    );
    assert_eq!(
        send("draft.read", json!({"id":branch}))["text"],
        "Sea  breeze"
    );
    send("sessions.delete", json!({"id":sid}));
    send("sessions.read", json!({"id":sid}));
    println!("Conversation results {}", json!(rows));
    assert_eq!(
        rows.iter()
            .filter(|r| r["reply"]["error"].is_string())
            .count(),
        5
    );
    Ok(())
}

#[test]
fn reference_sources_and_revocation() -> Result<()> {
    with_services(|h, api, notes, tasks| {
        let note = id()?;
        let task = id()?;
        let entry = id()?;
        let capsule = id()?;
        view_call(
            api,
            &notes,
            "notes/create",
            json!({"noteId":note,"requestId":id()?,"title":"Tide","body":"Tide","tags":[]}),
        )?;
        view_call(
            api,
            &tasks,
            "tasks/create",
            json!({"taskId":task,"requestId":id()?,"values":{"title":"Tide","statusKey":"open","priorityKey":null,"sortKey":1,"startAt":null,"dueAt":null}}),
        )?;
        for (key, op, input) in [
            (
                "journal",
                "save-entry",
                json!({"entryId":entry,"requestId":id()?,"revision":0,"versionId":null,"day":20260228,"minutes":0,"mood":"neutral","body":"Tide"}),
            ),
            (
                "capsules",
                "capture",
                json!({"capsuleId":capsule,"requestId":id()?,"materialId":id()?,"body":"Tide","source":"Field","sourceUrl":"","assetIds":[]}),
            ),
        ] {
            unpack(h.operation(
                &Context::default(),
                &h.binding(key)?,
                op,
                Some(&raw(&input)?),
            )?)?;
        }
        let search =
            |key: &str, q: &str| call(h, "references.search", json!({"pluginKey":key,"query":q}));
        for (key, entity) in [
            ("notes", note),
            ("tasks", task),
            ("capsules", capsule),
            ("journal", entry),
        ] {
            for q in ["", "Tide"] {
                let page = search(key, q)?;
                assert_eq!(
                    page["items"][0],
                    json!({"pluginKey":key,"entityId":entity,"title":"Tide"}),
                    "{key} {page}"
                );
                if key == "capsules" {
                    assert_eq!(page["nextCursor"], "archive:")
                }
            }
        }
        assert_eq!(search("capsules", "absent")?["items"], json!([]));
        assert_eq!(
            call(
                h,
                "references.search",
                json!({"pluginKey":"capsules","cursor":"archive:","query":""})
            )?,
            json!({"items":[]})
        );
        for invalid in [
            json!({"pluginKey":"tasks","query":"","indexCursor":"abc"}),
            json!({"pluginKey":"notes","query":"a","indexCursor":"a","cursor":"b"}),
            json!({"pluginKey":"journal","query":"","path":"secret"}),
        ] {
            assert_eq!(call(h, "references.search", invalid), Err(INVALID))
        }
        unpack(api.invoke(
            &Context::default(),
            "platform.plugins.enable",
            Some(&raw(
                &json!({"key":"journal","enabled":false,"revision":h.binding("journal")?.revision}),
            )?),
        ))?;
        assert_eq!(search("journal", ""), Err(DENIED));
        let access = h.setting("plugin-api-access")?;
        h.save("plugin-api-access",access.as_ref(),&json!({"enabled":true,"disabledOperations":[format!("{}/query",h.binding("tasks")?.installation)]}))?;
        assert_eq!(search("tasks", ""), Err(DENIED));
        assert!(search("notes", "").is_ok());
        Ok(())
    })
}

#[test]
fn retired_note_lease_preserves_assistant_draft() -> Result<()> {
    with_services(|host, api, original_view, _| {
        let note_id = id()?;
        let title = "Retained reference";
        let note = view_call(
            api,
            &original_view,
            "notes/create",
            json!({"noteId":note_id,"requestId":id()?,"title":title,"body":"Original note","tags":[]}),
        )?;
        let session = call(host, "sessions.create", json!({}))?;
        let read_draft = || call(host, "draft.read", json!({"id":session["id"]}));
        let reference = json!({"pluginKey":"notes","entityId":note_id,"title":title});
        call(
            host,
            "draft.save",
            json!({"sessionId":session["id"],"revision":0,"text":"Keep this draft","selection":{"providerId":id()?,"modelId":"local-fixture"},"references":[reference]}),
        )?;
        let draft = read_draft()?;
        assert_eq!(draft["text"], "Keep this draft");
        assert_eq!(draft["references"], json!([reference]));
        let original_note =
            view_call(api, &original_view, "notes/read", json!({"fileId":note_id}))?;
        assert_eq!(original_note["revision"], note["revision"]);
        let rejected_write = json!({"fileId":note_id,"requestId":id()?,"expectedRevision":note["revision"],"expectedVersionId":note["versionId"],"source":string(&note, "source").replace("Original note", "Abandoned edit")});
        let binding = host.binding("notes")?;
        let toggle = |enabled, revision| {
            unpack(api.invoke(
                &Context::default(),
                "platform.plugins.enable",
                Some(&raw(
                    &json!({"key":"notes","enabled":enabled,"revision":revision}),
                )?),
            ))
        };
        let disabled = toggle(false, json!(binding.revision))?;
        assert_eq!(
            view_call(api, &original_view, "notes/replace", rejected_write.clone()),
            Err(MISSING)
        );
        assert_eq!(read_draft()?, draft);
        let search = || {
            call(
                host,
                "references.search",
                json!({"pluginKey":"notes","query":""}),
            )
        };
        assert_eq!(search(), Err(DENIED));
        toggle(true, disabled["revision"].clone())?;
        let reopened = unpack(api.invoke(
            &Context::default(),
            "platform.views.open",
            Some(&raw(
                &json!({"mount":"mobilePrimary","pluginKey":"notes","viewKey":"main","dialogs":true}),
            )?),
        ))?;
        assert_ne!(reopened["surfaceId"], original_view["surfaceId"]);
        assert!(!binding.current());
        assert_eq!(
            view_call(api, &original_view, "notes/replace", rejected_write),
            Err(MISSING)
        );
        assert_eq!(
            view_call(api, &reopened, "notes/read", json!({"fileId":note_id}))?,
            original_note
        );
        assert_eq!(read_draft()?, draft);
        assert_eq!(search()?["items"], json!([reference]));
        Ok(())
    })
}

#[test]
fn picked_draft_attachment_streams_once_and_rechecks_revision() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let select = |size: usize| -> Result<Value> {
        let file = h
            .attachment_writer(Some(size as u64))?
            .import(&vec![b'x'; size][..])?;
        Ok(
            json!({"sessionId":"","revision":0,"offset":0,"attachment":{"id":id()?,"size":size,"mime":"text/plain","name":"report.txt"},"ticket":file["ticket"]}),
        )
    };
    let request = select(900_001)?;
    let mut ambiguous = request.clone();
    ambiguous["contentBase64"] = json!("YQ==");
    assert!(call(&h, "draft.attach", ambiguous).is_err());
    let reply = call(&h, "draft.attach", request.clone())?;
    assert_eq!(reply["nextOffset"], 900_001);
    assert_eq!(reply["draft"]["revision"], 1);
    assert_eq!(reply["draft"]["attachments"][0], request["attachment"]);
    assert_eq!(call(&h, "draft.attach", request), Err(DENIED));
    assert_eq!(call(&h, "draft.attach", select(12)?), Err(CONFLICT));
    Ok(())
}

#[test]
fn draft_chunks_names_images_and_limits() -> Result<()> {
    let prefix = "a".repeat(7999);
    assert_eq!(
        drafts::attachment_text(format!("{prefix}海").as_bytes())?,
        format!("{prefix}海")
    );
    assert_eq!(
        drafts::attachment_text(format!("{prefix}ab\0").as_bytes()),
        Err(INVALID)
    );
    assert_eq!(drafts::attachment_text(&[b'a'; 8001])?.len(), 8001);
    let (_dir, h) = fixture("windows")?;
    let attach = |file: &Value, revision: i64, offset: usize, bytes: &[u8]| {
        call(
            &h,
            "draft.attach",
            json!({"sessionId":"","revision":revision,"offset":offset,"attachment":file,"contentBase64":STANDARD.encode(bytes)}),
        )
    };
    let mut file = json!({"id":id()?,"size":1,"mime":"text/plain","name":"x"});
    for name in [
        ".",
        "..",
        "",
        " a",
        "a ",
        "a/b",
        "a:b",
        "a\\b",
        "a\t",
        "\u{85}",
        &"海".repeat(41),
    ] {
        file["name"] = json!(name);
        assert_eq!(attach(&file, 0, 0, b"x"), Err(INVALID));
    }
    file["name"] = json!("x");
    for bytes in [0, 1, 127, 255] {
        assert_eq!(attach(&file, 0, 0, &[bytes]), Err(INVALID))
    }
    for (mime, size) in [("text/plain", 0), ("application/json", 1)] {
        file["mime"] = json!(mime);
        file["size"] = json!(size);
        assert_eq!(attach(&file, 0, 0, b"x"), Err(INVALID));
    }
    file["mime"] = json!("image/png");
    let png = |width| -> Result<Vec<u8>> {
        let mut output = std::io::Cursor::new(Vec::new());
        image::GrayImage::new(width, 1)
            .write_to(&mut output, image::ImageFormat::Png)
            .map_err(|_| INVALID)?;
        Ok(output.into_inner())
    };
    for invalid in [png(4097)?, png(4096)?[..36].to_vec(), b"image".to_vec()] {
        file["size"] = json!(invalid.len());
        assert_eq!(attach(&file, 0, 0, &invalid), Err(INVALID))
    }
    let mut image = png(4096)?;
    image.resize(131072, 0);
    file["size"] = json!(image.len());
    assert_eq!(attach(&file, 0, 0, &image[..49153]), Err(INVALID));
    for (i, chunk) in image.chunks(8192).enumerate() {
        let progress = attach(&file, 0, i * 8192, chunk)?;
        assert_eq!(progress["nextOffset"], (i + 1) * 8192);
        assert!(progress["draft"].get("attachmentContents").is_none())
    }
    let mut text = json!({"id":id()?,"name":"a.md","mime":"text/markdown","size":32768});
    assert_eq!(attach(&text, 1, 0, b"a"), Ok(json!({"nextOffset":1})));
    let save = |revision, body: &str, refs: Value| {
        call(
            &h,
            "draft.save",
            json!({"sessionId":"","text":body,"references":refs,"revision":revision}),
        )
    };
    assert_eq!(save(1, "a\0b", json!([])), Err(INVALID));
    let reference = json!({"pluginKey":"journal","entityId":id()?,"title":"Day"});
    for refs in [
        json!([{"pluginKey":"../journal","entityId":id()?,"title":""}]),
        json!([{"pluginKey":"journal","entityId":"../a","title":""}]),
        json!([{"pluginKey":"journal","entityId":id()?,"title":"x".repeat(257)}]),
        json!(vec![reference.clone(); 6]),
    ] {
        assert_eq!(save(1, "", refs), Err(INVALID));
    }
    let body = "x".repeat(12000);
    let refs = json!([reference]);
    let saved = save(1, &body, refs.clone())?;
    assert_eq!(saved["revision"], 2);
    assert_eq!(save(1, &body, refs)?, saved);
    assert_eq!(save(1, "a", json!([])), Err(CONFLICT));
    for revision in 2..5 {
        text["id"] = json!(id()?);
        for index in 0..4 {
            let progress = attach(&text, revision, index * 8192, &[b'c'; 8192])?;
            assert_eq!(progress["nextOffset"], 8192 * (index + 1))
        }
    }
    text["id"] = json!(id()?);
    assert_eq!(attach(&text, 5, 0, b"d"), Ok(json!({"nextOffset":1})));
    Ok(())
}

#[test]
fn session_paging_branch_and_deletion_fences() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let key = id()?;
    let run = id()?;
    let version = id()?;
    let reference = json!({"pluginKey":"journal","entityId":id()?,"title":"Day"});
    let attachment = json!({"id":id()?,"name":"a.txt","size":1,"mime":"text/plain"});
    let prompt = id()?;
    let ctx = Context::default();
    h.providers.access(&h,&ctx,|s|{
        s.save(&format!("session:{key}"),&json!({"id":key,"title":"Tide","messageCount":32,"runId":run,"credentialDigest":"hidden","approvalMode":"full-access","messages":[]}))?;
        for index in 0..32{
            let message=match index{
                30=>json!({"id":prompt,"role":"user","text":"select","context":[reference],"attachments":[attachment],"attachmentContents":["YQ=="]}),
                31=>json!({"id":version,"role":"assistant","text":"Done"}),
                _=>json!({"id":id()?,"role":"assistant","text":format!("line {index}"),"runId":run,"version":2})
            };
            s.save(&format!("message:{key}:{index:016}"),&message)?;
        }
        s.save(&format!("context-marker:{key}:1"),&json!({"id":id()?,"before":20,"summary":"Summary"}))?;
        s.save(&format!("run:{run}"),&json!({"sessionId":key}))?;
        s.save(&format!("checkpoint:{run}:1"),&json!({}))?;
        s.save(&format!("reply-version:{key}:{version}:1"),&json!({"id":version,"role":"assistant","text":"Earlier"}))
    })?;
    let read = |before| call(&h, "sessions.read", json!({"id":key,"before":before}));
    let list = call(&h, "sessions.list", json!({}))?;
    assert!(list[0].get("credentialDigest").is_none() && list[0].get("messages").is_none());
    let page = read(0)?;
    assert_eq!(page["before"], 4);
    assert_eq!(page["contextMarkers"][0]["summary"], "Summary");
    assert!(
        page.get("credentialDigest").is_none()
            && page["messages"][26].get("attachmentContents").is_none()
    );
    assert_eq!(read(4)?["messages"][3]["text"], "line 3");
    assert!(read(4)?.get("contextMarkers").is_none());
    assert_eq!(read(33), Err(INVALID));
    assert_eq!(
        call(&h, "sessions.search", json!({"query":"LINE 0"}))?,
        list
    );
    let branch = id()?;
    let fork = |message: &str| {
        call(
            &h,
            "sessions.fork",
            json!({"id":key,"messageId":message,"branchId":branch}),
        )
    };
    let created = fork(&version)?;
    assert_eq!(created, fork(&version)?);
    assert_eq!(fork(&prompt), Err(CONFLICT));
    assert_eq!(created["messageCount"], 30);
    assert_eq!(created["before"], 2);
    assert_eq!(created["approvalMode"], "request");
    assert!(created.get("runId").is_none() && created.get("credentialDigest").is_none());
    for row in array(&created, "messages") {
        assert!(row.get("runId").is_none() && row.get("version").is_none())
    }
    let draft = call(&h, "draft.read", json!({"id":branch}))?;
    assert_eq!(draft["references"], json!([reference]));
    assert_eq!(draft["attachments"], json!([attachment]));
    assert!(draft.get("attachmentContents").is_none());
    h.providers.access(&h, &ctx, |s| {
        let stored: drafts::Draft = s.read(&format!("draft:{branch}"))?.ok_or(BAD)?;
        assert_eq!(stored.attachment_contents, ["YQ=="]);
        assert_eq!(s.save("oversized", &"x".repeat(512 * 1024)), Err(INVALID));
        Ok(())
    })?;
    let group = json!({"name":"海".repeat(60),"id":id()?,"session":{"id":key,"revision":0}});
    let saved = call(&h, "groups.create", group.clone())?;
    assert_eq!(call(&h, "groups.create", group)?, saved);
    assert_eq!(
        call(&h, "groups.delete", json!({"id":saved["id"],"revision":1})),
        Err(CONFLICT)
    );
    call(&h, "groups.delete", json!({"id":saved["id"],"revision":0}))?;
    assert_eq!(read(0)?["revision"], 2);
    assert!(read(0)?.get("groupId").is_none());
    call(
        &h,
        "draft.save",
        json!({"sessionId":key,"revision":0,"text":"hello","references":[]}),
    )?;
    call(
        &h,
        "draft.attach",
        json!({"sessionId":key,"revision":1,"offset":0,"attachment":{"id":id()?,"name":"a","mime":"text/plain","size":2},"contentBase64":"YQ=="}),
    )?;
    let plan = format!("confirmation:{}", id()?);
    h.providers.access(&h, &ctx, |s| {
        s.save(&plan, &json!({"status":"unknown","sessionId":key}))
    })?;
    assert_eq!(call(&h, "sessions.delete", json!({"id":key})), Err(BUSY));
    h.providers.access(&h, &ctx, |s| s.remove(&plan))?;
    call(&h, "sessions.delete", json!({"id":key}))?;
    h.providers.access(&h,&ctx,|s|{
        let count:i64=s.db.query_row("SELECT count(*) FROM app_settings WHERE scope=? AND (instr(setting_key,?) OR instr(setting_key,?))",params![s.scope,key,run],|r|r.get(0))?;
        assert_eq!(count,0);
        assert_eq!(s.session(&branch)?.external,None);
        Ok(())
    })
}
