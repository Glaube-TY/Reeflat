use super::*;
pub(super) mod resilience;
pub(in crate::workspace) mod services;
use std::io::{Cursor, Write};
const PROVIDER: &str = r#"let value=1;
reeflat.registerOperation('read',()=>value);
reeflat.registerOperation('send',async n=>{for(let i=0;i<n;i++)await reeflat.publishEvent('sample','read',++value);return value;});
reeflat.registerEntitySource('notes');
reeflat.registerView('main');"#;
const CONSUMER: &str = r#"let received=[];
reeflat.registerOperation('start',async requestId=>{
 const observe=e=>received.push(e);
 const watch=await reeflat.watchApi('provider','sample','provider/read',null,observe);
 await reeflat.watchApi('provider','sample','provider/read',null,observe,true);
 const value=await reeflat.invokeApi('provider','sample','provider/read',null);
 await reeflat.enqueueJob('task',{requestId,runAt:'2020-01-01T00:00:00.000Z',input:value});
 return [watch.value,value];
});
reeflat.registerOperation('burst',()=>reeflat.invokeApi('provider','sample','provider/send',9));
reeflat.registerOperation('state',async requestId=>[received,await reeflat.jobStatus(requestId)]);
reeflat.registerOperation('task',job=>job.input+5);"#;
fn manifest(key: &str, code: &str, ops: &[(&str, &str)]) -> Value {
    let name = json!({"en":"Plugin","zh":"测试"});
    let mut m = json!({"format":1,"key":key,"name":name,"version":"1.0.0","minAppVersion":"0.0.1","runtime":"ecmascript","entry":"main.js","operations":ops.iter().map(|(k,d)|json!({"key":k,"domainOperationKey":d,"inputSchema":{},"outputSchema":{}})).collect::<Vec<_>>(),"providedApis":[{"apiContractKey":"sample","operations":ops.iter().map(|v|v.0).collect::<Vec<_>>(),"transports":["http"]}],"apiDependencies":[],"dependencies":[],"configuration":[],"intervals":[],"files":{"main.js":{"size":code.len(),"sha256":digest(code)}},"storage":null,"maxInstances":null,"views":[],"defaultViewKey":null});
    if key == "provider" {
        m["configuration"] = json!([{"key":"label","kind":"text","initial":"","label":name}]);
        m["entitySources"] = json!([{"key":"notes","name":name,"intents":["relate"],"binding":{"kind":"records","typeKey":"note"}}]);
        m["views"] = json!([{"key":"main","title":name,"kind":"component","role":"primary","hosts":["desktopCanvas"],"preferredWidth":0.5,"preferredHeight":0.5,"maxInstances":null,"iconKey":"home","operations":["read"],"menus":[{"key":"peek","title":name,"operationKey":"read"}]}]);
        m["defaultViewKey"] = json!("main");
    }
    if key == "consumer" {
        m["apiDependencies"]=json!(["read","write"].map(|kind|json!({"provider":"provider","apiContractKey":"sample","operationKey":kind,"required":true})));
        m["entitySourceIntents"] = json!(["relate"]);
    }
    m
}
fn archive(m: &Value, code: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("plugin.json", options).unwrap();
    zip.write_all(&encode(m).unwrap()).unwrap();
    zip.start_file("main.js", options).unwrap();
    zip.write_all(code.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}
pub(in crate::workspace) fn call(api: &Broker, op: &str, v: Value) -> Value {
    let result = api.invoke(&Context::default(), op, Some(&raw(&v).unwrap()));
    if let Some(e) = &result.error {
        panic!("{op}: {e:?}")
    }
    unpack(result).unwrap()
}
fn install(h: &Host, m: &Value, code: &str, enable: bool) -> Value {
    let bytes = archive(m, code);
    Package::inspect(&bytes).unwrap();
    let package = STANDARD.encode(bytes);
    println!("PACKAGE {} {package}", m["key"]);
    let api = h.api();
    let info = call(
        &api,
        "platform.plugins.inspect",
        json!({"packageBase64":package}),
    );
    call(
        &api,
        "platform.plugins.install",
        json!({"packageBase64":package,"context":h.context,"key":m["key"],"expectedRevision":info["expectedRevision"],"enable":enable}),
    )
}
fn bundled() -> Package {
    let code = "reeflat.registerOperation('check',()=>true)";
    let m = manifest("bundled", code, &[("check", "read")]);
    Package::builtin(
        &encode(&json!({"manifest":m,"files":{"main.js":STANDARD.encode(code)}})).unwrap(),
    )
    .unwrap()
}
fn actor(b: &Arc<Binding>) -> Caller {
    Caller {
        binding: b.clone(),
        stack: vec![b.key().into()],
        view: None,
        file_reader: None,
        dialog_delivery: None,
        callback: false,
    }
}
#[test]
fn r9_dialog_directory_transport_and_recovery() -> Result<()> {
    let _fixture = services::service_fixture();
    let (parent, _proof, root) = super::super::tests::create()?;
    let root = Arc::new(root);
    let settings = parent.path().join("settings");
    std::fs::create_dir(&settings)?;
    let host = Host::new(
        root.clone(),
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
    let trust = call(&api, "platform.extensions.trust.status", json!({}));
    call(
        &api,
        "platform.extensions.trust.set",
        json!({"context":host.context(),"state":trust["state"],"value":"trusted"}),
    );
    let script = r#"
reeflat.registerView('main');
reeflat.registerOperation('read', async input => reeflat.openDialog(input.prompt, 'result', input.context, input.complete ? 'complete' : undefined));
reeflat.registerOperation('result', async answer => {
    if (!answer.confirmed) return {cancelled:true};
    if (answer.context.fail) reeflat.rejectOperation('invalid_argument');
    if (!answer.context.fileId) return answer.values;
    return reeflat.prepareFileWriteFromDialog({requestId:answer.context.uploadId,fileId:answer.context.fileId,
         expectedRevision:1,input:answer.values.text,prefixEdits:[{start:0,end:1,text:'Q'}]});
});
reeflat.registerOperation('complete', async prepared => reeflat.commitFileWrite({requestId:prepared.requestId,revision:prepared.revision}));
"#;
    let mut package = manifest(
        "provider",
        script,
        &[
            ("read", "write"),
            ("result", "write"),
            ("complete", "write"),
        ],
    );
    package.as_object_mut().unwrap().remove("entitySources");
    package["configuration"] = json!([]);
    package["providedApis"] = json!([]);
    install(&host, &package, script, true);
    let binding = host.binding("provider")?;
    let descriptors = api
        .discover(&Context::default())
        .into_iter()
        .chain(host.scoped(actor(&binding)).discover(&Context::default()))
        .filter(|entry| {
            matches!(
                entry.operation_id.as_str(),
                "files.upload.dialog"
                    | "platform.dialogs.ack"
                    | "platform.dialogs.edit"
                    | "platform.dialogs.read"
                    | "platform.dialogs.submit"
                    | "platform.plugins.resources.read"
                    | "ui.dialog.open"
                    | "ui.view.context"
            )
        })
        .map(|entry| (entry.operation_id.clone(), entry))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(descriptors.len(), 8);
    println!("R9_DESCRIPTORS {}", serde_json::to_string(&descriptors)?);
    let workspace = id()?;
    let panel = id()?;
    {
        let lock = root.inner.lock().unwrap();
        lock.db[1].execute(
            "INSERT INTO workspaces VALUES(?,'Dialog fixture',NULL,'8',1,1,NULL)",
            [&workspace],
        )?;
        lock.db[1].execute("INSERT INTO entity_ownerships VALUES(?,'platform','platform','workspace-panel',NULL,NULL)",[&panel])?;
        lock.db[1].execute(
            "INSERT INTO workspace_panels VALUES(?,?,'provider','main',1,1,NULL)",
            params![panel, workspace],
        )?;
    }
    let view = call(
        &api,
        "platform.views.open",
        json!({"key":"provider","viewKey":"main","mount":"desktop","panelId":panel,"workspaceId":workspace,"dialogs":true}),
    );
    let surface = &view["surfaceId"];
    let open = |prompt: Value, context: Value, complete: bool| {
        let menu = call(
            &api,
            "platform.views.menu.open",
            json!({"surfaceId":surface,"keys":["peek"],"input":{"prompt":prompt,"context":context,"complete":complete}}),
        );
        call(
            &api,
            "platform.views.menu.invoke",
            json!({"surfaceId":surface,"id":menu["id"],"key":"peek"}),
        )["result"]["requestId"]
            .clone()
    };
    let transport = |op: &str, request: &Value, mut input: Value| {
        input["surfaceId"] = surface.clone();
        input["requestId"] = request.clone();
        unpack(api.invoke(
            &Context::default(),
            &format!("platform.dialogs.{op}"),
            Some(&raw(&input).unwrap()),
        ))
    };
    let wait = |request: &Value| {
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            let reply = transport("read", request, json!({})).unwrap();
            if reply["completed"] == true {
                break reply;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let fields = json!({"kind":"form","title":{"zh":"草稿","en":"Draft"},"fields":[{"kind":"number","key":"count","initial":1,"label":{"zh":"个数","en":"Count"}}]});
    let request = open(fields.clone(), json!({}), false);
    assert_eq!(
        call(
            &api,
            "platform.views.describe",
            json!({"surfaceId":surface})
        )["dialogRequestId"],
        request
    );
    let before = transport("read", &request, json!({}))?;
    assert_eq!(before["phase"], "waiting");
    let part = transport(
        "read",
        &request,
        json!({"part":"values","revision":1,"offset":2}),
    )?;
    assert_eq!(part["offset"], 2);
    assert_eq!(part["totalBytes"], 13);
    let edit = transport(
        "edit",
        &request,
        json!({"revision":1,"valuesBase64":STANDARD.encode(br#"{"count":"-"}"#)}),
    )?;
    assert_eq!(edit["revision"], 2);
    assert_eq!(
        transport("submit", &request, json!({"confirmed":true,"revision":1})),
        Err(CONFLICT)
    );
    assert_eq!(
        transport("submit", &request, json!({"confirmed":true,"revision":2})),
        Err(INVALID)
    );
    assert_eq!(transport("ack", &request, json!({})), Err(CONFLICT));
    assert!(transport("submit", &request, json!({"confirmed":false,"revision":2}))?.is_null());
    assert_eq!(wait(&request)["code"], "");
    transport("ack", &request, json!({}))?;
    let failing = open(fields, json!({"fail":true}), false);
    transport("submit", &failing, json!({"confirmed":true,"revision":1}))?;
    let failure = wait(&failing);
    assert!(
        failure["code"]
            .as_str()
            .is_some_and(|code| !code.is_empty())
    );
    assert!(transport("abandon", &failing, json!({})).is_err());
    assert_eq!(transport("read", &failing, json!({}))?, failure);
    let retained = |request: &Value| -> Result<Option<String>> {
        let lock = root.inner.lock().unwrap();
        Ok(lock.db[3]
            .query_row(
                "SELECT phase FROM plugin_dialog_drafts WHERE draft_id=?",
                [request.as_str().unwrap()],
                |row| row.get(0),
            )
            .optional()?)
    };
    assert_eq!(retained(&failing)?.as_deref(), Some("unknown"));
    transport("ack", &failing, json!({}))?;
    let recovered = host.retained_dialogs(binding.key(), &binding.installation)?;
    assert!(
        recovered
            .iter()
            .any(|draft| failing == draft.request_id && draft.phase == "unknown")
    );
    assert!(
        recovered
            .iter()
            .any(|draft| request == draft.request_id && draft.phase == "delivered")
    );
    let file_id = id()?;
    let upload_id = id()?;
    let session = root.record_session(
        binding.key(),
        &binding.installation,
        true,
        true,
        binding.as_ref(),
    )?;
    session.execute(
        "files.write",
        &encode(&json!({"fileId":file_id,"requestId":id()?,"expectedRevision":0,"text":"P:旧💡"}))?,
    )?;
    let source = json!({"fileId":file_id,"revision":1,"offset":2});
    let editor = open(
        json!({"kind":"editor","title":{"zh":"编辑","en":"Edit"},"documentTitle":"Test","source":source}),
        json!({"fileId":file_id,"uploadId":upload_id}),
        true,
    );
    let input = transport(
        "read",
        &editor,
        json!({"part":"text","revision":1,"offset":0}),
    )?;
    assert_eq!(
        STANDARD
            .decode(input["contentBase64"].as_str().unwrap())
            .unwrap(),
        "旧💡"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        transport(
            "edit",
            &editor,
            json!({"revision":1,"start":0,"end":3,"insertBase64":STANDARD.encode("\"新文本\"")})
        )?["revision"],
        2
    );
    transport("submit", &editor, json!({"confirmed":true,"revision":2}))?;
    assert_eq!(wait(&editor)["code"], "");
    transport("ack", &editor, json!({}))?;
    assert!(retained(&editor)?.is_none());
    assert_eq!(
        session.dialog_source(&json!({"fileId":file_id,"revision":2,"offset":0}))?,
        "Q:新文本"
    );
    let large_id = id()?;
    let large_request = id()?;
    let long_text = format!("P:{}{}💡尾", "x".repeat((2 << 20) - 1), "文".repeat(8192));
    let staged=session.stage_document(&json!({"requestId":large_request,"fileId":large_id,"fileExtension":"txt","expectedRevision":0}),long_text.as_bytes())?;
    session.execute(
        "files.upload.commit",
        &encode(&json!({"requestId":large_request,"revision":staged["revision"]}))?,
    )?;
    let source = json!({"fileId":large_id,"revision":1,"offset":"2"});
    let large = open(
        json!({"kind":"editor","title":{"zh":"编辑","en":"Edit"},"source":source}),
        json!({"fileId":large_id,"uploadId":id()?}),
        true,
    );
    let metadata = transport("read", &large, json!({}))?;
    assert_eq!(metadata["textEncoding"], "utf16le");
    assert_eq!(
        metadata["textBytes"],
        long_text[2..].encode_utf16().count() * 2
    );
    let storage_bytes: i64 = root.inner.lock().unwrap().db[3].query_row(
        "SELECT payload_bytes FROM editor_recovery_drafts WHERE draft_id=?",
        [large.as_str().unwrap()],
        |row| row.get(0),
    )?;
    assert!(storage_bytes < 2048);
    let first = transport(
        "read",
        &large,
        json!({"part":"text","revision":1,"offset":0}),
    )?;
    assert_eq!(
        STANDARD
            .decode(first["contentBase64"].as_str().unwrap())
            .unwrap()
            .len(),
        49152
    );
    let crossed =
        json!({"revision":1,"start":8191,"end":8193,"insertBase64":STANDARD.encode("\"💧\"")});
    assert_eq!(transport("edit", &large, crossed)?["revision"], 2);
    assert!(
        transport(
            "read",
            &large,
            json!({"part":"text","revision":1,"offset":0})
        )
        .is_err()
    );
    transport("submit", &large, json!({"revision":2,"confirmed":true}))?;
    assert_eq!(wait(&large)["code"], "");
    transport("ack", &large, json!({}))?;
    let expected = format!("Q:{}💧{}", &long_text[2..8193], &long_text[8195..]);
    assert_eq!(
        session.dialog_source(&json!({"fileId":large_id,"revision":2}))?,
        expected
    );
    eprintln!(
        "dialog_external bytes={} metadata_bytes={storage_bytes} edited=true",
        long_text.len()
    );
    host.close();
    Ok(())
}

#[test]
fn independent_services_and_revocation() -> Result<()> {
    let _fixture = services::service_fixture();
    let (parent, _proof, root) = super::super::tests::create()?;
    let settings = parent.path().join("settings");
    std::fs::create_dir(&settings)?;
    let root = Arc::new(root);
    let installation = id()?;
    let directory = parent.path().join("selected");
    std::fs::create_dir(&directory)?;
    let native = Arc::new(Native {
        directory,
        opened: AtomicU64::new(0),
    });
    let options = |force_safe| Options {
        settings: settings.clone(),
        installation: installation.clone(),
        backend: "windows".into(),
        frontend: "desktop".into(),
        capabilities: [
            "system.resources.read",
            "system.resources.select",
            "system.resources.open",
            "system.resources.context-menu",
            "system.links.icon",
        ]
        .map(String::from)
        .to_vec(),
        platform: Some(native.clone()),
        force_safe,
    };
    let h = Host::new(root.clone(), options(false), vec![bundled()])?;
    let api = h.api();
    let status = call(&api, "platform.extensions.trust.status", json!({}));
    call(
        &api,
        "platform.extensions.trust.set",
        json!({"context":h.context,"state":status["state"],"value":"trusted"}),
    );
    let mut a = manifest("provider", PROVIDER, &[("read", "read"), ("send", "write")]);
    let b = manifest(
        "consumer",
        CONSUMER,
        &[
            ("start", "write"),
            ("task", "write"),
            ("state", "read"),
            ("burst", "write"),
        ],
    );
    let required = Package::inspect(&archive(&b, CONSUMER))?;
    assert_eq!(h.providers(&required).unwrap_err(), UNAVAILABLE);
    let mut optional = b.clone();
    for dep in optional["apiDependencies"].as_array_mut().unwrap() {
        dep["required"] = json!(false);
    }
    let optional = Package::inspect(&archive(&optional, CONSUMER))?;
    assert!(h.providers(&optional)?.is_empty());
    let first = install(&h, &a, PROVIDER, true);
    assert!(h.providers(&optional)?.is_empty());
    assert_eq!(h.providers(&required)?.len(), 1);
    assert_eq!(first["revision"], 0);
    let provider = h.binding("provider")?;
    let scope = h.scoped(actor(&provider));
    let descriptors = api
        .discover(&Context::default())
        .into_iter()
        .chain(scope.discover(&Context::default()))
        .filter(|d| d.provider.is_empty())
        .map(|d| (d.operation_id.clone(), d))
        .collect::<BTreeMap<_, _>>();
    println!(
        "PROJECTION {}",
        serde_json::to_string(&descriptors).unwrap()
    );
    let names = |broker: &Broker, ctx: &Context| {
        broker
            .discover(ctx)
            .into_iter()
            .map(|d| d.operation_id)
            .collect::<BTreeSet<_>>()
    };
    let management = names(&api, &Context::default());
    let plugin = names(&scope, &Context::default());
    let mut query = Context::default();
    query.read_only = true;
    let read_management = names(&api, &query);
    let read_plugin = names(&scope, &query);
    for (id, descriptor) in &descriptors {
        let admin = id.starts_with("platform.")
            || matches!(
                id.as_str(),
                "identity.allocate" | "system.status" | "system.environment"
            );
        let scoped = !id.starts_with("platform.");
        let read = descriptor.domain_operation_key == "read";
        assert_eq!(management.contains(id), admin, "{id}");
        assert_eq!(plugin.contains(id), scoped, "{id}");
        assert_eq!(read_management.contains(id), admin && read, "{id}");
        assert_eq!(read_plugin.contains(id), scoped && read, "{id}");
        for (broker, permitted) in [(&api, admin), (&scope, scoped)] {
            if !permitted || !read {
                assert_eq!(
                    broker.invoke(&query, id, None).error.unwrap().code(),
                    "forbidden",
                    "{id}"
                );
            }
        }
    }
    println!(
        "PERMISSIONS {}",
        json!({"management":management,"plugin":plugin,"readManagement":read_management,"readPlugin":read_plugin})
    );
    install(&h, &b, CONSUMER, true);
    let consumer = h.binding("consumer")?;
    let client = h.scoped(actor(&consumer));
    let apis = call(
        &client,
        "api.discover",
        json!({"provider":"provider","apiContractKey":"sample"}),
    );
    assert_eq!(apis["watchableOperations"], json!(["provider/read"]));
    let config = call(&scope, "config.read", Value::Null);
    let change = json!({"requestId":id()?,"revision":config["revision"],"values":{"label":"中文"}});
    assert_eq!(
        call(&scope, "config.write", change.clone()),
        call(&scope, "config.write", change)
    );
    let row = id()?;
    let create =
        json!({"entityId":row,"requestId":id()?,"typeKey":"note","values":{"title":"测试"}});
    let created = call(&scope, "data.create", create.clone());
    assert_eq!(created["revision"], 1);
    let basis = call(
        &scope,
        "data.get",
        json!({"entityId":row,"typeKey":"note","withHeads":true}),
    );
    assert_eq!(basis["record"]["title"], "测试");
    let address = json!({"provider":"provider","sourceKey":"notes","entityId":row});
    let resolved = call(&client, "entities.resolve", address.clone());
    assert_eq!(resolved["status"], "available");
    assert!(resolved.get("title").is_none());
    assert_eq!(call(&client, "entities.describe", address), resolved);
    let entities = call(&client, "entities.list", json!({"intent":"relate"}));
    assert_eq!(entities["items"][0]["provider"], "provider");
    let workspace = id()?;
    let panel = id()?;
    {
        let stores = root.inner.lock().unwrap();
        stores.db[1].execute(
            "INSERT INTO workspaces VALUES(?,'Test',NULL,'8',1,1,NULL)",
            [&workspace],
        )?;
        stores.db[1].execute("INSERT INTO entity_ownerships VALUES(?,'platform','platform','workspace-panel',NULL,NULL)",[&panel])?;
        stores.db[1].execute(
            "INSERT INTO workspace_panels VALUES(?,?,'provider','main',1,1,NULL)",
            params![panel, workspace],
        )?;
    }
    let path = parent.path().join("active");
    let frame = |op: &str, input: Value| {
        encode(&json!({"format":1,"id":"frame","operationId":op,"input":input})).unwrap()
    };
    let discover = exchange(
        &path,
        "desktop",
        &frame("platform.operations.discover", json!({})),
    )?;
    assert!(
        discover["ok"] == true
            && discover["result"]
                .as_array()
                .unwrap()
                .iter()
                .all(|d| string(d, "operationId").starts_with("platform.views.")),
        "{discover}"
    );
    assert_eq!(
        exchange(&path, "desktop", &frame("platform.plugins.list", json!({})))?["ok"],
        false
    );
    assert!(
        exchange(
            &path,
            "mobile",
            &frame("platform.operations.discover", json!({}))
        )
        .is_err()
    );
    let view = call(
        &api,
        "platform.views.open",
        json!({"key":"provider","viewKey":"main","mount":"desktop","panelId":panel,"workspaceId":workspace}),
    );
    assert_eq!(view["trustedBuiltin"], false);
    let mut mounted = actor(&provider);
    mounted.view = Some(view.clone());
    let pending = h.clone();
    let origin = pending
        .views
        .lock()
        .unwrap()
        .surface(string(&view, "surfaceId"))
        .unwrap();
    let request =
        json!({"id":id()?,"moduleKey":"provider","viewKey":"main","workspaceId":workspace});
    let navigation =
        std::thread::spawn(move || pending.navigation_reply(&Context::default(), &origin, request));
    let until = Instant::now() + Duration::from_secs(3);
    while call(
        &api,
        "platform.views.describe",
        json!({"surfaceId":view["surfaceId"]}),
    )["navigation"]
        .is_null()
    {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    let view_api = h.scoped(mounted);
    let lease = json!({"surfaceId":view["surfaceId"]});
    let available = call(&api, "platform.views.discover", lease.clone());
    assert!(
        available
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["operationId"] == "provider/read")
    );
    let interaction = json!({"surfaceId":view["surfaceId"],"generation":view["generation"],"operationId":"provider/read","input":null});
    assert_eq!(
        api.invoke(
            &Context::default(),
            "platform.views.interact",
            Some(&raw(&interaction)?)
        )
        .error
        .unwrap()
        .code(),
        "forbidden"
    );
    let description = call(&api, "platform.views.describe", lease.clone());
    let mut ticket =
        json!({"surfaceId":view["surfaceId"],"requestId":description["navigation"]["id"]});
    assert_eq!(
        call(&api, "platform.views.navigation.claim", ticket.clone()),
        true
    );
    assert!(
        api.invoke(
            &Context::default(),
            "platform.views.navigation.claim",
            Some(&raw(&ticket)?)
        )
        .error
        .is_some()
    );
    ticket["panelId"] = json!(panel);
    assert_eq!(
        call(&api, "platform.views.navigation.complete", ticket),
        true
    );
    assert_eq!(navigation.join().unwrap()?.description["panelId"], panel);
    assert!(
        call(&api, "platform.views.describe", lease)
            .get("navigation")
            .is_none()
    );
    let undeclared = json!({"surfaceId":view["surfaceId"],"path":"main.js"});
    assert_eq!(
        api.invoke(
            &Context::default(),
            "platform.views.resource",
            Some(&raw(&undeclared)?)
        )
        .error
        .unwrap()
        .code(),
        "forbidden"
    );
    let context = call(&view_api, "ui.view.context", Value::Null);
    assert_eq!(context["panelId"], panel);
    assert!(context.get("sessionId").is_none());
    #[cfg(windows)]
    resource_contract(&api, &view_api, &native, &provider)?;
    let prefs = call(&view_api, "ui.view.state.read", json!({}));
    call(
        &view_api,
        "ui.view.state.write",
        json!({"state":prefs["state"],"value":{"position":2}}),
    );
    let request = json!({"operationId":"platform.events.entities","input":null});
    let stream = call(&api, "platform.events.subscribe", request);
    assert_eq!(stream["value"], json!([]));
    let event = json!({"kind":"entity.changed","spaceId":h.space,"domain":"provider","type":"item","entityId":id()?,"revision":1,"origin":"sync","serverSeq":2,"queryVersion":digest("v"),"requestId":id()?});
    let mut earlier = event.clone();
    earlier["revision"] = json!(0);
    earlier["serverSeq"] = json!(7);
    h.publish_entities(&[earlier, event.clone(), event.clone()])?;
    let poll = json!({"subscriptionId":stream["subscriptionId"],"afterSequence":0,"waitMs":0});
    let change = call(&api, "platform.events.next", poll.clone());
    let mut latest = event.clone();
    latest["serverSeq"] = json!(7);
    assert_eq!(change["value"], json!([latest]));
    let mut controls = poll.clone();
    controls["surfaceIds"] = json!([id()?]);
    let controlled = call(&api, "platform.events.next", controls.clone());
    assert_eq!(controlled["themeSafe"], h.appearance_seed()?["safe"]);
    let revision = controlled["themeRevision"].as_str().unwrap();
    h.theme_revision.fetch_add(1, Ordering::Release);
    let newer = call(&api, "platform.events.next", controls.clone());
    assert_ne!(newer["themeRevision"].as_str().unwrap(), revision);
    assert_eq!(controlled["controls"], json!([]));
    assert_eq!(controlled["accessGeneration"], h.accounts.generation());
    controls["surfaceIds"] = json!([]);
    let version = || call(&api, "platform.events.next", controls.clone())["controlVersion"].clone();
    h.changed();
    assert_eq!(version(), controlled["controlVersion"]);
    h.controls_changed();
    assert_ne!(version(), controlled["controlVersion"]);
    controls["surfaceIds"] = json!(vec![id()?; 33]);
    assert!(
        h.events(&Context::default(), "platform.events.next", &controls)
            .is_err()
    );
    assert_eq!(call(&api, "platform.events.next", poll), change);
    let previous = h.content_revision("provider");
    h.changed();
    assert_eq!(h.content_revision("provider"), previous);
    let unrelated = h.content_revision("consumer");
    let changes = (0..257)
        .map(|i| json!({"domain":"provider","type":"item","entityId":i.to_string()}))
        .collect::<Vec<_>>();
    h.root.committed(&changes[..25]);
    let next = |cursor: &Value| {
        call(
            &api,
            "platform.events.next",
            json!({"subscriptionId":stream["subscriptionId"],"afterSequence":cursor["sequence"],"waitMs":0}),
        )
    };
    let full = next(&change);
    assert_eq!(full["value"].as_array().unwrap().len(), 24);
    let tail = next(&full);
    assert_eq!(tail["value"].as_array().unwrap().len(), 1);
    h.root.committed(&changes);
    let compact = next(&tail);
    assert_eq!(compact["value"][0]["kind"], "query.changed");
    assert_eq!(compact["value"].as_array().unwrap().len(), 1);
    assert_eq!(next(&compact)["kind"], "idle");
    assert_eq!(h.content_revision("consumer"), unrelated);
    assert!(h.content_revision("provider") > previous);
    call(
        &api,
        "platform.events.close",
        json!({"subscriptionId":stream["subscriptionId"]}),
    );
    h.verify_limits(&provider, &consumer)?;
    let surface = &view["surfaceId"];
    assert_eq!(
        call(
            &api,
            "platform.views.invoke",
            json!({"surfaceId":surface,"operationId":"provider/read","input":null})
        ),
        1
    );
    let menu = call(
        &api,
        "platform.views.menu.open",
        json!({"surfaceId":surface,"keys":["peek"],"input":null}),
    );
    assert_eq!(
        call(
            &api,
            "platform.views.menu.invoke",
            json!({"surfaceId":surface,"id":menu["id"],"key":"peek"})
        )["result"],
        1
    );
    let next = call(
        &api,
        "platform.views.menu.open",
        json!({"surfaceId":surface,"keys":["peek"],"input":null}),
    );
    assert_eq!(
        call(
            &api,
            "platform.views.menu.close",
            json!({"surfaceId":surface,"id":next["id"]})
        ),
        true
    );
    assert_eq!(
        call(&api, "platform.views.close", json!({"surfaceId":surface})),
        true
    );
    let reopened = call(
        &api,
        "platform.views.open",
        json!({"key":"provider","viewKey":"main","mount":"desktop","panelId":panel,"workspaceId":workspace}),
    );
    assert_ne!(reopened["surfaceId"], view["surfaceId"]);
    assert_ne!(reopened["generation"], view["generation"]);
    assert_eq!(reopened["viewScope"], view["viewScope"]);
    assert!(view["viewScope"].as_str().is_some_and(valid_digest));
    assert!(array(&view, "readOperations").contains(&json!("read")));
    assert!(view["accessGeneration"].is_u64());
    let surface = &reopened["surfaceId"];
    h.suspend_views();
    assert!(
        api.invoke(
            &Context::default(),
            "platform.views.describe",
            Some(&raw(&json!({"surfaceId":surface}))?)
        )
        .error
        .is_some()
    );
    let due = id()?;
    let queued = call(
        &client,
        "jobs.enqueue",
        json!({"requestId":due,"operationKey":"task","input":1,"runAt":"2099-01-01T00:00:00.000Z"}),
    );
    let cancel = call(
        &client,
        "jobs.cancel",
        json!({"requestId":due,"revision":queued["revision"]}),
    );
    assert_eq!(cancel["state"], "cancelled");
    call(
        &client,
        "jobs.forget",
        json!({"requestId":due,"revision":cancel["revision"]}),
    );
    assert_eq!(call(&client, "jobs.list", Value::Null), json!([]));
    let job = json!(id()?);
    assert_eq!(call(&api, "consumer/start", job.clone()), json!([1, 1]));
    let request = json!({"operationId":"provider/read","input":null});
    let subs = (0..8)
        .map(|_| call(&api, "platform.events.subscribe", request.clone()))
        .collect::<Vec<_>>();
    assert_eq!(subs[0]["value"], 1);
    assert_eq!(
        h.events(&Context::default(), "platform.events.subscribe", &request),
        Err(BUSY)
    );
    call(&api, "provider/send", json!(1));
    let poll = json!({"subscriptionId":subs[0]["subscriptionId"],"afterSequence":0,"waitMs":10000});
    assert_eq!(call(&api, "platform.events.next", poll.clone())["value"], 2);
    let mut invalid = poll.clone();
    invalid["waitMs"] = json!(10001);
    assert_eq!(
        h.events(&Context::default(), "platform.events.next", &invalid),
        Err(INVALID)
    );
    for sub in subs {
        call(
            &api,
            "platform.events.close",
            json!({"subscriptionId":sub["subscriptionId"]}),
        );
    }
    let wait = |code: &str| {
        let start = Instant::now();
        loop {
            let state = call(&api, "consumer/state", job.clone());
            if state[1]["state"] == "completed" && state[0].to_string().contains(code) {
                println!("DELIVERY {state}");
                return state;
            }
            assert!(start.elapsed() < Duration::from_secs(6), "{state}");
            std::thread::sleep(Duration::from_millis(45))
        }
    };
    let state = wait("event");
    assert_eq!(state[1]["result"], 6);
    assert_eq!(call(&api, "consumer/burst", Value::Null), 11);
    wait("plugin_event_overflow");
    wait("changed");
    assert_eq!(h.resources_in_use().1, 1);
    let mut remote = Context::default();
    remote.transport = "http".into();
    let access = call(&api, "platform.plugins.api-access.read", json!({}));
    assert!(
        api.invoke(&remote, "provider/read", Some(&raw(&Value::Null)?))
            .error
            .is_none()
    );
    call(
        &api,
        "platform.plugins.api-access.configure",
        json!({"context":h.context,"state":access["state"],"enabled":false,"key":"provider","installationId":provider.installation,"installationRevision":provider.revision}),
    );
    assert!(
        api.invoke(&remote, "provider/read", Some(&raw(&Value::Null)?))
            .error
            .is_some()
    );
    a["version"] = json!("1.0.1");
    call(
        &api,
        "platform.plugins.enable",
        json!({"key":"provider","revision":first["revision"],"enabled":false}),
    );
    let second = install(&h, &a, PROVIDER, false);
    assert_eq!(first["installationId"], second["installationId"]);
    assert!(!provider.current() && !consumer.current());
    assert_eq!(h.providers(&required).unwrap_err(), UNAVAILABLE);
    assert!(scope.discover(&Context::default()).is_empty());
    assert_eq!(h.resources_in_use(), (0, 0, 0, 0, 0));
    call(
        &api,
        "platform.plugins.enable",
        json!({"key":"provider","revision":second["revision"],"enabled":true}),
    );
    assert_eq!(call(&api, "provider/read", Value::Null), 1);
    h.close();
    assert!(api.discover(&Context::default()).is_empty());
    let mut other = options(false);
    other.installation = id()?;
    let isolated = Host::new(root.clone(), other, vec![bundled()])?;
    assert!(isolated.binding("provider").is_err());
    assert_eq!(
        call(
            &isolated.api(),
            "platform.extensions.trust.status",
            json!({})
        )["value"],
        "unset"
    );
    assert_eq!(
        call(&isolated.api(), "platform.plugins.sync-status", json!({}))["issues"],
        json!({})
    );
    let untrusted = call(&isolated.api(), "platform.plugins.list", json!({}));
    assert!(
        array(&untrusted, "items")
            .iter()
            .any(|m| m["key"] == "provider" && m["pendingTrust"] == true)
    );
    let untrusted_seed = isolated.appearance_seed()?;
    assert_eq!(untrusted_seed["safe"], true);
    assert_eq!(untrusted_seed["safeMode"], false);
    isolated.close();
    let safe = Host::new(root.clone(), options(true), vec![bundled()])?;
    let safe_seed = safe.appearance_seed()?;
    assert_eq!(safe_seed["safe"], true);
    assert_eq!(safe_seed["safeMode"], true);
    assert!(safe.binding("provider").is_err() && safe.binding("consumer").is_err());
    assert_eq!(call(&safe.api(), "bundled/check", Value::Null), true);
    let platform = safe.platform_files()?;
    let selected = platform.execute(
        "files.lookup",
        &encode(&json!({"path":"extensions/consumer/selection.json","logicalOnly":true}))?,
    )?;
    assert_eq!(
        call(
            &safe.api(),
            "platform.extensions.rescue",
            json!({"context":safe.context,"key":"consumer","version":selected["versionId"]})
        ),
        json!({"ok":true})
    );
    safe.request_safe_mode(false)?;
    safe.close();
    let h = Host::new(root, options(false), vec![bundled()])?;
    let api = h.api();
    let a = h.binding("provider")?;
    let consumer_record = h.previous("consumer").ok_or(BAD)?;
    assert_eq!(consumer_record["enabled"], false);
    call(
        &api,
        "platform.plugins.enable",
        json!({"key":"consumer","revision":consumer_record["revision"],"enabled":true}),
    );
    let failed = h.binding("consumer")?;
    assert_eq!(
        call(
            &api,
            "platform.plugins.report-failure",
            json!({"key":"consumer","installationId":failed.installation,"revision":failed.revision,"stage":"run","code":"runtime_failed"})
        )["ok"],
        true
    );
    assert!(!failed.current() && a.current());
    assert_eq!(
        call(
            &h.scoped(actor(&a)),
            "data.get",
            json!({"entityId":row,"typeKey":"note"})
        )["title"],
        "测试"
    );
    let status = call(&api, "platform.safety.read", json!({}));
    let shell = json!({"instance":status["instance"],"attempt":status["attempt"],"stage":"shell"});
    let snapshot = call(
        &api,
        "platform.safety.startup",
        json!({"spaceContext":h.context,"instance":status["instance"],"attempt":status["attempt"],"action":"restart"}),
    );
    assert!(snapshot.get("trusted").is_none());
    assert_eq!(snapshot["actions"], json!(["restart", "safe", "close"]));
    assert_eq!(snapshot["attempt"], h.context);
    assert_eq!(
        call(&api, "platform.safety.heartbeat", shell)["activating"],
        true
    );
    assert_eq!(
        call(
            &api,
            "platform.plugins.compatibility",
            json!({"minAppVersion":"0.0.4"})
        )["issue"],
        "app_version_too_low"
    );
    call(
        &api,
        "platform.plugins.enable",
        json!({"key":"provider","revision":a.revision,"enabled":false}),
    );
    assert!(!a.current() && h.binding("consumer").is_err());
    for key in ["consumer", "provider"] {
        call(
            &api,
            "platform.plugins.uninstall",
            json!({"key":key,"revision":h.previous(key).unwrap()["revision"]}),
        );
    }
    h.close();
    assert_eq!(h.resources_in_use(), (0, 0, 0, 0, 0));
    println!("RETIRED {:?}", h.resources_in_use());
    Ok(())
}
#[test]
fn package_oracle() {
    let code = "reeflat.registerOperation('check',()=>true)";
    let base = manifest("entries", code, &[("check", "read")]);
    let mut collection = base.clone();
    let schema = json!({"type":"object","properties":{"title":{"type":"string"}},"required":["title"],"additionalProperties":false});
    let spec = json!({"key":"note","apiContractKey":"notes","operations":["list","get","create","update","delete","restore"],"fields":schema});
    collection["collections"] = json!([spec]);
    let mut collision = collection.clone();
    collision["collections"][0]["operationPrefix"] = json!("note");
    collision["operations"].as_array_mut().unwrap().push(
        json!({"key":"note-list","domainOperationKey":"read","inputSchema":{},"outputSchema":{}}),
    );
    let mut too_many = base.clone();
    too_many["collections"] = json!(
        (0..9)
            .map(|n| {
                let mut s = spec.clone();
                s["key"] = json!(format!("note{n}"));
                s
            })
            .collect::<Vec<_>>()
    );
    let mut digest_error = base.clone();
    digest_error["files"]["main.js"]["sha256"] = json!("0".repeat(64));
    let mut bilingual = base.clone();
    bilingual["name"] = json!({"en":"Test"});
    let mut component = base.clone();
    component["entry"] = json!("../main.js");
    let mut collision_case = archive(&base, code);
    let mut duplicate = zip::ZipWriter::new_append(Cursor::new(collision_case)).unwrap();
    duplicate
        .start_file(
            "MAIN.JS",
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
    duplicate.write_all(code.as_bytes()).unwrap();
    collision_case = duplicate.finish().unwrap().into_inner();
    let mut raw = archive(&base, code);
    raw.pop();
    for (name, bytes) in [
        ("valid", archive(&base, code)),
        ("truncated", raw),
        ("casefold", collision_case),
        ("collection", archive(&collection, code)),
        ("collision", archive(&collision, code)),
        ("nine", archive(&too_many, code)),
        ("digest", archive(&digest_error, code)),
        ("bilingual", archive(&bilingual, code)),
        ("escape", archive(&component, code)),
    ] {
        let result = Package::inspect(&bytes);
        let details = match &result {
            Ok(p) => json!(
                p.descriptors()
                    .into_iter()
                    .map(|d| (d.operation_key, d.domain_operation_key))
                    .collect::<BTreeMap<_, _>>()
            ),
            Err(e) => json!(e.0),
        };
        println!("CASE {name} {} {details}", STANDARD.encode(bytes));
        assert_eq!(
            result.is_ok(),
            matches!(name, "valid" | "collection"),
            "{name} {details}"
        );
    }
    let mut versions = json!({});
    for v in [
        "",
        "0.0.1",
        "0.0.2",
        "0.0.1-rc.1",
        "0.01.1",
        "1.1.0-rc.0",
        "0.0.0",
    ] {
        let request = if v.is_empty() {
            json!({})
        } else {
            json!({"minAppVersion":v})
        };
        versions[v] = json!(compatible(&request).err().map_or("", |e| e.0));
    }
    println!("VERSIONS {versions}");
}
struct Native {
    directory: PathBuf,
    opened: AtomicU64,
}
impl Platform for Native {
    fn supports(&self, op: &str) -> bool {
        op.starts_with("system.resources.")
            || op == "system.links.icon"
            || op.starts_with("system.desktop.")
            || op.starts_with("system.programs.")
            || op.starts_with("system.applications.")
            || matches!(op, "system.launch.outcome" | "system.links.open")
    }
    fn select(&self, _: &str, _: &str) -> Result<Option<PathBuf>> {
        Ok(Some(self.directory.clone()))
    }
    fn open_file(&self, _: &Path, _: &str, _: u64) -> Result<()> {
        Err(UNAVAILABLE)
    }
    fn resolve(&self, host: &str, _: Instant) -> Result<Vec<std::net::IpAddr>> {
        Ok(vec![
            if host == "example.org" {
                "1.1.1.1"
            } else {
                "127.0.0.1"
            }
            .parse()
            .unwrap(),
        ])
    }
    fn fetch(
        &self,
        url: &str,
        addresses: &[std::net::IpAddr],
        _: usize,
        _: Instant,
    ) -> Result<(Vec<u8>, Option<String>)> {
        assert_eq!(addresses.len(), 1);
        match url {
            "https://example.org/" => Ok((br#"<link rel="icon" href="/icon.png">"#.to_vec(), None)),
            "https://example.org/icon.png" => Ok((sample_icon(), None)),
            _ => panic!("unexpected origin"),
        }
    }
    fn dispatch(&self, _: &str, op: &str, args: &Value) -> Result<Value> {
        if op == "system.programs.select" {
            return Ok(
                json!({"cancelled":false,"programs":[{"path":self.directory.join("Tool.exe"),"parent":"parent","target":"file"}]}),
            );
        }
        if op == "system.programs.open" {
            assert_eq!(
                args["program"]["path"],
                json!(self.directory.join("Tool.exe"))
            );
            self.opened.fetch_add(1, Ordering::AcqRel);
            return Ok(Value::Null);
        }
        assert_eq!(Path::new(string(&args["grant"], "path")), self.directory);
        match op {
            "system.resources.open" | "system.resources.menu" => {
                self.opened.fetch_add(1, Ordering::AcqRel);
                Ok(Value::Null)
            }
            "system.resources.list" => Ok(
                json!({"items":[{"entryKey":"demo.md","displayName":"demo.md","kind":"file"}],"nextOffset":null}),
            ),
            "system.resources.icon" => Ok(json!({"pngBase64":STANDARD.encode(sample_icon())})),
            _ => Err(UNAVAILABLE),
        }
    }
}
fn sample_icon() -> Vec<u8> {
    let mut png = Cursor::new(vec![]);
    image::RgbaImage::new(8, 16)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    png.into_inner()
}
#[cfg(windows)]
fn resource_contract(api: &Broker, view: &Broker, native: &Native, p: &Binding) -> Result<()> {
    let slot = json!({"slot":"folder"});
    let entry = json!({"slot":"folder","entryKey":"demo.md"});
    assert_eq!(
        call(view, "system.resources.binding", slot.clone())["bound"],
        false
    );
    assert_eq!(
        call(view, "system.resources.select", slot.clone())["cancelled"],
        false
    );
    let bound = call(view, "system.resources.binding", slot.clone());
    assert_eq!(bound["bound"], true);
    assert!(bound.get("path").is_none());
    let options = json!({"slot":"folder","state":bound["state"],"hideWindowsShortcutFiles":true,"launchableOnly":false});
    assert_eq!(
        call(view, "system.resources.options", options.clone())["hideWindowsShortcutFiles"],
        true
    );
    assert!(
        view.invoke(
            &Context::default(),
            "system.resources.options",
            Some(&raw(&options)?)
        )
        .error
        .is_some()
    );
    assert_eq!(
        call(view, "system.resources.list", slot.clone())["items"][0]["entryKey"],
        "demo.md"
    );
    let icon = call(view, "system.resources.icon", entry.clone());
    assert_eq!(call(view, "system.icons.normalize", icon.clone()), icon);
    assert_eq!(
        call(
            view,
            "system.links.icon",
            json!({"uri":"https://example.org/private?query=redacted"})
        ),
        icon
    );
    assert!(
        view.invoke(
            &Context::default(),
            "system.links.icon",
            Some(&raw(&json!({"uri":"https://localhost/private"}))?)
        )
        .error
        .is_some()
    );
    assert_eq!(native.opened.load(Ordering::Acquire), 0);
    for action in ["system.resources.open", "system.resources.menu"] {
        call(view, action, entry.clone());
        assert!(
            view.invoke(&Context::default(), action, Some(&raw(&entry)?))
                .error
                .is_some()
        );
        let rows = call(
            api,
            "platform.system.actions.list",
            json!({"installationId":p.installation}),
        );
        let row = rows.as_array().unwrap().last().unwrap();
        assert_eq!(row["state"], "accepted");
        call(
            api,
            "platform.system.actions.observe",
            json!({"installationId":p.installation,"requestIds":[row["requestId"]],"allowUnknown":false}),
        );
    }
    assert_eq!(native.opened.load(Ordering::Acquire), 2);
    call(view, "system.resources.clear", slot.clone());
    assert_eq!(call(view, "system.resources.binding", slot)["bound"], false);
    Ok(())
}
#[test]
fn native_directory_matches_controls() -> Result<()> {
    let (parent, _proof, root) = super::super::tests::create()?;
    let settings = parent.path().join("installation");
    std::fs::create_dir(&settings)?;
    let expected: BTreeMap<String, Value> = serde_json::from_str(include_str!("native.json"))?;
    let native = Native {
        directory: settings.clone(),
        opened: AtomicU64::new(0),
    };
    let host = Host::new(
        Arc::new(root),
        Options {
            settings,
            installation: id()?,
            backend: "windows".into(),
            frontend: "desktop".into(),
            capabilities: expected.keys().cloned().collect(),
            platform: Some(Arc::new(native)),
            force_safe: false,
        },
        vec![],
    )?;
    let registered = host
        .directory
        .bind(None, Some(Arc::new(|_| true)))
        .discover(&Context::default())
        .into_iter()
        .filter(|d| expected.contains_key(&d.operation_id))
        .map(|d| (d.operation_id.clone(), json!(d)))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(expected.len(), 24);
    assert_eq!(registered, expected);
    let policy = call(&host.api(), "platform.notifications.settings", json!({}));
    assert_eq!(policy["enabled"], false);
    assert_eq!(
        call(&host.api(), "platform.notifications.list", json!({}))["totalCount"],
        0
    );
    host.close();
    Ok(())
}

#[test]
fn mobile_workbench_search() -> Result<()> {
    let _fixture = services::service_fixture();
    let (parent, _proof, root) = super::super::tests::create()?;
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
        vec![],
    )?;
    let api = host.api();
    let trust = call(&api, "platform.extensions.trust.status", json!({}));
    call(
        &api,
        "platform.extensions.trust.set",
        json!({"context":host.context(),"state":trust["state"],"value":"trusted"}),
    );
    let file = id()?;
    let script = r#"reeflat.registerView('main');
reeflat.registerEntitySource('notes');
reeflat.registerOperation('read',async input=>{
 const [file]=await reeflat.fileSummaries(['DOCUMENT']);
 const item={id:file.fileId,version:file.versionId,title:'Result',field:'title'};
 return input.entityId?{items:[item]}:input.cursor?{items:[]}:{items:[item,item],nextCursor:'page'};
});"#
        .replace("DOCUMENT", &file);
    let mut package = manifest("provider", &script, &[("read", "read")]);
    package["providedApis"] = json!([]);
    package["views"][0]["hosts"] = json!(["desktopCanvas", "mobilePage"]);
    package["entitySources"][0]["binding"] = json!({"kind":"files","extensions":["txt"]});
    package["entitySources"][0]["open"] =
        json!({"viewKey":"main","operationKey":"read","focus":true});
    package["searchSources"] = json!([{"key":"documents","name":{"zh":"文档","en":"Documents"},"entitySourceKey":"notes","readOperation":"read","fields":["title"]}]);
    install(&host, &package, &script, true);
    let b = host.binding("provider")?;
    let session = host
        .root
        .record_session(b.key(), &b.installation, true, true, b.as_ref())?;
    session.execute(
        "files.write",
        &encode(&json!({"fileId":file,"requestId":id()?,"expectedRevision":0,"text":"example"}))?,
    )?;
    let list = call(&api, "platform.plugins.list", json!({"kind":"plugin"}));
    let source = &list["items"][0]["searchSources"][0];
    assert_eq!(source["enabled"], false);
    let enable = json!({"pluginKey":"provider","sourceKey":"documents","state":source["state"],"enabled":true});
    let enabled = call(&api, "platform.search.enable", enable.clone());
    assert_eq!(enabled["enabled"], true);
    let rejected = |op: &str, v: &Value| {
        api.invoke(&Context::default(), op, Some(&raw(v).unwrap()))
            .error
            .is_some()
    };
    assert!(rejected("platform.search.enable", &enable));
    let mut query = json!({"pluginKey":"provider","sourceKey":"documents","state":enabled["state"],"query":"result","locale":"en","limit":5});
    let result = call(&api, "platform.search.query", query.clone());
    assert_eq!(array(&result, "items").len(), 1);
    query["cursor"] = result["nextCursor"].clone();
    assert_eq!(
        call(&api, "platform.search.query", query.clone())["items"],
        json!([])
    );
    query["query"] = json!("other");
    assert!(rejected("platform.search.query", &query));
    let mut hit = json!({"pluginKey":"provider","sourceKey":"documents","state":enabled["state"],"query":"result","entityId":file,"version":result["items"][0]["version"]});
    assert_eq!(
        call(&api, "platform.search.resolve", hit.clone())["detail"]["entityId"],
        file
    );
    hit["version"] = json!(id()?);
    assert!(rejected("platform.search.resolve", &hit));
    host.close();
    Ok(())
}
#[test]
fn micro_view_dimensions_preserve_valid_declared_minima() -> Result<()> {
    let mut package = manifest("provider", PROVIDER, &[("read", "read"), ("send", "write")]);
    package["views"][0]["preferredWidth"] = json!(0.01);
    package["views"][0]["preferredHeight"] = json!(0.02);
    package["views"][0]["minWidth"] = json!(40);
    package["views"][0]["minHeight"] = json!(64);
    let parsed = Package::inspect(&archive(&package, PROVIDER))?;
    assert_eq!(parsed.manifest["views"][0]["minHeight"], 64);
    for invalid in [json!(0), json!(-1), json!(1.5), json!(16385), json!("40")] {
        package["views"][0]["minWidth"] = invalid;
        assert!(Package::inspect(&archive(&package, PROVIDER)).is_err());
    }
    Ok(())
}

#[test]
fn protected_dialog_slots_ignore_idle_surfaces_and_release_on_drop() -> Result<()> {
    let mut views = Views::default();
    let mut slots = Vec::new();
    for client in ["first", "second"] {
        for _ in 0..8 {
            let surface = id()?;
            let slot = views.reserve_dialog(&surface, Some(client))?;
            assert!(Arc::ptr_eq(
                &slot,
                &views.reserve_dialog(&surface, Some(client))?
            ));
            slots.push(slot);
        }
        assert!(views.reserve_dialog(&id()?, Some(client)).is_err());
    }
    assert!(views.reserve_dialog(&id()?, Some("third")).is_err());
    slots.pop();
    views.reserve_dialog(&id()?, Some("third"))?;
    Ok(())
}

#[test]
fn desktop_workbench() -> Result<()> {
    let _fixture = services::service_fixture();
    let (parent, _proof, root) = super::super::tests::create()?;
    let settings = parent.path().join("installation");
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
        builtin_packages()?,
    )?;
    if let Ok(path) = std::env::var("REEFLAT_CONTROL_ORACLE") {
        let expected: BTreeMap<String, Value> = serde_json::from_slice(&std::fs::read(path)?)?;
        let registered = host
            .directory
            .bind(None, Some(Arc::new(|_| true)))
            .discover(&Context::default())
            .into_iter()
            .filter(|d| expected.contains_key(&d.operation_id))
            .map(|d| (d.operation_id.clone(), json!(d)))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(expected.len(), 19);
        assert_eq!(registered, expected);
        println!("19 descriptors match");
    }
    let api = host.api();
    let read = || call(&api, "platform.workspaces.read", json!({}));
    let initial = read();
    let panel = &initial["panels"][0];
    assert_eq!(initial["workspaces"][0]["name"], "开始使用");
    assert_eq!(panel["moduleKey"], "welcome");
    let workspace = &panel["workspaceId"];
    let selected = call(
        &api,
        "platform.workspaces.select",
        json!({"context":host.context(),"workspaceId":workspace,"selectionState":initial["selectionState"]}),
    );
    assert_eq!(selected["activeWorkspaceId"], *workspace);
    assert_eq!(selected["workbenchState"], initial["state"]);
    assert_eq!(selected["selectionState"], read()["selectionState"]);
    assert_eq!(read()["activeWorkspaceId"], *workspace);
    let blocked = json!({"pluginKey":"welcome","operation":"read","offset":0});
    assert!(
        api.invoke(
            &Context::default(),
            "platform.workspaces.panels",
            Some(&raw(&blocked)?)
        )
        .error
        .is_some()
    );
    let addresses = json!({"workspaceId":workspace,"panelId":panel["panelId"]});
    let before = call(&api, "platform.workspaces.layout.read", addresses.clone());
    let saved = call(
        &api,
        "platform.workspaces.layout.write",
        json!({"context":host.context(),"workspaceId":workspace,"panelId":panel["panelId"],"layoutState":before["layoutState"],"layout":{"x":0,"y":0,"width":0.5,"height":1,"locked":false,"zIndex":0,"viewConfigJson":"{}"}}),
    );
    let batch = json!({"context":host.context(),"workspaceId":workspace,"complete":true,"updates":[{"panelId":panel["panelId"],"layoutState":saved["layoutState"],"x":0.1,"y":0,"width":0.6,"height":1}]});
    let states = call(&api, "platform.workspaces.layout.batch", batch.clone());
    let after = call(&api, "platform.workspaces.layout.read", addresses);
    assert_eq!(states[string(panel, "panelId")], after["layoutState"]);
    assert_eq!(after["layout"]["width"], 0.6);
    assert_eq!(after["layout"]["zIndex"], 0);
    assert!(
        api.invoke(
            &Context::default(),
            "platform.workspaces.layout.batch",
            Some(&raw(&batch)?)
        )
        .error
        .is_some()
    );
    let list = call(&api, "platform.plugins.list", json!({"kind":"plugin"}));
    assert_eq!(
        array(&list, "items")
            .iter()
            .map(|item| string(item, "key"))
            .collect::<Vec<_>>(),
        [
            "accounting",
            "assistant",
            "calendar",
            "capsules",
            "files",
            "journal",
            "launcher",
            "notes",
            "tasks",
            "welcome"
        ]
    );
    let files = array(&list, "items")
        .iter()
        .find(|item| item["key"] == "files")
        .unwrap();
    assert_eq!(files["available"], false);
    assert_eq!(files["registered"], false);
    assert_eq!(
        array(
            &call(&api, "platform.plugins.compatibility", json!({})),
            "builtins"
        )
        .len(),
        11
    );
    let view = call(
        &api,
        "platform.views.open",
        json!({"key":"welcome","viewKey":"main","mount":"desktop","workspaceId":panel["workspaceId"],"panelId":panel["panelId"]}),
    );
    let resource = call(
        &api,
        "platform.views.resource",
        json!({"surfaceId":view["surfaceId"],"path":"assets/app-icon.webp","offset":1}),
    );
    assert_eq!(resource["offset"], 1);
    assert_eq!(resource["mime"], "image/webp");
    for (op, input) in [
        (
            "platform.views.resource",
            json!({"surfaceId":view["surfaceId"],"path":"main.js"}),
        ),
        (
            "platform.views.interact",
            json!({"surfaceId":view["surfaceId"],"generation":view["generation"],"operationId":"system.status","input":null}),
        ),
    ] {
        assert!(
            api.invoke(&Context::default(), op, Some(&raw(&input)?))
                .error
                .is_some()
        );
    }
    let read_home = || {
        call(
            &api,
            "platform.settings.shared.read",
            json!({"key":"mobile-home","defaultValue":null}),
        )
    };
    let home = read_home();
    let mut value = home["value"].clone();
    assert_eq!(array(&value, "icons").len(), 9);
    assert_eq!(array(&value, "tabs").len(), 3);
    assert_eq!(array(&value, "cards").len(), 3);
    for (key, bad) in [
        ("icons", json!(["welcome/main", "welcome/main"])),
        ("tabs", json!(["a/b", "b/c", "c/d", "d/e"])),
        ("schema", json!(2)),
        ("cards", json!([value["cards"][0], value["cards"][0]])),
        (
            "cards",
            json!([{"id":id()?,"view":"welcome/main","size":"W"}]),
        ),
        (
            "cards",
            json!([{"id":id()?,"view":"tasks/main","size":"W","options":{"title":"x".repeat(4096)}}]),
        ),
    ] {
        let mut invalid = value.clone();
        invalid[key] = bad;
        let input =
            json!({"key":"mobile-home","value":invalid,"requestId":id()?,"state":home["state"]});
        assert!(
            api.invoke(
                &Context::default(),
                "platform.settings.shared.change",
                Some(&raw(&input)?)
            )
            .error
            .is_some()
        );
    }
    assert_eq!(read_home(), home);
    value["tabs"] = json!(["welcome/main"]);
    let input = json!({"key":"mobile-home","value":value,"requestId":id()?,"state":home["state"]});
    let changed = call(&api, "platform.settings.shared.change", input.clone());
    assert_eq!(changed, read_home());
    assert_eq!(
        changed,
        call(&api, "platform.settings.shared.change", input)
    );
    assert_eq!(changed["value"], value);
    let mobile = call(&api, "platform.ui.mobile.read", json!({}));
    let write = json!({"state":mobile["state"],"value":{"pinned":[panel["panelId"]],"slots":6,"selected":null,"shortcut":null}});
    assert_eq!(
        call(&api, "platform.ui.mobile.write", write.clone())["configured"],
        true
    );
    assert!(
        api.invoke(
            &Context::default(),
            "platform.ui.mobile.write",
            Some(&raw(&write)?)
        )
        .error
        .is_some()
    );
    let mut prefs = initial["preferences"].clone();
    prefs["id"] = json!(id()?);
    prefs["globalThemeKey"] = json!("kestrel-web");
    let request = json!({"context":host.context(),"preferences":prefs,"requestId":id()?});
    for _ in 0..2 {
        assert_eq!(
            call(&api, "platform.workspaces.preferences", request.clone())["revision"],
            1
        );
    }
    assert_eq!(read()["preferences"]["globalThemeKey"], "kestrel-web");
    let mut stale = request;
    stale["requestId"] = json!(id()?);
    stale["preferences"]["globalThemeKey"] = json!("reeflat-default");
    assert_eq!(
        api.invoke(
            &Context::default(),
            "platform.workspaces.preferences",
            Some(&raw(&stale)?)
        )
        .error
        .unwrap()
        .code(),
        "conflict"
    );
    assert_eq!(read()["preferences"]["globalThemeKey"], "kestrel-web");
    let widths = call(&api, "platform.ui.sidebars.read", json!({}));
    let resize = json!({"state":widths["state"],"key":"workspace-sidebar","width":225});
    assert_eq!(
        call(&api, "platform.ui.sidebars.write", resize.clone())["widths"]["workspace-sidebar"],
        225
    );
    assert_eq!(
        api.invoke(
            &Context::default(),
            "platform.ui.sidebars.write",
            Some(&raw(&resize)?)
        )
        .error
        .unwrap()
        .code(),
        "conflict"
    );
    let other = id()?;
    for action in ["create", "rename", "remove"] {
        let mut change = json!({"context":host.context(),"requestId":id()?,"action":action,"workspaceId":other,"state":read()["state"]});
        if action != "remove" {
            change["name"] = json!(action);
        }
        let result = call(&api, "platform.workspaces.change", change.clone());
        assert_eq!(result, call(&api, "platform.workspaces.change", change));
        assert_eq!(result["state"], read()["state"]);
    }
    let trust = call(&api, "platform.extensions.trust.status", json!({}));
    call(
        &api,
        "platform.extensions.trust.set",
        json!({"context":host.context(),"state":trust["state"],"value":"trusted"}),
    );
    let mut provider = manifest("provider", PROVIDER, &[("read", "read"), ("send", "write")]);
    provider["operations"][0]["inputSchema"] = json!({"type":"object","properties":{"panel":{"type":"object","properties":{"workspaceId":{"type":"string"},"panelId":{"type":"string"},"viewKey":{"type":"string"}},"required":["workspaceId","panelId","viewKey"],"additionalProperties":false}},"required":["panel"],"additionalProperties":false});
    install(&host, &provider, PROVIDER, true);
    let reference = id()?;
    call(
        &api,
        "platform.workspaces.change",
        json!({"context":host.context(),"requestId":id()?,"action":"createPanel","workspaceId":workspace,"panelId":reference,"moduleKey":"provider","viewKey":"main","state":read()["state"]}),
    );
    let listing = call(
        &api,
        "platform.workspaces.panels",
        json!({"pluginKey":"provider","operation":"read","offset":0}),
    );
    assert_eq!(
        listing,
        json!({"items":[{"workspaceId":workspace,"panelId":reference,"viewKey":"main"}],"nextOffset":null})
    );
    assert!(
        api.invoke(
            &Context::default(),
            "platform.workspaces.panels",
            Some(&raw(&json!({"pluginKey":"provider","operation":"send"}))?)
        )
        .error
        .is_some()
    );
    host.close();
    Ok(())
}
#[test]
fn unknown_cannot_forget() -> Result<()> {
    let (parent, _proof, root) = super::super::tests::create()?;
    let root = Arc::new(root);
    let settings = parent.path().join("retained-workspace-settings");
    fs::create_dir(&settings)?;
    let host = Host::new(
        root.clone(),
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
    let context = host.context();
    let starting = call(&api, "platform.workspaces.read", json!({}));
    let workspace = starting["workspaces"][0]["id"].clone();
    let original = id()?;
    let input = json!({"requestId":original,"state":starting["state"],"action":"rename","workspaceId":workspace,"name":"Retained name"});
    let body = canonical(&input)?;
    let fingerprint =
        database::fingerprint(&format!("platform/{}", host.device), "workspace", &body)?;
    root.inner.lock().unwrap().db[3].execute(
        "INSERT INTO platform_command_intents VALUES(?,?,'workspace',?,?,?)",
        params![original, host.device, body, fingerprint, now()],
    )?;
    let pending = call(
        &api,
        "platform.workspaces.pending",
        json!({"context":context}),
    );
    assert_eq!(pending[0]["requestId"], original);
    assert_eq!(pending[0]["outcome"], "unknown");
    let outcome = |request: &str| {
        call(
            &api,
            "platform.workspaces.outcome",
            json!({"context":context,"requestId":request}),
        )
    };
    assert_eq!(outcome(&original)["input"], input);
    let invoke = |operation: &str, input: Value| {
        api.invoke(&Context::default(), operation, Some(&raw(&input).unwrap()))
    };
    let forget = |request: &str| {
        invoke(
            "platform.workspaces.forget",
            json!({"context":context,"requestId":request}),
        )
    };
    assert!(forget(&original).error.is_some());
    let blocked = id()?;
    assert!(invoke("platform.workspaces.change",json!({"context":context,"requestId":blocked,"state":starting["state"],"action":"rename","workspaceId":workspace,"name":"Must not replace"})).error.is_some());
    assert_eq!(outcome(&blocked), Value::Null);
    assert_eq!(outcome(&original)["outcome"], "unknown");
    let distinct = id()?;
    let confirmed = id()?;
    call(
        &api,
        "platform.workspaces.change",
        json!({"context":context,"requestId":confirmed,"state":starting["state"],"action":"create","workspaceId":distinct,"name":"Independent workspace"}),
    );
    assert_eq!(outcome(&confirmed)["outcome"], "confirmed");
    let mut duplicate = json!({"context":context,"requestId":confirmed,"state":starting["state"],"action":"create","workspaceId":distinct,"name":"Independent workspace"});
    assert_eq!(
        call(&api, "platform.workspaces.change", duplicate.clone()),
        outcome(&confirmed)["result"]
    );
    duplicate["name"] = json!("Other");
    assert!(
        invoke("platform.workspaces.change", duplicate)
            .error
            .is_some()
    );
    let stale = id()?;
    assert!(invoke("platform.workspaces.change",json!({"context":context,"requestId":stale,"state":starting["state"],"action":"create","workspaceId":id()?,"name":"Reading"})).error.is_none());
    assert_eq!(outcome(&stale)["outcome"], "confirmed");
    assert_eq!(
        root.read_workbench()?["workspaces"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(
        !root.inner.lock().unwrap().db[1]
            .prepare("SELECT 1 FROM sync_outbox WHERE request_id=?")?
            .exists([&stale])?
    );
    assert!(forget(&stale).error.is_none());
    assert!(forget(&confirmed).error.is_none());
    let rejected = id()?;
    assert!(invoke("platform.workspaces.change",json!({"context":context,"requestId":rejected,"state":starting["state"],"action":"rename","workspaceId":distinct,"name":"Rejected stale name","observedName":"Earlier name"})).error.is_some());
    assert_eq!(outcome(&rejected)["outcome"], "rejected");
    assert_eq!(outcome(&rejected)["input"]["name"], "Rejected stale name");
    assert!(forget(&rejected).error.is_none());
    assert_eq!(outcome(&rejected), Value::Null);
    assert_eq!(outcome(&original)["input"], input);
    host.close();
    Ok(())
}
