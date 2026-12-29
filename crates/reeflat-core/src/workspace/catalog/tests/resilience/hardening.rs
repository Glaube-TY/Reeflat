use super::*;
const SCRIPT: &str = "reeflat.registerOperation('read',()=>1)";
fn sample(key: &str) -> Value {
    manifest(key, SCRIPT, &[("read", "read")])
}
fn submit(host: &Arc<Host>, m: &Value, script: &str, enable: bool) -> Result<Value> {
    let key = string(m, "key");
    let ticket = host.stage_extension("", None, archive(m, script).as_slice())?;
    let plan = host.manage(&Context::default(), "platform.plugins.inspect", &ticket)?;
    host.manage(&Context::default(),"platform.plugins.install",&json!({"ticket":plan["ticket"],"context":host.context,"key":key,"expectedRevision":plan["expectedRevision"],"enable":enable}))
}
fn selected(host: &Host, key: &str) -> Result<Option<Value>> {
    host.platform_files()?
        .extension_file(&format!("extensions/{key}/selection.json"), None)?
        .map(|(_, _, body)| Ok(serde_json::from_slice(&body)?))
        .transpose()
}
#[test]
fn activation_is_preserved_and_exports_cannot_shrink() -> Result<()> {
    with_extensions(|host, api| {
        let mut m = sample("alpha");
        let first = submit(host, &m, SCRIPT, true)?;
        m["version"] = json!("1.1.0");
        let upgraded = submit(host, &m, SCRIPT, true)?;
        assert_eq!(upgraded["installationId"], first["installationId"]);
        assert_eq!(upgraded["revision"], 1);
        assert_eq!(call(api, "alpha/read", json!(null)), 1);
        toggle(host, "alpha", false);
        m["version"] = json!("1.2.0");
        assert_eq!(submit(host, &m, SCRIPT, true)?["enabled"], false);
        assert!(host.binding("alpha").is_err());
        let before = selected(host, "alpha")?;
        for (field, value) in [("providedApis", json!([])), ("dataSchemaVersion", json!(2))] {
            let mut changed = m.clone();
            changed[field] = value;
            assert!(submit(host, &changed, SCRIPT, true).is_err());
            assert_eq!(selected(host, "alpha")?, before);
        }
        uninstall(host, "alpha");
        assert_eq!(submit(host, &m, SCRIPT, true)?["enabled"], true);
        Ok(())
    })
}
#[test]
fn wrapper_budget_precedes_selection() -> Result<()> {
    with_extensions(|host, _| {
        let mut m = sample("large");
        m["retiredFields"] = json!([]);
        m["retiredFields"] = json!(["x".repeat(131000 - canonical(&m)?.len())]);
        Package::inspect(&archive(&m, SCRIPT))?;
        assert!(submit(host, &m, SCRIPT, false).is_err());
        assert_eq!(selected(host, "large")?, None);
        Ok(())
    })
}
pub(super) fn reopen_after(
    seed: impl FnOnce(&Arc<Host>) -> Result<()>,
    verify: impl FnOnce(&Arc<Host>) -> Result<()>,
) -> Result<()> {
    let _fixture = services::service_fixture();
    let (parent, secrets, root) = crate::workspace::tests::create()?;
    let settings = parent.path().join("settings");
    std::fs::create_dir(&settings)?;
    let options = Options {
        settings,
        installation: id()?,
        backend: "windows".into(),
        frontend: "desktop".into(),
        capabilities: vec![],
        platform: None,
        force_safe: false,
    };
    {
        let h = Host::new(Arc::new(root), options.clone(), vec![])?;
        let status = call(&h.api(), "platform.extensions.trust.status", json!({}));
        call(
            &h.api(),
            "platform.extensions.trust.set",
            json!({"context":h.context,"state":status["state"],"value":"trusted"}),
        );
        seed(&h)?;
        h.close();
    }
    let reopened = Root::open(
        &parent.path().join("active"),
        crate::workspace::Intent::Resume { expected: "" },
        secrets,
    )?;
    let h = Host::new(Arc::new(reopened), options, vec![])?;
    verify(&h)?;
    h.close();
    Ok(())
}
#[test]
fn interrupted_publication_reopens_authoritative_package() -> Result<()> {
    for published in [false, true] {
        reopen_after(
            |h| {
                let mut m = sample("alpha");
                let old = submit(h, &m, SCRIPT, true)?;
                m["version"] = json!("1.2.0");
                let verified = h.fixture_package(&archive(&m, SCRIPT))?;
                let p = &verified.package;
                h.stage(&verified, Some(&old), true, lifecycle::Source::Local)?;
                if published {
                    h.publish(&p, true, true, Some(&old), None)?;
                    let path = h
                        .root
                        .inner
                        .lock()
                        .unwrap()
                        .path
                        .join("plugins/alpha")
                        .join(format!("{}.zip", p.digest));
                    std::fs::remove_file(path)?;
                }
                assert_eq!(h.package(&old)?.manifest["version"], "1.0.0");
                assert_eq!(h.setting("extension-intent")?.unwrap()["digest"], p.digest);
                Ok(())
            },
            |h| {
                let record = h.previous("alpha").unwrap();
                assert_eq!(record["revision"], i64::from(published));
                assert_eq!(
                    h.binding("alpha")?.package.manifest["version"],
                    if published { "1.2.0" } else { "1.0.0" }
                );
                assert_eq!(h.setting("extension-intent")?.unwrap(), json!({}));
                h.shared_applied()?;
                assert_eq!(h.previous("alpha").unwrap(), record);
                println!(
                    "reopen published={published} revision={} registered=true",
                    record["revision"]
                );
                Ok(())
            },
        )?;
    }
    Ok(())
}
#[test]
fn failed_activation_is_visible_and_can_be_isolated() -> Result<()> {
    reopen_after(
        |h| {
            let prior = submit(h, &sample("alpha"), SCRIPT, true)?;
            let broken = "throw new Error('start')";
            let declaration = manifest("alpha", broken, &[("read", "read")]);
            assert_eq!(submit(h, &declaration, broken, true), Err(UNAVAILABLE));
            assert_eq!(h.previous("alpha").as_ref(), Some(&prior));
            assert!(h.binding("alpha").is_ok());
            let verified = h.fixture_package(&archive(&declaration, broken))?;
            let replacement = h.stage(&verified, Some(&prior), true, lifecycle::Source::Local)?;
            h.publish(&verified.package, true, true, Some(&prior), None)?;
            h.save("plugin-installation:alpha", Some(&prior), &replacement)?;
            Ok(())
        },
        |h| {
            let row = &call(&h.api(), "platform.plugins.list", json!({}))["items"][0];
            assert_eq!(row["installed"], true);
            assert_eq!(row["enabled"], true);
            assert_eq!(row["registered"], false);
            assert!(row["issue"].is_string());
            toggle(h, "alpha", false);
            assert_eq!(selected(h, "alpha")?.unwrap()["enabled"], false);
            Ok(())
        },
    )
}
#[test]
fn live_directory_and_paged_tombstones() -> Result<()> {
    reopen_after(
        |h| {
            for n in 0..128 {
                submit(h, &sample(&format!("addon{n}")), SCRIPT, false)?;
            }
            let excess = sample("extra");
            let api = h.api();
            let read = |query: Value| call(&api, "platform.plugins.list", query);
            let old = read(json!({"limit":5}));
            submit(h, &excess, SCRIPT, false)?;
            let cursor = old["nextCursor"].as_str().unwrap();
            assert!(
                api.invoke(
                    &Context::default(),
                    "platform.plugins.list",
                    Some(&raw(&json!({"limit":5,"cursor":cursor}))?)
                )
                .error
                .is_some()
            );
            let mut page = read(json!({}));
            let mut ids = Vec::new();
            loop {
                let rows = array(&page, "items");
                assert!(rows.len() <= 16);
                ids.extend(rows.iter().map(|row| string(row, "key").to_string()));
                if page["nextCursor"].is_null() {
                    break;
                }
                page = read(json!({"cursor":page["nextCursor"]}));
            }
            assert_eq!(
                ids,
                h.registry
                    .lock()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
            );
            assert_eq!(ids.len(), 129);
            let surfaces = read(json!({"kind":"plugin","surfaces":true}));
            assert!(array(&surfaces, "items").is_empty() && surfaces["nextCursor"].is_null());
            let skip = read(json!({"limit":5,"around":"addon55"}));
            assert_eq!(skip["items"][2]["key"], "addon55");
            let previous = read(json!({"limit":5,"cursor":skip["previousCursor"]}));
            assert_eq!(
                read(json!({"limit":5,"cursor":previous["nextCursor"]}))["items"],
                skip["items"]
            );
            assert_eq!(
                read(json!({"query":"extra","locale":"zh"}))["items"][0]["key"],
                "extra"
            );
            uninstall(h, "addon0");
            assert_eq!(submit(h, &sample("addon0"), SCRIPT, false)?["revision"], 2);
            assert_eq!(h.registry.lock().unwrap().len(), 129);
            uninstall(h, "addon0");
            assert_eq!(selected(h, "addon0")?.unwrap()["installed"], false);
            for n in 1..128 {
                uninstall(h, &format!("addon{n}"));
            }
            uninstall(h, "extra");
            h.save("plugin-installation:broken", None, &json!({}))?;
            submit(h, &sample("alive"), SCRIPT, true)?;
            Ok(())
        },
        |h| {
            assert_eq!(h.registry.lock().unwrap().len(), 1);
            assert!(h.binding("alive").is_ok());
            assert!(h.hub.lock().unwrap().issues.contains_key("broken"));
            assert_eq!(submit(h, &sample("addon0"), SCRIPT, true)?["revision"], 4);
            println!(
                "live=129 keyset=ok expired=rejected tombstones=129 malformed=isolated reinstall=ok"
            );
            Ok(())
        },
    )
}
#[test]
fn committed_selection_retires_and_rebinds_a_live_host() -> Result<()> {
    with_extensions(|host, _| {
        submit(host, &sample("alpha"), SCRIPT, true)?;
        let mut selection = selected(host, "alpha")?.unwrap();
        let files = host.platform_files()?;
        let path = "extensions/alpha/selection.json";
        let (file, mut revision, _) = files.extension_file(path, None)?.unwrap();
        let event = json!({"domain":"platform","type":"managed-file","entityId":file});
        for installed in [false, true] {
            selection["installed"] = json!(installed);
            selection["enabled"] = json!(installed);
            revision = files
                .extension_file(path, Some((&encode(&selection)?, revision)))?
                .unwrap()
                .1;
            host.root.committed(std::slice::from_ref(&event));
            let deadline = Instant::now() + Duration::from_secs(3);
            while host.binding("alpha").is_ok() != installed && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(host.binding("alpha").is_ok(), installed);
            assert_eq!(host.previous("alpha").unwrap()["installed"], installed);
        }
        Ok(())
    })
}
#[test]
fn provenance_and_future_fields_are_closed() -> Result<()> {
    with_extensions(|host, _| {
        submit(host, &sample("alpha"), SCRIPT, true)?;
        let mut chosen = selected(host, "alpha")?.unwrap();
        assert_eq!(chosen["format"], 1);
        assert_eq!(chosen["origin"], "local");
        chosen["future"] = json!("unsupported");
        let files = host.platform_files()?;
        let path = "extensions/alpha/selection.json";
        let (_, rev, _) = files.extension_file(path, None)?.unwrap();
        files.extension_file(path, Some((&encode(&chosen)?, rev)))?;
        host.shared_applied()?;
        assert!(host.binding("alpha").is_err());
        assert!(submit(host, &sample("alpha"), SCRIPT, true).is_err());
        assert_eq!(selected(host, "alpha")?, Some(chosen));
        Ok(())
    })
}

fn replace_selection(h: &Arc<Host>, choice: &Value) -> Result<()> {
    let files = h.platform_files()?;
    let path = "extensions/alpha/selection.json";
    let revision = files.extension_file(path, None)?.map_or(0, |f| f.1);
    files.extension_file(path, Some((&encode(choice)?, revision)))?;
    h.shared_applied()
}
impl Host {
    pub(in crate::workspace) fn trust_fixture(self: &Arc<Self>) {
        let api = self.api();
        let state = call(&api, "platform.extensions.trust.status", json!({}));
        call(
            &api,
            "platform.extensions.trust.set",
            json!({"context":self.context,"state":state["state"],"value":"trusted"}),
        );
    }
    pub(in crate::workspace) fn publish_fixture(self: &Arc<Self>) -> Result<()> {
        self.trust_fixture();
        let choice = local_selection(self, &sample("alpha"))?;
        replace_selection(self, &choice)?;
        assert!(self.fixture_loaded());
        Ok(())
    }
    pub(in crate::workspace) fn fixture_loaded(&self) -> bool {
        self.binding("alpha").is_ok()
    }
}
fn local_selection(h: &Host, m: &Value) -> Result<Value> {
    let bytes = archive(m, SCRIPT);
    let hash = digest(&bytes);
    let files = h.platform_files()?;
    let (file, _, _) = files
        .extension_file(&format!("extensions/alpha/{hash}/0.bin"), Some((&bytes, 0)))?
        .unwrap();
    Ok(
        json!({"format":1,"key":"alpha","origin":"local","sha256":hash,"installed":true,"enabled":true,"chunks":[{"fileId":file,"size":bytes.len(),"hash":hash}]}),
    )
}
#[test]
fn receive_local_checks_contract_and_rejects_invalid_provenance() -> Result<()> {
    with_extensions(|h, api| {
        let mut m = sample("alpha");
        let original = local_selection(h, &m)?;
        replace_selection(h, &original)?;
        assert!(h.binding("alpha").is_ok());
        let first = h.previous("alpha").unwrap();
        let mut broken = m.clone();
        broken["providedApis"] = json!([]);
        let incompatible = local_selection(h, &broken)?;
        replace_selection(h, &incompatible)?;
        assert!(h.binding("alpha").is_err());
        assert_eq!(h.previous("alpha").unwrap(), first);
        assert_eq!(selected(h, "alpha")?.unwrap(), incompatible);
        replace_selection(h, &original)?;
        m["version"] = json!("1.0.1");
        let upgraded = submit(h, &m, SCRIPT, true)?;
        let current = selected(h, "alpha")?.unwrap();
        assert_eq!(current["format"], 1);
        for field in ["format", "origin", "chunks", "proof", "missing"] {
            let mut bad = current.clone();
            match field {
                "format" => bad["format"] = json!(2),
                "origin" => bad["origin"] = json!("marketplace"),
                "chunks" => bad["chunks"][0]["other"] = json!(false),
                "proof" => bad["proof"] = Value::Null,
                _ => {
                    bad.as_object_mut().unwrap().remove("origin");
                }
            }
            replace_selection(h, &bad)?;
            assert!(h.binding("alpha").is_err());
            assert!(
                call(api, "platform.plugins.sync-status", json!({}))["issues"]["alpha"].is_string()
            );
            let lookup = h.platform_files()?.execute(
                "files.lookup",
                &encode(&json!({"path":"extensions/alpha/selection.json","logicalOnly":true}))?,
            )?;
            for (op, args) in [
                (
                    "platform.plugins.enable",
                    json!({"key":"alpha","revision":upgraded["revision"],"enabled":false}),
                ),
                (
                    "platform.plugins.uninstall",
                    json!({"key":"alpha","revision":upgraded["revision"]}),
                ),
                (
                    "platform.extensions.rescue",
                    json!({"key":"alpha","context":h.context,"version":lookup["versionId"]}),
                ),
            ] {
                assert!(
                    h.manage(&Context::default(), op, &args).is_err(),
                    "{field} {op}"
                );
            }
            assert_eq!(selected(h, "alpha")?.unwrap(), bad);
            assert_eq!(h.previous("alpha").unwrap(), upgraded);
            replace_selection(h, &current)?;
            assert!(h.binding("alpha").is_ok());
        }
        Ok(())
    })
}
#[test]
fn paused_trust_is_local() -> Result<()> {
    with_extensions(|host, api| {
        submit(host, &sample("alpha"), SCRIPT, true)?;
        let before = selected(host, "alpha")?;
        for value in ["paused", "trusted"] {
            let status = call(api, "platform.extensions.trust.status", json!({}));
            host.manage(
                &Context::default(),
                "platform.extensions.trust.set",
                &json!({"context":host.context,"state":status["state"],"value":value}),
            )?;
            assert_eq!(host.binding("alpha").is_ok(), value == "trusted");
            assert_eq!(selected(host, "alpha")?, before);
        }
        Ok(())
    })
}

#[test]
fn trust_impact_and_management_scope() -> Result<()> {
    with_extensions(|h, api| {
        submit(h, &sample("alpha"), SCRIPT, true)?;
        submit(h, &sample("sleeping"), SCRIPT, false)?;
        let prior = call(api, "platform.extensions.trust.status", json!({}));
        assert_eq!(array(&prior, "affected").len(), 1);
        assert_eq!(prior["affected"][0]["key"], "alpha");
        let binding = h.binding("alpha")?;
        let scoped = h.scoped(actor(&binding));
        for op in [
            "platform.plugins.install",
            "platform.plugins.enable",
            "platform.plugins.uninstall",
            "platform.extensions.rescue",
            "platform.extensions.trust.set",
        ] {
            let available = |broker: &Broker, ctx: &Context| {
                broker.discover(ctx).iter().any(|d| d.operation_id == op)
            };
            assert!(available(api, &Context::default()));
            assert!(!available(&scoped, &Context::default()));
            let mut ctx = Context::default();
            ctx.agent_provider = Some("agent".into());
            assert!(!available(api, &ctx));
            ctx.agent_provider = None;
            ctx.external_agent = true;
            assert!(!available(api, &ctx));
            ctx.external_agent = false;
            for remote in ["http", "mcp"] {
                ctx.transport = remote.into();
                assert!(!available(api, &ctx));
            }
        }
        toggle(h, "sleeping", true);
        assert_eq!(
            h.manage(
                &Context::default(),
                "platform.extensions.trust.set",
                &json!({"context":h.context,"state":prior["state"],"value":"paused"})
            ),
            Err(CONFLICT)
        );
        Ok(())
    })
}
