use super::*;

#[test]
fn capsule_links_are_read_only() -> Result<()> {
    let platform = Arc::new(AttachmentViewer(AtomicU64::new(0)));
    with_platform(Some(platform.clone()), |host, api, _, _| {
        let view = desktop_view(host, api, "capsules")?;
        let open = |uri: &str| view_call(api, &view, "capsules/open-link", json!({"uri":uri}));
        assert_eq!(open("https://example.org/news"), Err(DENIED));
        assert_eq!(open("file://localhost/a"), Err(INVALID));
        assert_eq!(platform.0.load(Ordering::SeqCst), 0);
        Ok(())
    })
}

fn capture(host: &Arc<Host>, assets: Value) -> Result<String> {
    let capsule = id()?;
    let request = id()?;
    let receipt = invoke(
        host,
        "capsules",
        "capture",
        json!({"capsuleId":capsule,"requestId":request,"materialId":id()?,"body":"海边🌊","source":"Field","sourceUrl":"","assetIds":assets}),
    )?;
    assert_eq!(receipt["status"], "confirmed");
    assert_eq!(
        invoke(
            host,
            "capsules",
            "capture-outcome",
            json!({"requestId":request,"capsuleId":capsule})
        )?["status"],
        "confirmed"
    );
    Ok(capsule)
}
fn review(capsule: &str, mode: &str, target: &Value) -> Result<Value> {
    let mut request = json!({"reviewId":id()?,"items":[{"capsuleId":capsule,"revision":1}],"mode":mode,"title":"Tide","body":"Shore"});
    if mode == "append" {
        for key in ["fileId", "revision", "versionId"] {
            request[key] = target[key].clone();
        }
    }
    Ok(request)
}

#[test]
fn capsule_archive_and_navigation() -> Result<()> {
    with_services(|host, api, notes, _| {
        let view = mobile_view(api, "capsules");
        let send = |key: &str, input| invoke(host, "capsules", key, input);
        let captured = capture(host, json!([asset_round_trip(host, "capsules")?]))?;
        let input = json!({"capsuleId":captured});
        assert_eq!(
            send("read", input.clone())?["attachments"][0]["name"],
            "附件🌊.txt"
        );
        assert_eq!(send("recent", json!({}))?[0]["capsuleId"], captured);
        assert_eq!(
            send("list", json!({"archived":false}))?["items"][0]["capsuleId"],
            captured
        );
        assert_eq!(
            send("open-source-capsule", json!({"id":captured}))?["id"],
            captured
        );
        assert_eq!(
            send("open-source-capsule", json!({"id":"bad"})),
            Err(INVALID)
        );
        let new = review(&captured, "new", &Value::Null)?;
        let saved = send("archive", new.clone())?;
        assert_eq!(saved["status"], "archived", "{saved}");
        let note = &saved["noteId"];
        let target = || send("note-target", json!({"fileId":note}));
        let first = target()?;
        assert_eq!(first["revision"], 1);
        send("note-targets", json!({"query":"Tide"}))?;
        let second = capture(host, json!([]))?;
        let append = review(&second, "append", &first)?;
        assert_eq!(send("archive", append.clone())?["status"], "archived");
        assert_eq!(send("archive", append)?["status"], "archived");
        assert_eq!(target()?["revision"], 2);
        let stale = capture(host, json!([]))?;
        let refused = send("archive", review(&stale, "append", &first)?)?;
        assert_eq!(refused["status"], "rejected");
        assert_eq!(refused["failure"], "conflict");
        let result = json!({"reviewId":new["reviewId"],"requestId":new["reviewId"]});
        assert_eq!(send("archive-outcome", result)?["outcome"], "confirmed");
        for op in ["review", "review-reconcile"] {
            assert_eq!(
                send(op, json!({"reviewId":new["reviewId"]}))?["noteId"],
                *note
            );
        }
        std::thread::scope(|scope| -> Result<()> {
            let opened = scope.spawn(|| view_call(api, &view, "capsules/open-note", input.clone()));
            let ticket = pending_navigation(api, &view);
            assert_eq!(
                ticket["detail"],
                json!({"operationKey":"open-source-note","entityId":note})
            );
            let mut receipt = json!({"surfaceId":view["surfaceId"],"requestId":ticket["id"]});
            call(api, "platform.views.navigation.claim", receipt.clone());
            receipt["targetSurfaceId"] = notes["surfaceId"].clone();
            receipt["targetGeneration"] = notes["generation"].clone();
            call(api, "platform.views.navigation.complete", receipt);
            opened.join().unwrap()?;
            Ok(())
        })?;
        disable(host, api, "notes")?;
        assert!(send("note-targets", json!({"query":""})).is_err());
        assert!(target().is_err());
        assert!(view_call(api, &view, "capsules/open-note", input).is_err());
        for mode in ["new", "append", "only"] {
            let key = capture(host, json!([]))?;
            let request = review(&key, mode, &first)?;
            let outcome = send("archive", request.clone())?;
            assert_eq!(
                outcome["status"],
                if mode == "only" {
                    "archived"
                } else {
                    "rejected"
                }
            );
            assert_eq!(outcome["items"][0]["reviewId"], request["reviewId"]);
        }
        assert_eq!(
            array(&send("list", json!({"archived":true}))?, "items").len(),
            3
        );
        Ok(())
    })
}

#[test]
fn capsule_pending_review_recovers_once() -> Result<()> {
    with_services(|host, api, notes, _| {
        let note = id()?;
        let created = view_call(
            api,
            &notes,
            "notes/create",
            json!({"noteId":note,"requestId":id()?,"title":"Coast","body":"Before","tags":[]}),
        )?;
        let capsule = capture(host, json!([]))?;
        let review = id()?;
        let request = id()?;
        let original = file(
            host,
            "capsules",
            "read",
            json!({"fileId":capsule,"encoding":"utf8"}),
        )?;
        assert!(original["text"].is_string(), "{original}");
        let mut card: Value = serde_json::from_str(string(&original, "text"))?;
        card["reviewId"] = json!(review);
        file(
            host,
            "capsules",
            "write",
            json!({"fileId":capsule,"requestId":id()?,"expectedRevision":1,"fileExtension":"json","mime":original["mime"],"text":card.to_string()}),
        )?;
        let pending = json!({"reviewId":review,"requestId":review,"previousReviewId":null,"mode":"append","status":"pending","phase":"writing","items":[{"capsuleId":capsule,"revision":1,"claimId":id()?,"archiveId":id()?}],"title":"","body":"After","parentId":null,"failure":null,"noteId":note,"noteRequestId":request,"baseRevision":1,"baseVersionId":created["versionId"],"startId":id()?,"finishId":id()?,"failureId":id()?,"createdAt":"2026-04-09T00:00:00.000Z"});
        file(
            host,
            "capsules",
            "write",
            json!({"fileId":review,"requestId":review,"expectedRevision":0,"path":format!("reviews/{review}.json"),"fileExtension":"json","mime":"application/vnd.reeflat.capsule-review+json","text":pending.to_string()}),
        )?;
        let source = string(&created, "source").to_string() + "\nAfter";
        let progress = file(
            host,
            "notes",
            "upload.begin",
            json!({"fileId":note,"requestId":request,"expectedRevision":1,"fileExtension":"md","mime":"text/markdown","totalBytes":source.len()}),
        )?;
        let resume = || {
            invoke(
                host,
                "capsules",
                "review-reconcile",
                json!({"reviewId":review}),
            )
        };
        let outcome = || {
            invoke(
                host,
                "capsules",
                "archive-outcome",
                json!({"reviewId":review,"requestId":review}),
            )
        };
        assert_eq!(outcome()?["outcome"], "unknown");
        assert_eq!(resume()?["status"], "pending");
        let partial = file(
            host,
            "notes",
            "upload.append",
            json!({"requestId":request,"revision":progress["revision"],"offset":0,"text":source}),
        )?;
        assert_eq!(partial["ready"], true);
        for _ in 0..2 {
            assert_eq!(resume()?["status"], "archived");
        }
        assert_eq!(outcome()?["outcome"], "confirmed");
        let saved = view_call(api, &notes, "notes/read", json!({"fileId":note}))?;
        assert_eq!(saved["revision"], 2);
        assert_eq!(saved["text"], source);
        let receipt=unpack(host.scoped(actor(&host.binding("capsules")?)).invoke(&Context::default(),"api.invoke",Some(&raw(&json!({"provider":"notes","apiContractKey":"notes","operationId":"notes/reconcile","input":{"fileId":note,"requestId":request,"expectedRevision":1}}))?)))?;
        assert_eq!(receipt["status"], "committed");
        Ok(())
    })
}
