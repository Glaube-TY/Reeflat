use super::*;
use ed25519_dalek::{Signer, SigningKey};

#[derive(Default)]
struct CatalogServer {
    objects: BTreeMap<String, Vec<u8>>,
    requests: Vec<String>,
    connections: usize,
    validations: usize,
    hits: usize,
    tag: String,
    conditional: bool,
    issued: Option<time::OffsetDateTime>,
}

fn seal(key: &SigningKey, domain: &str, mut doc: Value) -> Result<Value> {
    let mut message = format!("reeflat-market-{domain}\n").into_bytes();
    message.extend(trust::bytes(&doc)?);
    doc["signature"] = json!(STANDARD.encode(key.sign(&message).to_bytes()));
    Ok(doc)
}

fn publish(
    server: &mut CatalogServer,
    root: &SigningKey,
    signer: &SigningKey,
    seq: u32,
    variant: u32,
) -> Result<()> {
    let issued = *server
        .issued
        .get_or_insert_with(time::OffsetDateTime::now_utc);
    let date = |seconds: i64| {
        (issued + time::Duration::seconds(seconds))
            .replace_nanosecond(123_000_000)
            .unwrap()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    };
    let keys = seal(
        root,
        "root",
        json!({"format":1,"generation":1,"keys":[{
        "keyId":"test","purpose":"market-index-release","publicKey":STANDARD.encode(signer.verifying_key().as_bytes()),
        "notBefore":date(-300),"notAfter":date(86400)
    }],"revokedKeyIds":[]}),
    )?;
    let mut entries = Vec::new();
    let mut revocations = Vec::new();
    for n in 1..=124 {
        let key = format!("extension-{n:03}");
        let revision = if n == 1 && variant > 1 { 2 } else { 1 };
        let mut row = json!({"key":key,"kind":"plugin","ownerId":"5","repoId":n.to_string(),"repository":format!("publisher/{key}"),"health":"healthy"});
        if variant == 3 && n == 1 {
            row["health"] = json!("revoked");
            revocations.push(json!({"key":key,"reason":"retired","revokedAt":date(-10)}));
        } else {
            let version = format!("1.0.{revision}");
            let hash = digest(format!("release-{n}-{revision}"));
            row["release"] =
                json!({"version":version,"releaseId":"10","assetId":"11","sha256":hash});
            row["proof"] = seal(
                signer,
                "release",
                json!({"format":1,"key":key,"version":version,"sha256":hash,"ownerId":"5","repoId":n.to_string(),"keyId":"test"}),
            )?;
            row["metadata"] = json!({"name":{"en":key,"zh":key},"description":{"en":key,"zh":key},"author":"publisher","url":"","minAppVersion":"0.0.1","requiredFeatures":[],"appIcon":"icon.png","readme":{"default":"README.md"}});
            for (name, ext, content) in [
                ("icon.png", "png", format!("image-{n}")),
                ("README.md", "md", format!("document-{n}-{revision}")),
            ] {
                let sha = digest(&content);
                let path = format!("assets/{sha}.{ext}");
                row["display"][name] = json!({"path":path,"sha256":sha,"size":content.len()});
                server.objects.insert(path, content.into_bytes());
            }
        }
        entries.push(row);
    }
    let snapshot = trust::bytes(
        &json!({"format":1,"sequence":seq,"entries":entries,"revocations":revocations}),
    )?;
    let hash = digest(&snapshot);
    let path = format!("snapshots/{hash}.json");
    let head = seal(
        signer,
        "head",
        json!({"format":1,"sequence":seq,"keysGeneration":1,"keysPath":"keys.json","keysSha256":digest(trust::bytes(&keys)?),"snapshotSha256":hash,"snapshotPath":path,"publishedAt":date(-40),"expiresAt":date(600),"keyId":"test"}),
    )?;
    server.tag = format!("\"{hash}\"");
    server.objects.insert(path, snapshot);
    server
        .objects
        .insert("keys.json".into(), trust::bytes(&keys)?);
    server
        .objects
        .insert("head.json".into(), trust::bytes(&head)?);
    Ok(())
}

fn respond(socket: TcpStream, state: Arc<Mutex<CatalogServer>>) -> std::io::Result<()> {
    let mut reader = BufReader::new(socket);
    loop {
        let mut lines = (&mut reader).lines();
        let Some(line) = lines.next() else {
            return Ok(());
        };
        let line = line?;
        let route = line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .trim_start_matches('/');
        limit(route).unwrap();
        let mut match_header = None;
        for header in lines {
            let header = header?;
            if header.is_empty() {
                break;
            }
            let (name, value) = header.split_once(':').unwrap();
            match name.to_ascii_lowercase().as_str() {
                "authorization" | "cookie" => panic!("not anonymous"),
                "if-none-match" => match_header = Some(value.trim().to_string()),
                _ => (),
            }
        }
        let mut server = state.lock().unwrap();
        server.requests.push(route.into());
        let mut tag = String::new();
        if route == "head.json" {
            if let Some(header) = match_header {
                server.validations += 1;
                if header == server.tag && server.conditional {
                    server.hits += 1;
                    write!(
                        reader.get_mut(),
                        "HTTP/1.1 304 Not Modified\r\nETag: {}\r\n\r\n",
                        server.tag
                    )?;
                    continue;
                }
            }
            tag = format!("ETag: {}\r\n", server.tag);
        }
        let bytes = &server.objects[route];
        write!(
            reader.get_mut(),
            "HTTP/1.1 200 OK\r\n{tag}Content-Length: {}\r\n\r\n",
            bytes.len()
        )?;
        reader.get_mut().write_all(bytes)?;
    }
}

#[test]
fn marketplace_verified_refresh_and_cache() -> Result<()> {
    let key = || {
        SigningKey::from_bytes(
            &ring::rand::generate(&ring::rand::SystemRandom::new())
                .unwrap()
                .expose(),
        )
    };
    let root = key();
    let signer = key();
    let server = Arc::new(Mutex::new(CatalogServer::default()));
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let weak = Arc::downgrade(&server);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Some(state) = weak.upgrade() else {
                break;
            };
            let Ok(socket) = stream else {
                break;
            };
            state.lock().unwrap().connections += 1;
            socket.set_nodelay(true).unwrap();
            std::thread::spawn(move || {
                let _ = respond(socket, state);
            });
        }
    });
    let result = with_extensions(|host, _| {
        let origin = Origin {
            url: format!("http://{address}"),
            root: STANDARD.encode(root.verifying_key().as_bytes()),
            preview: false,
        };
        *host.market.endpoint.lock().unwrap() = Some(origin.clone());
        let get = |refresh| {
            host.marketplace(
                &Context::default(),
                "platform.marketplace.catalog",
                &json!({"kind":"plugin","refresh":refresh}),
            )
        };
        let requests = || std::mem::take(&mut server.lock().unwrap().requests);
        publish(&mut server.lock().unwrap(), &root, &signer, 1, 1)?;
        let page = get(false)?;
        let first = requests();
        assert_eq!(first.len(), 3);
        assert_eq!(first[0], "head.json");
        assert_eq!(first[1], "keys.json");
        assert!(first[2].starts_with("snapshots/"));
        assert_eq!(server.lock().unwrap().connections, 1);
        *host.market.index.lock().unwrap() = None;
        host.load_market()?;
        assert_eq!(get(false)?["checked"], false);
        let current = host.catalog_index()?;
        let forward = host.market_page(
            &current,
            &json!({"kind":"plugin","after":page["next"],"sequence":1}),
            false,
            false,
            false,
        )?;
        let backward = host.market_page(
            &current,
            &json!({"kind":"plugin","before":forward["previous"],"sequence":1}),
            false,
            false,
            false,
        )?;
        assert_eq!(backward["items"], page["items"]);
        assert!(requests().is_empty());
        server.lock().unwrap().conditional = true;
        let confirmed = get(true)?;
        assert_eq!(confirmed, page);
        assert_eq!(requests(), ["head.json"]);
        assert_eq!(server.lock().unwrap().hits, 1);
        server.lock().unwrap().conditional = false;
        assert_eq!(get(true)?, page);
        assert_eq!(requests(), ["head.json"]);
        assert_eq!(server.lock().unwrap().validations, 2);
        let read = |n, revision| -> Result<()> {
            let key = format!("extension-{n:03}");
            let asset = |name| {
                host.market_asset(&origin,&json!({"key":key,"name":name,"sha256":digest(format!("release-{n}-{revision}"))}))
            };
            assert_eq!(
                asset("README.md")?["text"],
                format!("document-{n}-{revision}")
            );
            assert!(asset("icon.png")?["image"].is_string());
            Ok(())
        };
        for n in 1..=124 {
            read(n, 1)?;
        }
        assert_eq!(requests().len(), 248);
        for n in 1..=124 {
            read(n, 1)?;
        }
        assert!(requests().is_empty());
        let db = rusqlite::Connection::open(host.options.settings.join("market-cache.sqlite"))?;
        assert_eq!(
            db.execute(
                "UPDATE blobs SET body=zeroblob(length(body)) WHERE hash=?",
                [digest("document-7-1")]
            )?,
            1
        );
        read(7, 1)?;
        assert_eq!(requests().len(), 1);
        read(7, 1)?;
        assert!(requests().is_empty());
        publish(&mut server.lock().unwrap(), &root, &signer, 2, 2)?;
        assert_eq!(get(true)?["sequence"], 2);
        assert_eq!(requests().len(), 3);
        for n in 1..=124 {
            read(n, if n == 1 { 2 } else { 1 })?;
        }
        let updated = requests();
        assert_eq!(updated, [format!("assets/{}.md", digest("document-1-2"))]);
        let prior = host.catalog_index()?;
        let name = "extension-001";
        let proof = &prior.rows[name]["proof"];
        host.admit_release(name, proof)?;
        let previous = server.lock().unwrap().objects.clone();
        publish(&mut server.lock().unwrap(), &root, &signer, 3, 3)?;
        assert_eq!(get(true)?["items"][0]["health"], "revoked");
        assert_eq!(host.admit_release(name, proof), Err(REVOKED));
        let install = json!({"key":name,"context":host.context,"expectedRevision":null,"sha256":proof["sha256"]});
        assert_eq!(
            host.marketplace(
                &Context::default(),
                "platform.marketplace.install",
                &install
            ),
            Err(REVOKED)
        );
        assert!(read(1, 2).is_err());
        server.lock().unwrap().objects = previous;
        assert_eq!(get(true), Err(Error("marketplace_rollback")));
        assert_eq!(host.admit_release(name, proof), Err(REVOKED));
        assert_eq!(host.catalog_index()?.floor["sequence"], 3);
        let counts = server.lock().unwrap();
        println!(
            "MARKET_CACHE {}",
            json!({"resources":248,"repeatGets":0,"changed":updated.len(),"damageRefetch":1,"cold":first,"initialConnections":1,"connections":counts.connections,"validated":counts.validations,"notModified":counts.hits,"sameHeadKeys":0,"sameHeadSnapshots":0,"warmNetwork":0,"revoked":true,"rollbackDenied":true})
        );
        Ok(())
    });
    drop(server);
    let _ = TcpStream::connect(address);
    result
}
