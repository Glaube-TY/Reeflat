use super::*;

#[test]
fn resource_services_on_both_paths() -> Result<()> {
    let _fixture = service_fixture();
    let shortcut = id()?;
    let request = id()?;
    let png = STANDARD.encode(sample_icon());
    let values = json!({"title":"Site","kindKey":"link","target":"https://example.org/"});
    let context = json!({"requestId":request,"shortcutId":shortcut,"expectedRevision":1,"values":values,"remove":true});
    let record = json!({"shortcutId":shortcut,"title":"Site","kindKey":"link","target":"https://example.org/","revision":1});
    let cases = [
        (
            "files",
            vec![
                ("browse", json!({}), "system.resources.list"),
                ("choose", json!({}), "system.resources.select"),
                ("open", json!({"id":"entry"}), "system.resources.open"),
                (
                    "open-outcome",
                    json!({"requestId":request}),
                    "system.resources.open-outcome",
                ),
                (
                    "system-menu",
                    json!({"id":"entry"}),
                    "system.resources.menu",
                ),
                ("icon", json!({"id":"entry"}), "system.resources.icon"),
                ("disconnect", json!({}), "system.resources.clear"),
                (
                    "options",
                    json!({"state":"a","hideWindowsShortcutFiles":true}),
                    "system.resources.options",
                ),
                ("preferences", json!({}), "ui.view.state.read"),
                (
                    "set-preferences",
                    json!({"state":"a","value":{"view":"tree","parent":"dir"}}),
                    "ui.view.state.write",
                ),
            ],
        ),
        (
            "launcher",
            vec![
                ("environment", json!({}), "system.environment"),
                ("allocate", json!({}), "identity.allocate"),
                (
                    "create",
                    json!({"shortcutId":shortcut,"requestId":request,"values":values}),
                    "data.create",
                ),
                (
                    "update",
                    json!({"shortcutId":shortcut,"requestId":request,"expectedRevision":1,"values":values}),
                    "data.update",
                ),
                ("read", json!({"shortcutId":shortcut}), "data.get"),
                ("list", json!({}), "data.list"),
                (
                    "delete",
                    json!({"shortcutId":shortcut,"requestId":request,"expectedRevision":1}),
                    "data.delete",
                ),
                (
                    "restore",
                    json!({"shortcutId":shortcut,"requestId":request,"expectedRevision":1}),
                    "data.restore",
                ),
                ("pending-writes", json!({}), "data.pending"),
                ("outcome", json!({"requestId":request}), "data.outcome"),
                ("forget-write", json!({"requestId":request}), "data.forget"),
                ("browse", json!({"source":"desktop"}), "system.desktop.list"),
                ("browse-trash", json!({}), "data.list"),
                ("new-link", json!({}), "ui.dialog.open"),
                ("edit-shortcut", json!({"id":shortcut}), "ui.dialog.open"),
                (
                    "save-shortcut",
                    json!({"confirmed":true,"context":context,"values":values}),
                    "data.update",
                ),
                ("finish-save", json!({"requestId":request}), "data.forget"),
                ("delete-shortcut", json!({"id":shortcut}), "ui.dialog.open"),
                ("restore-shortcut", json!({"id":shortcut}), "ui.dialog.open"),
                (
                    "change-deleted",
                    json!({"confirmed":true,"context":context}),
                    "data.delete",
                ),
                ("launch", json!({"id":shortcut}), "system.links.open"),
                (
                    "launch-outcome",
                    json!({"requestId":request}),
                    "system.launch.outcome",
                ),
                (
                    "system-menu",
                    json!({"source":"desktop","id":"app.exe"}),
                    "system.desktop.menu",
                ),
                ("preferences", json!({}), "ui.view.state.read"),
                (
                    "set-preferences",
                    json!({"state":"a","value":{"source":"custom"}}),
                    "ui.view.state.write",
                ),
                ("choose-folder", json!({}), "system.resources.options"),
                ("add-programs", json!({}), "data.commit"),
                (
                    "icon",
                    json!({"id":shortcut,"source":"custom"}),
                    "system.links.icon",
                ),
                ("icon-file", json!({"id":shortcut}), "files.lookup"),
                (
                    "set-icon",
                    json!({"id":shortcut,"expectedRevision":0,"pngBase64":png}),
                    "files.write",
                ),
                (
                    "clear-icon",
                    json!({"id":shortcut,"expectedRevision":1}),
                    "files.delete",
                ),
            ],
        ),
    ];
    let packages = builtin_packages()?;
    for (plugin, operations) in cases {
        let package = packages.iter().find(|p| p.key() == plugin).unwrap();
        assert_eq!(operations.len(), package.operations.len());
        let mut results = BTreeMap::new();
        for bundled in [false, true] {
            let service = package.service(bundled)?.unwrap();
            for (key, input, expected) in &operations {
                assert!(package.operations[*key].input.accepts(input), "{key}");
                let mut calls = vec![];
                let returned=service.invoke("operation",key,input,|method,encoded|{
                    let v:Value=serde_json::from_str(encoded).unwrap();
                    let value=match method {
                        "system.environment"=>json!({"capabilities":[]}),
                        "identity.allocate"=>json!(request),
                        "data.get"=>record.clone(),
                        "data.list"=>json!({"items":[record],"nextCursor":null}),
                        "system.resources.binding"=>json!({"bound":true,"displayName":"Dir","state":"a","hideWindowsShortcutFiles":false}),
                        "system.resources.list"|"system.desktop.list"=>json!({"items":[{"entryKey":"app.exe","displayName":"App","kind":"file"}],"nextOffset":null}),
                        "system.resources.select"=>json!({"cancelled":false}),
                        "system.resources.options"=>{assert_eq!(v["launchableOnly"],plugin=="launcher");v.clone()},
                        "system.programs.select"=>json!({"cancelled":false,"items":[{"targetId":shortcut,"displayName":"App"}]}),
                        "system.icons.normalize"=>v.clone(),
                        "files.lookup" if *key=="clear-icon"=>json!({"fileId":shortcut,"revision":1}),
                        "files.write"|"files.delete"=>json!({"status":"committed","revision":1}),
                        "data.create"|"data.update"|"data.delete"|"data.restore"=>json!({"revision":2}),
                        "ui.dialog.open"=>{assert_eq!(v["completionOperation"],"finish-save");assert_eq!(v["resultOperation"],if key.ends_with("link")||key.starts_with("edit"){"save-shortcut"}else{"change-deleted"});Value::Null},
                        _=>Value::Null,
                    };
                    calls.push((method.to_owned(),v));
                    reeflat_runner::Reply{envelope:json!({"value":value}),may_write:false}
                }).unwrap_or_else(|err|panic!("{plugin}/{key} {err:?} {calls:?}"));
                assert_eq!(
                    calls.iter().filter(|(name, _)| name == expected).count(),
                    if *key == "allocate" { 2 } else { 1 },
                    "{key} {calls:?}"
                );
                let prior = results.insert(key, (returned.clone(), calls.clone()));
                if bundled {
                    assert_eq!(prior, Some((returned, calls)), "{key}");
                } else {
                    assert!(prior.is_none());
                }
                println!("resource-contract {plugin}/{key} bundled={bundled}");
            }
            for (key, bad) in if plugin == "files" {
                [
                    ("browse", json!({"cursor":"4097"})),
                    (
                        "set-preferences",
                        json!({"value":{"view":"grid","parent":"../x"}}),
                    ),
                ]
            } else {
                [
                    ("browse", json!({"source":"unknown"})),
                    ("icon", json!({"source":"folder","pixelSize":999})),
                ]
            } {
                let result = service.invoke("operation", key, &bad, |method, _| {
                    assert_eq!(method, "system.resources.binding");
                    reeflat_runner::Reply {
                        envelope: json!({"value":{"bound":true}}),
                        may_write: false,
                    }
                });
                assert_eq!(
                    result,
                    Err(reeflat_runner::Rejection::Code("invalid_argument".into()))
                );
            }
        }
    }
    Ok(())
}

#[test]
fn resource_directory() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let native = Arc::new(Native {
        directory: folder.path().to_owned(),
        opened: AtomicU64::new(0),
    });
    with_platform(Some(native.clone()), |host, api, _, _| {
        let mut descriptors = BTreeMap::new();
        let mut manifests = BTreeMap::new();
        for (key, count) in [
            ("files", 10),
            ("launcher", 31),
            ("notes", 71),
            ("tasks", 94),
            ("accounting", 16),
            ("calendar", 10),
            ("capsules", 19),
            ("journal", 21),
        ] {
            let binding = host.binding(key)?;
            let before = descriptors.len();
            for descriptor in host
                .scoped(actor(&binding))
                .discover(&Context::default())
                .into_iter()
                .filter(|d| d.provider == key)
            {
                assert!(
                    descriptors
                        .insert(descriptor.operation_id.clone(), descriptor)
                        .is_none()
                );
            }
            assert_eq!(descriptors.len() - before, count, "{key}");
            manifests.insert(key, binding.package.manifest.clone());
        }
        println!(
            "RESOURCE_DIRECTORY {}",
            json!({"descriptors":descriptors,"manifests":manifests})
        );
        let view = desktop_view(host, api, "files")?;
        let mut browser = Context::default();
        browser.browser_desktop = true;
        browser.view_client = Some(id()?);
        let desktop = json!({"mount":"desktop","key":"files","viewKey":"main","workspaceId":view["workspaceId"],"panelId":view["panelId"]});
        assert!(
            api.invoke(&browser, "platform.views.open", Some(&raw(&desktop)?))
                .error
                .is_some()
        );
        let browser_call =
            json!({"surfaceId":view["surfaceId"],"operationId":"files/choose","input":{}});
        assert!(
            api.invoke(
                &browser,
                "platform.views.invoke",
                Some(&raw(&browser_call)?)
            )
            .error
            .is_some()
        );
        let binding = host.binding("files")?;
        assert!(
            host.scoped(actor(&binding))
                .invoke(&browser, "files/choose", Some(&raw(&json!({}))?))
                .error
                .is_some()
        );
        assert_eq!(native.opened.load(Ordering::Acquire), 0);
        let run = |key: &str, input| view_call(api, &view, &format!("files/{key}"), input);
        assert_eq!(run("browse", json!({}))?["bound"], false);
        assert_eq!(run("choose", json!({}))?["cancelled"], false);
        let page = run("browse", json!({}))?;
        assert_eq!(page["items"][0]["title"], "demo.md");
        let item = json!({"id":"demo.md"});
        assert!(run("icon", item.clone())?["pngBase64"].is_string());
        assert!(run("open", json!({"id":"../invalid"})).is_err());
        let installation = &host.binding("files")?.installation;
        for operation in ["open", "system-menu"] {
            run(operation, item.clone())?;
            let actions = call(
                api,
                "platform.system.actions.list",
                json!({"installationId":installation}),
            );
            let action = actions.as_array().unwrap().last().unwrap();
            assert_eq!(action["state"], "accepted");
            call(
                api,
                "platform.system.actions.observe",
                json!({"installationId":installation,"requestIds":[action["requestId"]],"allowUnknown":false}),
            );
        }
        assert_eq!(native.opened.load(Ordering::Acquire), 2);
        let options = json!({"state":page["state"],"hideWindowsShortcutFiles":true});
        assert_eq!(
            run("options", options.clone())?["hideWindowsShortcutFiles"],
            true
        );
        assert_eq!(run("options", options), Err(CONFLICT));
        let prefs = run("preferences", json!({}))?;
        let saved = run(
            "set-preferences",
            json!({"state":prefs["state"],"value":{"view":"tree","parent":""}}),
        )?;
        assert_eq!(saved["value"]["view"], "tree");
        run("disconnect", json!({}))?;
        assert_eq!(run("browse", json!({}))?["bound"], false);
        assert_eq!(
            run("open-outcome", json!({"requestId":id()?}))?["outcome"],
            "unknown"
        );
        Ok(())
    })
}

#[test]
fn shortcut_domain() -> Result<()> {
    with_services(|host, api, _, _| {
        assert!(host.binding("files").is_err());
        let mobile = json!({"mount":"mobilePrimary","pluginKey":"files","viewKey":"main"});
        assert!(
            api.invoke(
                &Context::default(),
                "platform.views.open",
                Some(&raw(&mobile)?)
            )
            .error
            .is_some()
        );
        assert!(
            api.invoke(&Context::default(), "files/choose", Some(&raw(&json!({}))?))
                .error
                .is_some()
        );
        let view = mobile_view(api, "launcher");
        let run = |key: &str, input| view_call(api, &view, &format!("launcher/{key}"), input);
        let allocation = run("allocate", json!({}))?;
        let shortcut = &allocation["shortcutId"];
        let link = json!({"title":"Site","kindKey":"link","target":"https://example.org/"});
        let create = |values| {
            run(
                "create",
                json!({"shortcutId":shortcut,"requestId":allocation["requestId"],"values":values}),
            )
        };
        for invalid in [
            "file:///app",
            "https://name@example.org",
            "https://example.org/ a",
        ] {
            assert_eq!(
                create(json!({"title":"Site","kindKey":"link","target":invalid})),
                Err(INVALID)
            );
        }
        let created = create(link.clone())?;
        assert_eq!(
            run("read", json!({"shortcutId":shortcut}))?["target"],
            link["target"]
        );
        assert_eq!(
            run("browse", json!({"source":"custom"}))?["items"][0]["id"],
            *shortcut
        );
        assert!(run("add-programs", json!({})).is_err());
        let mutation = |key: &str, rev: i64| {
            let mut input = json!({"shortcutId":shortcut,"requestId":id()?,"expectedRevision":rev});
            if key == "update" {
                input["values"] = link.clone();
                input["values"]["title"] = json!("Changed");
            }
            run(key, input)
        };
        assert_eq!(created["revision"], 1);
        mutation("update", 1)?;
        assert!(mutation("delete", 1).is_err());
        mutation("delete", 2)?;
        assert_eq!(run("browse-trash", json!({}))?["items"][0]["id"], *shortcut);
        mutation("restore", 3)?;
        let png = STANDARD.encode(sample_icon());
        let set = json!({"id":shortcut,"expectedRevision":0,"pngBase64":png});
        run("set-icon", set.clone())?;
        assert_eq!(run("set-icon", set), Err(CONFLICT));
        let icon = run("icon-file", json!({"id":shortcut}))?;
        assert_eq!(icon["revision"], 1);
        assert!(run("icon", json!({"source":"custom","id":shortcut}))?["pngBase64"].is_string());
        run("clear-icon", json!({"id":shortcut,"expectedRevision":1}))?;
        for key in [
            "save-shortcut",
            "finish-save",
            "change-deleted",
            "launch-outcome",
        ] {
            assert!(run(key, json!({})).is_err());
        }
        Ok(())
    })
}
