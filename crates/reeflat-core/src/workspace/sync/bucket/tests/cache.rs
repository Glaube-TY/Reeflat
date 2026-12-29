use super::*;
use std::io::BufRead;
use std::net::{Ipv4Addr, TcpListener};
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    Clean,
    Short,
    Corrupt,
    Slow,
    WrongHead,
    WrongPin,
    Revoked,
    Refused,
}
struct Provider<'a, T> {
    wire: T,
    fault: Fault,
    packets: u32,
    office: &'a Office,
}
impl<T: Read> Read for Provider<'_, T> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.wire.read(bytes)
    }
}
impl<T: Write> Write for Provider<'_, T> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() == 4 && u32::from_be_bytes(bytes.try_into().unwrap()) as usize > OBJECT {
            self.packets += 1;
        }
        if self.packets == 2 && bytes.len() == 65536 {
            self.packets += 1;
            match self.fault {
                Fault::Short => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Fault::Corrupt => {
                    let mut changed = bytes.to_vec();
                    changed[17] ^= 1;
                    return self.wire.write(&changed);
                }
                Fault::Slow => std::thread::sleep(Duration::from_millis(3300)),
                Fault::Revoked => self.office.revoked.store(true, Ordering::SeqCst),
                _ => (),
            }
        }
        self.wire.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.wire.flush()
    }
}
fn serve(
    listener: TcpListener,
    root: &Root,
    account: &Account<'_>,
    office: &Office,
    fault: Fault,
) -> Result<()> {
    listener.set_nonblocking(true)?;
    let start = Instant::now();
    let mut socket = loop {
        if let Ok((stream, _)) = listener.accept() {
            break stream;
        }
        require(start.elapsed() < Duration::from_secs(12), DOWN)?;
        std::thread::sleep(Duration::from_millis(10));
    };
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut request = std::io::BufReader::new(&mut socket).lines();
    require(
        request.next().ok_or(BAD)?? == "POST /api/sync/cache HTTP/1.1",
        BAD,
    )?;
    while !request.next().ok_or(BAD)??.is_empty() {}
    socket.write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: upgrade\r\nUpgrade: reeflat-cache-v1\r\n\r\n")?;
    let (wire, mut channel) = root.accept_cache(socket, Ipv4Addr::LOCALHOST)?;
    if fault == Fault::WrongHead {
        channel[0] ^= 1;
    }
    root.serve_cache(
        account,
        &mut Provider {
            wire,
            fault,
            packets: 0,
            office,
        },
        channel,
    )
}
fn verify_group(endpoint: &Endpoint, document: bool) -> Result<()> {
    let office = Office::new()?;
    let (folder, protector, root) = create()?;
    let source = Arc::new(root);
    let origin = Cache::default();
    let mut alice = office.session()?;
    alice.network = Some(Network {
        cache: &origin,
        locate: Box::new(|_| Ok(None)),
    });
    let password = opaque()?;
    let mut a = endpoint.host(&source, &alice, &password)?;
    println!("LAN hosted");
    let pin = server_fingerprint(source.signing_identity()?.verifying_key().as_bytes());
    let sink = Cache::default();
    let address = Mutex::new((String::new(), pin.clone()));
    let mut bob = office.session()?;
    let dest = folder.path().join("peer");
    let mut b = endpoint.join(
        endpoint.preview(&bob, &password)?,
        &bob,
        &id()?,
        &dest,
        protector.clone(),
    )?;
    let peer = Root::open(
        &dest,
        Intent::Resume {
            expected: &source.generation().space_id,
        },
        protector,
    )?;
    bob.bind(&peer)?;
    println!("LAN joined");
    let size = if document {
        (64 << 20) + 65_537
    } else {
        9 << 20
    };
    let blob = if document {
        engine::managed::documents::write_note(&source, size, "streamed note\n")?.2
    } else {
        sized_attachment(&source, size)?
    };
    for _ in 0..8 {
        if !a.step(&source, &alice)? {
            break;
        }
    }
    assert!(origin.populated());
    println!("LAN populated");
    bob.network = Some(Network {
        cache: &sink,
        locate: Box::new(|_| {
            let (address, server_key) = address.lock().unwrap().clone();
            Ok(Some(Peer {
                installation: alice.installation.clone(),
                client: HubClient {
                    channel: None,
                    address,
                    server_key,
                    remote_address: String::new(),
                },
            }))
        }),
    });
    let enabled = |active: bool| -> Result<()> {
        let stores = peer.inner.lock().unwrap();
        stores.db[0].execute(
            "INSERT OR REPLACE INTO app_settings VALUES(?,?,?,?)",
            params![
                format!("device:{}", stores.g.device_id),
                "bucket-lan",
                canonical(&json!({"enabled":active}))?,
                now()
            ],
        )?;
        sink.clear();
        Ok(())
    };
    let run = |fault: Fault, task: &mut dyn FnMut() -> Result<Value>| -> Result<Value> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        *address.lock().unwrap() = (
            format!("http://{}", listener.local_addr()?),
            if fault == Fault::WrongPin {
                digest("different")
            } else {
                pin.clone()
            },
        );
        if fault == Fault::Refused {
            drop(listener);
            return task();
        }
        std::thread::scope(|scope| {
            let service = scope.spawn(|| -> Result<()> {
                let connections = if document {
                    size.div_ceil(OBJECT as u64).div_ceil(lan::SLOTS as u64)
                } else {
                    1
                };
                for _ in 0..connections {
                    serve(listener.try_clone()?, &source, &alice, &office, fault)?;
                }
                Ok(())
            });
            let outcome = task();
            if let Err(failure) = service.join().unwrap() {
                println!("LAN server {}", failure.0);
            }
            outcome
        })
    };
    let full = segments::packet_length(OBJECT)? as u64;
    let total = (size / OBJECT as u64) * full
        + segments::packet_length((size % OBJECT as u64) as usize)? as u64;
    let mut verify = || peer.verify_attachment(&bob);
    let assert_bytes = |group: &str, result: Value, via: u64| {
        println!(
            "LAN {group} bytes={} GET={} peer={} ms={}",
            result["bytes"], result["originBytes"], result["peerBytes"], result["elapsedMs"]
        );
        assert_eq!(result["bytes"], size.to_string());
        assert_eq!(result["originBytes"], (total - via).to_string());
        assert_eq!(result["peerBytes"], via.to_string());
    };
    run(Fault::Clean, &mut || {
        b.step(&peer, &bob)?;
        Ok(Value::Null)
    })?;
    peer.sync_object(&blob)?;
    let initial = sink.status(true);
    println!(
        "LAN initial peer={} GET={} served={}",
        initial["peerBytes"],
        initial["originBytes"],
        origin.status(true)["servedBytes"]
    );
    let accepted = initial["peerBytes"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    if document {
        let received = initial["originBytes"]
            .as_str()
            .ok_or(BAD)?
            .parse::<u64>()
            .map_err(|_| BAD)?;
        assert!(accepted > 0 && received > 0 && accepted + received >= total);
        let fallback = run(Fault::Refused, &mut verify)?;
        assert_bytes("forced-origin", fallback, 0);
        let hit = run(Fault::Clean, &mut verify)?;
        let peer_bytes = hit["peerBytes"]
            .as_str()
            .ok_or(BAD)?
            .parse::<u64>()
            .map_err(|_| BAD)?;
        assert!(peer_bytes > 0 && peer_bytes < total);
        assert_bytes("warm", hit, peer_bytes);
        eprintln!(
            "S11L3 {}",
            json!({"document":size,"cacheHitBytes":peer_bytes,"forcedOriginBytes":total,"sha256":blob.sha256})
        );
        return Ok(());
    }
    assert!(accepted >= total);
    assert_eq!(origin.status(true)["servedBytes"], accepted.to_string());
    enabled(false)?;
    assert_bytes("disabled", verify()?, 0);
    enabled(true)?;
    origin.clear();
    assert_bytes("cold", run(Fault::Clean, &mut verify)?, 0);
    source.verify_attachment(&alice)?;
    assert_bytes("warm", run(Fault::Clean, &mut verify)?, total);
    assert_eq!(
        origin.status(true)["servedBytes"],
        (accepted + total).to_string()
    );
    for (name, fault, via) in [
        ("tampered", Fault::Corrupt, full),
        ("short", Fault::Short, full),
        ("slow", Fault::Slow, full),
        ("channel", Fault::WrongHead, 0),
        ("pin", Fault::WrongPin, 0),
        ("unreachable", Fault::Refused, 0),
    ] {
        assert_bytes(name, run(fault, &mut verify)?, via);
    }
    let before = sink.status(true);
    assert!(run(Fault::Revoked, &mut verify).is_err());
    assert_eq!(before["originBytes"], sink.status(true)["originBytes"]);
    office.revoked.store(false, Ordering::SeqCst);
    let old = source.bucket_mark(&a.keys)?;
    let live = alice.mode()?;
    lan::check_authority(&source, &a.keys, &alice, &peer, &bob, &live, old.hash)?;
    write(&source, &id()?, 0, "advance")?;
    a.step(&source, &alice)?;
    assert_eq!(verify(), Err(STALE));
    assert_eq!(before["originBytes"], sink.status(true)["originBytes"]);
    Ok(())
}
#[test]
#[ignore]
fn isolated_cache() -> Result<()> {
    let fixtures: Value =
        serde_json::from_str(&std::env::var("BUCKET_FIXTURES").map_err(|_| BAD)?)?;
    let mut strong = 0;
    for fixture in fixtures.as_array().ok_or(BAD)? {
        if fixture["weak"] == true {
            continue;
        }
        let mut location = fixture["location"].clone();
        location["prefix"] = json!(format!("probe/{}", opaque()?));
        println!("LAN begin {}", text(&location, "kind"));
        let endpoint = Endpoint::new(&location, &fixture["credentials"])?;
        if location["kind"] == "s3" {
            endpoint.create_test_bucket()?;
            println!("LAN created");
        }
        verify_group(&endpoint, false)?;
        strong += 1;
    }
    assert_eq!(strong, 2);
    Ok(())
}

#[test]
#[ignore]
fn managed_document_bucket_cache_and_forced_origin() -> Result<()> {
    let store = local::Store::new()?;
    verify_group(&store.endpoint()?, true)
}
