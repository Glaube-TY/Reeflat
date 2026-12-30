use super::*;
use crate::workspace::catalog::tests::services::with_services;
use std::net::TcpStream;
fn setup(h: &Host) -> Result<(TcpListener, String, Value)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let saved = call(
        h,
        "models.save",
        json!({"baseUrl":format!("http://{}/v1",listener.local_addr()?),"name":"Fixture","proxyMode":"direct","modelId":"gpt-6-sol","apiKey":"fixture-only"}),
    )?;
    let sel = json!({"providerId":saved["id"],"modelId":"gpt-6-sol"});
    let initial = call(h, "settings.read", json!({}))?;
    call(
        h,
        "settings.write",
        json!({"context":initial["context"],"state":initial["state"],"enabled":true,"selection":sel}),
    )?;
    let session = call(h, "sessions.create", json!({}))?;
    Ok((listener, string(&session, "id").into(), sel))
}
fn accept(listener: &TcpListener) -> (TcpStream, Value) {
    listener.set_nonblocking(true).unwrap();
    let start = Instant::now();
    loop {
        if let Ok((mut stream, _)) = listener.accept() {
            stream.set_nonblocking(false).unwrap();
            let (_, bytes) = incoming(&mut stream, "fixture-only");
            return (stream, serde_json::from_slice(&bytes).unwrap());
        }
        assert!(start.elapsed() < Duration::from_secs(14), "no request");
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn frame(stream: &mut TcpStream, delta: Value, reason: Value) {
    write!(
        stream,
        "data: {}\n\n",
        json!({"choices":[{"index":0,"delta":delta,"finish_reason":reason}]})
    )
    .unwrap()
}
fn stream_reply(mut stream: TcpStream, delta: Value) {
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    frame(&mut stream, delta, json!("stop"));
    write!(stream, "data: [DONE]\n\n").unwrap()
}
fn answer(listener: &TcpListener) -> Value {
    let (stream, request) = accept(listener);
    stream_reply(
        stream,
        json!({"content":"OK","reasoning_content":"private reasoning"}),
    );
    request
}
fn events(h: &Host, run: &Value, seq: i64) -> Result<Value> {
    call(
        h,
        "run.events",
        json!({"runId":run["runId"],"afterSeq":seq}),
    )
}
fn wait(h: &Host, run: &Value) -> Result<Value> {
    let start = Instant::now();
    loop {
        let v = events(h, run, 0)?;
        if v["snapshot"]["state"] != "running" {
            return Ok(v["snapshot"].clone());
        }
        assert!(start.elapsed() < Duration::from_secs(14));
        std::thread::sleep(Duration::from_millis(10))
    }
}
fn proposal(socket: TcpStream, name: &str, input: Value) {
    stream_reply(
        socket,
        json!({"tool_calls":[{"index":0,"id":"call1","type":"function","function":{"name":name,"arguments":input.to_string()}}]}),
    )
}
#[test]
fn execution_directory_and_results() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let (listener, sid, sel) = setup(&h)?;
    let rid = "01900000-0000-7000-8000-000000000001";
    let mut rows = vec![];
    let mut invoke = |op: &str, input: Value| {
        let reply = call(&h, op, input).unwrap_or_else(|e| json!({"error":e.0}));
        rows.push(json!({"op":op,"reply":reply}));
        reply
    };
    let change = invoke(
        "sessions.approval",
        json!({"sessionId":sid,"mode":"assisted","expected":"request"}),
    );
    assert_eq!(change["approvalMode"], "assisted", "{change}");
    invoke(
        "sessions.approval",
        json!({"sessionId":sid,"mode":"full-access","expected":"request"}),
    );
    invoke(
        "context.read",
        json!({"id":sid,"selection":sel,"text":"海"}),
    );
    invoke(
        "context.compact",
        json!({"id":sid,"selection":sel,"expectedRevision":0,"requestId":rid}),
    );
    invoke("run.start", json!({"sessionId":sid,"input":"Hello"}));
    let run = invoke(
        "run.start",
        json!({"sessionId":sid,"input":"Hello","expectedApproval":"assisted","profile":"light","requestId":rid}),
    );
    assert_eq!(run["state"], "running", "{run}");
    answer(&listener);
    let done = wait(&h, &run)?;
    assert_eq!(done["state"], "completed", "{done}");
    invoke("run.events", json!({"runId":rid,"afterSeq":10000}));
    invoke("run.cancel", json!({"runId":rid}));
    invoke("confirmations.list", json!({"sessionId":sid}));
    invoke(
        "confirmations.decide",
        json!({"confirmationId":rid,"decision":"reject"}),
    );
    invoke("confirmations.check", json!({"confirmationId":rid}));
    println!("Execution results {}", json!(rows));
    assert!(
        !events(&h, &run, 0)?
            .to_string()
            .contains("private reasoning")
    );
    assert_eq!(
        call(
            &h,
            "run.start",
            json!({"sessionId":sid,"input":"Hello","replace":0})
        ),
        Err(INVALID)
    );
    Ok(())
}
#[test]
fn approval_cancel_stream_and_regeneration() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let (listener, sid, _) = setup(&h)?;
    let mode = |before: &str, after: &str| {
        call(
            &h,
            "sessions.approval",
            json!({"sessionId":sid,"mode":after,"expected":before}),
        )
    };
    mode("request", "assisted")?;
    let run = call(
        &h,
        "run.start",
        json!({"sessionId":sid,"input":"Hi","expectedApproval":"assisted"}),
    )?;
    let (mut socket, _) = accept(&listener);
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
    )?;
    frame(
        &mut socket,
        json!({"content":"visible fixture-"}),
        Value::Null,
    );
    frame(&mut socket, json!({"content":"only"}), Value::Null);
    for _ in 0..160 {
        if events(&h, &run, 0)?["snapshot"]["sequence"] != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10))
    }
    mode("assisted", "full-access")?;
    mode("full-access", "assisted")?;
    let snapshot = events(&h, &run, 0)?;
    assert_eq!(snapshot["snapshot"]["state"], "running");
    assert!(!snapshot.to_string().contains("fixture-"));
    assert!(
        snapshot["snapshot"]["text"]
            .as_str()
            .unwrap()
            .starts_with("visible")
    );
    mode("assisted", "request")?;
    assert_eq!(wait(&h, &run)?["state"], "cancelled");
    drop(socket);
    let second = call(&h, "run.start", json!({"sessionId":sid,"input":"New"}))?;
    answer(&listener);
    let reply = wait(&h, &second)?;
    let pos = reply["replyPosition"].as_u64().unwrap() as usize;
    let page = call(&h, "sessions.read", json!({"id":sid}))?;
    let target = json!({"messageId":page["messages"][pos]["id"],"position":pos});
    let regen = call(
        &h,
        "run.start",
        json!({"sessionId":sid,"regenerate":target}),
    )?;
    answer(&listener);
    assert_eq!(wait(&h, &regen)?["replyVersion"], 2);
    assert_eq!(
        call(
            &h,
            "sessions.reply-version",
            json!({"sessionId":sid,"messageId":target["messageId"],"version":1})
        )?["text"],
        "OK"
    );
    Ok(())
}
#[test]
fn compact_anchors_and_history_budget() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let (listener, sid, sel) = setup(&h)?;
    h.providers.access(&h, &Context::default(), |s| {
        let mut row = s.session(&sid)?;
        row.message_count = 16;
        for i in 0..16 {
            s.save(
                &format!("message:{sid}:{i:016}"),
                &json!({"id":id()?,"role":if i%2==0{"user"}else{"assistant"},"text":"Ocean"}),
            )?
        }
        s.save(&format!("session:{sid}"), &row)
    })?;
    let req = json!({"id":sid,"selection":sel,"requestId":id()?,"expectedRevision":0});
    let before = call(&h, "context.read", json!({"id":sid,"selection":sel}))?;
    assert_eq!(before["canCompact"], true);
    let worker = std::thread::spawn(move || {
        let (mut socket, body) = accept(&listener);
        assert_eq!(body["stream"], false);
        send(
            &mut socket,
            r#"{"choices":[{"message":{"content":"Ocean"}}]}"#,
        )
    });
    let after = call(&h, "context.compact", req.clone())?;
    worker.join().unwrap();
    assert_eq!(after["markers"][0]["before"], 4);
    assert_eq!(after["markers"][0]["coveredTurns"], 2);
    assert_eq!(call(&h, "context.compact", req)?, after);
    Ok(())
}
#[test]
fn controlled_task_approval_and_delegation() -> Result<()> {
    with_services(|h, _, _, _| {
        let (listener, sid, _) = setup(h)?;
        h.providers.access(h, &Context::default(),|s|{
            let tx=s.db.unchecked_transaction()?;
            for i in 0..132 {
                let key=id()?;
                let status=match i {130=>"cancelled",131=>"pending",_=>"completed"};
                let mut row=json!({"id":key,"sessionId":sid,"runId":id()?,"version":1,"owner":s.scope,"installationId":"","status":status,"actions":[{"id":id()?,"arguments":{},"status":"skipped"}]});
                if i==131 {row["expiresAt"]=json!(now()-1);}
                row["fingerprint"]=json!(approval::fingerprint(&row));
                s.save(&format!("confirmation:{key}"),&row)?;
            }
            tx.commit()?;
            Ok(())
        })?;
        assert_eq!(call(h, "confirmations.list", json!({}))?, json!([]));
        let mut request = json!({"sessionId":sid,"history":true});
        let mut audit = BTreeSet::new();
        let mut completed = 0;
        let mut expired = 0;
        loop {
            let page = call(h, "confirmations.list", request.clone())?;
            let items = array(&page, "items");
            assert!(items.len() <= 24);
            for plan in items {
                assert!(audit.insert(string(plan, "id").to_owned()));
                assert!(plan["actions"][0].get("arguments").is_none());
                completed += i32::from(plan["status"] == "completed");
                expired += i32::from(plan["status"] == "expired");
            }
            if page["nextCursor"].is_null() {
                break;
            }
            request["cursor"] = page["nextCursor"].clone();
        }
        assert_eq!((audit.len(), completed, expired), (132, 130, 1));
        let run = call(h, "run.start", json!({"sessionId":sid,"input":"organize"}))?;
        let (stream, req) = accept(&listener);
        assert!(
            array(&req, "tools")
                .iter()
                .any(|f| f["function"]["name"] == "tasks_create_plan")
        );
        proposal(
            stream,
            "tasks_create_plan",
            json!({"tasks":[{"title":"Ocean"},{"title":"Bay"}]}),
        );
        let first = wait(h, &run)?;
        assert_eq!(first["state"], "awaiting-confirmation", "{first}");
        let plans = call(h, "confirmations.list", json!({"sessionId":sid}))?;
        let plan = &plans[0];
        let decision = json!({"confirmationId":plan["id"],"decision":"approve","selectedActionIds":[plan["actions"][0]["id"]]});
        assert_eq!(
            call(
                h,
                "confirmations.decide",
                json!({"confirmationId":plan["id"],"decision":"approve","selectedActionIds":[]})
            ),
            Err(INVALID)
        );
        let access = h.setting("plugin-api-access")?;
        let denied = json!({"enabled":true,"disabledOperations":[format!("{}/create",h.binding("tasks")?.installation)]});
        h.save("plugin-api-access", access.as_ref(), &denied)?;
        assert_eq!(
            call(h, "confirmations.decide", decision.clone()),
            Err(DENIED)
        );
        h.save("plugin-api-access", Some(&denied), &json!({"enabled":true}))?;
        let final_plan = call(h, "confirmations.decide", decision.clone())?;
        assert_eq!(final_plan["status"], "partial", "{final_plan}");
        assert_eq!(final_plan["actions"][1]["status"], "skipped");
        assert_eq!(call(h, "confirmations.decide", decision)?, final_plan);
        let reply = answer(&listener);
        let snapshot = wait(h, &run)?;
        assert_eq!(snapshot["state"], "completed");
        simulate_lost_reply(h, &final_plan)?;
        let restored = call(
            h,
            "confirmations.check",
            json!({"confirmationId":plan["id"]}),
        )?;
        assert_eq!(restored["status"], "partial", "{restored}");
        assert!(reply["messages"].to_string().contains("created"));
        let receipts = call(
            h,
            "confirmations.list",
            json!({"sessionId":sid,"runIds":[run["runId"]]}),
        )?;
        assert_eq!(receipts.as_array().ok_or(BAD)?.len(), 1);
        assert_eq!(receipts[0]["id"], restored["id"]);
        println!(
            "F2_AI_APPROVAL {}",
            json!({"completedBefore":completed,"expiredBefore":expired,"audit":audit.len(),"realAction":restored["actions"][0]["status"],"recheck":restored["status"]})
        );
        assert_eq!(wait(h, &run)?["state"], "completed");
        Ok(())
    })
}
#[test]
fn workspace_outcome_needs_original_grant() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let (listener, sid, _) = setup(&h)?;
    let target = tools::Target::get(&h, tools::PLATFORM)?;
    let read = "platform.workspaces.read";
    let change = "platform.workspaces.change";
    let limited = json!({"enabled":true,"platformOperations":[read]});
    let full = json!({"enabled":true,"platformOperations":[read,change]});
    h.save("plugin-api-access", None, &full)?;
    let list = || target.invoke(&h, &Context::default(), read, &json!({}), "");
    let initial = list()?;
    let run = call(
        &h,
        "run.start",
        json!({"sessionId":sid,"input":"workspace"}),
    )?;
    let (socket, _) = accept(&listener);
    proposal(
        socket,
        "plugin_catalog_invoke",
        json!({"pluginKey":tools::PLATFORM,"operation":change,"input":{"context":h.context,"action":"create","name":"Island","state":initial["state"]}}),
    );
    let pending = wait(&h, &run)?;
    assert_eq!(pending["state"], "awaiting-confirmation", "{pending}");
    let plan = call(
        &h,
        "confirmations.decide",
        json!({"confirmationId":pending["confirmationId"],"decision":"approve"}),
    )?;
    assert_eq!(plan["status"], "completed", "{plan}");
    answer(&listener);
    assert_eq!(wait(&h, &run)?["state"], "completed");
    let after = list()?;
    assert_eq!(
        array(&after, "workspaces").len(),
        array(&initial, "workspaces").len() + 1
    );
    simulate_lost_reply(&h, &plan)?;
    let check = || {
        call(
            &h,
            "confirmations.check",
            json!({"confirmationId":plan["id"]}),
        )
    };
    h.save("plugin-api-access", Some(&full), &limited)?;
    assert_eq!(check(), Err(DENIED));
    h.save("plugin-api-access", Some(&limited), &full)?;
    assert_eq!(check()?["status"], "completed");
    assert_eq!(list()?, after);
    Ok(())
}
#[test]
fn overlapping_task_batch_keeps_receipt_and_history() -> Result<()> {
    with_services(|h, _, _, _| {
        let (listener, sid, _) = setup(h)?;
        call(
            h,
            "sessions.approval",
            json!({"expected":"request","mode":"assisted","sessionId":sid}),
        )?;
        let run = call(
            h,
            "run.start",
            json!({"sessionId":sid,"input":"organize","expectedApproval":"assisted"}),
        )?;
        let (socket, _) = accept(&listener);
        proposal(
            socket,
            "tasks_create_plan",
            json!({"tasks":[{"title":"Ocean"}]}),
        );
        let (socket, req) = accept(&listener);
        let content = req["messages"].to_string();
        assert!(
            content.contains("created")
                && !content.contains("owner")
                && !content.contains("fingerprint")
        );
        proposal(
            socket,
            "tasks_create_plan",
            json!({"tasks":[{"title":"Ocean"},{"title":"River"}]}),
        );
        let (socket, req) = accept(&listener);
        assert!(req["messages"].to_string().contains("partial"));
        let preamble = "Checking the list. ".repeat(1024);
        stream_reply(
            socket,
            json!({"content":preamble,"tool_calls":[{"index":0,"id":"call1","type":"function","function":{"name":"tasks_query","arguments":json!({"collection":"unfinished"}).to_string()}}]}),
        );
        let final_request = answer(&listener);
        let messages = array(&final_request, "messages");
        assert_eq!(messages[messages.len() - 2]["content"], preamble);
        assert!(
            !final_request["messages"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .to_string()
                .contains("River")
        );
        let snapshot = wait(h, &run)?;
        assert_eq!(snapshot["state"], "completed", "{snapshot}");
        assert_eq!(snapshot["references"][0]["title"], "Ocean", "{snapshot}");
        assert_eq!(
            call(h, "confirmations.list", json!({"sessionId":sid}))?
                .as_array()
                .unwrap()
                .len(),
            1
        );
        Ok(())
    })
}

#[test]
fn broker_without_outcome_blocks_replay_and_delete() -> Result<()> {
    with_services(|h, _, _, _| {
        let (listener, sid, _) = setup(h)?;
        let mut previous = "request";
        for mode in ["assisted", "full-access"] {
            call(
                h,
                "sessions.approval",
                json!({"expected":previous,"mode":mode,"sessionId":sid}),
            )?;
            let run = call(
                h,
                "run.start",
                json!({"sessionId":sid,"input":"review","expectedApproval":mode}),
            )?;
            let (socket, _) = accept(&listener);
            proposal(
                socket,
                "plugin_catalog_invoke",
                json!({"pluginKey":"capsules","operation":"review-reconcile","input":{"reviewId":id()?}}),
            );
            if mode == "assisted" {
                let snap = wait(h, &run)?;
                assert_eq!(snap["state"], "awaiting-confirmation", "{snap}");
                let plan = call(
                    h,
                    "confirmations.decide",
                    json!({"confirmationId":snap["confirmationId"],"decision":"reject"}),
                )?;
                assert_eq!(plan["status"], "rejected");
            }
            answer(&listener);
            assert_eq!(wait(h, &run)?["state"], "completed");
            if mode == "full-access" {
                let plans = call(h, "confirmations.list", json!({"sessionId":sid}))?;
                let plan = plans
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|p| p["runId"] == run["runId"])
                    .unwrap();
                assert_eq!(plan["automatic"], true);
                assert_eq!(plan["actions"][0]["kind"], "broker");
                assert!(plan["actions"][0]["outcome"].is_null());
                simulate_lost_reply(h, plan)?;
                let checked = call(
                    h,
                    "confirmations.check",
                    json!({"confirmationId":plan["id"]}),
                )?;
                assert_eq!(checked["status"], "unknown");
                assert!(call(h, "sessions.delete", json!({"id":sid})).is_err());
                let resume = json!({"sessionId":sid,"requestId":id()?,"resumeRunId":run["runId"],"expectedApproval":mode});
                assert_eq!(
                    h.providers.invoke(
                        h,
                        &Context::default(),
                        "run.start",
                        &serde_json::to_vec(&resume)?
                    ),
                    Err(PENDING)
                );
                assert!(listener.accept().is_err());
                let key = format!("confirmation:{}", string(plan, "id"));
                h.providers.access(h, &Context::default(), |s| {
                    let stored = s.read::<Value>(&key)?.unwrap();
                    for field in [
                        "owner",
                        "fingerprint",
                        "installationId",
                        "packageDigest",
                        "requestId",
                        "inputFingerprint",
                    ] {
                        let mut altered = stored.clone();
                        if matches!(field, "owner" | "fingerprint") {
                            altered[field] = json!(id()?)
                        } else {
                            altered["actions"][0][field] = json!(id()?)
                        }
                        s.save(&key, &altered)?;
                        assert!(s.plans(&sid).is_err(), "{field}");
                    }
                    s.save(&key, &stored)
                })?;
            }
            previous = mode;
        }
        Ok(())
    })
}
#[test]
fn fixed_responses_stream_and_context_limit() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let (_listener, sid, _) = setup(&h)?;
    *h.providers.fixed_response.lock().unwrap() = Some(concat!(
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"OK\"}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"reasoning\",\"content\":\"hidden\"},{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"OK\"}]}]}}\n\n"
    ));
    let base = "https://api.openai.com/v1";
    let saved = call(
        &h,
        "models.save",
        json!({"baseUrl":base,"name":"Fixed","proxyMode":"direct","modelId":"gpt-6-sol","apiKey":"test-only"}),
    )?;
    let sel = json!({"providerId":saved["id"],"modelId":"gpt-6-sol"});
    let run = call(
        &h,
        "run.start",
        json!({"sessionId":sid,"selection":sel,"input":"Hi"}),
    )?;
    let complete = wait(&h, &run)?;
    assert_eq!(complete["text"], "OK", "{complete}");
    assert!(!complete.to_string().contains("hidden"));
    call(
        &h,
        "models.save",
        json!({"name":"Fixed","baseUrl":base,"id":saved["id"],"revision":1,"choice":{"id":"gpt-6-sol","selected":true,"contextWindowOverride":1024}}),
    )?;
    let sid = call(&h, "sessions.create", json!({}))?["id"].clone();
    let full = call(
        &h,
        "run.start",
        json!({"sessionId":sid,"selection":sel,"input":"海".repeat(2000)}),
    )?;
    assert_eq!(wait(&h, &full)?["error"], WINDOW.0);
    Ok(())
}
#[test]
fn explicit_resume_after_stream_loss_and_cancel() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let (listener, sid, _) = setup(&h)?;
    let run = call(&h, "run.start", json!({"sessionId":sid,"input":"Hi"}))?;
    let (mut socket, _) = accept(&listener);
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
    )?;
    frame(&mut socket, json!({"content":"partial"}), Value::Null);
    drop(socket);
    let interrupted = wait(&h, &run)?;
    assert_eq!(interrupted["resumable"], true, "{interrupted}");
    let resume = json!({"sessionId":sid,"requestId":id()?,"resumeRunId":run["runId"]});
    call(&h, "run.start", resume.clone())?;
    answer(&listener);
    let done = wait(&h, &run)?;
    assert_eq!(done["text"], "OK");
    assert_eq!(done["replyPosition"], interrupted["replyPosition"]);
    assert_eq!(call(&h, "run.start", resume), Err(CONFLICT));
    let next = call(&h, "run.start", json!({"sessionId":sid,"input":"Hi"}))?;
    let (_socket, _) = accept(&listener);
    assert_eq!(
        call(&h, "run.cancel", json!({"runId":next["runId"]}))?,
        true
    );
    assert_eq!(wait(&h, &next)?["state"], "cancelled");
    Ok(())
}
fn simulate_lost_reply(h: &Host, plan: &Value) -> Result<()> {
    h.providers.access(h, &Context::default(), |s| {
        let key = format!("confirmation:{}", plan["id"].as_str().unwrap());
        let mut stored = s.read::<Value>(&key)?.unwrap();
        stored["status"] = json!("unknown");
        let action = &mut stored["actions"][0];
        action["status"] = json!("unknown");
        action.as_object_mut().unwrap().remove("result");
        s.save(&key, &stored)
    })
}
#[test]
fn document_windows_agent_read_follows_the_same_version_to_eof() -> Result<()> {
    with_services(|h, _, _, _| {
        let (_listener, _sid, _) = setup(h)?;
        let entry = id()?;
        let body = "海岸🌊".repeat(980);
        let input = json!({"entryId":entry,"requestId":id()?,"revision":0,"versionId":null,"day":20260228,"minutes":0,"mood":"neutral","body":body});
        unpack(h.operation(
            &Context::default(),
            &h.binding("journal")?,
            "save-entry",
            Some(&raw(&input)?),
        )?)?;
        let fetch = |input: &Value| -> Result<Value> {
            let tools::Output::Reply(row) =
                tools::dispatch(h, &Context::default(), "journal_read", input, &json!({}))?
            else {
                panic!("read expected")
            };
            Ok(row)
        };
        let first = fetch(&json!({"entryId":entry}))?;
        let mut joined = string(&first, "body").to_owned();
        let mut offset = first["nextOffset"].clone();
        let mut parts = 1;
        while !offset.is_null() {
            let next = fetch(
                &json!({"entryId":entry,"revision":first["revision"],"versionId":first["versionId"],"offset":offset}),
            )?;
            assert_eq!(next["versionId"], first["versionId"]);
            joined.push_str(string(&next, "text"));
            assert_ne!(next["nextOffset"], offset);
            offset = next["nextOffset"].clone();
            parts += 1;
        }
        assert_eq!(joined, body);
        assert!(parts > 1);
        eprintln!(
            "JOURNAL_TOOL {}",
            json!({"bytes":joined.len(),"parts":parts,"exact":true})
        );
        Ok(())
    })
}

#[test]
fn journal_attachment_receipt_and_scope() -> Result<()> {
    with_services(|h, _, _, _| {
        let (listener, sid, _) = setup(h)?;
        let entry = id()?;
        unpack(h.operation(&Context::default(),&h.binding("journal")?,"save-entry",Some(&raw(&json!({"entryId":entry,"requestId":id()?,"revision":0,"versionId":null,"day":20260228,"minutes":0,"mood":"neutral","body":"Tide"}))?))?)?;
        let target = tools::Target::get(h, "journal")?;
        let read = || {
            target.invoke(
                h,
                &Context::default(),
                "entry",
                &json!({"entryId":entry}),
                "",
            )
        };
        let refs = json!([{"pluginKey":"journal","entityId":entry,"title":"Ocean"}]);
        call(h, "memory.save", json!({"text":"Sky","enabled":true}))?;
        call(
            h,
            "draft.save",
            json!({"sessionId":sid,"revision":0,"references":refs,"text":"attach"}),
        )?;
        let file = json!({"id":id()?,"name":"a.txt","mime":"text/plain","size":3});
        call(
            h,
            "draft.attach",
            json!({"sessionId":sid,"revision":1,"attachment":file,"offset":0,"contentBase64":"YWJj"}),
        )?;
        let draft = call(h, "draft.read", json!({"id":sid}))?;
        let run = call(
            h,
            "run.start",
            json!({"sessionId":sid,"input":"attach","draftSessionId":sid,"draftRevision":draft["revision"],"attachments":[file],"context":refs}),
        )?;
        assert_eq!(call(h, "draft.read", json!({"id":sid}))?["text"], "");
        let (stream, req) = accept(&listener);
        for token in ["Sky", "Tide", "abc"] {
            assert!(req["messages"].to_string().contains(token), "{token}")
        }
        proposal(stream, "journal_attach", json!({"entryId":entry}));
        let first = wait(h, &run)?;
        assert_eq!(first["state"], "awaiting-confirmation", "{first}");
        assert_eq!(read()?["revision"], 1);
        let decision = json!({"confirmationId":first["confirmationId"],"decision":"approve"});
        let plan = call(h, "confirmations.decide", decision)?;
        assert_eq!(plan["status"], "completed", "{plan}");
        answer(&listener);
        assert_eq!(wait(h, &run)?["state"], "completed");
        assert!(read()?["body"].as_str().unwrap().contains("rf-asset:"));
        simulate_lost_reply(h, &plan)?;
        let check = json!({"confirmationId":plan["id"]});
        let previous = h.setting("plugin-api-access")?;
        let deny = json!({"enabled":true,"disabledOperations":[format!("{}/entry-outcome",h.binding("journal")?.installation)]});
        h.save("plugin-api-access", previous.as_ref(), &deny)?;
        assert_eq!(call(h, "confirmations.check", check.clone()), Err(DENIED));
        h.save("plugin-api-access", Some(&deny), &json!({"enabled":true}))?;
        let checked = call(h, "confirmations.check", check.clone())?;
        assert_eq!(checked["status"], "completed", "{checked}");
        assert_eq!(checked, call(h, "confirmations.check", check)?);
        assert_eq!(read()?["revision"], 2);
        Ok(())
    })
}
#[test]
fn automatic_and_staging_permissions() -> Result<()> {
    with_services(|h, _, _, _| {
        let (listener, sid, _) = setup(h)?;
        let mut before = "request";
        for mode in ["assisted", "full-access"] {
            call(
                h,
                "sessions.approval",
                json!({"expected":before,"mode":mode,"sessionId":sid}),
            )?;
            let run = call(
                h,
                "run.start",
                json!({"sessionId":sid,"input":"organize","expectedApproval":mode}),
            )?;
            let (socket, _) = accept(&listener);
            proposal(
                socket,
                "tasks_create_plan",
                json!({"tasks":[{"title":"Ocean"}]}),
            );
            let second = answer(&listener);
            assert!(second["messages"].to_string().contains("created"));
            assert_eq!(wait(h, &run)?["state"], "completed");
            before = mode;
        }
        let plans = call(h, "confirmations.list", json!({"sessionId":sid}))?;
        assert_eq!(plans.as_array().unwrap().len(), 2);
        assert!(
            plans
                .as_array()
                .unwrap()
                .iter()
                .all(|p| p["automatic"] == true && p["status"] == "completed")
        );
        let inspect = json!({"pluginKey":"journal","operation":"save-entry"});
        let tools::Output::Reply(schema) = tools::dispatch(
            h,
            &Context::default(),
            "plugin_catalog_describe",
            &inspect,
            &json!({}),
        )?
        else {
            panic!()
        };
        let operation = &schema["items"][0];
        assert!(
            operation["inputSchema"]["properties"]
                .get("requestId")
                .is_none()
        );
        assert!(!array(&operation["inputSchema"], "required").contains(&json!("entryId")));
        assert_eq!(operation["allocate"], json!(["entryId"]));
        let frame = json!({"pluginKey":"journal","operation":"input-frame","input":{"transferId":id()?,"offset":0,"text":"Tide"}});
        let stage = || {
            tools::dispatch(
                h,
                &Context::default(),
                "plugin_catalog_invoke",
                &frame,
                &json!({}),
            )
        };
        let access = h.setting("plugin-api-access")?;
        let denied = json!({"enabled":true,"disabledOperations":[format!("{}/input-frame",h.binding("journal")?.installation)]});
        h.save("plugin-api-access", access.as_ref(), &denied)?;
        assert!(matches!(stage(), Err(DENIED)));
        h.save("plugin-api-access", Some(&denied), &json!({"enabled":true}))?;
        let tools::Output::Reply(reply) = stage()? else {
            panic!()
        };
        assert_eq!(reply["nextOffset"], 4);
        Ok(())
    })
}

#[test]
fn agent_stream_proof() -> Result<()> {
    let (_dir, h) = fixture("windows")?;
    let (listener, sid, selection) = setup(&h)?;
    let prompt = format!("  {} \n", "海".repeat(4030));
    let saved = call(
        &h,
        "draft.save",
        json!({"sessionId":sid,"text":prompt,"references":[],"revision":0}),
    )?;
    assert_eq!(saved["text"], prompt);
    let mut revision = number(&saved, "revision");
    let bytes = format!("{}NOT_SHARED", "附件".repeat(7000)).into_bytes();
    let mut files = Vec::new();
    for i in 0..5 {
        let file = json!({"id":id()?,"mime":"text/plain","name":format!("file{i}.txt"),"size":bytes.len()});
        let mut receipt = Value::Null;
        for (index, chunk) in bytes.chunks(19307).enumerate() {
            receipt = call(
                &h,
                "draft.attach",
                json!({"sessionId":sid,"revision":revision,"offset":index*19307,"attachment":file,"contentBase64":B64.encode(chunk)}),
            )?;
        }
        revision += 1;
        assert_eq!(receipt["draft"]["revision"], revision);
        files.push(file);
    }
    let preview = call(&h, "context.read", json!({"id":sid,"selection":selection}))?;
    let ranges = array(&preview, "sendRanges");
    assert_eq!(ranges.len(), 5);
    assert!(ranges.iter().all(|v| number(v, "sent") > 8000
        && number(v, "sent") < bytes.len() as i64
        && v["reason"] == "privacy"));
    let run = call(
        &h,
        "run.start",
        json!({"sessionId":sid,"input":"","profile":"light","useDraft":true,"draftRevision":revision,"draftSessionId":sid}),
    )?;
    let (mut stream, request) = accept(&listener);
    assert!(!request.to_string().contains("NOT_SHARED"));
    assert_eq!(request["messages"][1]["content"][0]["text"], prompt);
    assert_eq!(array(&request["messages"][1], "content").len(), 6);
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
    )?;
    let body = "分段回复".repeat(1792);
    frame(&mut stream, json!({"content":body}), Value::Null);
    let start = Instant::now();
    while events(&h, &run, 0)?["snapshot"]["textParts"] != 1 {
        assert!(start.elapsed() < Duration::from_secs(8));
        std::thread::sleep(Duration::from_millis(10));
    }
    h.providers.access(&h, &Context::default(), |store| {
        let snapshot: Value = store
            .read(&format!("run:{}", string(&run, "runId")))?
            .ok_or(BAD)?;
        assert_eq!(snapshot["state"], "running");
        assert_eq!(snapshot["textParts"], 1);
        let key = string(&snapshot, "textKey");
        let first: String = store
            .read(&format!("agent-part:{key}:0000000000000000"))?
            .ok_or(BAD)?;
        assert_eq!(format!("{first}{}", string(&snapshot, "text")), body);
        Ok(())
    })?;
    for _ in 1..50 {
        frame(&mut stream, json!({"content":body}), Value::Null)
    }
    frame(&mut stream, json!({"content":"END"}), json!("stop"));
    drop(stream);
    let complete = wait(&h, &run)?;
    assert_eq!(complete["stopReason"], "stop");
    assert_eq!(complete["sendRanges"], preview["sendRanges"]);
    let page = call(&h, "sessions.read", json!({"id":sid}))?;
    let reply = &page["messages"][1];
    let tail = string(reply, "text");
    assert!(tail.ends_with("END") && tail.len() <= super::super::stream::PART);
    assert!(reply.get("textKey").is_none());
    let first = call(
        &h,
        "sessions.part",
        json!({"id":sid,"messageId":reply["id"],"position":1,"part":0}),
    )?;
    assert!(string(&first, "text").starts_with("分段回复"));
    let full = format!("{}END", body.repeat(50));
    h.providers.access(&h, &Context::default(), |s| {
        let user: Message = s
            .read(&format!("message:{sid}:0000000000000000"))?
            .ok_or(BAD)?;
        assert_eq!(user.text, prompt);
        assert_eq!(user.attachments.len(), files.len());
        for file in &user.attachment_contents {
            assert_eq!(s.file_bytes(file, bytes.len())?, bytes)
        }
        let mut answer: Message = s
            .read(&format!("message:{sid}:0000000000000001"))?
            .ok_or(BAD)?;
        s.restore_text(&mut answer)?;
        assert_eq!(answer.text, full);
        Ok(())
    })?;
    let export = call(&h, "sessions.export", json!({"id":sid,"zh":true}))?;
    let ticket = string(&export, "ticket");
    let mut markdown = Vec::new();
    h.take_attachment(ticket)?.copy_verified(&mut markdown)?;
    assert!(h.take_attachment(ticket).is_err() && markdown.len() > 1 << 20);
    let document = std::str::from_utf8(&markdown).map_err(|_| BAD)?;
    assert!(document.contains(&prompt) && document.ends_with(&format!("{full}\n")));
    let mut reasons = vec!["stop"];
    for (signal, expected) in [(json!("length"), "limit"), (Value::Null, "disconnect")] {
        let fresh = call(&h, "sessions.create", json!({}))?;
        let run = call(
            &h,
            "run.start",
            json!({"sessionId":fresh["id"],"input":"question","profile":"light"}),
        )?;
        let (mut socket, _) = accept(&listener);
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
        )?;
        frame(&mut socket, json!({"content":"kept"}), signal);
        drop(socket);
        let snapshot = wait(&h, &run)?;
        assert_eq!(snapshot["stopReason"], expected);
        assert_eq!(snapshot["text"], "kept");
        assert_eq!(
            call(&h, "sessions.read", json!({"id":fresh["id"]}))?["messages"][1]["text"],
            "kept"
        );
        reasons.push(expected);
    }
    let fresh = call(&h, "sessions.create", json!({}))?;
    let mut pixels = std::io::Cursor::new(Vec::new());
    image::GrayImage::new(2050, 2050)
        .write_to(&mut pixels, image::ImageFormat::Png)
        .map_err(|_| BAD)?;
    let image = pixels.into_inner();
    let file = json!({"id":id()?,"mime":"image/png","name":"image.png","size":image.len()});
    for (index, chunk) in image.chunks(49152).enumerate() {
        call(
            &h,
            "draft.attach",
            json!({"sessionId":fresh["id"],"revision":0,"offset":index*49152,"attachment":file,"contentBase64":B64.encode(chunk)}),
        )?;
    }
    let privacy = call(
        &h,
        "context.read",
        json!({"id":fresh["id"],"selection":selection}),
    )?;
    assert_eq!(privacy["sendRanges"][0]["reason"], "pixels");
    let denied = call(
        &h,
        "run.start",
        json!({"sessionId":fresh["id"],"input":"","useDraft":true,"profile":"light","draftRevision":1,"draftSessionId":fresh["id"]}),
    )?;
    assert_eq!(wait(&h, &denied)?["stopReason"], "denied");
    assert!(listener.accept().is_err());
    reasons.push("denied");
    call(&h, "sessions.delete", json!({"id":fresh["id"]}))?;
    call(&h, "sessions.delete", json!({"id":sid}))?;
    h.providers.access(&h, &Context::default(), |s| {
        assert!(s.records::<String>("agent-part:", 1)?.is_empty());
        Ok(())
    })?;
    println!(
        "AGENT_STREAM {}",
        json!({"inputChars":prompt.chars().count(),"inputBytes":prompt.len(),"attachments":files.len(),"attachmentBytes":bytes.len()*files.len(),"sentRanges":ranges,"replyBytes":full.len(),"parts":reply["textParts"],"tailBytes":tail.len(),"persistedBeforeStop":true,"stopReasons":reasons,"markdownBytes":markdown.len(),"verified":true})
    );
    Ok(())
}
