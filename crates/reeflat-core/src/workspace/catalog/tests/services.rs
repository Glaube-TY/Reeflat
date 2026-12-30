use super::*;
mod contracts;

pub(in crate::workspace) fn service_fixture() -> std::sync::MutexGuard<'static, ()> {
    use crate::workspace::tests::SERVICE_FIXTURES;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    SERVICE_FIXTURES[NEXT.fetch_add(1, Ordering::Relaxed) as usize % SERVICE_FIXTURES.len()]
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

pub(in crate::workspace::catalog) fn with_services(
    test: impl FnOnce(&Arc<Host>, &Broker, Value, Value) -> Result<()>,
) -> Result<()> {
    with_platform(None, test)
}
#[test]
fn assistant_registration_keeps_both_workbenches_available() -> Result<()> {
    let _fixtures = crate::workspace::tests::SERVICE_FIXTURES
        .each_ref()
        .map(|slot| slot.lock().unwrap_or_else(|error| error.into_inner()));
    let mut hosts = Vec::new();
    for _ in 0..2 {
        let (parent, _proof, root) = super::super::super::tests::create()?;
        let settings = parent.path().join("installation");
        std::fs::create_dir(&settings)?;
        let host = Host::new(
            Arc::new(root),
            Options {
                settings,
                installation: id()?,
                backend: "android".into(),
                frontend: "mobile".into(),
                capabilities: vec![],
                platform: None,
                force_safe: false,
            },
            builtin_packages()?,
        )?;
        hosts.push((parent, host));
    }
    for (_, host) in &hosts {
        let list = call(
            &host.api(),
            "platform.plugins.list",
            json!({"kind":"plugin"}),
        );
        let registered = array(&list, "items")
            .iter()
            .filter(|item| item["registered"] == true)
            .map(|item| string(item, "key"))
            .collect::<Vec<_>>();
        assert_eq!(
            registered,
            [
                "accounting",
                "assistant",
                "calendar",
                "capsules",
                "journal",
                "launcher",
                "notes",
                "tasks",
                "welcome"
            ]
        );
    }
    for (_, host) in &hosts {
        host.close();
    }
    Ok(())
}

#[test]
fn assistant_view_has_no_settings_authority() -> Result<()> {
    with_services(|host, api, _, _| {
        let view = call(
            api,
            "platform.views.open",
            json!({"mount":"mobilePrimary","pluginKey":"assistant","viewKey":"main"}),
        );
        let binding = host.binding("assistant")?;
        assert!(binding.builtin && binding.package.operations.is_empty());
        assert!(binding.service.is_none());
        assert!(host.binding("tasks")?.service.is_some());
        let scoped = host.scoped(actor(&binding));
        assert!(
            !scoped
                .discover(&Context::default())
                .iter()
                .any(|d| d.provider == "assistant")
        );
        for name in [
            "platform.plugins.api-access.read",
            "platform.plugins.api-access.operations",
            "platform.plugins.api-access.configure",
            "platform.local-api.remote-address.read",
            "platform.local-api.remote-address.write",
            "platform.agent.external.issue",
            "platform.agent.settings.read",
        ] {
            let input = json!({});
            assert!(unpack(scoped.invoke(&Context::default(), name, Some(&raw(&input)?))).is_err());
            assert!(view_call(api, &view, name, input).is_err());
        }
        let inactive = call(
            api,
            "platform.plugins.enable",
            json!({"key":"assistant","revision":binding.revision,"enabled":false}),
        );
        assert!(host.binding("assistant").is_err());
        call(
            api,
            "platform.plugins.enable",
            json!({"key":"assistant","revision":inactive["revision"],"enabled":true}),
        );
        assert!(!binding.current());
        assert!(host.binding("assistant")?.service.is_none());
        call(
            api,
            "platform.views.open",
            json!({"mount":"mobilePrimary","pluginKey":"assistant","viewKey":"main"}),
        );
        Ok(())
    })
}

fn desktop_view(host: &Host, api: &Broker, key: &str) -> Result<Value> {
    let state = call(api, "platform.workspaces.read", json!({}));
    let workspace = &state["workspaces"][0]["id"];
    let panel = id()?;
    call(
        api,
        "platform.workspaces.change",
        json!({"context":host.context(),"requestId":id()?,"action":"createPanel","workspaceId":workspace,"panelId":panel,"moduleKey":key,"viewKey":"main","state":state["state"]}),
    );
    Ok(call(
        api,
        "platform.views.open",
        json!({"mount":"desktop","key":key,"workspaceId":workspace,"panelId":panel,"viewKey":"main","dialogs":true}),
    ))
}
pub(in crate::workspace::catalog) fn with_platform(
    platform: Option<Arc<dyn Platform>>,
    test: impl FnOnce(&Arc<Host>, &Broker, Value, Value) -> Result<()>,
) -> Result<()> {
    let _fixture = service_fixture();
    let (parent, _proof, root) = super::super::super::tests::create()?;
    let settings = parent.path().join("installation");
    std::fs::create_dir(&settings)?;
    let host = Host::new(
        Arc::new(root),
        Options {
            settings,
            installation: id()?,
            backend: if platform.is_some() {
                "windows"
            } else {
                "android"
            }
            .into(),
            frontend: if platform.is_some() {
                "desktop"
            } else {
                "mobile"
            }
            .into(),
            capabilities: platform
                .iter()
                .flat_map(|native| {
                    [
                        "system.files.open",
                        "system.links.open",
                        "system.resources.read",
                        "system.resources.open",
                        "system.resources.select",
                        "system.resources.context-menu",
                        "system.desktop.context-menu",
                        "system.programs.select",
                        "system.programs.open",
                        "system.programs.icon",
                        "system.desktop.open",
                        "system.applications.open",
                        "system.links.icon",
                        "system.launch.outcome",
                    ]
                    .into_iter()
                    .filter(|name| native.supports(name))
                    .map(str::to_owned)
                })
                .collect(),
            platform,
            force_safe: false,
        },
        builtin_packages()?,
    )?;
    let api = host.api();
    let open = |plugin: &str| {
        call(
            &api,
            "platform.views.open",
            json!({"mount":"mobilePrimary","pluginKey":plugin,"viewKey":"main","dialogs":true}),
        )
    };
    let notes = if host.options.platform.is_some() {
        desktop_view(&host, &api, "notes")?
    } else {
        open("notes")
    };
    let tasks = if host.options.platform.is_some() {
        Value::Null
    } else {
        open("tasks")
    };
    let result = test(&host, &api, notes, tasks);
    host.close();
    result
}
pub(in crate::workspace) fn view_call(
    api: &Broker,
    view: &Value,
    operation: &str,
    input: Value,
) -> Result<Value> {
    let outcome = api.invoke(
        &Context::default(),
        "platform.views.invoke",
        Some(&raw(
            &json!({"surfaceId":view["surfaceId"],"operationId":operation,"input":input}),
        )?),
    );
    if let Some(error) = &outcome.error {
        eprintln!("{operation}: {error:?}");
    }
    unpack(outcome)
}

#[test]
fn closed_view_releases_file_snapshot_and_cancels_queued_append() -> Result<()> {
    with_services(|host, api, notes, _| {
        let file = id()?;
        let request = id()?;
        let binding = host.binding("notes")?;
        let scoped = host.scoped(actor(&binding));
        call(
            &scoped,
            "files.write",
            json!({"fileId":file,"requestId":id()?,"expectedRevision":0,"text":"page"}),
        );
        call(
            &scoped,
            "files.upload.begin",
            json!({"fileId":file,"requestId":request,"expectedRevision":1,"totalBytes":1}),
        );
        let query = json!({"fileId":file,"encoding":"utf8"});
        for _ in 0..2 {
            assert_eq!(
                view_call(api, &notes, "files.read.chunk", query.clone())?["text"],
                "page"
            );
        }
        assert_eq!(host.root.file_cache.lock().unwrap().usage(), (1, 4));
        let queue = &host.root.writes;
        let serving = queue.serving.lock().unwrap();
        let first = queue.next.load(Ordering::Acquire);
        std::thread::scope(|threads| {
            let writing = threads.spawn(|| {
                view_call(
                    api,
                    &notes,
                    "files.upload.append",
                    json!({"requestId":request,"offset":0,"revision":0,"text":"x"}),
                )
            });
            let started = std::time::Instant::now();
            while queue.next.load(Ordering::Acquire) == first
                && !writing.is_finished()
                && started.elapsed() < Duration::from_secs(5)
            {
                std::thread::yield_now();
            }
            let queued = queue.next.load(Ordering::Acquire) != first;
            host.suspend_views();
            drop(serving);
            assert!(writing.join().unwrap().is_err());
            assert!(queued);
        });
        assert_eq!(host.root.file_cache.lock().unwrap().usage(), (0, 0));
        assert_eq!(
            call(&scoped, "files.upload.state", json!({"requestId":request}))["receivedBytes"],
            0
        );
        assert!(view_call(api, &notes, "files.read.chunk", query).is_err());
        Ok(())
    })
}

#[test]
fn stale_browser_layout_cannot_commit_a_panel_or_change_replay() -> Result<()> {
    let native = Arc::new(AttachmentViewer(AtomicU64::new(0)));
    with_platform(Some(native), |host, api, notes, _| {
        let mut first = Context::default();
        first.browser_desktop = true;
        first.browser_session = true;
        first.view_client = Some(id()?);
        let mut second = first.clone();
        second.view_client = Some(id()?);
        let change = "platform.workspaces.change";
        let workspace = string(&notes, "workspaceId");
        let panel = string(&notes, "panelId");
        let original = host.root.read_workbench()?;
        let request = id()?;
        let mut command = json!({
            "action":"createPanel","workspaceId":workspace,"panelId":id()?,
            "moduleKey":"notes","viewKey":"main","context":host.context(),
            "requestId":request,"state":original["state"]
        });
        let submit = |input: &Value| host.workbench(&second, change, &encode(input)?);
        assert_eq!(submit(&command), Err(INVALID));
        command["layoutStates"] = json!({});
        assert_eq!(submit(&command), Err(CONFLICT));
        for member in array(&original, "panels") {
            let key = string(member, "panelId");
            let layout = host.root.panel_layout(&host.device, workspace, key, None)?;
            command["layoutStates"][key] = json!(layout.layout_state);
        }
        let update = json!({
            "workspaceId":workspace,"panelId":panel,"context":host.context(),
            "layoutState":command["layoutStates"][panel],
            "layout":{"x":0,"y":0,"width":0.5,"height":1,"locked":false,"zIndex":0,"viewConfigJson":"{}"}
        });
        let saved = host.workbench(
            &first,
            "platform.workspaces.layout.write",
            &encode(&update)?,
        )?;
        assert_eq!(submit(&command), Err(CONFLICT));
        assert_eq!(
            unpack(api.invoke(&Context::default(), change, Some(&raw(&command)?))),
            Err(CONFLICT)
        );
        assert_eq!(host.root.read_workbench()?, original);
        {
            let stores = host.root.inner.lock().unwrap();
            for (index, table) in [
                (1, "local_commits"),
                (1, "local_command_receipts"),
                (3, "platform_command_intents"),
            ] {
                let sql = format!("SELECT 1 FROM {table} WHERE request_id=?");
                assert!(!stores.db[index].prepare(&sql)?.exists([&request])?);
            }
        }
        command["layoutStates"][panel] = saved["layoutState"].clone();
        let accepted = submit(&command)?;
        command["layoutStates"] = json!({});
        assert_eq!(submit(&command)?, accepted);
        let stores = host.root.inner.lock().unwrap();
        for (index, sql) in [
            (
                1,
                "SELECT command_json FROM local_commits WHERE request_id=?",
            ),
            (
                3,
                "SELECT input_json FROM platform_command_intents WHERE request_id=?",
            ),
        ] {
            let body: String = stores.db[index].query_row(sql, [&request], |row| row.get(0))?;
            assert!(!body.contains("layoutStates"));
        }
        Ok(())
    })
}

#[test]
fn desktop_panel_move_is_idempotent_and_requires_a_canvas() -> Result<()> {
    let native = Arc::new(AttachmentViewer(AtomicU64::new(0)));
    with_platform(Some(native), |host, api, notes, _| {
        let change = "platform.workspaces.change";
        let read = || call(api, "platform.workspaces.read", json!({}));
        let before = read();
        let target = id()?;
        let created = call(
            api,
            change,
            json!({"action":"create","context":host.context(),"requestId":id()?,"state":before["state"],"name":"Target","workspaceId":target}),
        );
        let moving = json!({
            "action":"movePanel","requestId":id()?,"context":host.context(),
            "fromWorkspaceId":notes["workspaceId"],"workspaceId":target,"panelId":notes["panelId"],
            "moduleKey":"notes","viewKey":"main","state":created["state"]
        });
        let initial = read();
        let mut automated = Context::default();
        automated.agent_provider = Some("reeflat/platform".into());
        let mut adding = moving.clone();
        adding.as_object_mut().unwrap().remove("fromWorkspaceId");
        adding["action"] = json!("createPanel");
        adding["panelId"] = json!(id()?);
        for request in [&moving, &adding] {
            assert_eq!(
                host.workbench(&automated, change, &encode(request)?),
                Err(CANVAS_REQUIRED)
            );
        }
        let mut stale = moving.clone();
        stale["requestId"] = json!(id()?);
        stale["state"] = before["state"].clone();
        let rejected =
            |input: &Value| unpack(api.invoke(&Context::default(), change, Some(&raw(input)?)));
        assert_eq!(rejected(&stale), Err(CONFLICT));
        assert_eq!(read(), initial);
        let confirmed = call(api, change, moving.clone());
        assert_eq!(confirmed, call(api, change, moving.clone()));
        assert_eq!(rejected(&adding), Err(CONFLICT));
        let after = call(
            api,
            "platform.workspaces.read",
            json!({"workspaceId":notes["workspaceId"]}),
        );
        let destination = call(
            api,
            "platform.workspaces.read",
            json!({"workspaceId":target}),
        );
        assert_eq!(after["state"], destination["state"]);
        assert!(
            !array(&after, "panels")
                .iter()
                .any(|panel| panel["panelId"] == notes["panelId"])
        );
        assert_eq!(
            array(&initial, "panels").len(),
            array(&after, "panels").len() + array(&destination, "panels").len()
        );
        assert_eq!(array(&destination, "panels").len(), 1);
        let member = array(&destination, "panels")
            .iter()
            .find(|panel| panel["panelId"] == notes["panelId"])
            .unwrap();
        assert_eq!(member["workspaceId"], target);
        assert_eq!(member["moduleKey"], "notes");
        Ok(())
    })
}

#[test]
fn desktop_surfaces_cross_workspaces_with_fair_browser_limits() -> Result<()> {
    let native = Arc::new(AttachmentViewer(AtomicU64::new(0)));
    with_platform(Some(native), |host, api, notes, _| {
        call(
            api,
            "platform.views.close",
            json!({"surfaceId":notes["surfaceId"]}),
        );
        let change = "platform.workspaces.change";
        let first = notes["workspaceId"].clone();
        let second = json!(id()?);
        let before = call(api, "platform.workspaces.read", json!({}));
        let mut current = call(
            api,
            change,
            json!({"action":"create","context":host.context(),"requestId":id()?,"state":before["state"],"name":"Second","workspaceId":second}),
        );
        let mut panels = Vec::new();
        for index in 0..33 {
            let workspace = if index < 2 { &first } else { &second };
            let panel = id()?;
            current = call(
                api,
                change,
                json!({"action":"createPanel","context":host.context(),"requestId":id()?,"state":current["state"],"workspaceId":workspace,"panelId":panel,"moduleKey":"notes","viewKey":"main"}),
            );
            panels.push(json!({"mount":"desktop","key":"notes","viewKey":"main","workspaceId":workspace,"panelId":panel,"dialogs":true}));
        }
        let mut clients = Vec::new();
        for _ in 0..5 {
            let mut client = Context::default();
            client.view_client = Some(id()?);
            client.browser_desktop = true;
            client.browser_session = true;
            clients.push(client);
        }
        let open =
            |ctx: &Context, input: &Value| unpack(host.view(ctx, "platform.views.open", input)?);
        panels[32]["dialogs"] = json!(false);
        for client in &clients[..4] {
            for panel in &panels[..32] {
                open(client, panel)?;
            }
            assert_eq!(open(client, &panels[32]), Err(BUSY));
        }
        assert_eq!(host.views.lock().unwrap().len(), 128);
        assert_eq!(open(&clients[4], &panels[0]), Err(BUSY));
        host.close_view_client(clients[0].view_client.as_deref().unwrap());
        assert_eq!(host.views.lock().unwrap().len(), 96);
        open(&clients[4], &panels[0])?;
        assert_eq!(open(&clients[4], &panels[0]), Err(CONFLICT));
        for client in &clients[1..] {
            host.close_view_client(client.view_client.as_deref().unwrap());
        }
        assert_eq!(host.views.lock().unwrap().len(), 0);
        Ok(())
    })
}

#[test]
fn workspace_restore_and_reparent_respect_capacity_and_instances() -> Result<()> {
    let native = Arc::new(AttachmentViewer(AtomicU64::new(0)));
    with_platform(Some(native), |host, _, notes, _| {
        let original = host.root.read_workbench()?;
        let source = &notes["workspaceId"];
        let target = id()?;
        let first = array(&original, "panels")
            .iter()
            .find(|p| p["moduleKey"] == "welcome")
            .unwrap();
        let change = |mut command: Value| {
            command["context"] = json!(host.context());
            command["state"] = host.root.read_workbench()?["state"].clone();
            command["requestId"] = json!(id()?);
            host.workbench(
                &Context::default(),
                "platform.workspaces.change",
                &encode(&command)?,
            )
        };
        change(json!({"action":"create","workspaceId":target,"name":"Target"}))?;
        change(json!({"action":"remove","workspaceId":source}))?;
        let second = id()?;
        change(
            json!({"action":"createPanel","workspaceId":target,"panelId":second,"moduleKey":"welcome","viewKey":"main"}),
        )?;
        let welcome = json!({"action":"reparent","workspaceId":target,"panelId":first["panelId"],"moduleKey":"welcome","viewKey":"main"});
        assert_eq!(change(welcome.clone()), Err(CONFLICT));
        {
            let stores = host.root.inner.lock().unwrap();
            let tx = stores.db[1].unchecked_transaction()?;
            for _ in 0..2046 {
                let panel = id()?;
                database::reserve(&tx, &panel, "workspace-panel")?;
                tx.execute(
                    "INSERT INTO workspace_panels VALUES(?,?,'notes','main',1,1,NULL)",
                    params![panel, target],
                )?;
            }
            tx.commit()?;
        }
        change(
            json!({"action":"reparent","workspaceId":target,"panelId":notes["panelId"],"moduleKey":"notes","viewKey":"main"}),
        )?;
        let full = host.root.read_workbench()?;
        assert_eq!(array(&full, "panels").len(), 2048);
        let recover = json!({"action":"recover","workspaceId":source});
        assert_eq!(change(welcome), Err(CONFLICT));
        assert_eq!(host.root.read_workbench()?, full);
        change(recover)?;
        let snapshot = |workspace: &Value| {
            host.root
                .workbench_page(&json!({"workspaceId":workspace}), "")
        };
        let recovered = snapshot(source)?;
        let restored = snapshot(&json!(target))?;
        assert_eq!(array(&restored, "panels").len(), 2048);
        assert_eq!(array(&recovered, "panels").len(), 1);
        assert_eq!(recovered["panels"][0]["panelId"], first["panelId"]);
        assert!(array(&recovered, "displaced").is_empty());
        change(json!({"action":"removePanel","workspaceId":target,"panelId":second}))?;
        assert_eq!(array(&snapshot(&json!(target))?, "panels").len(), 2047);
        assert_eq!(snapshot(source)?["panels"], recovered["panels"]);
        Ok(())
    })
}

#[test]
fn notes_fault_after_commit_preserves_receipt_and_discovery() -> Result<()> {
    with_services(|host, api, notes, _| {
        let binding = host.binding("notes")?;
        let scoped = host.scoped(actor(&binding));
        let service = binding.service.as_ref().unwrap();
        let ctx = Context::default();
        let note = id()?;
        let request = id()?;
        let create =
            json!({"noteId":note,"requestId":request,"title":"Islet","body":"Coast","tags":[]});
        let mut writes = 0;
        let fault = service.invoke("operation", "create", &create, |method, input| {
            let raw = serde_json::from_str::<Box<RawValue>>(input).unwrap();
            let result = scoped.invoke(&ctx, method, Some(&raw));
            let may_write = result.may_write;
            let value = unpack(result).unwrap();
            if method == "files.write" {
                writes += 1;
                assert!(may_write);
                return reeflat_runner::Reply {
                    envelope: json!({"value":"x".repeat(320000)}),
                    may_write,
                };
            }
            reeflat_runner::Reply {
                envelope: json!({"value":value}),
                may_write,
            }
        });
        assert_eq!(fault, Err(reeflat_runner::Rejection::Unknown));
        host.retire();
        assert!(Arc::ptr_eq(&binding, &host.binding("notes")?));
        assert!(
            scoped
                .discover(&ctx)
                .iter()
                .any(|op| op.operation_id == "notes/create")
        );
        let saved = view_call(api, &notes, "notes/read", json!({"fileId":note}))?;
        assert!(string(&saved, "text").contains("Coast"));
        assert_eq!(saved["revision"], 1);
        assert_eq!(writes, 1);
        Ok(())
    })
}

#[test]
#[ignore]
fn large_notes_workspace_resolves_known_references_without_listing() -> Result<()> {
    with_services(|host, api, notes, _| {
        use std::time::Instant;
        let asset = id()?;
        let contents = b"shore,ridge\n";
        let stage = host
            .attachment_writer(Some(contents.len() as u64))?
            .import(&contents[..])?;
        let request = json!({"assetId":asset,"requestId":id()?,"metadataId":id()?,"metadataRequestId":id()?,"hash":stage["hash"],"name":"coast.csv","extension":"csv","length":stage["size"],"ticket":stage["ticket"]});
        let saved = view_call(api, &notes, "notes/asset-begin", request)?;
        assert_eq!(saved["asset"]["assetId"], asset);
        let binding = host.binding("notes")?;
        let scoped = host.scoped(actor(&binding));
        let service = binding.service.as_ref().unwrap();
        let ctx = Context::default();
        let ids = (0..4338).map(|_| id()).collect::<Result<Vec<_>>>()?;
        let mut chunks = std::collections::HashMap::new();
        let mut files = Vec::new();
        for (index, note) in ids.iter().enumerate() {
            let title = if index == 2 {
                "Page 1".to_owned()
            } else {
                format!("Page {index}")
            };
            let parent = if index == 2 {
                format!("\"parentId\": \"{}\"\n", ids[0])
            } else {
                String::new()
            };
            let text = format!(
                "---\n\"id\": \"{note}\"\n\"title\": \"{title}\"\n\"tags\": []\n\"created\": \"2026-12-01T00:00:00.000Z\"\n\"updated\": \"2026-12-01T00:00:00.000Z\"\n{parent}---\n"
            );
            let mut file = json!({"fileId":note,"fileExtension":"md","mime":"text/markdown","revision":1,"versionId":id()?,"contentHash":digest(&text),"deleted":false,"size":text.len()});
            files.push(file.clone());
            file["offset"] = json!(0);
            file["nextOffset"] = Value::Null;
            file["text"] = json!(text);
            chunks.insert(note.clone(), file);
        }
        let longest = std::cell::Cell::new(0);
        let invoke = |key: &str, request: Value, direct: bool| {
            let start = Instant::now();
            let mut reads = 0;
            let mut turn = start;
            let result=service.invoke("operation",key,&request,|method,input|{
                longest.set(longest.get().max(turn.elapsed().as_micros()));
                let args:Value=serde_json::from_str(input).unwrap();
                let value=match method {
                    "files.list"=>{
                        let limit=args["limit"].as_u64().unwrap() as usize;
                        if direct {assert_eq!(limit,1);assert!(args["cursor"].is_string());}
                        let offset=args["cursor"].as_str().map_or(0,|cursor|cursor.parse::<usize>().unwrap());
                        let end=(offset+limit).min(files.len());
                        json!({"items":&files[offset..end],"state":"stable","conflictCount":0,"nextCursor":(end<files.len()).then(||end.to_string())})
                    }
                    "files.index.displays" if !direct=>Value::Null,
                    "files.index.summaries" if direct=>{
                        let page=args["fileIds"].as_array().unwrap();
                        assert!(page.len()<=5);
                        Value::Array(page.iter().map(|key|chunks[key.as_str().unwrap()].clone()).collect())
                    }
                    "files.read.chunk" if chunks.contains_key(string(&args,"fileId"))=>{
                        reads+=1;
                        chunks[string(&args,"fileId")].clone()
                    }
                    _=>{
                        let raw=serde_json::from_str::<Box<RawValue>>(input).unwrap();
                        let reply=scoped.invoke(&ctx,method,Some(&raw));
                        assert!(!reply.may_write,"{method}");
                        unpack(reply).unwrap()
                    }
                };
                turn=Instant::now();
                reeflat_runner::Reply{envelope:json!({"value":value}),may_write:false}
            }).unwrap_or_else(|reason|panic!("{key} {request}: {reason:?}"));
            longest.set(longest.get().max(turn.elapsed().as_micros()));
            if direct {
                assert!(reads <= 3);
                println!(
                    "reference_direct_us={} header_reads={reads}",
                    start.elapsed().as_micros()
                );
            }
            result
        };
        let insert = json!({"fileId":ids[2],"kind":"asset","targetId":asset});
        let resolved = invoke("resolve-reference", insert.clone(), true);
        assert_eq!(resolved["hash"], stage["hash"]);
        let link = json!({"fileId":ids[0],"kind":"note","targetId":ids[2]});
        let qualified = invoke("resolve-reference", link.clone(), true);
        assert_eq!(
            invoke(
                "resolve-reference",
                json!({"fileId":ids[2],"reference":format!("rf-asset:{asset}")}),
                true
            ),
            resolved
        );
        for mut query in [
            json!({"kind":"all"}),
            json!({"kind":"link-targets","query":"Page"}),
        ] {
            longest.set(0);
            let mut completed = 0;
            let mut slowest = 0;
            loop {
                let start = Instant::now();
                let page = invoke("workspace", query.clone(), false);
                slowest = slowest.max(start.elapsed().as_micros());
                if page["loading"].is_null() {
                    assert_eq!(page["totalCount"], files.len());
                    let mut follow = query.clone();
                    follow.as_object_mut().unwrap().remove("continuation");
                    let order = if query["kind"] == "all" {
                        "title"
                    } else {
                        "path"
                    };
                    let mut prior = String::new();
                    let mut seen = std::collections::HashSet::new();
                    let mut next = page;
                    loop {
                        for item in next["items"].as_array().unwrap() {
                            assert!(seen.insert(string(item, "fileId").to_owned()));
                            assert!(prior.as_str() <= string(item, order));
                            prior = string(item, order).to_owned();
                        }
                        if next["nextCursor"].is_null() {
                            break;
                        }
                        follow["cursor"] = next["nextCursor"].clone();
                        next = invoke("workspace", follow.clone(), false);
                    }
                    assert_eq!(seen.len(), files.len());
                    break;
                }
                let count = page["loading"]["completed"].as_u64().unwrap();
                assert!(count > completed);
                completed = count;
                query["continuation"] = page["loading"]["cursor"].clone();
            }
            println!(
                "workspace_kind={} progress={completed} max_operation_us={slowest} max_turn_upper_us={}",
                query["kind"],
                longest.get()
            );
        }
        let href = json!({"fileId":ids[2],"href":resolved["href"]});
        assert_eq!(invoke("resolve-reference", href, false), resolved);
        assert_eq!(invoke("resolve-reference", insert, true), resolved);
        assert_eq!(invoke("resolve-reference", link, true), qualified);
        assert_eq!(
            invoke(
                "resolve-reference",
                json!({"fileId":ids[0],"wiki":qualified["wiki"]}),
                false
            ),
            qualified
        );
        Ok(())
    })
}

#[test]
fn cold_index_builtin_notes() -> Result<()> {
    with_services(|_host, api, notes, _tasks| {
        let invoke = |key: &str, input| view_call(api, &notes, &format!("notes/{key}"), input);
        let parent = id()?;
        for n in 0..9 {
            let mut request = json!({"noteId":if n==0{parent.clone()}else{id()?},"requestId":id()?,"title":format!("Coast {n}"),"body":"Wave","tags":["shore"]});
            if n == 8 {
                request["parentId"] = json!(parent);
            }
            assert_eq!(invoke("create", request)?["published"], true);
        }
        let mut request = json!({"limit":5});
        let mut roots = std::collections::HashSet::new();
        for _ in 0..16 {
            let page = invoke("list-children", request.clone())?;
            if let Some(cursor) = page["loading"]["cursor"].as_str() {
                request["continuation"] = json!(cursor);
                continue;
            }
            assert_eq!(page["totalCount"], 8);
            for row in page["items"].as_array().unwrap() {
                assert!(roots.insert(string(row, "fileId").to_owned()));
            }
            let Some(cursor) = page["nextCursor"].as_str() else {
                break;
            };
            request = json!({"cursor":cursor,"limit":5});
        }
        assert_eq!(roots.len(), 8);
        assert_eq!(
            invoke("list-children", json!({"parentId":parent,"limit":5}))?["totalCount"],
            1
        );
        let mut topic = json!({"keyword":"Coast","tag":"shore","count":10,"offset":0});
        let mut ids = std::collections::HashSet::new();
        for _ in 0..16 {
            let page = invoke("topic-page", topic.clone())?;
            topic["state"] = page["state"].clone();
            if page["pending"] == true {
                continue;
            }
            let rows = page["items"].as_array().unwrap();
            for item in rows {
                assert!(ids.insert(string(item, "fileId").to_owned()));
            }
            if rows.len() < 5 {
                break;
            }
            topic["offset"] = json!(5);
        }
        assert_eq!(ids.len(), 9);
        let mut query = json!({"query":"Coast","limit":5,"locale":"zh"});
        for _ in 0..24 {
            let page = invoke("search", query.clone())?;
            for row in page["items"].as_array().unwrap() {
                assert!(ids.remove(string(row, "id")));
            }
            let Some(cursor) = page["nextCursor"].as_str() else {
                assert!(ids.is_empty());
                return Ok(());
            };
            query["cursor"] = json!(cursor);
        }
        panic!("search did not terminate")
    })
}
#[test]
fn builtin_service_round_trip() -> Result<()> {
    with_services(|host, api, notes, tasks| {
        let invoke = |view: &Value, operation: &str, input: Value| {
            call(
                api,
                "platform.views.invoke",
                json!({"surfaceId":view["surfaceId"],"operationId":operation,"input":input}),
            )
        };
        let note = id()?;
        let create =
            json!({"noteId":note,"requestId":id()?,"title":"Test","body":"正文","tags":[]});
        let saved = invoke(&notes, "notes/create", create);
        assert_eq!(saved["published"], true);
        let page = invoke(&notes, "notes/read", json!({"fileId":note}));
        assert_eq!(page["text"], saved["source"]);
        invoke(&tasks, "tasks/new-task", json!({}));
        let surface = &tasks["surfaceId"];
        let state = call(api, "platform.views.describe", json!({"surfaceId":surface}));
        assert!(is_id(string(&state, "dialogRequestId")));
        let descriptors = ["notes", "tasks"]
            .into_iter()
            .flat_map(|key| {
                host.scoped(actor(&host.binding(key).unwrap()))
                    .discover(&Context::default())
            })
            .filter(|d| !d.provider.is_empty())
            .map(|d| (d.operation_id.clone(), d))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(descriptors.len(), 167);
        for operation in ["tasks/task-tags", "tasks/change-tag"] {
            assert!(descriptors.contains_key(operation));
        }
        println!(
            "SERVICE_DESCRIPTORS {}",
            serde_json::to_string(&descriptors)?
        );
        let transport = |action: &str, mut input: Value| {
            input["surfaceId"] = surface.clone();
            input["requestId"] = state["dialogRequestId"].clone();
            unpack(api.invoke(
                &Context::default(),
                &format!("platform.dialogs.{action}"),
                Some(&raw(&input)?),
            ))
        };
        assert_eq!(transport("read", json!({}))?["revision"], 1);
        let values =
            json!({"title":"新任务","completed":false,"priority":"none","start":"","due":""});
        assert_eq!(
            transport(
                "edit",
                json!({"revision":1,"valuesBase64":STANDARD.encode(encode(&values)?)})
            )?["revision"],
            2
        );
        assert_eq!(
            transport("submit", json!({"revision":1,"confirmed":true})),
            Err(CONFLICT)
        );
        transport("submit", json!({"revision":2,"confirmed":true}))?;
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let result = transport("read", json!({}))?;
            if result["completed"] == true {
                assert_eq!(result["code"], "");
                break;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(25));
        }
        transport("ack", json!({}))?;
        let page = invoke(&tasks, "tasks/browse", json!({}));
        assert_eq!(page["items"][0]["title"], "新任务");
        let menu = call(
            api,
            "platform.views.menu.open",
            json!({"surfaceId":surface,"keys":["delete-task"],"input":{"id":page["items"][0]["id"]}}),
        );
        let token = json!({"surfaceId":surface,"id":menu["id"],"key":"delete-task"});
        let result = call(api, "platform.views.menu.invoke", token.clone());
        assert!(is_id(string(&result["result"], "requestId")));
        assert!(
            api.invoke(
                &Context::default(),
                "platform.views.menu.invoke",
                Some(&raw(&token)?)
            )
            .error
            .is_some()
        );
        Ok(())
    })
}

#[test]
fn installed_services_reopen() -> Result<()> {
    let _fixture = service_fixture();
    let (parent, proof, root) = super::super::super::tests::create()?;
    let generation = root.generation();
    let settings = parent.path().join("installation");
    std::fs::create_dir(&settings)?;
    let installation = id()?;
    let options = || Options {
        settings: settings.clone(),
        installation: installation.clone(),
        backend: "android".into(),
        frontend: "mobile".into(),
        capabilities: vec![],
        platform: None,
        force_safe: false,
    };
    let mut initial = builtin_packages()?;
    initial.retain(|p| !contracts::PLUGINS.contains(&p.key()));
    let first = Host::new(Arc::new(root), options(), initial)?;
    let notes = first.previous("notes").unwrap();
    let tasks = first.previous("tasks").unwrap();
    let waiting = {
        let api = first.api();
        let surface = call(
            &api,
            "platform.views.open",
            json!({"mount":"mobilePrimary","pluginKey":"notes","viewKey":"main","dialogs":true}),
        );
        let note = id()?;
        view_call(
            &api,
            &surface,
            "notes/create",
            json!({"noteId":note,"requestId":id()?,"title":"Test","body":"","tags":[]}),
        )?;
        let choice = view_call(&api, &surface, "notes/task-links", json!({"id":note}))?;
        let send = |action: &str, request: &Value, mut input: Value| {
            input["surfaceId"] = surface["surfaceId"].clone();
            input["requestId"] = request.clone();
            call(&api, &format!("platform.dialogs.{action}"), input)
        };
        let selection = &choice["requestId"];
        let edit = |request: &Value, values: &str| {
            send(
                "edit",
                request,
                json!({"revision":1,"valuesBase64":STANDARD.encode(values)}),
            )
        };
        assert_eq!(edit(selection, r#"{"selection":"new"}"#)["revision"], 2);
        send("submit", selection, json!({"revision":2,"confirmed":true}));
        let deadline = Instant::now() + Duration::from_secs(5);
        while send("read", selection, json!({}))["completed"] != true {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
        send("ack", selection, json!({}));
        let form = call(
            &api,
            "platform.views.describe",
            json!({"surfaceId":surface["surfaceId"]}),
        )["dialogRequestId"]
            .clone();
        assert_eq!(edit(&form, r#"{"title":"shore"}"#)["revision"], 2);
        form
    };
    first.close();
    drop(first);
    let root = Root::open(
        &parent.path().join("active"),
        crate::workspace::Intent::Resume {
            expected: &generation.space_id,
        },
        proof,
    )?;
    let reopened = Host::new(Arc::new(root), options(), builtin_packages()?)?;
    assert_eq!(reopened.previous("notes").unwrap(), notes);
    assert_eq!(reopened.previous("tasks").unwrap(), tasks);
    let drafts = reopened.retained_dialogs("notes", &reopened.binding("notes")?.installation)?;
    let draft = drafts
        .iter()
        .find(|draft| waiting == draft.request_id)
        .ok_or(MISSING)?;
    assert_eq!(draft.phase, "waiting");
    assert_eq!(draft.revision, 2);
    assert_eq!(
        draft.raw_values.as_ref().unwrap().get(),
        r#"{"title":"shore"}"#
    );
    assert!(reopened.binding("assistant")?.service.is_none());
    for key in ["notes", "tasks", "welcome", "assistant"]
        .into_iter()
        .chain(contracts::PLUGINS)
    {
        assert!(reopened.binding(key)?.current());
    }
    reopened.close();
    Ok(())
}

fn recurrence(month: u32, day: u32, hour: u32) -> Value {
    json!({"rule":{"frequencyKey":"daily","interval":1,"weekdays":[]},"schedule":{"timezoneId":"America/New_York","anchorKind":"start","anchorLocal":{"year":2026,"month":month,"day":day,"hour":hour,"minute":30},"dueOffsetMinutes":null}})
}

#[test]
fn reminder_owner_lookup_skips_only_missing_records() -> Result<()> {
    let _guard = service_fixture();
    let service = builtin_packages()?
        .into_iter()
        .find(|package| package.key() == "tasks")
        .unwrap()
        .service(true)?
        .unwrap();
    for (kind, operation) in [
        ("task", "ordinary-notifications"),
        ("series", "series-notifications"),
    ] {
        let owner = id()?;
        let plan = |code: &str| {
            service.invoke("operation", operation, &json!({}), |method, encoded| {
                let envelope = match method {
                    "data.list" => json!({"value":{"items":[{"enabled":true,format!("{kind}Id"):owner}],"nextCursor":"next"}}),
                    "data.get" => {
                        let query: Value = serde_json::from_str(encoded).unwrap();
                        assert_eq!(query["typeKey"], kind);
                        assert_eq!(query["entityId"], owner);
                        assert_eq!(query["includeDeleted"], true);
                        json!({"code":code})
                    }
                    _ => panic!("unexpected {method}"),
                };
                reeflat_runner::Reply {
                    envelope,
                    may_write: false,
                }
            })
        };
        assert_eq!(
            plan("not_found"),
            Ok(json!({"items":[],"nextCursor":"next"}))
        );
        assert_eq!(
            plan("forbidden"),
            Err(reeflat_runner::Rejection::Code("forbidden".into()))
        );
    }
    Ok(())
}

#[test]
fn recurring_notifications_and_calendar() -> Result<()> {
    with_services(|host, api, _, tasks| {
        let invoke =
            |key: &str, input: Value| view_call(api, &tasks, &format!("tasks/{key}"), input);
        let binding = host.binding("tasks")?;
        let source = |key: &str, input: Value| {
            let mut context = Context::default();
            context.read_only = true;
            unpack(
                host.operation(&context, &binding, key, Some(&raw(&input).unwrap()))
                    .unwrap(),
            )
            .unwrap()
        };
        for (rule, after, resolution) in [
            (recurrence(3, 7, 2), "2026-03-07T07:30:00Z", "gap-forward"),
            (
                recurrence(10, 31, 1),
                "2026-10-31T05:30:00Z",
                "fold-earlier",
            ),
        ] {
            let next = invoke("preview-next", json!({"recurrence":rule,"afterUtc":after}))?;
            assert_eq!(next["startResolution"], resolution);
        }
        for boundary in ["2019-12-31T23:59:59Z", "2038-01-01T00:00:00Z"] {
            assert_eq!(
                invoke(
                    "preview-next",
                    json!({"recurrence":recurrence(3,7,2),"afterUtc":boundary})
                ),
                Err(INVALID)
            );
        }
        let kind = id()?;
        let instance = id()?;
        invoke(
            "create-series",
            json!({"seriesId":kind,"phaseId":id()?,"taskId":instance,"title":"周期","priorityKey":null,"requestId":id()?,"recurrence":recurrence(3,7,2)}),
        )?;
        let other = id()?;
        let mut task = String::new();
        for i in 0..4 {
            task = if i == 0 { other.clone() } else { id()? };
            invoke(
                "create",
                json!({"taskId":task,"requestId":id()?,"values":{"title":format!("计划{i}"),"priorityKey":null,"startAt":"2026-03-08T07:30:00.000Z","dueAt":null,"sortKey":i,"statusKey":"open"}}),
            )?;
        }
        for (owner, owner_id, op, target) in [
            ("task", &task, "ordinary-notifications", &task),
            ("series", &kind, "series-notifications", &instance),
        ] {
            let reminder = id()?;
            invoke(
                "write-reminder",
                json!({"ownerKind":owner,"ownerId":owner_id,"reminderId":reminder,"requestId":id()?,"action":"create","expectedRevision":0,"values":{"anchorKind":"start","offsetSecondsBefore":60,"enabled":true}}),
            )?;
            let plan = source(op, json!({}));
            let at =
                wire::parse_utc_time(string(&plan["items"][0], "fireAt")).map_err(|_| BAD)? / 1000;
            let included = source(op, json!({"fromMs":at,"untilMs":at+1}));
            let excluded = source(op, json!({"fromMs":at-1,"untilMs":at}));
            assert_eq!(included["items"], plan["items"]);
            assert_eq!(excluded["items"], json!([]));
            assert!(excluded["nextCursor"].is_null());
            println!(
                "NOTIFICATION_SOURCE {}",
                json!({"source":op,"included":array(&included,"items").len(),"excluded":array(&excluded,"items").len()})
            );
            assert_eq!(plan["items"][0]["id"], reminder);
            assert_eq!(plan["items"][0]["target"]["entityId"], *target);
        }
        let mut query = json!({"from":"2026-03-01T00:00:00.000Z","until":"2026-04-01T00:00:00.000Z","fromDay":"2026-03-01","untilDay":"2026-04-01","locale":"zh"});
        let first = source("calendar-items", query.clone());
        assert_eq!(array(&first, "items").len(), 4);
        query["cursor"] = first["nextCursor"].clone();
        let second = source("calendar-items", query);
        assert_eq!(array(&second, "items").len(), 1);
        assert!(second["nextCursor"].is_null());
        let next = id()?;
        let skip = json!({"taskId":instance,"expectedRevision":1,"expectedSeriesRevision":1,"requestId":id()?,"nextTaskId":next,"statusKey":"skipped"});
        invoke("advance-series", skip.clone())?;
        assert_eq!(
            source("series-notifications", json!({}))["items"][0]["target"]["entityId"],
            next
        );
        assert_eq!(
            invoke("advance-series", skip.clone()),
            Err(Error("plugin_outcome_unknown"))
        );
        let outcome = invoke("outcome", json!({"requestId":skip["requestId"]}))?;
        assert_eq!(outcome["requestId"], skip["requestId"]);
        let reminders = source("series-notifications", json!({}));
        assert_eq!(array(&reminders, "items").len(), 1);
        assert_eq!(reminders["items"][0]["target"]["entityId"], next);
        assert_eq!(
            array(
                &invoke("query", json!({"query":"计划","limit":5,"locale":"zh"}))?,
                "items"
            )
            .len(),
            4
        );
        invoke(
            "write-reminder",
            json!({"ownerKind":"task","ownerId":other,"reminderId":id()?,"requestId":id()?,"action":"create","expectedRevision":0,"values":{"anchorKind":"start","offsetSecondsBefore":60,"enabled":true}}),
        )?;
        let targets = |key| {
            array(&source(key, json!({})), "items")
                .iter()
                .map(|item| item["target"]["entityId"].clone())
                .collect::<Vec<_>>()
        };
        invoke(
            "delete",
            json!({"taskId":task,"expectedRevision":1,"requestId":id()?}),
        )?;
        assert_eq!(targets("ordinary-notifications"), [json!(other)]);
        assert_eq!(targets("series-notifications"), [json!(next)]);
        invoke(
            "stop-series",
            json!({"taskId":next,"expectedRevision":1,"expectedSeriesRevision":1,"requestId":id()?}),
        )?;
        assert!(targets("series-notifications").is_empty());
        assert_eq!(targets("ordinary-notifications"), [json!(other)]);
        invoke(
            "restore",
            json!({"taskId":task,"expectedRevision":2,"requestId":id()?}),
        )?;
        let restored = targets("ordinary-notifications");
        assert_eq!(restored.len(), 2);
        assert!(restored.contains(&json!(task)) && restored.contains(&json!(other)));
        let resumed = id()?;
        invoke(
            "resume-series",
            json!({"seriesId":kind,"expectedRevision":2,"nextTaskId":resumed,"nextPhaseId":id()?,"requestId":id()?}),
        )?;
        assert_eq!(targets("series-notifications"), [json!(resumed)]);
        for offset in [120, 30, 180, 20, 150, 90] {
            invoke(
                "write-reminder",
                json!({"ownerKind":"task","ownerId":task,"reminderId":id()?,"requestId":id()?,"action":"create","expectedRevision":0,"values":{"anchorKind":"start","offsetSecondsBefore":offset,"enabled":true}}),
            )?;
        }
        let first = source("ordinary-notifications", json!({}));
        assert_eq!(array(&first, "items").len(), 5);
        let excluded = source("ordinary-notifications", json!({"fromMs":0,"untilMs":1}));
        assert!(array(&excluded, "items").is_empty());
        let second = source(
            "ordinary-notifications",
            json!({"cursor":first["nextCursor"]}),
        );
        assert!(second["nextCursor"].is_null());
        let sorted = array(&first, "items")
            .iter()
            .chain(array(&second, "items"))
            .map(|item| (string(item, "fireAt"), string(item, "id")))
            .collect::<Vec<_>>();
        assert_eq!(sorted.len(), 8);
        assert!(sorted.windows(2).all(|pair| pair[0] < pair[1]));
        println!(
            "NOTIFICATION_TIMELINE {}",
            json!({"ordered":sorted.len(),"pages":2,"interleavedEmptyWindow":true})
        );
        Ok(())
    })
}

#[test]
fn documents_and_references() -> Result<()> {
    with_services(|host, api, notes, tasks| {
        let note = |key: &str, input: Value| view_call(api, &notes, &format!("notes/{key}"), input);
        let task = |key: &str, input: Value| view_call(api, &tasks, &format!("tasks/{key}"), input);
        let file = id()?;
        let request = id()?;
        let saved = note(
            "create",
            json!({"noteId":file,"requestId":request,"title":"记录","body":"中文检索".repeat(550),"tags":[]}),
        )?;
        assert_eq!(saved["published"], true);
        assert_eq!(
            note("outcome", json!({"requestId":request}))?["status"],
            "committed"
        );
        let mut query = json!({"query":"中文检索","locale":"zh","limit":5});
        let mut page = note("search", query.clone())?;
        for _ in 0..24 {
            if page["preparing"] != true || !array(&page, "items").is_empty() {
                break;
            }
            let cursor = page["nextCursor"].as_str().unwrap();
            assert_ne!(query["cursor"], cursor);
            query["cursor"] = json!(cursor);
            page = note("search", query.clone())?;
        }
        assert_eq!(page["items"][0]["id"], file);
        let target = id()?;
        let relation = id()?;
        let source = json!({"provider":"notes","sourceKey":"note","entityId":file});
        let mut link = source.clone();
        link["relationId"] = json!(relation);
        task(
            "create",
            json!({"taskId":target,"requestId":id()?,"source":link,"values":{"title":"关联","statusKey":"open","sortKey":1,"priorityKey":null,"startAt":null,"dueAt":null}}),
        )?;
        let by_task = task("list-source-references", json!({"taskId":target}))?;
        assert_eq!(by_task["items"][0]["sourceStatus"], "available");
        let by_note = |status: &str| -> Result<()> {
            let refs = task("list-source-references", json!({"source":source,"limit":5}))?;
            assert_eq!(refs["items"][0]["targetId"], target);
            assert_eq!(refs["items"][0]["targetStatus"], status);
            Ok(())
        };
        by_note("available")?;
        task(
            "delete",
            json!({"taskId":target,"requestId":id()?,"expectedRevision":1}),
        )?;
        by_note("deleted")?;
        task(
            "restore",
            json!({"taskId":target,"requestId":id()?,"expectedRevision":2}),
        )?;
        by_note("available")?;
        let revision = host.binding("tasks")?.revision;
        let inactive = call(
            api,
            "platform.plugins.enable",
            json!({"key":"tasks","revision":revision,"enabled":false}),
        );
        assert!(task("read", json!({"taskId":target})).is_err());
        assert!(note("task-links", json!({"id":file})).is_err());
        assert_eq!(note("read", json!({"fileId":file}))?["revision"], 1);
        call(
            api,
            "platform.plugins.enable",
            json!({"key":"tasks","revision":inactive["revision"],"enabled":true}),
        );
        let reopened = call(
            api,
            "platform.views.open",
            json!({"mount":"mobilePrimary","pluginKey":"tasks","viewKey":"main","dialogs":true}),
        );
        assert_eq!(
            view_call(
                api,
                &reopened,
                "tasks/list-source-references",
                json!({"taskId":target})
            )?["items"][0]["sourceStatus"],
            "available"
        );
        note("task-links", json!({"id":file}))?;
        Ok(())
    })
}

#[test]
fn notes_branch_repair() -> Result<()> {
    with_services(|_, api, notes, _| {
        let call = |key: &str, payload| view_call(api, &notes, &format!("notes/{key}"), payload);
        let complete = |key: &str, mut payload: Value| -> Result<Value> {
            let mut done = None;
            loop {
                let page = call(key, payload.clone())?;
                let Some(cursor) = page["loading"]["cursor"].as_str() else {
                    return Ok(page);
                };
                let step = page["loading"]["completed"].as_i64().unwrap();
                assert!(done.is_none_or(|previous| previous < step));
                done = Some(step);
                payload["continuation"] = json!(cursor);
            }
        };
        let name = id()?;
        let backlink = id()?;
        let saved = call(
            "create",
            json!({"noteId":name,"requestId":id()?,"title":"旧标题","body":"内容","tags":["组"]}),
        )?;
        call(
            "create",
            json!({"noteId":backlink,"requestId":id()?,"title":"引用文档","body":"参考 [[旧标题]]","tags":["组"]}),
        )?;
        let related = json!({"kind":"backlinks","fileId":name});
        let old = complete("workspace", related.clone())?;
        assert_eq!(old["items"][0]["fileId"], backlink);
        let text = string(&saved, "source").replace("旧标题", "新标题");
        call(
            "replace",
            json!({"fileId":name,"requestId":id()?,"expectedRevision":1,"expectedVersionId":saved["versionId"],"source":text}),
        )?;
        let publish = json!({"fileId":name,"revision":2});
        assert_eq!(complete("publish", publish.clone())?["status"], "ready");
        assert_eq!(complete("publish", publish)?["status"], "ready");
        let updated = call("read", json!({"fileId":backlink}))?;
        assert_eq!(updated["revision"], 2);
        assert!(string(&updated, "text").contains("[[新标题]]"));
        let new = complete("workspace", related)?;
        assert_eq!(new["items"][0]["fileId"], backlink);
        let tags = complete("workspace", json!({"kind":"tags","query":""}))?;
        assert_eq!(tags["items"], json!([{"name":"组","count":2}]));
        let search = complete("workspace", json!({"kind":"search","query":"参考"}))?;
        assert_eq!(search["items"][0]["fileId"], backlink);
        println!("notes-branch old=1 new=2 replay=2 backlinks=1 tags=2 search=1");
        Ok(())
    })
}

#[test]
fn first_rename_without_device_reference_history() -> Result<()> {
    with_services(|_, api, notes, _| {
        let file = id()?;
        let saved = view_call(
            api,
            &notes,
            "notes/create",
            json!({"noteId":file,"requestId":id()?,"title":"Before","body":"正文","tags":[]}),
        )?;
        let source = string(&saved, "source").replace("Before", "After");
        let changed = view_call(
            api,
            &notes,
            "notes/replace",
            json!({"fileId":file,"requestId":id()?,"expectedRevision":1,"expectedVersionId":saved["versionId"],"source":source}),
        )?;
        assert_eq!(changed["status"], "committed");
        assert_eq!(changed["revision"], 2);
        let read = view_call(api, &notes, "notes/read", json!({"fileId":file}))?;
        assert_eq!(read["text"], source);
        Ok(())
    })
}

#[test]
fn edit_after_remote_revision_protects_external_changes() -> Result<()> {
    with_services(|host, api, notes, _| {
        let file = id()?;
        let saved = view_call(
            api,
            &notes,
            "notes/create",
            json!({"noteId":file,"requestId":id()?,"title":"Before","body":"original","tags":[]}),
        )?;
        let (directory, descriptor) = {
            let stores = host.root.inner.lock().unwrap();
            stores.db[0].execute(
                "INSERT INTO app_settings VALUES(?,'sync-v1-binding','null',?)",
                params![
                    format!("device:{}", stores.g.device_id),
                    crate::workspace::now()
                ],
            )?;
            (
                stores.path.join("files/notes"),
                stores.db[3].query_row(
                    "SELECT descriptor FROM plugin_file_projections WHERE file_id=?",
                    [&file],
                    |row| row.get::<_, String>(0),
                )?,
            )
        };
        let descriptor_value: Value = serde_json::from_str(&descriptor)?;
        let path = directory.join(string(&descriptor_value, "location"));
        let original = std::fs::read(&path)?;
        let write = |prior: &Value, source: &str| {
            view_call(
                api,
                &notes,
                "notes/replace",
                json!({"fileId":file,"requestId":id()?,"expectedRevision":prior["revision"],"expectedVersionId":prior["versionId"],"source":source}),
            )
        };
        let missing = id()?;
        let remote = string(&saved, "source").replace(
            "original",
            &format!("remote [link](../attachments/ab/{missing}.csv \"rf-asset:{missing}\")"),
        );
        let changed = write(&saved, &remote)?;
        host.root.inner.lock().unwrap().db[3].execute("UPDATE plugin_file_projections SET descriptor=?,descriptor_hash=?,byte_count=? WHERE file_id=?",params![descriptor,digest(&descriptor),descriptor.len(),file])?;
        let next = remote.replace("remote", "edited");
        std::fs::write(&path, b"external")?;
        assert_eq!(write(&changed, &next), Err(Error("external_change")));
        assert_eq!(std::fs::read(&path)?, b"external");
        std::fs::write(&path, original)?;
        assert_eq!(write(&changed, &next)?["revision"], 3);
        assert_eq!(std::fs::read_to_string(path)?, next);
        let mut publish = json!({"fileId":file,"revision":3});
        for _ in 0..8 {
            let progress = view_call(api, &notes, "notes/publish", publish.clone())?;
            if progress["status"] == "ready" {
                assert_eq!(
                    view_call(api, &notes, "notes/read", json!({"fileId":file}))?["text"],
                    next
                );
                return Ok(());
            }
            publish["continuation"] = progress["loading"]["cursor"].clone();
        }
        panic!("Unresolved attachment prevented publication")
    })
}

struct AttachmentViewer(AtomicU64);
impl Platform for AttachmentViewer {
    fn supports(&self, operation: &str) -> bool {
        matches!(operation, "system.files.open" | "system.links.open")
    }
    fn select(&self, _: &str, _: &str) -> Result<Option<PathBuf>> {
        Err(DENIED)
    }
    fn open_file(&self, path: &Path, hash: &str, size: u64) -> Result<()> {
        assert_eq!(size, 8193);
        assert_eq!(path.file_name().unwrap(), "附件.txt");
        assert_eq!(digest(std::fs::read(path)?), hash);
        match self.0.fetch_add(1, Ordering::SeqCst) {
            0 => Ok(()),
            1 => Err(DENIED),
            _ => Err(UNKNOWN),
        }
    }
    fn dispatch(&self, _: &str, operation: &str, _: &Value) -> Result<Value> {
        if operation == "system.links.open" {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        Err(DENIED)
    }
}
#[test]
fn clipboard_streaming_receipts_and_offset_guard() -> Result<()> {
    with_services(|host, api, notes, _| {
        let mut encoded = std::io::Cursor::new(Vec::new());
        let mut pixels = vec![0u8; 1024 * 1024 * 3];
        getrandom::fill(&mut pixels).unwrap();
        let image = image::RgbImage::from_raw(1024, 1024, pixels).unwrap();
        image
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        for (extension, source) in [
            ("png", encoded.into_inner()),
            ("csv", vec![b'A'; (2 << 20) + 5]),
        ] {
            assert!(source.len() > 2 << 20);
            let length = source.len().to_string();
            let mut transfer = String::new();
            let mut offset = 0usize;
            let mut reply = Value::Null;
            for chunk in source.chunks(512 << 10) {
                if offset > 0 {
                    assert!(
                        host.paste_slice("other", &transfer, &length, &offset.to_string(), chunk)
                            .is_err()
                    );
                    assert!(
                        host.paste_slice("", &transfer, &length, "1", chunk)
                            .is_err()
                    );
                }
                reply=host.paste_attachment(&json!({"size":length,"offset":offset.to_string(),"upload":transfer,"contentBase64":STANDARD.encode(chunk)}))?;
                offset += chunk.len();
                if offset < source.len() {
                    assert_eq!(reply["offset"], offset.to_string());
                    transfer = reply["upload"].as_str().unwrap().to_string();
                }
            }
            assert_eq!(reply["hash"], digest(&source));
            let asset = id()?;
            let request = json!({"assetId":asset,"requestId":id()?,"metadataId":id()?,"metadataRequestId":id()?,"hash":reply["hash"],"name":format!("test.{extension}"),"extension":extension,"length":length,"ticket":reply["ticket"]});
            let saved = view_call(api, &notes, "notes/asset-begin", request)?;
            assert_eq!(saved["asset"]["hash"], reply["hash"]);
            let grant = view_call(
                api,
                &notes,
                "notes/asset-read",
                json!({"assetId":asset,"attachment":"export"}),
            )?;
            let mut output = Vec::new();
            host.take_attachment(grant["ticket"].as_str().unwrap())?
                .copy_verified(&mut output)?;
            assert_eq!(output, source);
            eprintln!(
                "clipboard type={extension} bytes={length} sha256={} owner_guard=true offset_guard=true",
                reply["hash"]
            );
        }
        Ok(())
    })
}
#[test]
fn native_attachment_receipts() -> Result<()> {
    with_services(|host, api, notes, _| {
        let invoke = |op: &str, input: Value| view_call(api, &notes, &format!("notes/{op}"), input);
        assert!(host.attachment_writer(Some(u64::MAX)).is_err());
        assert!(
            host.attachment_writer(Some(i64::MAX as u64))?
                .shortage()
                .is_some()
        );
        assert!(
            host.attachment_writer(Some(9))?
                .import(&b"short"[..])
                .is_err()
        );
        for size in [8193, 65536, 65537, 5 << 20] {
            let source = vec![42u8; size];
            let stage = host
                .attachment_writer(Some(size as u64))?
                .import(source.as_slice())?;
            let asset = id()?;
            let request = json!({"assetId":asset,"requestId":id()?,"metadataId":id()?,"metadataRequestId":id()?,"hash":stage["hash"],"name":"test.csv","extension":"csv","length":stage["size"],"ticket":stage["ticket"]});
            let saved = invoke("asset-begin", request.clone())?;
            assert_eq!(saved["asset"]["hash"], digest(&source));
            assert_eq!(
                invoke("asset-begin", request.clone())?["asset"]["assetId"],
                asset
            );
            let duplicate = host
                .attachment_writer(Some(size as u64))?
                .import(source.as_slice())?;
            let mut repeated = request;
            repeated["ticket"] = duplicate["ticket"].clone();
            repeated["requestId"] = json!(id()?);
            assert_eq!(invoke("asset-begin", repeated)?["asset"]["assetId"], asset);
            assert!(
                host.root
                    .inner
                    .lock()
                    .unwrap()
                    .incoming(string(&duplicate, "ticket"))
                    .is_err()
            );
            let meta = invoke("asset-read", json!({"assetId":asset,"attachment":"export"}))?;
            let ticket = string(&meta, "ticket");
            let mut reader = host.take_attachment(ticket)?;
            assert!(host.take_attachment(ticket).is_err());
            let mut output = vec![];
            reader.copy_verified(&mut output)?;
            assert_eq!(output, source);
        }
        assert_eq!(
            invoke("asset-list", json!({}))?["items"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        Ok(())
    })
}
#[test]
fn attachment_sync_boundary() -> Result<()> {
    with_services(|host, api, notes, _| {
        let invoke = |op: &str, input: Value| view_call(api, &notes, &format!("notes/{op}"), input);
        let limit = crate::workspace::sync::MAX_OBJECT as u64;
        let size = limit + 1;
        let mut source = std::io::Read::take(std::io::repeat(42), size);
        let stage = host.attachment_writer(Some(size))?.import(&mut source)?;
        let asset = id()?;
        host.root.inner.lock().unwrap().publication_configured = true;
        let saved = invoke(
            "asset-begin",
            json!({"assetId":asset,"requestId":id()?,"metadataId":id()?,"metadataRequestId":id()?,"hash":stage["hash"],"name":"large.csv","extension":"csv","length":stage["size"],"ticket":stage["ticket"]}),
        )?;
        assert_eq!(saved["asset"]["assetId"], asset);
        assert_eq!(saved["asset"].as_object().unwrap().len(), 10);
        let mut configured = None;
        for enabled in [true, false] {
            host.root.inner.lock().unwrap().publication_configured = enabled;
            let list = invoke("asset-list", json!({}))?;
            assert_eq!(list["items"][0]["assetId"], asset);
            let detail = invoke("asset-read", json!({"assetId":asset,"attachment":"head"}))?;
            let snapshot = (list, detail);
            if let Some(previous) = &configured {
                assert_eq!(&snapshot, previous);
            } else {
                configured = Some(snapshot);
            }
            let status = synchronization::mode::progress(&host.root.inner.lock().unwrap())?;
            assert!(status.get("attachmentLimit").is_none());
        }
        Ok(())
    })
}
#[test]
fn attachment_without_ticket_streams_binary() -> Result<()> {
    with_platform(None, |host, api, notes, _| {
        let invoke =
            |key: &str, input: Value| view_call(api, &notes, &format!("notes/{key}"), input);
        let source = vec![0xff; (1 << 20) + 9];
        let asset = id()?;
        let request = id()?;
        let hash = digest(&source);
        let start = invoke(
            "asset-begin",
            json!({
                "assetId":asset,"requestId":request,"metadataId":id()?,"metadataRequestId":id()?,
                "hash":hash,"name":"samples.bin","extension":"bin","totalBytes":source.len().to_string()
            }),
        )?;
        let mut revision = start["progress"]["revision"].clone();
        let mut offset = 0usize;
        for bytes in source.chunks(8192) {
            let next = invoke(
                "asset-append",
                json!({
                    "assetId":asset,"requestId":request,"hash":hash,"revision":revision,
                    "offset":offset.to_string(),"contentBase64":STANDARD.encode(bytes)
                }),
            )?;
            offset += bytes.len();
            assert_eq!(next["receivedBytes"], offset);
            revision = next["revision"].clone();
        }
        let saved = invoke(
            "asset-commit",
            json!({
                "assetId":asset,"requestId":request,"hash":hash,"revision":revision
            }),
        )?;
        assert_eq!(saved["asset"]["hash"], hash);
        let grant = invoke("asset-read", json!({"assetId":asset,"attachment":"export"}))?;
        let mut output = Vec::new();
        host.take_attachment(grant["ticket"].as_str().unwrap())?
            .copy_verified(&mut output)?;
        assert!(output == source);
        eprintln!("binary_non_ticket bytes={offset} sha256={hash}");
        Ok(())
    })
}
#[test]
fn attachment_chunks_and_reconciliation() -> Result<()> {
    let viewer = Arc::new(AttachmentViewer(AtomicU64::new(0)));
    with_platform(Some(viewer.clone()), |host, api, notes, _| {
        let invoke =
            |key: &str, input: Value| view_call(api, &notes, &format!("notes/{key}"), input);
        let bytes = vec![42u8; 8193];
        let asset = id()?;
        let request = id()?;
        let hash = digest(&bytes);
        let begin = json!({"assetId":asset,"requestId":request,"metadataId":id()?,"metadataRequestId":id()?,"hash":hash,"name":"附件.txt","extension":"txt","totalBytes":bytes.len()});
        let first = invoke("asset-begin", begin.clone())?;
        let append = |version: &Value, offset: usize, part: &[u8]| {
            invoke(
                "asset-append",
                json!({"assetId":asset,"requestId":request,"hash":hash,"revision":version,"offset":offset,"contentBase64":STANDARD.encode(part)}),
            )
        };
        let revision = &first["progress"]["revision"];
        assert!(append(revision, 0, &bytes).is_err());
        let next = append(revision, 0, &bytes[..8192])?;
        assert_eq!(next["receivedBytes"], 8192);
        assert!(append(revision, 0, &bytes[..1]).is_err());
        let state = invoke(
            "asset-state",
            json!({"assetId":asset,"hash":hash,"requestId":request}),
        )?;
        assert_eq!(state["revision"], next["revision"]);
        let end = append(&state["revision"], 8192, &bytes[8192..])?;
        assert_eq!(end["ready"], true);
        let commit =
            json!({"assetId":asset,"hash":hash,"requestId":request,"revision":end["revision"]});
        let saved = invoke("asset-commit", commit.clone())?;
        assert_eq!(saved["status"], "ready");
        assert_eq!(invoke("asset-commit", commit)?, saved);
        assert_eq!(invoke("asset-begin", begin)?["status"], "reused");
        let part = invoke(
            "asset-read",
            json!({"assetId":asset,"revision":1,"offset":8192}),
        )?;
        assert_eq!(part["contentBase64"], STANDARD.encode([42]));
        let open =
            |revision: u64| invoke("asset-open", json!({"assetId":asset,"revision":revision}));
        assert!(open(2).is_err());
        assert_eq!(viewer.0.load(Ordering::SeqCst), 0);
        let installation = host.binding("notes")?.installation.clone();
        for state in ["accepted", "rejected", "unknown"] {
            let result = open(1);
            assert_eq!(result.is_ok(), state == "accepted", "{result:?}");
            let rows = call(
                api,
                "platform.system.actions.list",
                json!({"installationId":installation}),
            );
            let row = rows.as_array().unwrap().last().unwrap();
            assert_eq!(row["state"], state);
            call(
                api,
                "platform.system.actions.observe",
                json!({"installationId":installation,"requestIds":[row["requestId"]],"allowUnknown":state=="unknown"}),
            );
        }
        assert_eq!(viewer.0.load(Ordering::SeqCst), 3);
        Ok(())
    })
}

#[test]
fn concurrent_summaries_and_three_way_merge() -> Result<()> {
    with_services(|host, api, notes, _| {
        let invoke =
            |key: &str, input: Value| view_call(api, &notes, &format!("notes/{key}"), input);
        host.root.prepare_sync_identity()?;
        let epoch = id()?;
        let generation = id()?;
        {
            let stores = host.root.inner.lock().unwrap();
            let binding = json!({"role":"client","epoch":epoch,"serverKey":digest("server"),"address":"https://example.invalid","accountId":id()?,"memberGeneration":generation});
            stores.db[0].execute(
                "INSERT INTO app_settings VALUES(?,'sync-v1-binding',?,?)",
                params![
                    format!("device:{}", stores.g.device_id),
                    canonical(&binding)?,
                    reeflat_contract::now_ms() as i64
                ],
            )?;
        }
        host.root.accept_fixture_seal(&epoch, &generation)?;
        let file = id()?;
        let original = invoke(
            "create",
            json!({"noteId":file,"requestId":id()?,"title":"合并","body":"first\nsecond\nthird\n","tags":[]}),
        )?;
        let base = string(&original, "source");
        let version = &original["versionId"];
        let change = |text: &str| json!({"fileId":file,"baseRevision":1,"baseVersionId":version,"source":text});
        invoke(
            "replace",
            json!({"fileId":file,"expectedRevision":1,"requestId":id()?,"source":base.replace("first","remote")}),
        )?;
        assert_eq!(
            invoke("read-chunk", json!({"fileId":file,"revision":1}))?["versionId"],
            *version
        );
        assert_eq!(
            invoke("rebase", change(&base.replace("first", "local")))?["status"],
            "conflict"
        );
        let merged = invoke("rebase", change(&base.replace("third", "local")))?;
        assert_eq!(merged["status"], "ready");
        assert!(string(&merged, "source").contains("remote\nsecond\nlocal"));
        let mounts=["recent","favorites"].map(|key|call(api,"platform.views.open",json!({"mount":"mobileBento","pluginKey":"notes","viewKey":key,"cardId":id().unwrap()})));
        std::thread::scope(|scope| -> Result<()> {
            let recent = scope.spawn(|| {
                view_call(
                    api,
                    &mounts[0],
                    "notes/recent-page",
                    json!({"offset":0,"count":5}),
                )
            });
            let favorites = scope.spawn(|| {
                view_call(
                    api,
                    &mounts[1],
                    "notes/favorites-page",
                    json!({"sortBy":"favorited","sortOrder":"desc"}),
                )
            });
            assert_eq!(recent.join().unwrap()?["items"][0]["fileId"], file);
            assert_eq!(favorites.join().unwrap()?["items"], json!([]));
            Ok(())
        })
    })
}

fn pending_navigation(api: &Broker, source: &Value) -> Value {
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let state = call(
            api,
            "platform.views.describe",
            json!({"surfaceId":source["surfaceId"]}),
        );
        if let Some(ticket) = state.get("navigation") {
            return ticket.clone();
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn parallel_entity_navigation_requires_claim_and_target_receipts() -> Result<()> {
    with_services(|host, api, notes, tasks| {
        let file = id()?;
        let task = id()?;
        view_call(
            api,
            &notes,
            "notes/create",
            json!({"noteId":file,"requestId":id()?,"title":"定位","body":"正文","tags":[]}),
        )?;
        view_call(
            api,
            &tasks,
            "tasks/create",
            json!({"taskId":task,"requestId":id()?,"values":{"title":"打开","statusKey":"open","startAt":null,"dueAt":null,"sortKey":1,"priorityKey":null}}),
        )?;
        let navigate = |from: &Value, to: &Value, entity: &str| -> Result<Value> {
            let mut mounted = actor(&host.binding(string(from, "moduleKey"))?);
            mounted.view = Some(from.clone());
            let target = host.binding(string(to, "moduleKey"))?;
            let source = &target.package.manifest["entitySources"][0];
            host.navigate(&Context::default(), &mounted, &target, source, entity)
        };
        std::thread::scope(|scope| -> Result<()> {
            let to_note = scope.spawn(|| navigate(&tasks, &notes, &file));
            let to_task = scope.spawn(|| navigate(&notes, &tasks, &task));
            for (source, target) in [(&tasks, &notes), (&notes, &tasks)] {
                let request = pending_navigation(api, source);
                if target == &notes {
                    assert_eq!(
                        request["detail"],
                        json!({"operationKey":"open-source-note","entityId":file})
                    );
                } else {
                    assert!(request.get("detail").is_none());
                }
                let mut receipt =
                    json!({"surfaceId":source["surfaceId"],"requestId":request["id"]});
                call(api, "platform.views.navigation.claim", receipt.clone());
                receipt["targetSurfaceId"] = target["surfaceId"].clone();
                receipt["targetGeneration"] = json!(number(target, "generation") + 1);
                let finish = || {
                    api.invoke(
                        &Context::default(),
                        "platform.views.navigation.complete",
                        Some(&raw(&receipt).unwrap()),
                    )
                };
                assert!(finish().error.is_some());
                receipt["targetGeneration"] = target["generation"].clone();
                call(api, "platform.views.navigation.complete", receipt.clone());
                assert!(
                    api.invoke(
                        &Context::default(),
                        "platform.views.navigation.complete",
                        Some(&raw(&receipt)?)
                    )
                    .error
                    .is_some()
                );
            }
            assert_eq!(
                to_note.join().unwrap()?,
                json!({"surfaceId":notes["surfaceId"],"generation":notes["generation"]})
            );
            assert_eq!(
                to_task.join().unwrap()?,
                json!({"surfaceId":tasks["surfaceId"],"generation":tasks["generation"]})
            );
            Ok(())
        })?;
        let active = host
            .views
            .lock()
            .unwrap()
            .surface(string(&tasks, "surfaceId"))
            .unwrap();
        assert_eq!(active.dialogs.lock().unwrap().len(), 1);
        Ok(())
    })
}

#[test]
fn navigation_timeout_failure_and_release() -> Result<()> {
    with_services(|host, api, notes, _| {
        let source = host
            .views
            .lock()
            .unwrap()
            .surface(string(&notes, "surfaceId"))
            .unwrap();
        let start = |focus: bool| {
            let mut request = json!({"id":id().unwrap(),"moduleKey":"tasks","viewKey":"main"});
            if focus {
                request["detail"] =
                    json!({"entityId":id().unwrap(),"operationKey":"open-source-note"});
            }
            host.navigation_reply(&Context::default(), &source, request)
                .err()
                .unwrap()
        };
        let unavailable = Error("plugin_ui_unavailable");
        assert_eq!(start(false), unavailable);
        for (focus, close, expected) in [
            (true, false, unavailable),
            (false, false, UNKNOWN),
            (false, true, UNKNOWN),
        ] {
            std::thread::scope(|scope| {
                let wait = scope.spawn(|| start(focus));
                let request = pending_navigation(api, &notes);
                let mut receipt = json!({"surfaceId":notes["surfaceId"],"requestId":request["id"]});
                call(api, "platform.views.navigation.claim", receipt.clone());
                if close {
                    call(
                        api,
                        "platform.views.close",
                        json!({"surfaceId":notes["surfaceId"]}),
                    );
                } else {
                    receipt["failed"] = json!(true);
                    call(api, "platform.views.navigation.complete", receipt);
                }
                assert_eq!(wait.join().unwrap(), expected);
            });
        }
        Ok(())
    })
}
