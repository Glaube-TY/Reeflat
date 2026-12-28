use super::*;
const SCRIPT: &str = "reeflat.registerOperation('read',()=>1)";
fn sample(key: &str) -> Value {
    manifest(key, SCRIPT, &[("read", "read")])
}
fn submit(host: &Arc<Host>, m: &Value, script: &str, enable: bool) -> Result<Value> {
    let key = string(m, "key");
    host.manage(&Context::default(),"platform.plugins.install",&json!({"packageBase64":STANDARD.encode(archive(m,script)),"context":host.context,"key":key,"expectedRevision":host.previous(key).unwrap_or_default()["revision"],"enable":enable}))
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
fn reopen_after(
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
                let p = Package::inspect(&archive(&m, SCRIPT))?;
                h.stage(&p, Some(&old), true)?;
                if published {
                    h.publish(&p, true, true, Some(&old))?;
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
            submit(h, &sample("alpha"), SCRIPT, true)?;
            let broken = "throw new Error('start')";
            submit(
                h,
                &manifest("alpha", broken, &[("read", "read")]),
                broken,
                true,
            )?;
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
fn live_limit_and_paged_tombstones() -> Result<()> {
    reopen_after(
        |h| {
            for n in 0..128 {
                submit(h, &sample(&format!("addon{n}")), SCRIPT, false)?;
            }
            let excess = sample("extra");
            assert_eq!(
                submit(h, &excess, SCRIPT, false).unwrap_err(),
                Error("installation_limit")
            );
            assert_eq!(selected(h, "extra")?, None);
            uninstall(h, "addon0");
            submit(h, &excess, SCRIPT, false)?;
            assert!(submit(h, &sample("addon0"), SCRIPT, false).is_err());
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
            assert_eq!(submit(h, &sample("addon0"), SCRIPT, true)?["revision"], 2);
            println!(
                "live=128 overflow=no-selection tombstones=129 malformed=isolated reinstall=ok"
            );
            Ok(())
        },
    )
}
