use super::*;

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
