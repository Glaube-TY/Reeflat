use super::*;

fn events(host: &Arc<Host>) -> Result<Value> {
    let window = range();
    invoke(
        host,
        "calendar",
        "events",
        json!({"from":window["from"],"until":window["until"]}),
    )
}

#[test]
fn calendar_dialogs() -> Result<()> {
    with_services(|host, api, _, _| {
        let view = mobile_view(api, "calendar");
        let open = |key: &str, input| -> Result<Value> {
            let response = view_call(api, &view, &format!("calendar/{key}"), input)?;
            let description = call(
                api,
                "platform.views.describe",
                json!({"surfaceId":view["surfaceId"]}),
            );
            let request = description["dialogRequestId"].clone();
            assert!(request.is_string(), "{response}");
            Ok(request)
        };
        let transport = |request: &Value, action: &str, mut input: Value| {
            input["surfaceId"] = view["surfaceId"].clone();
            input["requestId"] = request.clone();
            unpack(api.invoke(
                &Context::default(),
                &format!("platform.dialogs.{action}"),
                Some(&raw(&input)?),
            ))
        };
        let finish = |request: &Value, rev: i32, confirmed: bool| -> Result<()> {
            let submit = || {
                transport(
                    request,
                    "submit",
                    json!({"revision":rev,"confirmed":confirmed}),
                )
            };
            submit()?;
            assert!(submit().is_err());
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let state = transport(request, "read", json!({}))?;
                if state["completed"] == true {
                    assert_eq!(state["code"], "");
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(15));
            }
            println!("contract calendar/submit-event confirmed={confirmed}");
            transport(request, "ack", json!({}))?;
            assert!(transport(request, "read", json!({})).is_err());
            Ok(())
        };
        let start = "2026-04-08T10:00:00.000Z";
        let end = "2026-04-08T11:00:00.000Z";
        let input = json!({"startAt":start,"endAt":end});
        let form = |request: &Value, title: &str| {
            let values = json!({"title":title,"start":start,"end":end,"reminder-enabled":false,"reminder":start});
            transport(
                request,
                "edit",
                json!({"revision":1,"valuesBase64":STANDARD.encode(encode(&values)?)}),
            )
        };
        assert_eq!(
            open("open-event", json!({"startAt":end,"endAt":start})),
            Err(INVALID)
        );
        assert_eq!(
            open("open-event", json!({"startAt":end,"endAt":end})),
            Err(INVALID)
        );
        finish(&open("open-event", input.clone())?, 1, false)?;
        assert_eq!(events(host)?["totalCount"], 0);
        let request = open("open-event", input)?;
        assert_eq!(form(&request, "Tide")?["revision"], 2);
        assert_eq!(
            transport(&request, "submit", json!({"revision":1,"confirmed":true})),
            Err(CONFLICT)
        );
        assert_eq!(transport(&request, "read", json!({}))?["revision"], 2);
        finish(&request, 2, true)?;
        let result = events(host)?;
        assert_eq!(result["totalCount"], 1);
        let event = &result["items"][0]["eventId"];
        assert_eq!(
            open("open-event", json!({"eventId":event,"id":id()?})),
            Err(INVALID)
        );
        finish(&open("open-event", json!({"id":event}))?, 1, false)?;
        let edit = open("open-event", json!({"eventId":event}))?;
        form(&edit, "波浪")?;
        finish(&edit, 2, true)?;
        let saved = events(host)?;
        assert_eq!(saved["items"][0]["revision"], 2);
        assert_eq!(saved["items"][0]["title"], "波浪");
        assert_eq!(
            invoke(
                host,
                "calendar",
                "delete-event",
                json!({"eventId":event,"requestId":id()?,"expectedRevision":1,"expectedVersionId":result["items"][0]["versionId"]})
            ),
            Err(CONFLICT)
        );
        let delete = || open("confirm-delete", json!({"eventId":event}));
        finish(&delete()?, 1, false)?;
        assert_eq!(events(host)?["totalCount"], 1);
        finish(&delete()?, 1, true)?;
        assert_eq!(events(host)?["totalCount"], 0);
        Ok(())
    })
}

fn source_keys(host: &Arc<Host>) -> Result<Vec<String>> {
    let page = invoke(host, "calendar", "sources", json!({}))?;
    Ok(array(&page, "items")
        .iter()
        .map(|v| string(v, "key").to_owned())
        .collect())
}

#[test]
fn three_calendar_sources() -> Result<()> {
    with_services(|host, api, notes, tasks| {
        let view = mobile_view(api, "calendar");
        let sources = || source_keys(host);
        let describe = || {
            call(
                api,
                "platform.views.describe",
                json!({"surfaceId":view["surfaceId"]}),
            )
        };
        let initial = describe();
        assert_eq!(
            initial["sourceDomains"],
            json!(["accounting", "notes", "tasks"])
        );
        let fetch = |provider: &str, window: Value| {
            view_call(
                api,
                &view,
                "calendar/source-items",
                json!({"provider":provider,"range":window}),
            )
        };
        assert_eq!(sources()?, ["accounting", "notes", "tasks"]);
        let note = id()?;
        view_call(
            api,
            &notes,
            "notes/create",
            json!({"noteId":note,"requestId":id()?,"title":"Tide","body":"Wave","tags":[]}),
        )?;
        let mut period = range();
        let now = time::OffsetDateTime::now_utc();
        for (key, days) in [("from", -1), ("until", 1)] {
            let day = now + time::Duration::days(days);
            period[key] = json!(format!("{}T00:00:00.000Z", day.date()));
            period[format!("{key}Day")] = json!(day.date().to_string());
        }
        assert_eq!(fetch("notes", period)?["items"][0]["id"], note);
        let task = id()?;
        view_call(
            api,
            &tasks,
            "tasks/create",
            json!({"taskId":task,"requestId":id()?,"values":{"title":"Coast","statusKey":"open","priorityKey":null,"sortKey":1,"startAt":null,"dueAt":"2026-04-08T09:00:00.000Z"}}),
        )?;
        let account = account(host, "USD", 0)?;
        invoke(host, "accounting", "save-entry", expense(&account)?)?;
        assert_eq!(fetch("accounting", range())?["items"], json!([]));
        enable_summary(host, api)?;
        let mut bad = range();
        bad["cursor"] = json!("broken");
        assert!(fetch("accounting", bad).is_err());
        assert_eq!(array(&fetch("tasks", range())?, "items").len(), 1);
        let daily = fetch("accounting", range())?;
        assert_eq!(daily["items"][0]["id"], "2026-04-08");
        let old = host.binding("accounting")?;
        let old_api = host.scoped(actor(&old));
        let disabled = disable(host, api, "accounting")?;
        assert_eq!(describe()["sourceDomains"], json!(["notes", "tasks"]));
        assert_eq!(sources()?, ["notes", "tasks"]);
        assert!(!old.current());
        assert!(fetch("accounting", range()).is_err());
        call(
            api,
            "platform.plugins.enable",
            json!({"key":"accounting","enabled":true,"revision":disabled["revision"]}),
        );
        assert_eq!(sources()?, ["accounting", "notes", "tasks"]);
        assert!(!old.current());
        assert_eq!(describe()["sourceDomains"], initial["sourceDomains"]);
        assert_ne!(describe()["sourceRevision"], initial["sourceRevision"]);
        assert!(
            old_api
                .invoke(
                    &Context::default(),
                    "accounting/calendar-items",
                    Some(&raw(&range())?)
                )
                .error
                .is_some()
        );
        assert_eq!(fetch("accounting", range())?, daily);
        Ok(())
    })
}

#[test]
fn calendar_source_directory_pages() -> Result<()> {
    with_services(|host, _, _, _| {
        for n in 0..14 {
            let key = format!("source{n:02}");
            let code = "reeflat.registerOperation('items',()=>null)";
            let mut spec = manifest(&key, code, &[("items", "read")]);
            spec["calendarSource"] = json!("items");
            let package = Arc::new(Package::builtin(&encode(
                &json!({"manifest":spec,"files":{"main.js":STANDARD.encode(code)}}),
            )?)?);
            let installation = id()?;
            host.save(&format!("plugin-installation:{key}"),None,&json!({"format":1,"installationId":installation,"revision":0,"descriptor":package.manifest,"digest":package.digest,"source":"bundled","installed":true,"enabled":true}))?;
            host.bindings.lock().unwrap().insert(
                key,
                Arc::new(Binding {
                    activation: id()?,
                    owner: Arc::downgrade(host),
                    package,
                    installation,
                    revision: 0,
                    builtin: true,
                    file_reader: Default::default(),
                    active: AtomicBool::new(true),
                    service: None,
                    registration: Mutex::new(None),
                    dependencies: vec![],
                }),
            );
        }
        let first = invoke(host, "calendar", "sources", json!({}))?;
        assert_eq!(array(&first, "items").len(), 16);
        assert_eq!(first["nextCursor"], first["items"][15]["key"]);
        let tail = invoke(
            host,
            "calendar",
            "sources",
            json!({"after":first["nextCursor"]}),
        )?;
        assert_eq!(array(&tail, "items").len(), 1);
        assert_eq!(tail["items"][0]["key"], "tasks");
        assert!(tail["nextCursor"].is_null());
        Ok(())
    })
}

#[test]
fn calendar_notifications() -> Result<()> {
    with_services(|host, api, _, _| {
        let account = id()?;
        host.accounts.test_account(&account);
        let send = |key: &str, input| invoke(host, "calendar", key, input);
        let now = time::OffsetDateTime::now_utc()
            .replace_nanosecond(0)
            .unwrap();
        let instant = |mins: i64| {
            (now + time::Duration::minutes(mins))
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap()
                .replace('Z', ".000Z")
        };
        let mut created = BTreeMap::new();
        for i in 0..6 {
            let event = id()?;
            let request = id()?;
            let receipt = send(
                "save-event",
                json!({"eventId":event,"requestId":request,"expectedRevision":0,"title":"Tide","startAt":instant(60+i),"endAt":instant(120+i),"reminderAt":instant(30+i)}),
            )?;
            assert_eq!(
                send("outcome", json!({"requestId":request}))?["status"],
                "committed"
            );
            created.insert(event, receipt);
        }
        let first = send("event-notifications", json!({}))?;
        assert_eq!(array(&first, "items").len(), 5);
        let next = send("event-notifications", json!({"cursor":first["nextCursor"]}))?;
        assert_eq!(array(&next, "items").len(), 1);
        assert!(next["nextCursor"].is_null());
        host.notification_tick()?;
        let list = host.notifications(
            &Context::default(),
            "platform.notifications.list",
            &json!({"feed":"upcoming","limit":10}),
        )?;
        assert_eq!(list["totalCount"], 6);
        let job = &list["items"][0];
        let open = || {
            host.notifications(
                &Context::default(),
                "platform.notifications.open",
                &json!({"jobId":job["jobId"]}),
            )
        };
        let target = string(job, "notificationId");
        assert_eq!(
            open()?,
            json!({"jobId":job["jobId"],"moduleKey":"calendar","viewKey":"main","detail":{"operationKey":"open-event","entityId":target}})
        );
        let view = mobile_view(api, "calendar");
        view_call(api, &view, "calendar/open-event", json!({"id":target}))?;
        let state = call(
            api,
            "platform.views.describe",
            json!({"surfaceId":view["surfaceId"]}),
        );
        assert!(is_id(string(&state, "dialogRequestId")));
        let click = |owner: &str| {
            host.notifications(
                &Context::default(),
                "platform.notifications.open",
                &notifications::test_click(host, job, 0, owner)?,
            )
        };
        assert_eq!(click(&id()?), Err(MISSING));
        assert_eq!(click(&account)?, open()?);
        host.accounts.invalidate();
        assert_eq!(open(), Err(DENIED));
        host.accounts.test_account(&account);
        send(
            "delete-event",
            json!({"eventId":target,"requestId":id()?,"expectedRevision":1,"expectedVersionId":created[target]["versionId"]}),
        )?;
        assert!(open().is_err());
        Ok(())
    })
}

#[test]
fn multiplexed_domain_clients_and_flood() -> Result<()> {
    with_services(|host, api, _, _| {
        let mut sessions = Vec::new();
        for _ in 0..10 {
            let mut ctx = Context::default();
            ctx.view_client = Some(id()?);
            ctx.transport = "http".into();
            ctx.browser_session = true;
            let sub = host.events(
                &ctx,
                "platform.events.subscribe",
                &json!({"operationId":"platform.events.entities","input":{}}),
            )?;
            let mut ids = Vec::new();
            for key in ["calendar", "tasks", "notes"] {
                let mut local = ctx.clone();
                local.transport.clear();
                let mount = json!({"mount":"mobilePrimary","pluginKey":key,"viewKey":"main"});
                let surface =
                    unpack(api.invoke(&local, "platform.views.open", Some(&raw(&mount)?)))?;
                if key == "calendar" {
                    assert_eq!(
                        surface["sourceDomains"],
                        json!(["accounting", "notes", "tasks"])
                    )
                }
                ids.push(surface["surfaceId"].clone());
            }
            sessions.push((ctx, sub["subscriptionId"].clone(), ids))
        }
        let surface_ids = sessions
            .iter()
            .flat_map(|s| s.2.iter().cloned())
            .collect::<Vec<_>>();
        let next = |ctx: &Context, stream: &Value, after: i64| {
            host.events(ctx,"platform.events.next",&json!({"subscriptionId":stream,"afterSequence":after,"surfaceIds":surface_ids,"waitMs":0}))
        };
        assert_eq!(next(&sessions[1].0, &sessions[0].1, 0), Err(DENIED));
        let mut other = sessions[0].0.clone();
        other.transport.clear();
        assert_eq!(next(&other, &sessions[0].1, 0), Err(DENIED));
        assert_eq!(
            host.events(
                &sessions[1].0,
                "platform.events.close",
                &json!({"subscriptionId":sessions[0].1})
            ),
            Err(DENIED)
        );
        let burst=(0..800).map(|n|json!({"domain":"accounting","type":"entry","entityId":n.to_string(),"serverSeq":n})).collect::<Vec<_>>();
        host.root.committed(&burst);
        for (ctx, stream, ids) in &sessions {
            let frame = next(ctx, stream, 0)?;
            assert_eq!(
                array(&frame, "controls")
                    .iter()
                    .map(|c| c["surfaceId"].clone())
                    .collect::<Vec<_>>(),
                *ids
            );
            assert_eq!(array(&frame, "value").len(), 1);
            assert_eq!(frame["value"][0]["kind"], "query.changed");
            assert_eq!(frame["value"][0]["serverSeq"], 799);
            assert_eq!(next(ctx, stream, 1)?["kind"], "idle");
        }
        host.root.committed(
            &(0..300)
                .map(|n| json!({"domain":format!("src{n}")}))
                .collect::<Vec<_>>(),
        );
        for (ctx, stream, _) in &sessions {
            assert_eq!(next(ctx, stream, 1)?["value"][0]["kind"], "resync");
        }
        host.root.committed(&[json!({"domain":"tasks"})]);
        for (ctx, stream, _) in &sessions {
            assert_eq!(next(ctx, stream, 2)?["value"][0]["domain"], "tasks");
            host.close_view_client(ctx.view_client.as_deref().unwrap());
            assert_eq!(next(ctx, stream, 3), Err(MISSING));
        }
        println!(
            "MULTIPLEX sessions=10 surfaces=30 flood=800 domainFrames=1 resync=300 isolated=true"
        );
        Ok(())
    })
}
