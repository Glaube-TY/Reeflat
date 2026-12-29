use super::*;
mod accounting;
mod calendar;
mod capsules;
mod journal;
mod resources;
mod tasks;

pub(super) const PLUGINS: [&str; 4] = ["accounting", "calendar", "capsules", "journal"];

fn invoke(host: &Arc<Host>, plugin: &str, key: &str, input: Value) -> Result<Value> {
    let result = host
        .operation(
            &Context::default(),
            &host.binding(plugin)?,
            key,
            Some(&raw(&input)?),
        )
        .and_then(unpack);
    println!("contract {plugin}/{key} {:?}", result.as_ref().map(|_| ()));
    result
}

#[test]
fn service_contracts() -> Result<()> {
    with_services(|host, api, _, _| {
        let mut descriptors = BTreeMap::new();
        let mut manifests = BTreeMap::new();
        for (key, total) in PLUGINS.into_iter().zip([19, 10, 22, 21]) {
            let binding = host.binding(key)?;
            let registered = host
                .scoped(actor(&binding))
                .discover(&Context::default())
                .into_iter()
                .filter(|d| d.provider == key)
                .collect::<Vec<_>>();
            assert_eq!(registered.len(), total);
            for descriptor in registered {
                assert!(
                    descriptors
                        .insert(descriptor.operation_id.clone(), descriptor)
                        .is_none()
                );
            }
            manifests.insert(key, binding.package.manifest.clone());
            let source = "reeflat.registerOperation('check',()=>true)";
            let package = archive(&manifest(key, source, &[("check", "read")]), source);
            assert!(Package::inspect(&package).is_ok());
            assert_eq!(
                unpack(api.invoke(
                    &Context::default(),
                    "platform.plugins.inspect",
                    Some(&raw(&host.stage_extension(
                        "",
                        None,
                        package.as_slice()
                    )?)?)
                )),
                Err(CONFLICT)
            );
        }
        assert_eq!(descriptors.len(), 72);
        println!(
            "CONTRACT_DIRECTORY {}",
            json!({"descriptors":descriptors,"manifests":manifests})
        );
        Ok(())
    })
}

#[test]
fn note_preferences_share_defaults_and_choices() -> Result<()> {
    with_services(|host, api, notes, _| {
        let binding = host.binding("notes")?;
        let key = format!("plugin-configuration:{}", binding.installation);
        let saved = json!({"revision":1,"requestId":id()?,"format":1,"owner":"notes",
            "installationId":binding.installation,"values":{"auto_reveal":true,"show_tag_counts":false}});
        host.save(&key, None, &saved)?;
        let target = json!({"context":host.context(),"key":"notes","installationId":binding.installation,"installationRevision":binding.revision});
        let managed = || call(api, "platform.plugins.configuration.read", target.clone());
        let read = || view_call(api, &notes, "notes/settings-read", json!({}));
        let initial = read()?;
        assert_eq!(initial, managed()["snapshot"]);
        assert_eq!(host.setting(&key)?.as_ref(), Some(&saved));
        assert_eq!(
            initial["values"],
            json!({"auto_reveal":true,"show_tag_counts":false,"font_size":0,"line_spacing":18,
                "reading_width":780,"show_char_count":true,"new_in_folder":false})
        );
        let mut edit = json!({"revision":1,"requestId":id()?,"values":initial["values"]});
        let mut request = target.clone();
        for field in ["font_size", "line_spacing", "reading_width"] {
            edit["values"][field] = json!(13);
            request
                .as_object_mut()
                .unwrap()
                .extend(edit.as_object().unwrap().clone());
            assert!(
                host.configuration(
                    &Context::default(),
                    "platform.plugins.configuration.write",
                    &request
                )
                .is_err()
            );
            assert!(view_call(api, &notes, "notes/settings-write", edit.clone()).is_err());
            assert_eq!(read()?, initial);
            edit["values"][field] = initial["values"][field].clone();
        }
        edit["values"] = json!({"auto_reveal":false,"show_tag_counts":true,"font_size":16,
            "line_spacing":20,"reading_width":600,"show_char_count":false,"new_in_folder":true});
        let result = view_call(api, &notes, "notes/settings-write", edit.clone())?;
        assert_eq!(result["values"], edit["values"]);
        assert_eq!(result["revision"], 2);
        assert_eq!(result, managed()["snapshot"]);
        request["values"] = initial["values"].clone();
        request["revision"] = result["revision"].clone();
        request["requestId"] = json!(id()?);
        call(api, "platform.plugins.configuration.write", request);
        assert_eq!(read()?["values"], initial["values"]);
        Ok(())
    })
}

fn range() -> Value {
    json!({"from":"2026-04-01T00:00:00.000Z","until":"2026-05-01T00:00:00.000Z","fromDay":"2026-04-01","untilDay":"2026-05-01","locale":"en"})
}

fn enable_summary(host: &Arc<Host>, api: &Broker) -> Result<()> {
    let binding = host.binding("accounting")?;
    let mut settings = json!({"context":host.context(),"key":"accounting","installationId":binding.installation,"installationRevision":binding.revision});
    let initial = call(api, "platform.plugins.configuration.read", settings.clone());
    assert_eq!(initial["snapshot"]["values"]["calendar_summary"], false);
    settings["revision"] = initial["snapshot"]["revision"].clone();
    settings["requestId"] = json!(id()?);
    settings["values"] = json!({"calendar_summary":true});
    call(api, "platform.plugins.configuration.write", settings);
    Ok(())
}

fn account(host: &Arc<Host>, currency: &str, opening: i64) -> Result<String> {
    let account = id()?;
    assert_eq!(
        invoke(
            host,
            "accounting",
            "save-account",
            json!({"accountId":account,"requestId":id()?,"expectedRevision":0,"kind":"bank","currency":currency,"name":currency,"openingMinor":opening,"archived":false})
        )?["outcome"],
        "confirmed"
    );
    Ok(account)
}

fn expense(account: &str) -> Result<Value> {
    Ok(
        json!({"accountId":account,"entryId":id()?,"requestId":id()?,"expectedRevision":0,"kind":"expense","category":"Lunch","day":"2026-04-08","amountMinor":320}),
    )
}

#[test]
fn disabled_builtin_listing() -> Result<()> {
    with_services(|host, api, _, _| {
        for key in PLUGINS {
            let current = host.binding(key)?;
            let view = mobile_view(api, key);
            let list = || {
                let rows = call(api, "platform.plugins.list", json!({"kind":"plugin"}));
                array(&rows, "items")
                    .iter()
                    .find(|item| item["key"] == key)
                    .unwrap()
                    .clone()
            };
            let disabled = disable(host, api, key)?;
            let row = list();
            for field in ["available", "installed", "trustedBuiltin"] {
                assert_eq!(row[field], true);
            }
            for field in ["enabled", "registered", "configurable"] {
                assert_eq!(row[field], false);
            }
            assert_eq!(row["views"][0]["available"], false);
            assert_eq!(row["installationId"], current.installation);
            let op = match key {
                "calendar" => "sources",
                "capsules" => "recent",
                "accounting" => "accounts",
                _ => "draft",
            };
            assert!(view_call(api, &view, &format!("{key}/{op}"), json!({})).is_err());
            assert!(
                host.directory
                    .bind(None, Some(Arc::new(|_| true)))
                    .invoke(
                        &Context::default(),
                        &format!("{key}/{op}"),
                        Some(&raw(&json!({}))?)
                    )
                    .error
                    .is_some()
            );
            assert!(api.invoke(&Context::default(),"platform.views.open",Some(&raw(&json!({"mount":"mobilePrimary","pluginKey":key,"viewKey":"main","dialogs":true}))?)).error.is_some());
            let unavailable = || {
                let row = list();
                assert_eq!(row["available"], false);
                assert_eq!(row["trustedBuiltin"], false);
            };
            for field in ["digest", "descriptor", "installed"] {
                let mut invalid = disabled.clone();
                invalid[field] = match field {
                    "installed" => json!(false),
                    "descriptor" => {
                        let mut m = disabled["descriptor"].clone();
                        m["version"] = json!("1.2.3");
                        m
                    }
                    _ => json!(digest("invalid")),
                };
                host.registry.lock().unwrap().insert(key.into(), invalid);
                unavailable();
            }
            host.registry
                .lock()
                .unwrap()
                .insert(key.into(), disabled.clone());
            host.hub
                .lock()
                .unwrap()
                .issues
                .insert(key.into(), "invalid_plugin_package".into());
            unavailable();
            host.hub.lock().unwrap().issues.remove(key);
            call(
                api,
                "platform.plugins.enable",
                json!({"key":key,"revision":disabled["revision"],"enabled":true}),
            );
            let active = list();
            assert_eq!(active["registered"], true);
            assert_eq!(active["configurable"], key == "accounting");
            assert_eq!(active["views"][0]["available"], true);
            assert_eq!(host.binding(key)?.installation, current.installation);
            invoke(host, key, op, json!({}))?;
        }
        Ok(())
    })
}

fn domains(root: &Root) -> Result<Vec<String>> {
    let stores = root.inner.lock().unwrap();
    let mut query =
        stores.db[1].prepare("SELECT domain_key FROM domain_query_states ORDER BY domain_key")?;
    Ok(query
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

#[test]
fn builtin_activation_and_cold_resume() -> Result<()> {
    let _fixtures = crate::workspace::tests::SERVICE_FIXTURES
        .each_ref()
        .map(|slot| slot.lock().unwrap_or_else(|error| error.into_inner()));
    let (parent, proof, mut root) = crate::workspace::tests::create()?;
    let generation = root.generation();
    let settings = parent.path().join("settings");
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
    let reopen = || {
        Root::open(
            &parent.path().join("active"),
            crate::workspace::Intent::Resume {
                expected: &generation.space_id,
            },
            proof.clone(),
        )
    };
    let initial = domains(&root)?;
    assert_eq!(initial, ["platform"]);
    drop(root);
    root = reopen()?;
    assert_eq!(domains(&root)?, initial);
    let mut expected = vec![];
    for (round, plugin) in PLUGINS.into_iter().map(Some).chain([None; 3]).enumerate() {
        let host = Host::new(Arc::new(root), options(), builtin_packages()?)?;
        let api = host.api();
        if round == 0 {
            expected = domains(&host.root)?;
            assert!(expected.contains(&"platform".into()));
            assert!(PLUGINS.iter().all(|k| !expected.iter().any(|d| d == k)));
            enable_summary(&host, &api)?;
            let bank = account(&host, "CNY", 0)?;
            invoke(&host, "accounting", "save-entry", expense(&bank)?)?;
        } else {
            assert_eq!(domains(&host.root)?, expected);
        }
        if round == 5 {
            for key in PLUGINS {
                assert!(host.binding(key).is_err());
            }
        } else {
            for key in PLUGINS {
                assert!(host.binding(key)?.current());
            }
            assert_eq!(
                invoke(&host, "calendar", "sources", json!({}))?["items"]
                    .as_array()
                    .unwrap()
                    .len(),
                3
            );
            assert_eq!(
                invoke(
                    &host,
                    "calendar",
                    "source-items",
                    json!({"provider":"accounting","range":range()})
                )?["items"][0]["id"],
                "2026-04-08"
            );
        }
        if let Some(key) = plugin {
            let state = disable(&host, &api, key)?;
            assert!(host.binding(key).is_err());
            call(
                &api,
                "platform.plugins.enable",
                json!({"key":key,"revision":state["revision"],"enabled":true}),
            );
            assert_eq!(host.binding(key)?.installation, state["installationId"]);
        } else if round == 4 {
            for key in PLUGINS {
                disable(&host, &api, key)?;
            }
        } else if round == 5 {
            for key in PLUGINS {
                let state = host.previous(key).unwrap();
                call(
                    &api,
                    "platform.plugins.enable",
                    json!({"key":key,"revision":state["revision"],"enabled":true}),
                );
            }
        }
        println!("activation {round} domains {expected:?}");
        host.close();
        drop(api);
        drop(host);
        root = reopen()?;
        assert_eq!(domains(&root)?, expected);
    }
    Ok(())
}

fn mobile_view(api: &Broker, key: &str) -> Value {
    call(
        api,
        "platform.views.open",
        json!({"mount":"mobilePrimary","pluginKey":key,"viewKey":"main","dialogs":true}),
    )
}

fn disable(host: &Arc<Host>, api: &Broker, key: &str) -> Result<Value> {
    let revision = host.binding(key)?.revision;
    Ok(call(
        api,
        "platform.plugins.enable",
        json!({"key":key,"revision":revision,"enabled":false}),
    ))
}

fn file(host: &Arc<Host>, plugin: &str, action: &str, input: Value) -> Result<Value> {
    let binding = host.binding(plugin)?;
    host.root
        .record_session(plugin, &binding.installation, true, true, binding.as_ref())?
        .execute(&format!("files.{action}"), &encode(&input)?)
}

fn asset_round_trip(host: &Arc<Host>, plugin: &str) -> Result<String> {
    let asset = id()?;
    let request = id()?;
    let bytes = vec![38; 8193];
    let hash = digest(&bytes);
    let send = |key: &str, input| invoke(host, plugin, key, input);
    let start = send(
        "asset-begin",
        json!({"assetId":asset,"metadataId":id()?,"requestId":request,"metadataRequestId":id()?,"hash":hash,"name":"附件🌊.txt","extension":"txt","totalBytes":bytes.len()}),
    )?;
    let append = |revision: &Value, offset: usize, part: &[u8]| {
        send(
            "asset-append",
            json!({"assetId":asset,"requestId":request,"revision":revision,"offset":offset,"contentBase64":STANDARD.encode(part),"hash":hash}),
        )
    };
    let first = append(&start["progress"]["revision"], 0, &bytes[..8192])?;
    assert_eq!(first["receivedBytes"], 8192);
    assert!(
        send(
            "asset-state",
            json!({"assetId":asset,"hash":digest("other")})
        )
        .is_err()
    );
    let state = send(
        "asset-state",
        json!({"assetId":asset,"hash":hash,"requestId":request}),
    )?;
    assert_eq!(state["revision"], first["revision"]);
    let last = append(&state["revision"], 8192, &bytes[8192..])?;
    let saved = send(
        "asset-commit",
        json!({"assetId":asset,"hash":hash,"requestId":request,"revision":last["revision"]}),
    )?;
    assert_eq!(saved["asset"]["hash"], hash);
    let mut collected = Vec::new();
    for offset in [0, 8192] {
        let part = send(
            "asset-read",
            json!({"assetId":asset,"revision":1,"offset":offset}),
        )?;
        collected.extend(STANDARD.decode(string(&part, "contentBase64")).unwrap());
    }
    assert_eq!(digest(collected), hash);
    Ok(asset)
}
