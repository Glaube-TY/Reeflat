use super::*;
mod author;
mod bulk;
mod configuration;
mod hardening;
mod large;

pub(in crate::workspace::catalog) fn with_extensions(
    test: impl FnOnce(&Arc<Host>, &Broker) -> Result<()>,
) -> Result<()> {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    static SYNC_SQL: AtomicU64 = AtomicU64::new(0);
    let _fixture = services::service_fixture();
    let (parent, _proof, root) = crate::workspace::tests::create()?;
    let settings = parent.path().join("settings");
    std::fs::create_dir(&settings)?;
    let host = Host::new(
        Arc::new(root),
        Options {
            settings,
            installation: id()?,
            backend: "windows".into(),
            frontend: "desktop".into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        },
        vec![],
    )?;
    let api = host.api();
    let status = call(&api, "platform.extensions.trust.status", json!({}));
    call(
        &api,
        "platform.extensions.trust.set",
        json!({"context":host.context,"state":status["state"],"value":"trusted"}),
    );
    assert!(!host.replication_mounted());
    for db in &mut host.root.inner.lock().unwrap().db {
        db.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(|event| {
                if let TraceEvent::Stmt(_, sql) = event
                    && [
                        "sync_outbox",
                        "sync_entity_clock",
                        "hub_sync_checkpoint",
                        "sync-v1-binding",
                        "bucket-binding",
                        "bucket-lan",
                        "sync_inbox",
                    ]
                    .iter()
                    .any(|name| sql.contains(name))
                {
                    SYNC_SQL.fetch_add(1, Ordering::Relaxed);
                }
            }),
        );
    }
    let result = test(&host, &api);
    assert!(!host.replication_mounted());
    assert_eq!(SYNC_SQL.load(Ordering::Relaxed), 0);
    {
        let stores = host.root.inner.lock().unwrap();
        assert!(
            !stores
                .g
                .directory(&stores.path)
                .join("sync.sqlite")
                .try_exists()?
        );
    }
    host.close();
    result
}

#[test]
fn saved_edges_survive_provider_removal() -> Result<()> {
    with_extensions(|host, _| {
        let mut source = manifest("provider", PROVIDER, &[("read", "read"), ("send", "write")]);
        let mut sources = Vec::new();
        for key in ["provider", "alternate"] {
            source["key"] = json!(key);
            install(host, &source, PROVIDER, true);
            let binding = host.binding(key)?;
            let note = id()?;
            host.root.record_session(key, &binding.installation, true, true, binding.as_ref())?.execute(
                "data.create",
                &encode(&json!({"requestId":id()?,"typeKey":"note","entityId":note,"values":{"title":key}}))?,
            )?;
            sources.push(note);
        }
        let script = "reeflat.registerOperation('read',()=>true)";
        let mut consumer = manifest("organizer", script, &[("read", "read")]);
        consumer["entitySourceIntents"] = json!(["relate"]);
        consumer["storage"] = json!({"format":1,"types":[
            {"key":"task","idKey":"taskId","fields":{"title":{"type":"text","nullable":false,"minLength":1,"maxLength":32}}},
            {"key":"source-reference","reference":{"sourceIntent":"relate","targetType":"task","targetKind":"task","relationType":"task-reference"}}
        ]});
        install(host, &consumer, script, true);
        let binding = host.binding("organizer")?;
        let session = host.root.record_session(
            "organizer",
            &binding.installation,
            true,
            true,
            binding.as_ref(),
        )?;
        let task = id()?;
        session.execute("data.create",&encode(&json!({"requestId":id()?,"entityId":task,"typeKey":"task","values":{"title":"Review"}}))?)?;
        let edge = |provider: &str, source: &str| json!({"sourceProvider":provider,"sourceDomainKey":provider,"sourceKey":"notes","sourceKind":"entity","sourceId":source,"sourceEntityTypeKey":"note","targetDomainKey":"organizer","targetId":task,"targetKind":"task","targetEntityTypeKey":"task","relationTypeKey":"task-reference"});
        let create = |values: Value| -> Result<String> {
            let relation = id()?;
            session.execute("data.create",&encode(&json!({"requestId":id()?,"typeKey":"source-reference","entityId":relation,"values":values}))?)?;
            Ok(relation)
        };
        let first = edge("provider", &sources[0]);
        for (field, value) in [
            ("sourceId", sources[1].as_str()),
            ("sourceProvider", "alternate"),
            ("sourceDomainKey", "platform"),
            ("sourceKind", "bogus"),
            ("sourceKey", "unknown"),
            ("sourceEntityTypeKey", "other"),
            ("targetId", sources[0].as_str()),
            ("targetDomainKey", "provider"),
            ("targetEntityTypeKey", "note"),
            ("relationTypeKey", "other"),
        ] {
            let mut invalid = first.clone();
            invalid[field] = json!(value);
            assert!(create(invalid).is_err(), "{field}");
        }
        let removed = create(first)?;
        create(edge("alternate", &sources[1]))?;
        for stage in ["online", "disabled", "removed"] {
            match stage {
                "disabled" => toggle(host, "provider", false),
                "removed" => uninstall(host, "provider"),
                _ => (),
            }
            for (filters, total) in [
                (json!([]), 2),
                (
                    json!([{"field":"sourceProvider","op":"eq","value":"alternate"}]),
                    1,
                ),
            ] {
                let result = session.execute(
                    "data.list",
                    &encode(&json!({"typeKey":"source-reference","limit":1,"filters":filters}))?,
                )?;
                assert_eq!(result["totalCount"], total);
                if total == 1 {
                    assert_eq!(result["items"][0]["sourceId"], sources[1]);
                }
            }
            let saved = session.execute(
                "data.get",
                &encode(&json!({"typeKey":"source-reference","entityId":removed}))?,
            )?;
            assert_eq!(saved["sourceId"], sources[0]);
        }
        for (action, revision) in [("delete", 1), ("restore", 2), ("delete", 3)] {
            session.execute(&format!("data.{action}"),&encode(&json!({"requestId":id()?,"typeKey":"source-reference","entityId":removed,"expectedRevision":revision}))?)?;
        }
        Ok(())
    })
}

#[test]
fn browser_collection_requires_bound_workbench() -> Result<()> {
    let _fixture = services::service_fixture();
    let (parent, _proof, root) = crate::workspace::tests::create()?;
    let settings = parent.path().join("settings");
    std::fs::create_dir(&settings)?;
    let host = Host::new(
        Arc::new(root),
        Options {
            settings,
            installation: id()?,
            backend: "docker".into(),
            frontend: "web".into(),
            capabilities: vec![],
            platform: None,
            force_safe: false,
        },
        vec![],
    )?;
    let api = host.api();
    let mut tab = Context::default();
    tab.browser_session = true;
    tab.transport = "http".into();
    tab.view_client = Some(id()?);
    tab.extension_admin = Some(Arc::new(|_| Ok(())));
    let invoke = |ctx: &Context, op: &str, input: Value| {
        unpack(api.invoke(ctx, op, Some(&raw(&input).unwrap())))
    };
    let trust = |value: &str| -> Result<()> {
        let state = invoke(&tab, "platform.extensions.trust.status", json!({}))?;
        invoke(
            &tab,
            "platform.extensions.trust.set",
            json!({"context":host.context,"state":state["state"],"value":value}),
        )?;
        Ok(())
    };
    trust("trusted")?;
    let script = "reeflat.registerOperation('query',()=>true);";
    let mut package = manifest("ledger", script, &[("query", "read")]);
    package["providedApis"][0]["transports"] = json!([]);
    package["collections"] = json!([{
        "key":"items","apiContractKey":"items","operations":["list","create"],
        "fields":{"type":"object","properties":{"title":{"type":"string"}},"required":["title"],"additionalProperties":false}
    }]);
    let ticket = host.stage_extension(
        tab.view_client.as_deref().unwrap(),
        None,
        archive(&package, script).as_slice(),
    )?;
    let info = invoke(&tab, "platform.plugins.inspect", ticket)?;
    invoke(
        &tab,
        "platform.plugins.install",
        json!({"ticket":info["ticket"],"context":host.context,"key":"ledger","expectedRevision":info["expectedRevision"],"enable":true}),
    )?;
    let mut client = tab.clone();
    client.extension_admin = None;
    let list = |ctx: &Context| invoke(ctx, "ledger/items-list", json!({"limit":16}));
    assert!(invoke(&client, "ledger/query", json!({})).is_err());
    let mut unbound = client.clone();
    unbound.view_client = None;
    assert!(list(&unbound).is_err());
    let mut external = client.clone();
    external.browser_session = false;
    assert!(list(&external).is_err());
    external.transport = "mcp".into();
    assert!(list(&external).is_err());
    let mut agent = client.clone();
    agent.external_agent = true;
    assert!(list(&agent).is_err());
    let mut reader = client.clone();
    reader.read_only = true;
    let create = json!({"entityId":id()?,"requestId":id()?,"values":{"title":"Shore"}});
    assert!(invoke(&reader, "ledger/items-create", create.clone()).is_err());
    assert_eq!(list(&reader)?["items"], json!([]));
    invoke(&client, "ledger/items-create", create)?;
    assert_eq!(list(&client)?["items"][0]["title"], "Shore");
    trust("paused")?;
    assert!(list(&client).is_err());
    Ok(())
}

#[test]
fn collection_receipts_stay_in_their_collection() -> Result<()> {
    with_extensions(|host, api| {
        let mut provider = manifest("ledger", "{}", &[]);
        provider["runtime"] = json!("none");
        provider["entry"] = Value::Null;
        provider["providedApis"] = json!([]);
        provider["collections"]=json!(["public","private"].map(|key|json!({
            "key":key,"apiContractKey":key,"operations":["get","create"],
            "fields":{"type":"object","properties":{"title":{"type":"string"}},"required":["title"],"additionalProperties":false}
        })));
        provider["recordIndexes"] =
            json!([{"collection":"public","field":"title","direction":"asc"}]);
        for (key, value) in [
            ("field", "title+1"),
            ("collection", "missing"),
            ("direction", "asc;"),
            ("sql", "title"),
        ] {
            let mut invalid = provider.clone();
            invalid["recordIndexes"][0][key] = json!(value);
            assert!(Package::inspect(&archive(&invalid, "{}")).is_err());
        }
        assert!(Package::inspect(&archive(&provider, "[]")).is_err());
        install(host, &provider, "{}", true);
        let script = r#"reeflat.registerOperation('lookup',requestId=>reeflat.invokeApi('ledger','public','ledger/public-outcome',{requestId}));
reeflat.registerOperation('observe',async requestId=>{
 await reeflat.watchApi('ledger','public','ledger/public-outcome',{requestId},()=>{});
 return true;
});"#;
        let mut reader = manifest(
            "reader",
            script,
            &[("lookup", "read"), ("observe", "write")],
        );
        reader["apiDependencies"] = json!([{"provider":"ledger","apiContractKey":"public","operationKey":"read","required":false}]);
        install(host, &reader, script, true);
        let list = call(api, "platform.plugins.list", json!({"kind":"plugin"}));
        for key in ["ledger", "reader"] {
            let item = array(&list, "items")
                .iter()
                .find(|item| item["key"] == key)
                .unwrap();
            assert_eq!(item["trustedBuiltin"], false);
            assert_eq!(item["registered"], true);
        }
        let write = |op: &str| -> Result<(String, bool)> {
            let request = id()?;
            let command = json!({"requestId":request,"entityId":id()?,"values":{"title":op}});
            let effect = api.invoke(&Context::default(), op, Some(&raw(&command)?));
            let may_write = effect.may_write;
            assert_eq!(unpack(effect)?["revision"], 1);
            Ok((request, may_write))
        };
        let (hidden, may_write) = write("ledger/private-create")?;
        let (own, _) = write("ledger/public-create")?;
        let lookup = |request: &str| -> Result<Value> {
            let mut ctx = Context::default();
            ctx.read_only = true;
            let effect = api.invoke(&ctx, "reader/lookup", Some(&raw(&json!(request))?));
            assert!(!effect.may_write);
            unpack(effect)
        };
        assert_eq!(lookup(&own)?["outcome"], "confirmed");
        assert_eq!(lookup(&hidden)?, Value::Null);
        assert!(may_write);
        assert_eq!(call(api, "reader/observe", json!(own)), true);
        let mut readonly = Context::default();
        readonly.read_only = true;
        let denied = api.invoke(
            &readonly,
            "ledger/public-create",
            Some(&raw(
                &json!({"requestId":id()?,"entityId":id()?,"values":{"title":"Denied"}}),
            )?),
        );
        assert!(denied.error.is_some());
        let active = host.binding("ledger")?;
        let declaration:String=host.root.inner.lock().unwrap().db[1].query_row("SELECT declaration FROM record_collections WHERE plugin_key='ledger' AND type_key='public'",[],|r|r.get(0))?;
        assert_eq!(
            serde_json::from_str::<Value>(&declaration)?,
            json!({"key":"public","open":true})
        );
        let mut session = host.root.record_session(
            "ledger",
            &active.installation,
            true,
            true,
            active.as_ref(),
        )?;
        let lost = id()?;
        let entry = id()?;
        session.interrupt = Some("committed");
        let interrupted = session.execute("data.create",&encode(&json!({"requestId":lost,"typeKey":"public","entityId":entry,"values":{"title":"Recovered"}}))?);
        session.interrupt = None;
        assert_eq!(interrupted, Err(Error("unknown")));
        let recovered = lookup(&lost)?;
        assert_eq!(recovered["outcome"], "confirmed");
        assert_eq!(recovered["entityId"], entry);
        assert_eq!(recovered["result"]["revision"], 1);
        let batch = id()?;
        let writes=["public","private"].map(|key|json!({"operation":"create","entityId":id().unwrap(),"typeKey":key,"values":{"title":key},"expectedRevision":0}));
        session.execute(
            "data.commit",
            &encode(&json!({"requestId":batch,"mutations":writes}))?,
        )?;
        assert_eq!(lookup(&batch)?, Value::Null);
        let before = host.binding("reader")?;
        toggle(host, "ledger", false);
        assert!(lookup(&own).is_err());
        toggle(host, "ledger", true);
        assert!(Arc::ptr_eq(&before, &host.binding("reader")?));
        assert_eq!(lookup(&own)?["outcome"], "confirmed");
        Ok(())
    })
}

fn toggle(host: &Host, key: &str, enabled: bool) {
    call(
        &host.api(),
        "platform.plugins.enable",
        json!({"key":key,"revision":host.previous(key).unwrap()["revision"],"enabled":enabled}),
    );
}

fn uninstall(host: &Host, key: &str) {
    call(
        &host.api(),
        "platform.plugins.uninstall",
        json!({"key":key,"revision":host.previous(key).unwrap()["revision"]}),
    );
}

#[test]
fn optional_providers_do_not_own_the_consumer() -> Result<()> {
    let script = r#"let notices=[],draft=0;
reeflat.registerOperation('draft',()=>++draft);
reeflat.registerOperation('source',()=>reeflat.invokeApi('provider','sample','provider/read',null));
reeflat.registerOperation('observe',async()=>{
 for(const events of [false,true])await reeflat.watchApi('provider','sample','provider/read',null,e=>notices.push(e),events);
 return true;
});
reeflat.registerOperation('notices',()=>notices);"#;
    for provider_first in [true, false] {
        with_extensions(|host, api| {
            let mut provider =
                manifest("provider", PROVIDER, &[("read", "read"), ("send", "write")]);
            let mut consumer = manifest(
                "consumer",
                script,
                &[
                    ("draft", "write"),
                    ("source", "read"),
                    ("observe", "write"),
                    ("notices", "read"),
                ],
            );
            consumer["dependencies"] = json!([{"key":"provider","required":false}]);
            consumer["apiDependencies"] = json!([{"provider":"provider","apiContractKey":"sample","operationKey":"read","required":false}]);
            if provider_first {
                install(host, &provider, PROVIDER, true);
            }
            install(host, &consumer, script, true);
            let editor = host.binding("consumer")?;
            assert_eq!(call(api, "consumer/draft", Value::Null), 1);
            if !provider_first {
                install(host, &provider, PROVIDER, true);
            }
            for step in 0..3 {
                assert_eq!(call(api, "consumer/source", Value::Null), 1);
                assert_eq!(call(api, "consumer/observe", Value::Null), true);
                assert_eq!(host.resources_in_use().1, 2);
                let prior = host.binding("provider")?;
                match step {
                    0 => toggle(host, "provider", false),
                    1 => uninstall(host, "provider"),
                    _ => {
                        prior.close();
                        host.retire();
                    }
                }
                assert!(!prior.current());
                assert!(
                    editor.current(),
                    "provider_first={provider_first} step={step}"
                );
                assert!(Arc::ptr_eq(&editor, &host.binding("consumer")?));
                let unavailable = api.invoke(
                    &Context::default(),
                    "consumer/source",
                    Some(&raw(&Value::Null)?),
                );
                assert_eq!(unavailable.error.unwrap().code(), "capability_unavailable");
                match step {
                    0 => toggle(host, "provider", true),
                    1 => {
                        provider["version"] = json!("1.0.1");
                        install(host, &provider, PROVIDER, true);
                    }
                    _ => host.refresh(),
                }
                assert!(!Arc::ptr_eq(&prior, &host.binding("provider")?));
                let until = Instant::now() + Duration::from_secs(3);
                loop {
                    let notices = call(api, "consumer/notices", Value::Null);
                    let events = notices.as_array().unwrap();
                    if events.len() == (step + 1) * 2 {
                        assert!(events.iter().all(|event| event["kind"] == "closed"
                            && event["code"] == "capability_unavailable"));
                        break;
                    }
                    assert!(Instant::now() < until, "{notices}");
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert_eq!(host.resources_in_use().1, 0);
                assert_eq!(call(api, "consumer/draft", Value::Null), step + 2);
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn local_read_tools_with_both_installed_runtimes() -> Result<()> {
    with_extensions(|host, api| {
        let mut library = manifest("library", "{}", &[]);
        library["runtime"] = json!("none");
        library["entry"] = Value::Null;
        library["providedApis"] = json!([]);
        library["collections"] = json!([{"key":"items","apiContractKey":"items","operations":["create","aggregate","search"],
            "fields":{"type":"object","properties":{"title":{"type":"string"},"amount":{"type":"integer"}},"required":["title","amount"],"additionalProperties":false}}]);
        assert!(Package::inspect(&archive(&library, "{}")).is_err());
        library["recordSearch"] = json!([{"collection":"items","fields":["title"]}]);
        for fields in [
            json!(["amount"]),
            json!(["title", "title"]),
            json!([]),
            json!(["missing"]),
        ] {
            let mut invalid = library.clone();
            invalid["recordSearch"][0]["fields"] = fields;
            assert!(Package::inspect(&archive(&invalid, "{}")).is_err())
        }
        install(host, &library, "{}", true);
        let script = "reeflat.registerOperation('add',v=>reeflat.createRecord('items',v));reeflat.registerOperation('sum',v=>reeflat.aggregateRecords('items',v));reeflat.registerOperation('find',v=>reeflat.searchRecords('items',v));";
        let mut register = manifest(
            "register",
            script,
            &[("add", "write"), ("sum", "read"), ("find", "read")],
        );
        register["storage"] = json!({"format":1,"types":[{"key":"items","idKey":"itemId","fields":{"title":{"type":"text","nullable":false,"minLength":1,"maxLength":256},"amount":{"type":"integer","nullable":false,"minimum":0,"maximum":1000000}}}]});
        register["recordSearch"] = library["recordSearch"].clone();
        register["datasets"] =
            json!([{"version":1,"key":"costs","collection":"items","fields":["amount"]}]);
        install(host, &register, script, true);
        let mut ctx = Context::default();
        ctx.read_only = true;
        let read = |op: &str, input: Value| -> Result<Value> {
            let effect = api.invoke(&ctx, op, Some(&raw(&input)?));
            assert!(!effect.may_write);
            let value = unpack(effect)?;
            assert!(encode(&value)?.len() <= 15360);
            Ok(value)
        };
        for (add, sum, find, amount) in [
            (
                "library/items-create",
                "library/items-aggregate",
                "library/items-search",
                23,
            ),
            ("register/add", "register/sum", "register/find", 47),
        ] {
            let record = id()?;
            call(
                api,
                add,
                json!({"requestId":id()?,"entityId":record,"values":{"title":"支出 Ｃafe","amount":amount}}),
            );
            let report = read(
                sum,
                json!({"metrics":[{"op":"sum","as":"total","field":"amount"}]}),
            )?;
            assert_eq!(report["totals"]["total"], amount);
            let hits = read(find, json!({"query":"支出 ca"}))?;
            assert_eq!(hits["items"].as_array().unwrap().len(), 1);
            assert_eq!(hits["items"][0]["entityId"], record);
            assert_eq!(
                read(find, json!({"query":""})).unwrap_err().0,
                "invalid_argument"
            );
            assert_eq!(
                read(
                    sum,
                    json!({"metrics":[{"op":"sum","as":"bad","field":"title"}]})
                )
                .unwrap_err()
                .0,
                "invalid_argument"
            );
        }
        let direct = host.scoped(actor(&host.binding("library")?));
        let entry = &call(&direct, "datasets.discover", json!({"version":1}))["items"][0];
        assert_eq!(entry["schema"]["idKey"], "itemId");
        let request = json!({"dataset":entry["dataset"],"options":{}});
        let rows = call(&direct, "datasets.list", request.clone());
        assert_eq!(rows["items"][0]["amount"], 47);
        assert!(rows["items"][0].get("title").is_none());
        assert!(
            direct
                .invoke(&ctx, "datasets.aggregate", Some(&raw(&request)?))
                .error
                .is_some()
        );
        toggle(host, "library", false);
        assert!(read("library/items-search", json!({"query":"支"})).is_err());
        Ok(())
    })
}

#[test]
fn installed_dataset_contract_and_revocation() -> Result<()> {
    with_extensions(|host, api| {
        let script = r#"let notices=[];
reeflat.registerOperation('query',async q=>{
 const sources=await reeflat.discoverDatasets();
 if(!q.op)return sources.items;
 if(q.op==='notices')return notices;
 const {dataset,schema}=sources.items[q.n];
 if(q.op==='watch'){await reeflat.watchDomain(dataset.provider,e=>notices.push(e));return true;}
 const field=Object.keys(schema.fields).find(k=>schema.fields[k]==='integer');
 if(q.op==='list')return reeflat.listDataset(dataset,{limit:1,...q.options});
 if(q.op==='get')return reeflat.getDataset(dataset,q.id);
 return reeflat.aggregateDataset(dataset,{groupBy:[field],metrics:[{op:'sum',field,as:'total'}],limit:1,...q.options});
 });"#;
        let mut client = manifest("charts", script, &[("query", "read")]);
        client["requiredFeatures"] = json!(["sparse-records@1", "dataset-query@1"]);
        let mut invalid = client.clone();
        invalid["requiredFeatures"] = json!(["dataset-query@2"]);
        let bad = archive(&invalid, script);
        assert_eq!(Package::inspect(&bad).err(), Some(UNSUP));
        assert_eq!(compatible(&invalid), Err(UNSUP));
        let ticket = host.stage_extension("", None, bad.as_slice())?;
        let rejected = api.invoke(
            &Context::default(),
            "platform.plugins.inspect",
            Some(&raw(&ticket)?),
        );
        assert_eq!(rejected.error.unwrap().code(), UNSUP.0);
        let invalid = json!({"ticket":ticket["ticket"],"context":host.context,"key":"charts","expectedRevision":null,"enable":true});
        let denied = api.invoke(
            &Context::default(),
            "platform.plugins.install",
            Some(&raw(&invalid)?),
        );
        assert!(denied.error.is_some());
        assert!(host.previous("charts").is_none());
        install(host, &client, script, true);
        let consumer = host.binding("charts")?;
        assert!(!consumer.builtin);
        let mut ctx = Context::default();
        ctx.read_only = true;
        let run = |input: Value| -> Result<Value> {
            let reply = api.invoke(&ctx, "charts/query", Some(&raw(&input)?));
            assert!(!reply.may_write);
            let result = unpack(reply)?;
            assert!(encode(&result)?.len() <= 15360);
            Ok(result)
        };
        let direct = host.scoped(actor(&consumer));
        assert_eq!(
            call(&direct, "datasets.discover", json!({"version":1}))["items"],
            json!([])
        );
        assert_eq!(run(json!({})).expect("QuickJS directory"), json!([]));
        for (provider, amount, base) in [("alpha", "cost", 10), ("beta", "price", 90)] {
            let mut spec = manifest(provider, "{}", &[]);
            spec["runtime"] = json!("none");
            spec["entry"] = Value::Null;
            spec["providedApis"] = json!([]);
            spec["collections"] = json!([{"key":"rows","apiContractKey":"rows","operations":["create"],"fields":{"type":"object","properties":{(amount):{"type":"integer"},"private":{"type":"string"}},"additionalProperties":false,"required":[amount,"private"]}}]);
            spec["datasets"] = json!([{"key":"sales","version":1,"collection":"rows","fields":[amount],"aggregate":true}]);
            let mut broken = spec.clone();
            broken["datasets"][0]["fields"] = json!(["unknown"]);
            assert!(Package::inspect(&archive(&broken, "{}")).is_err());
            install(host, &spec, "{}", true);
            assert!(!host.binding(provider)?.builtin);
            for i in 1..=3 {
                call(
                    api,
                    &format!("{provider}/rows-create"),
                    json!({"requestId":id()?,"entityId":id()?,"values":{(amount):base+i,"private":"hidden"}}),
                );
            }
        }
        let sources = run(json!({}))?;
        assert!(
            unpack(direct.invoke(
                &ctx,
                "datasets.discover",
                Some(&raw(&json!({"version":1,"after":"forged"}))?)
            ))
            .is_err()
        );
        assert_eq!(sources.as_array().unwrap().len(), 2);
        let list = run(json!({"op":"list","n":0}))?;
        let first = &list["items"][0];
        assert!(first.get("private").is_none());
        assert_eq!(
            &run(json!({"op":"get","n":0,"id":first["entityId"]}))?,
            first
        );
        for options in [
            json!({"typeKey":"other"}),
            json!({"operation":"delete"}),
            json!({"filters":[{"field":"private","op":"eq","value":"hidden"}]}),
        ] {
            assert!(run(json!({"op":"list","n":0,"options":options})).is_err());
        }
        let sum = |n: i64| run(json!({"op":"sum","n":n}));
        let groups = sum(0)?;
        assert_eq!(groups["totals"]["total"], 36);
        assert_eq!(sum(1)?["totals"]["total"], 276);
        let more = |op: &str, page: &Value| {
            run(json!({"op":op,"n":0,"options":{"cursor":page["nextCursor"]}}))
        };
        assert!(more("list", &list).is_ok());
        assert!(more("sum", &groups).is_ok());
        assert_eq!(run(json!({"op":"watch","n":0}))?, true);
        host.root.committed(
            &(0..600)
                .map(|_| json!({"domain":"alpha"}))
                .collect::<Vec<_>>(),
        );
        let notices = |count: usize| -> Result<Value> {
            for _ in 0..100 {
                let messages = run(json!({"op":"notices"}))?;
                if messages.as_array().unwrap().len() >= count {
                    return Ok(messages);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(BUSY)
        };
        let messages = notices(1)?;
        assert_eq!(messages.as_array().unwrap().len(), 1);
        assert_eq!(messages[0]["value"]["domain"], "alpha");
        assert_eq!(
            messages[0]["value"]["revision"],
            host.content_revision("alpha")
        );
        toggle(host, "alpha", false);
        assert_eq!(notices(2)?[1]["code"], "capability_unavailable");
        assert!(
            host.root
                .aggregate_pages
                .lock()
                .unwrap()
                .iter()
                .all(|p| p.owner != "alpha")
        );
        assert_eq!(run(json!({}))?, json!([sources[1]]));
        assert_eq!(sum(0)?["totals"]["total"], 276);
        toggle(host, "alpha", true);
        assert!(more("list", &list).is_err());
        assert!(more("sum", &groups).is_err());
        assert_eq!(sum(0)?["totals"]["total"], 36);
        let page = run(json!({"op":"list","n":0}))?;
        let mut newer = host.binding("alpha")?.package.manifest.clone();
        newer["version"] = json!("1.0.1");
        install(host, &newer, "{}", false);
        assert!(host.binding("alpha").is_ok());
        assert!(more("list", &page).is_err());
        assert_eq!(sum(0)?["totals"]["total"], 36);
        uninstall(host, "alpha");
        assert_eq!(sum(0)?["totals"]["total"], 276);
        assert!(Arc::ptr_eq(&consumer, &host.binding("charts")?));
        println!(
            "DATASET consumers=1 providers=2 sums=36,276 disable=true upgrade=true uninstall=true consumer_live=true notices=1"
        );
        Ok(())
    })
}

#[test]
fn semantic_sources_preserve_exact_legacy_intents() -> Result<()> {
    with_extensions(|host, api| {
        let code = "reeflat.registerEntitySource('books');reeflat.registerOperation('brief',()=>({title:'Reading',revision:1,subtitle:'New',statusBadge:'Ready',iconKey:'note'}));";
        let mut spec = manifest("shelf", code, &[("brief", "read")]);
        spec["entitySources"] = json!([{"key":"books","name":{"en":"Books","zh":"书籍"},"semanticIntents":["document.quote"],"binding":{"kind":"records","typeKey":"book"},"describeOperation":"brief"}]);
        let mut bad = spec.clone();
        bad["entitySources"][0]["semanticIntents"] = json!(["task-source"]);
        assert!(Package::inspect(&archive(&bad, code)).is_err());
        install(host, &spec, code, true);
        let source = host.binding("shelf")?;
        let entity = id()?;
        host.root.record_session("shelf",&source.installation,true,true,source.as_ref())?.execute("data.create",&encode(&json!({"requestId":id()?,"typeKey":"book","entityId":entity,"values":{"title":"Reading"}}))?)?;
        let script = "reeflat.registerOperation('read',async v=>{const {items}=await reeflat.listEntitySources(v.intent);return items.length?reeflat.describeEntitySource(items[0].provider,items[0].key,v.id,{rich:v.rich}):null});";
        let mut client = manifest("reader", script, &[("read", "read")]);
        client["semanticIntents"] = json!(["document.quote"]);
        client["entitySourceIntents"] = json!(["task-source"]);
        install(host, &client, script, true);
        let read = |intent: &str, rich: bool| {
            call(
                api,
                "reader/read",
                json!({"intent":intent,"rich":rich,"id":entity}),
            )
        };
        assert_eq!(read("task-source", true), Value::Null);
        let plain = read("document.quote", false);
        assert_eq!(plain["title"], "Reading");
        assert!(plain.get("subtitle").is_none());
        assert_eq!(read("document.quote", true)["statusBadge"], "Ready");
        toggle(host, "shelf", false);
        assert_eq!(read("document.quote", true), Value::Null);
        Ok(())
    })
}
