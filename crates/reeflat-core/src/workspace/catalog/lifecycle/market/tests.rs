use super::*;
mod cache;
use crate::workspace::catalog::tests::{call, resilience::with_extensions};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

#[test]
fn marketplace_wire_and_paths() -> Result<()> {
    let value = json!({"\u{e000}":"quote\"","\u{10000}":[true,"\n"]});
    assert_eq!(
        String::from_utf8(trust::bytes(&value)?).unwrap(),
        "{\"𐀀\":[true,\"\\n\"],\"\":\"quote\\\"\"}"
    );
    for bad in [
        "[]\n",
        "\u{feff}[]",
        "1.0",
        "-0",
        "9007199254740992",
        r#"{"a":1,"a":1}"#,
    ] {
        assert!(trust::decode(bad.as_bytes()).is_err());
    }
    for path in [
        "",
        "/head.json",
        "nested/head.json",
        "keys.json/",
        "%2e%2e/head.json",
        "../head.json",
        "head.json?x",
        "http://localhost",
        "assets/foo.md",
        "keys.json#",
        "objects/../head.json",
    ] {
        assert!(limit(path).is_err());
    }
    let hash = digest("x");
    for (path, size) in [
        ("head.json".to_owned(), 256 << 10),
        ("keys.json".to_owned(), 256 << 10),
        (format!("snapshots/{hash}.json"), 16 << 20),
        (format!("assets/{hash}.png"), 768 << 10),
        (format!("objects/{hash}.zip"), 64 << 20),
    ] {
        assert_eq!(limit(&path)?, size);
    }
    let floor = json!({"sequence":3,"generation":2,"keysSha256":hash,"headSha256":hash});
    for key in ["sequence", "generation", "keysSha256", "headSha256"] {
        let mut changed = floor.clone();
        changed[key] = if key.ends_with("256") {
            json!(digest("different"))
        } else {
            json!(1)
        };
        assert!(trust::advance(&floor, &changed).is_err());
    }
    Ok(())
}

struct Mirror {
    origin: Origin,
    folder: Arc<Mutex<String>>,
    downloads: Arc<AtomicU64>,
}
impl Mirror {
    fn select(&self, name: &str) {
        *self.folder.lock().unwrap() = name.into()
    }
    fn open(path: PathBuf) -> Result<Self> {
        let root = fs::read_to_string(path.join("public.txt"))?;
        let folder = Arc::new(Mutex::new("one".to_owned()));
        let active = Arc::downgrade(&folder);
        let downloads = Arc::new(AtomicU64::new(0));
        let counter = downloads.clone();
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}", listener.local_addr()?);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Some(active) = active.upgrade() else {
                    break;
                };
                let Ok(mut stream) = stream else { break };
                let mut lines = BufReader::new(&stream).lines();
                let Some(Ok(line)) = lines.next() else { break };
                let route = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .trim_start_matches('/');
                assert!(limit(route).is_ok());
                for header in lines {
                    let name = header.unwrap().to_lowercase();
                    if name.is_empty() {
                        break;
                    }
                    assert!(!name.starts_with("authorization:") && !name.starts_with("cookie:"));
                }
                let mode = active.lock().unwrap().clone();
                if route.starts_with("objects/") {
                    let Ok(mut file) = File::open(path.join(&mode).join(route)) else {
                        break;
                    };
                    let length = file.metadata().unwrap().len();
                    counter.fetch_add(1, Ordering::Relaxed);
                    if mode == "withdraw" {
                        *active.lock().unwrap() = "withdrawn".to_owned();
                    }
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                    );
                    let _ = std::io::copy(&mut file, &mut stream);
                    continue;
                }
                let (status, body) = match mode.as_str() {
                    "offline" => ("503 Unavailable", vec![]),
                    "redirect" => ("302 Redirect\r\nLocation: https://example.invalid", vec![]),
                    "large" => ("200 OK", vec![0; 262145]),
                    "tamper" => ("200 OK", b"{}".to_vec()),
                    _ => ("200 OK", fs::read(path.join(mode).join(route)).unwrap()),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body);
            }
        });
        Ok(Self {
            origin: Origin {
                root,
                url,
                preview: false,
            },
            folder,
            downloads,
        })
    }
}
impl Drop for Mirror {
    fn drop(&mut self) {
        let _ = TcpStream::connect(self.origin.url.trim_start_matches("http://"));
    }
}

#[test]
#[ignore = "requires offline author archives and a signed local mirror"]
fn marketplace_signed_large_archives() -> Result<()> {
    let base = PathBuf::from(std::env::var_os("REEFLAT_AUTHOR_MARKET").unwrap());
    let server = Mirror::open(base.join("mirror"))?;
    for revoke in [false, true] {
        with_extensions(|h, _| {
            *h.market.endpoint.lock().unwrap() = Some(server.origin.clone());
            let ctx = Context::default();
            let key = "tide-atlas";
            let load = |mode: &str| -> Result<Value> {
                server.select(mode);
                let page = h.marketplace(
                    &ctx,
                    "platform.marketplace.catalog",
                    &json!({"kind":"plugin","refresh":true}),
                )?;
                let row = &page["items"][0];
                assert_eq!(row["key"], key);
                let before = server.downloads.load(Ordering::Relaxed);
                let result=h.marketplace(&ctx,"platform.marketplace.install",&json!({"key":key,"sha256":row["sha256"],"context":h.context,"expectedRevision":row["expectedRevision"]}));
                let downloads = server.downloads.load(Ordering::Relaxed) - before;
                assert_eq!(downloads, 1);
                println!(
                    "MARKET {}",
                    json!({"mode":mode,"downloads":downloads,"version":row["version"],"error":result.as_ref().err().map(|e|e.0)})
                );
                result
            };
            load("one")?;
            let first = h.previous(key).unwrap();
            assert!(h.binding(key).is_ok());
            if revoke {
                assert_eq!(load("withdraw"), Err(REVOKED));
                assert_eq!(h.previous(key).as_ref(), Some(&first));
                assert!(h.binding(key).is_ok());
                assert_eq!(load("one"), Err(Error("marketplace_rollback")));
                assert_eq!(load("wrong"), Err(PROOF));
                assert_eq!(load("bad-proof"), Err(PROOF));
                assert_eq!(h.previous(key).as_ref(), Some(&first));
                println!("REJECT withdrawn=1 rollback=1 digest=1 proof=1 previous=available");
            } else {
                load("two")?;
                load("three")?;
                let current = h.previous(key).unwrap();
                assert_eq!(current["revision"], 2);
                assert_eq!(current["descriptor"]["version"], "1.0.2");
                assert_eq!(current["proof"].as_object().unwrap().len(), 8);
                assert_eq!(h.package(&current)?.len(), 64 << 20);
                assert_eq!(load("quota"), Err(archives::QUOTA));
                assert_eq!(h.previous(key).as_ref(), Some(&current));
                assert!(h.binding(key).is_ok());
                let fresh = h.stage_extension("", None, open_file(&base.join("1.0.3.zip"))?)?;
                let plan = h.manage(&ctx, "platform.plugins.inspect", &fresh)?;
                let install = json!({"context":h.context,"key":key,"ticket":plan["ticket"],"expectedRevision":2});
                assert!(
                    h.manage(&ctx, "platform.plugins.install", &install)
                        .is_err()
                );
                assert_eq!(h.previous(key).as_ref(), Some(&current));
                println!("ORIGIN local_takeover=false");
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn marketplace_unconfigured_is_closed() -> Result<()> {
    with_extensions(|host, api| {
        let response = api.invoke(
            &Context::default(),
            "platform.marketplace.catalog",
            Some(&super::raw(&json!({"kind":"plugin"}))?),
        );
        assert_eq!(response.error.unwrap().code(), UNSET.0);
        for code in [
            OFFLINE,
            PROOF,
            REVOKED,
            Error("marketplace_rollback"),
            Error("marketplace_expired"),
        ] {
            assert_eq!(fault(code).code(), code.0);
        }
        assert_eq!(fault(Error("marketplace_private")).code(), "internal_error");
        assert_eq!(
            host.marketplace(
                &Context::default(),
                "platform.marketplace.catalog",
                &json!({"kind":"plugin"})
            ),
            Err(UNSET)
        );
        let mut remote = Context::default();
        remote.external_agent = true;
        assert_eq!(
            host.marketplace(&remote, "platform.marketplace.catalog", &json!({})),
            Err(DENIED)
        );
        assert!(!allowed(&Context::default(), true, true));
        let mut browser = Context::default();
        browser.browser_session = true;
        browser.transport = "http".into();
        browser.view_client = Some("tab".into());
        assert!(allowed(&browser, true, false));
        assert!(!allowed(&browser, true, true));
        browser.extension_admin = Some(Arc::new(|_| Ok(())));
        assert!(allowed(&browser, true, true));
        browser.extension_admin = Some(Arc::new(|_| Err(Failure::Storage("forbidden"))));
        assert!(!allowed(&browser, true, true));
        Ok(())
    })
}

#[test]
#[ignore = "requires the public marketplace"]
fn marketplace_signed_public_catalog() -> Result<()> {
    with_extensions(|host, api| {
        let origin = configured().ok_or(UNSET)?;
        assert_eq!(origin.url, DOMAIN);
        assert!(!origin.preview);
        *host.market.endpoint.lock().unwrap() = Some(origin);
        let page = call(
            api,
            "platform.marketplace.catalog",
            json!({"kind":"plugin","refresh":true}),
        );
        assert_eq!(page["offline"], false);
        let index = host.catalog_index()?;
        assert_eq!(page["sequence"], index.floor["sequence"]);
        *host.market.index.lock().unwrap() = None;
        host.load_market()?;
        assert_eq!(host.catalog_index()?.floor, index.floor);
        let cached = host.marketplace(
            &Context::default(),
            "platform.marketplace.catalog",
            &json!({"kind":"plugin","refresh":false}),
        )?;
        assert_eq!(cached["checked"], false);
        let confirmed = host.marketplace(
            &Context::default(),
            "platform.marketplace.catalog",
            &json!({"kind":"plugin","refresh":true}),
        )?;
        assert_eq!(confirmed["offline"], false);
        assert_eq!(confirmed["sequence"], page["sequence"]);
        println!(
            "MARKET_PUBLIC {}",
            json!({"floor":index.floor,"etag":index.etag.lock().unwrap().is_some(),"cacheChecked":cached["checked"],"remoteChecked":confirmed["checked"]})
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a signed two-release mirror"]
fn marketplace_signed_roundtrip() -> Result<()> {
    let server = Mirror::open(PathBuf::from(
        std::env::var_os("REEFLAT_TEST_MARKET").unwrap(),
    ))?;
    with_extensions(|host, api| {
        *host.market.endpoint.lock().unwrap() = Some(server.origin.clone());
        let ctx = Context::default();
        let catalog = |kind: &str| {
            host.marketplace(
                &ctx,
                "platform.marketplace.catalog",
                &json!({"kind":kind,"refresh":true}),
            )
        };
        let install = |row: &Value| {
            host.marketplace(&ctx,"platform.marketplace.install",&json!({"context":host.context,"key":row["key"],"sha256":row["sha256"],"expectedRevision":row["expectedRevision"]}))
        };
        let key = "sample-plugin";
        let page = call(
            api,
            "platform.marketplace.catalog",
            json!({"kind":"plugin","refresh":true}),
        );
        let row = &page["items"][0];
        assert_eq!(row["key"], key);
        let asset = |name: &str| {
            host.marketplace(
                &ctx,
                "platform.marketplace.asset",
                &json!({"key":key,"name":name,"sha256":row["sha256"]}),
            )
        };
        assert!(string(&asset("README.md")?, "text").contains("tracker.invalid"));
        assert!(
            string(&asset(string(&row["metadata"], "appIcon"))?, "image")
                .starts_with("data:image/")
        );
        assert!(asset("../../head.json").is_err());
        let mut mirror = server.origin.clone();
        mirror.preview = true;
        *host.market.endpoint.lock().unwrap() = Some(mirror);
        assert_eq!(install(row), Err(DENIED));
        assert!(host.previous(key).is_none());
        *host.market.endpoint.lock().unwrap() = Some(server.origin.clone());
        server.select("offline");
        *host.market.index.lock().unwrap() = None;
        host.load_market()?;
        assert_eq!(catalog("plugin")?["offline"], true);
        assert!(asset("README.md").is_ok());
        for mode in ["redirect", "large", "expired", "wrong", "tamper", "banned"] {
            server.select(mode);
            let error = catalog("plugin").unwrap_err();
            println!("reject {mode} {}", error.0);
        }
        server.select("one");
        call(
            api,
            "platform.marketplace.install",
            json!({"context":host.context,"key":key,"sha256":row["sha256"],"expectedRevision":null}),
        );
        assert!(host.binding(key).is_ok());
        let path = format!("extensions/{key}/selection.json");
        let files = host.platform_files()?;
        let (_, rev, raw) = files.extension_file(&path, None)?.unwrap();
        let selected: Value = serde_json::from_slice(&raw)?;
        assert_eq!(selected["format"], 1);
        assert_eq!(selected["origin"], "marketplace");
        assert_eq!(selected["proof"].as_object().unwrap().len(), 8);
        let record = host.previous(key).unwrap();
        let target = json!({"context":host.context,"key":key,"installationId":record["installationId"],"installationRevision":record["revision"]});
        let usage = call(api, "platform.extensions.usage", target.clone());
        assert_eq!(usage["collections"][0]["key"], "items");
        assert_eq!(usage["indexes"][0]["field"], "amount");
        assert_eq!(usage["search"][0]["fields"][0], "title");
        let (parent, _identity, peer_root) = crate::workspace::tests::create()?;
        let settings = parent.path().join("settings");
        fs::create_dir(&settings)?;
        let peer = Host::new(
            Arc::new(peer_root),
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
        let status = call(&peer.api(), "platform.extensions.trust.status", json!({}));
        call(
            &peer.api(),
            "platform.extensions.trust.set",
            json!({"context":peer.context,"state":status["state"],"value":"trusted"}),
        );
        let mut incoming = selected.clone();
        let destination = peer.platform_files()?;
        for (i, part) in incoming["chunks"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            let location = format!("extensions/{key}/{}/{i}.bin", string(&selected, "sha256"));
            let (_, _, chunk) = files.extension_file(&location, None)?.unwrap();
            part["fileId"] = json!(
                destination
                    .extension_file(&location, Some((&chunk, 0)))?
                    .unwrap()
                    .0
            );
        }
        destination.extension_file(&path, Some((&encode(&incoming)?, 0)))?;
        assert_eq!(peer.receive_selection(&path), Err(PROOF));
        assert!(peer.previous(key).is_none());
        *peer.market.endpoint.lock().unwrap() = Some(server.origin.clone());
        peer.marketplace(
            &ctx,
            "platform.marketplace.catalog",
            &json!({"kind":"plugin","refresh":true}),
        )?;
        peer.receive_selection(&path)?;
        peer.refresh();
        assert!(!peer.binding(key)?.builtin);
        assert_eq!(peer.previous(key).unwrap()["proof"], record["proof"]);
        server.select("digest");
        peer.marketplace(
            &ctx,
            "platform.marketplace.catalog",
            &json!({"kind":"plugin","refresh":true}),
        )?;
        assert_eq!(peer.receive_selection(&path), Err(REVOKED));
        assert!(peer.binding(key).is_err());
        peer.close();
        server.select("one");
        println!("second host: rejected missing root, bound signed selection, retired by digest");
        let mut revision = rev;
        for field in ["signature", "repoId", "ownerId"] {
            let mut changed = selected.clone();
            changed["proof"][field] = if field == "signature" {
                json!(STANDARD.encode([0; 64]))
            } else {
                json!("987")
            };
            revision = files
                .extension_file(&path, Some((&encode(&changed)?, revision)))?
                .unwrap()
                .1;
            assert!(host.receive_selection(&path).is_err());
            assert_eq!(host.previous(key).unwrap(), record);
        }
        files.extension_file(&path, Some((&raw, revision)))?;
        host.receive_selection(&path)?;
        let package = host.package(&record)?;
        assert!(
            host.candidate(&package, Source::Local, Some(&record), true, true)
                .is_err()
        );
        let theme = catalog("theme")?;
        assert_eq!(theme["items"][0]["metadata"]["requiredFeatures"], json!([]));
        assert_eq!(theme["items"][0]["issue"], Value::Null);
        install(&theme["items"][0])?;
        assert!(host.binding("sample-theme").is_ok());
        let theme_list = call(api, "platform.plugins.list", json!({"kind":"theme"}));
        let installed = &theme_list["items"][0];
        assert_eq!(installed["key"], "sample-theme");
        for resource in array(&installed["appearance"], "resources") {
            let image = call(
                api,
                "platform.plugins.resources.read",
                json!({"key":"sample-theme","context":host.context,"installationId":installed["installationId"],"installationRevision":installed["revision"],"path":resource}),
            );
            assert!(image.is_object());
        }
        let entity = id()?;
        let invoke =
            |action: &str, input: Value| call(api, &format!("sample-plugin/items-{action}"), input);
        let request = id()?;
        let values = json!({"title":"海岸记录","amount":12});
        let made = invoke(
            "create",
            json!({"entityId":entity,"requestId":request,"values":values}),
        );
        println!(
            "created {made} outcome {}",
            invoke("outcome", json!({"requestId":request}))
        );
        assert_eq!(
            invoke("get", json!({"entityId":entity}))["title"],
            values["title"]
        );
        assert_eq!(
            invoke("search", json!({"query":"海岸"}))["items"][0]["entityId"],
            entity
        );
        assert_eq!(
            invoke("list", json!({"orderBy":"amount"}))["items"][0]["entityId"],
            entity
        );
        assert_eq!(
            invoke(
                "aggregate",
                json!({"metrics":[{"op":"sum","field":"amount","as":"amount"}]})
            )["totals"]["amount"],
            12
        );
        let update = json!({"entityId":entity,"expectedRevision":1,"requestId":id()?,"values":{"amount":15}});
        invoke("update", update);
        assert!(api.invoke(&ctx,"sample-plugin/items-update",Some(&super::raw(&json!({"entityId":entity,"expectedRevision":1,"requestId":id()?,"values":{"amount":55}}))?)).error.is_some());
        for (action, revision) in [("delete", 2), ("restore", 3)] {
            invoke(
                action,
                json!({"entityId":entity,"requestId":id()?,"expectedRevision":revision}),
            );
        }
        let toggle = |enabled| {
            call(
                api,
                "platform.plugins.enable",
                json!({"key":key,"revision":host.previous(key).unwrap()["revision"],"enabled":enabled}),
            )
        };
        toggle(false);
        assert!(
            api.invoke(
                &ctx,
                "platform.extensions.usage",
                Some(&super::raw(&target)?)
            )
            .error
            .is_some()
        );
        server.select("two");
        let second = catalog("plugin")?;
        assert!(install(row).is_err());
        install(&second["items"][0])?;
        let upgraded = host.previous(key).unwrap();
        assert_eq!(upgraded["enabled"], false);
        assert_eq!(upgraded["installationId"], record["installationId"]);
        assert_eq!(upgraded["descriptor"]["version"], "1.0.1");
        toggle(true);
        assert_eq!(invoke("get", json!({"entityId":entity}))["amount"], 15);
        for mode in ["one", "fork", "lower"] {
            server.select(mode);
            assert_eq!(catalog("plugin"), Err(Error("marketplace_rollback")));
        }
        server.select("revoke");
        assert_eq!(catalog("plugin")?["items"][0]["health"], "revoked");
        assert!(host.binding(key).is_err());
        assert_eq!(host.receive_selection(&path), Err(REVOKED));
        assert!(install(row).is_err());
        call(
            api,
            "platform.plugins.uninstall",
            json!({"key":key,"revision":host.previous(key).unwrap()["revision"]}),
        );
        assert_eq!(host.previous(key).unwrap()["installed"], false);
        println!(
            "verified mirror + offline display + CRUD + revision conflict + disabled upgrade + theme + revocation + uninstall"
        );
        Ok(())
    })
}
