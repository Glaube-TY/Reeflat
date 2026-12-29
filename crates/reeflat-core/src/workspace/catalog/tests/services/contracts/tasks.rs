use super::*;

#[test]
fn task_ordered_window_tags_and_batch() -> Result<()> {
    with_services(|_, api, _, tasks| {
        let send = |key: &str, input| view_call(api, &tasks, &format!("tasks/{key}"), input);
        let mut tasks = Vec::new();
        for n in 0..13 {
            let task = id()?;
            send(
                "create",
                json!({"taskId":task,"requestId":id()?,"values":{
                    "title":format!("Reef长列表 {n}"),"statusKey":"open","priorityKey":null,
                    "sortKey":n%3,"startAt":"2026-12-30T10:00:00.000Z","dueAt":"2026-12-30T12:00:00.000Z","planDay":"2026-12-30"
                }}),
            )?;
            tasks.push(task);
        }
        let request = json!({"collection":"today","window":true,"query":"eeF长","from":"2026-12-30T00:00:00.000Z","until":"2026-12-31T00:00:00.000Z","day":"2026-12-30","sort":"manual"});
        let mut query = request.clone();
        let mut observed = Vec::new();
        let mut pages = 0;
        loop {
            let page = send("query", query.clone())?;
            assert!(page.get("totalCount").is_none());
            observed.extend(
                page["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|row| string(row, "taskId").to_owned()),
            );
            pages += 1;
            if page["nextCursor"].is_null() {
                break;
            }
            assert!(pages < 4);
            query["cursor"] = page["nextCursor"].clone();
        }
        let mut truth = tasks
            .iter()
            .enumerate()
            .map(|(i, task)| (i % 3, task.clone()))
            .collect::<Vec<_>>();
        truth.sort_unstable();
        assert_eq!(
            observed,
            truth.into_iter().map(|entry| entry.1).collect::<Vec<_>>()
        );
        for sort in ["created", "manual", "title", "due", "priority", "completed"] {
            let page = send(
                "query",
                json!({"collection":"all","window":true,"sort":sort,"around":tasks[5]}),
            )?;
            assert_eq!(page["items"][0]["taskId"], tasks[5]);
        }
        for group in ["priority", "date", "project", "section"] {
            let page = send(
                "query",
                json!({"collection":"all","window":true,"group":group}),
            )?;
            assert_eq!(page["items"].as_array().unwrap().len(), 5);
        }
        let selected = &tasks[0];
        let mut tags = Vec::new();
        let mut revision = 1;
        for n in 0..33 {
            let tag = id()?;
            send(
                "write-organization",
                json!({"kind":"tag","entityId":tag,"action":"create","requestId":id()?,"expectedRevision":0,"values":{"name":format!("标签 {n}"),"sortKey":n,"color":""}}),
            )?;
            let result = send(
                "change-tag",
                json!({"taskId":selected,"requestId":id()?,"expectedRevision":revision,"tagId":tag,"attached":true}),
            )?;
            let ack = result["records"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["taskId"] == *selected)
                .unwrap();
            revision = ack["revision"].as_i64().unwrap();
            tags.push(tag);
        }
        let first = send("task-tags", json!({"taskId":selected}))?;
        let next = send(
            "task-tags",
            json!({"taskId":selected,"cursor":first["nextCursor"]}),
        )?;
        assert_eq!(first["items"].as_array().unwrap().len(), 32);
        assert_eq!(next["items"], json!([tags[32]]));
        assert!(next["nextCursor"].is_null());
        let choices = json!({"kind":"tag","taskId":selected,"query":"标签 3"});
        let assigned = send("organization-list", choices.clone())?;
        assert_eq!(assigned["items"].as_array().unwrap().len(), 4);
        assert!(
            assigned["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|tag| tag["attached"] == true)
        );
        let visible = send("query", json!({"collection":"all","tagId":tags[32]}))?;
        assert_eq!(visible["totalCount"], 1);
        assert_eq!(visible["items"][0]["taskId"], *selected);
        assert!(send("write-organization",json!({"kind":"tag","entityId":tags[32],"action":"delete","requestId":id()?,"expectedRevision":1})).is_err());
        assert!(send("query", query).is_err());
        send(
            "change-tag",
            json!({"taskId":selected,"requestId":id()?,"expectedRevision":revision,"tagId":tags[32],"attached":false}),
        )?;
        let refreshed = send("organization-list", choices)?;
        assert_eq!(refreshed["items"][3]["tagId"], tags[32]);
        assert_eq!(refreshed["items"][3]["attached"], false);
        assert_eq!(
            send("query", json!({"collection":"all","tagId":tags[32]}))?["totalCount"],
            0
        );
        for group in tasks[1..].chunks(4) {
            let items=group.iter().map(|task|json!({"taskId":task,"expectedRevision":1,"action":"update","values":{"priorityKey":"high"}})).collect::<Vec<_>>();
            let request_id = id()?;
            send("batch", json!({"requestId":request_id,"items":items}))?;
            send("forget-write", json!({"requestId":request_id}))?;
        }
        assert_eq!(
            send("query", json!({"collection":"all","priority":"high"}))?["totalCount"],
            12
        );
        let original = send("read", json!({"taskId":selected}))?;
        send(
            "convert-series",
            json!({"seriesId":id()?,"phaseId":id()?,"taskId":selected,"expectedRevision":original["revision"],"title":"周期标签","priorityKey":null,"requestId":id()?,"recurrence":recurrence(3,7,2)}),
        )?;
        let original = send("read", json!({"taskId":selected}))?;
        let successor = id()?;
        send(
            "advance-series",
            json!({"taskId":selected,"expectedRevision":original["revision"],"expectedSeriesRevision":1,"requestId":id()?,"nextTaskId":successor,"statusKey":"completed"}),
        )?;
        let change = json!({"taskId":successor,"requestId":id()?,"expectedRevision":1,"tagId":tags[0],"attached":false});
        send("change-tag", change.clone())?;
        assert!(send("change-tag", change).is_err());
        let current = send("read", json!({"taskId":successor}))?;
        send(
            "change-tag",
            json!({"taskId":successor,"requestId":id()?,"expectedRevision":current["revision"],"tagId":tags[32],"attached":true}),
        )?;
        for (tag, owner) in [(0, selected), (32, &successor)] {
            let result = send("query", json!({"collection":"all","tagId":tags[tag]}))?;
            assert_eq!(result["totalCount"], 1);
            assert_eq!(result["items"][0]["taskId"], *owner);
            for task in [selected, &successor] {
                let result = send("task-tags", json!({"taskId":task,"tagId":tags[tag]}))?;
                assert_eq!(
                    result["items"].as_array().unwrap().len(),
                    usize::from(task == owner)
                );
            }
        }
        assert_eq!(
            send("query", json!({"collection":"all","tagId":tags[1]}))?["totalCount"],
            2
        );
        eprintln!(
            "TASK_WINDOW {}",
            json!({"todayHits":observed.len(),"pages":pages,"groups":4,"sorts":6,"tags":tags.len(),"tagPages":2,"batchRows":12,"transactions":3,"staleCursor":"denied","independentTagSnapshots":2})
        );
        Ok(())
    })
}

#[test]
fn task_body_multimegabyte_round_trip() -> Result<()> {
    with_services(|_, api, _, tasks| {
        let send = |key: &str, input| view_call(api, &tasks, &format!("tasks/{key}"), input);
        let task = id()?;
        send(
            "create",
            json!({"taskId":task,"requestId":id()?,"values":{"title":"Tide","statusKey":"open","priorityKey":null,"sortKey":1,"startAt":null,"dueAt":null}}),
        )?;
        let file = id()?;
        let request = id()?;
        let chunk = "海🌊\"\\\r\n".repeat(740);
        let body = chunk.repeat(260);
        assert!(body.len() > 2 * 1024 * 1024);
        let mut progress = send(
            "body-begin",
            json!({"taskId":task,"requestId":request,"fileId":file,"expectedRevision":0,"totalBytes":body.len().to_string()}),
        )?;
        for n in 0..260 {
            progress = send(
                "body-append",
                json!({"requestId":request,"revision":progress["revision"],"offset":(n*chunk.len()).to_string(),"text":chunk}),
            )?;
        }
        assert_eq!(progress["ready"], true);
        let tail = body.len() - chunk.len();
        let mut draft = String::new();
        loop {
            let prior = send(
                "body-pending-read",
                json!({"requestId":request,"revision":progress["revision"],"offset":(tail+draft.len()).to_string()}),
            )?;
            draft.push_str(string(&prior, "text"));
            if prior["nextOffset"].is_null() {
                break;
            }
            assert_eq!(prior["nextOffset"], (tail + draft.len()).to_string());
        }
        assert!(draft == chunk);
        let result = send(
            "body-commit",
            json!({"taskId":task,"requestId":request,"revision":progress["revision"]}),
        )?;
        assert_eq!(result["status"], "committed");
        let mut received = String::new();
        let mut reads = 0;
        loop {
            let part = send(
                "body-read",
                json!({"taskId":task,"revision":result["revision"],"offset":received.len().to_string()}),
            )?;
            reads += 1;
            assert_eq!(part["fileId"], file);
            assert_eq!(part["versionId"], result["versionId"]);
            received.push_str(string(&part, "text"));
            if part["nextOffset"].is_null() {
                break;
            }
            assert_eq!(part["nextOffset"], received.len().to_string());
        }
        assert!(received == body);
        eprintln!(
            "TASK_BODY_STREAM {}",
            json!({"bodyBytes":body.len(),"appendFrames":260,"readFrames":reads,"exact":true})
        );
        Ok(())
    })
}
