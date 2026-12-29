use super::*;

#[test]
#[ignore = "requires the two offline author archives from sdk/public/author-test.mjs"]
fn offline_author_samples() -> Result<()> {
    let directory = PathBuf::from(std::env::var_os("REEFLAT_AUTHOR_SAMPLES").unwrap());
    with_extensions(|host, api| {
        let load = |kind: &str, archive: &str| {
            let bytes = std::fs::read(directory.join(kind).join(archive)).unwrap();
            let ticket = host.stage_extension("", None, bytes.as_slice()).unwrap();
            let info = call(
                api,
                "platform.plugins.inspect",
                json!({"ticket":ticket["ticket"],"kind":kind}),
            );
            let record = call(
                api,
                "platform.plugins.install",
                json!({"ticket":info["ticket"],"kind":kind,"key":info["key"],"context":info["context"],"expectedRevision":info["expectedRevision"],"enable":true}),
            );
            assert_eq!(record["digest"], digest(bytes));
            assert_eq!(record["source"], "user");
            assert_eq!(record["enabled"], true);
            assert_eq!(record["installed"], true);
            assert!(!host.binding(string(&info, "key")).unwrap().builtin);
            println!("INSTALLED {kind} {} {}", info["version"], record["digest"]);
            record
        };
        let plugin = load("plugin", "previous.zip");
        let theme = load("theme", "previous.zip");
        let script = r#"reeflat.registerOperation('query',async q=>{
 const {dataset}=(await reeflat.discoverDatasets()).items[0];
 const {key}=(await reeflat.listCalendarSources()).items[0];
 return {page:await reeflat.listDataset(dataset,{limit:1}),
  events:await reeflat.readCalendarSource(key,q.range),
  summary:await reeflat.describeEntitySource(key,'items',q.id,{rich:true})};
});"#;
        let mut reader = manifest("consumer-test", script, &[("query", "read")]);
        reader["entitySourceIntents"] = json!(["relate"]);
        reader["calendarSource"] = json!("query");
        install(host, &reader, script, true);
        let run = |action: &str, input: Value| call(api, &format!("sample-plugin/{action}"), input);
        run("observe", json!({"provider":"consumer-test"}));
        run("observe", json!({"provider":null}));
        let entity = id()?;
        let values = json!({"title":"示例记录","amount":12});
        run(
            "items-create",
            json!({"entityId":entity,"requestId":id()?,"values":values}),
        );
        assert_eq!(
            run("items-get", json!({"entityId":entity}))["title"],
            values["title"]
        );
        assert_eq!(
            run("items-list", json!({"orderBy":"amount"}))["items"][0]["entityId"],
            entity
        );
        assert_eq!(
            run("items-search", json!({"query":"示例"}))["items"][0]["entityId"],
            entity
        );
        assert_eq!(
            run(
                "items-aggregate",
                json!({"metrics":[{"op":"sum","as":"sum","field":"amount"}]})
            )["totals"]["sum"],
            12
        );
        assert_eq!(run("summary", json!({}))["label"], "示例");
        call(
            api,
            "platform.plugins.configuration.write",
            json!({"context":host.context,"key":"sample-plugin","installationId":plugin["installationId"],"installationRevision":plugin["revision"],"requestId":id()?,"revision":0,"values":{"label":"Test"}}),
        );
        let query = call(
            api,
            "consumer-test/query",
            json!({"id":entity,"range":{"from":"2000-01-01T00:00:00.000Z","until":"2099-01-01T00:00:00.000Z"}}),
        );
        println!("CONSUMER {query}");
        assert_eq!(query["page"]["items"][0]["title"], values["title"]);
        assert_eq!(query["events"]["items"][0]["label"], "Test");
        assert_eq!(query["summary"]["title"], values["title"]);
        let job = id()?;
        let chunk = r#"[{"amount":1,"title":"示例"}]"#;
        run("import-start", json!({"jobId":job,"chunk":chunk}));
        let resumed = run("import-resume", json!({"jobId":job}));
        assert_eq!(resumed["offset"], 0);
        let imported = run("import-next", json!({"jobId":job,"offset":0,"chunk":chunk}));
        assert_eq!(imported["state"], "completed", "{imported}");
        run("import-clear", json!({"jobId":job}));
        let render = || {
            let page = call(api, "platform.plugins.list", json!({"kind":"theme"}));
            let row = &page["items"][0];
            assert_eq!(row["key"], "sample-theme");
            assert_eq!(row["registered"], true);
            let mut resources = json!({});
            for path in array(&row["appearance"], "resources") {
                resources[path.as_str().unwrap()] = call(
                    api,
                    "platform.plugins.resources.read",
                    json!({"context":row["context"],"key":row["key"],"installationId":row["installationId"],"installationRevision":row["revision"],"path":path}),
                );
            }
            println!("THEME {}", json!({"row":row,"resources":resources}));
        };
        render();
        for (kind, old) in [("plugin", plugin), ("theme", theme)] {
            let upgraded = load(kind, "package.zip");
            assert_eq!(upgraded["descriptor"]["version"], "1.0.1");
            assert_eq!(upgraded["installationId"], old["installationId"]);
            assert_eq!(upgraded["revision"], 1);
        }
        render();
        let summary = run("summary", json!({}));
        assert_eq!(
            summary,
            json!({"label":"Test","matched":2,"totals":{"amount":13}})
        );
        println!("UPGRADED {summary}");
        for key in ["sample-plugin", "sample-theme", "consumer-test"] {
            uninstall(host, key);
            assert!(host.binding(key).is_err());
            assert_eq!(host.previous(key).unwrap()["installed"], false);
        }
        Ok(())
    })?;
    println!("UNINSTALLED no mounted replication, zero traced replication SQL, no side database");
    Ok(())
}
