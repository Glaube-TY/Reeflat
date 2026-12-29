use super::*;
use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::thread::JoinHandle;

pub(in crate::workspace::sync::bucket) struct Store {
    address: SocketAddr,
    worker: Option<JoinHandle<Result<()>>>,
    stopped: Arc<AtomicBool>,
    pub(super) audit: Arc<Audit>,
}

#[derive(Default)]
pub(super) struct Audit {
    pub(super) truncate: AtomicBool,
    pub(super) deletes: AtomicUsize,
}

impl Store {
    pub(in crate::workspace::sync::bucket) fn new() -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        let stopped = Arc::new(AtomicBool::new(false));
        let done = stopped.clone();
        let audit = Arc::new(Audit::default());
        let observed = audit.clone();
        let worker = std::thread::spawn(move || {
            let backing = tempfile::tempdir()?;
            let mut keys = BTreeMap::new();
            for stream in listener.incoming() {
                if done.load(Ordering::SeqCst) {
                    break;
                }
                exchange(stream?, backing.path(), &mut keys, &observed)?;
            }
            Ok(())
        });
        Ok(Self {
            address,
            worker: Some(worker),
            stopped,
            audit,
        })
    }

    pub(in crate::workspace::sync::bucket) fn endpoint(&self) -> Result<Endpoint> {
        Endpoint::new(
            &json!({"kind":"s3","endpoint":format!("http://{}",self.address),"prefix":"private","bucket":"sample","region":"test"}),
            &json!({"accessKeyId":"sample","secretAccessKey":"key"}),
        )
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(worker) = self.worker.take() {
            if let Ok(Err(error)) = worker.join() {
                eprintln!("loopback provider {}", error.0);
            }
        }
    }
}

fn exchange(
    mut socket: TcpStream,
    path: &Path,
    keys: &mut BTreeMap<String, String>,
    audit: &Audit,
) -> Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut input = BufReader::new(&mut socket);
    let mut lines = input.by_ref().lines();
    let first = lines.next().ok_or(BAD)??;
    let mut fields = first.split_whitespace();
    let method = fields.next().ok_or(BAD)?;
    let url = url::Url::parse(&format!("http://localhost{}", fields.next().ok_or(BAD)?))
        .map_err(|_| BAD)?;
    let mut headers = BTreeMap::new();
    for line in lines {
        let line = line?;
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').ok_or(BAD)?;
        headers.insert(name.to_lowercase(), value.trim().to_owned());
    }
    let size = headers
        .get("content-length")
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or_default();
    require(size <= MAX_PACKET, BAD)?;
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    let mut reply = Vec::new();
    let mut tag = String::new();
    if method == "DELETE" {
        audit.deletes.fetch_add(1, Ordering::SeqCst);
    }
    let status = if url.query().is_some() && audit.truncate.swap(false, Ordering::SeqCst) {
        reply = b"<ListBucketResult><Prefix>private/</Prefix><IsTruncated>true</IsTruncated><KeyCount>1</KeyCount><Contents><Key>private/head</Key></Contents></ListBucketResult>".to_vec();
        200
    } else if url.query().is_some() {
        let query: BTreeMap<_, _> = url.query_pairs().collect();
        let offset = query
            .get("continuation-token")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let count = (keys.len() - offset).min(64);
        let truncated = offset + count < keys.len();
        write!(
            reply,
            "<ListBucketResult><Prefix>private/</Prefix><KeyCount>{count}</KeyCount><IsTruncated>{truncated}</IsTruncated>"
        )?;
        if offset != 0 {
            write!(reply, "<ContinuationToken>{offset}</ContinuationToken>")?;
        }
        for name in keys.keys().skip(offset).take(count) {
            write!(reply, "<Contents><Key>private/{name}</Key></Contents>")?;
        }
        if truncated {
            write!(
                reply,
                "<NextContinuationToken>{}</NextContinuationToken>",
                offset + count
            )?;
        }
        write!(reply, "</ListBucketResult>")?;
        200
    } else {
        let key = url.path().strip_prefix("/sample/private/").ok_or(BAD)?;
        let file = path.join(digest(key));
        let current = keys.get(key);
        if headers
            .get("if-match")
            .is_some_and(|expected| current != Some(expected))
            || headers.contains_key("if-none-match") && current.is_some()
        {
            412
        } else {
            match method {
                "PUT" => {
                    tag = format!("\"{}\"", opaque()?);
                    fs::write(file, bytes)?;
                    keys.insert(key.into(), tag.clone());
                    201
                }
                "GET" if current.is_some() => {
                    tag = keys[key].clone();
                    reply = fs::read(file)?;
                    200
                }
                "DELETE" if current.is_some() => {
                    keys.remove(key);
                    fs::remove_file(file)?;
                    204
                }
                _ => 404,
            }
        }
    };
    write!(
        socket,
        "HTTP/1.1 {status} Reply\r\nConnection: close\r\nContent-Length: {}\r\n",
        reply.len()
    )?;
    if !tag.is_empty() {
        write!(socket, "ETag: {tag}\r\n")?;
    }
    socket.write_all(b"\r\n")?;
    socket.write_all(&reply)?;
    Ok(())
}

#[test]
#[ignore]
fn offline_130_generations_and_signed_writers() -> Result<()> {
    let provider = Store::new()?;
    let endpoint = provider.endpoint()?;
    let office = Office::new()?;
    let offline = office.session()?;
    let (_folder, protector, root) = create()?;
    let old = opaque()?;
    let latest = opaque()?;
    let mut initial = endpoint.host(&root, &offline, &old)?;
    let original = initial.keys.control(b"original")?;
    let original_head = initial.keys.header.clone();
    let mut keys = initial.keys.duplicate()?;
    let mode = offline.mode()?;
    let mut revision = root.bucket_mark(&keys)?.revision;
    let mut peak = 0;
    let alternating = [
        SyncKey::derive(&opaque()?, None)?,
        SyncKey::derive(&opaque()?, None)?,
    ];
    for number in 2..=130 {
        let folder = tempfile::tempdir()?;
        let device = id()?;
        let author = Root::open(
            &folder.path().join("peer"),
            Intent::Join {
                space: keys.space(),
                device: &device,
            },
            protector.clone(),
        )?;
        let account = office.session()?;
        account.bind(&author)?;
        let previous = endpoint.head()?.ok_or(MISSING)?;
        keys.advance(&endpoint)?;
        if number == 130 {
            keys.wrap(&latest)?;
        } else {
            keys.wrap_with(&alternating[number % 2])?;
        }
        assert_eq!(endpoint.head()?.ok_or(MISSING)?.tag, previous.tag);
        let bytes = encode(&Page::pending(Head::parse(&previous.body)?, &[])?)?;
        revision += 1;
        let front = Front {
            list_format: Some(LIST_FORMAT.into()),
            recycle_generation: Some(revision),
            mode: mode.clone(),
            revision,
            previous: digest(&previous.body),
            writers: BTreeMap::from([(device, next_tip(None, &bytes)?)]),
            page: keys.upload_as(&endpoint, &bytes, None, collection::batch_key(revision)?)?,
            ready: true,
            updated: utc()?,
            request: id()?,
        };
        let hash = digest(encode(&(&keys.header, &front))?);
        let (seal, deadline) = account.sign(&author, &mode, &hash)?;
        let head = keys.seal_head(&account, &author, front, seal)?;
        head.verify(&keys, &account, &mode, true, false)?;
        let packet = encode(&head)?;
        peak = peak.max(packet.len());
        require(Instant::now() < deadline, STALE)?;
        endpoint.put(HEAD, &previous.tag, &packet)?;
        assert_eq!(
            endpoint.put(HEAD, &previous.tag, &previous.body),
            Err(PRECONDITION)
        );
    }
    assert!(peak < 65536);
    assert!(keys.header.open(&old).is_err());
    assert!(initial.keys.read_control(&keys.control(b"new")?).is_err());
    assert_eq!(initial.step(&root, &offline), Err(UNLOCK_REQUIRED));
    assert!(root.unlock_bucket(&offline, &old).is_err());
    root.unlock_bucket(&offline, &latest)?;
    let (_, preview) = root.saved_bucket(&offline)?;
    assert_eq!(preview.keys.header.generation, 130);
    let mark = root.bucket_mark(&preview.keys)?;
    assert_eq!(mark.revision, revision);
    assert_eq!(mark.writers.len(), 1);
    let writers = root.inner.lock().unwrap().db[1].query_row(
        "SELECT count(*) FROM plugin_metadata WHERE plugin_key='platform' AND setting_key LIKE 'bucket-writer-tip:%'",
        [], |row| row.get::<_,u64>(0)
    )?;
    assert_eq!(writers, 130);
    let report = root.bucket_maintenance(&offline, false)?;
    assert_eq!(report["complete"], true);
    assert_eq!(report["candidates"], 0);
    keys.rewind(&endpoint, &original_head)?;
    assert_eq!(keys.read_control(&original)?, b"original");
    eprintln!(
        "S11L3 {}",
        json!({"generation":130,"activeTips":1,"writers":writers,"peakHead":peak,"casLost":129,"history":report})
    );
    Ok(())
}

#[test]
#[ignore]
fn strong_loopback_conditional_orphan_reclaim() -> Result<()> {
    let provider = Store::new()?;
    collect_losing_batch(&provider.endpoint()?, Some(&provider.audit))
}
