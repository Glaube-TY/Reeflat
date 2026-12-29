use super::*;
use std::io::Write;

pub(super) const QUOTA: Error = Error("market_package_quota");
pub(super) const MARKET_BYTES: u64 = Package::MARKET_LIMIT;
const TTL: Duration = Duration::from_secs(300);
const SPACE: Error = Error("insufficient_space");

#[derive(PartialEq, Eq)]
struct Stamp {
    identity: Identity,
    length: u64,
    modified: SystemTime,
}
fn stamp(path: &Path) -> Result<Stamp> {
    let file = open_file(path)?;
    let meta = file.metadata()?;
    Ok(Stamp {
        identity: identity(&file)?,
        length: meta.len(),
        modified: meta.modified()?,
    })
}

pub(super) struct Incoming {
    directory: Staging,
    stamp: Stamp,
    hash: String,
    generation: String,
}
pub(in crate::workspace::catalog) struct Verified {
    pub(in crate::workspace::catalog) package: Arc<Package>,
    source: Incoming,
}
enum Step {
    Uploaded(Incoming),
    Inspected(Verified, Value),
}
struct Ticket {
    issued: Instant,
    client: String,
    step: Step,
}
struct Indexed {
    stamp: Stamp,
    package: Arc<Package>,
    installation: String,
}
#[derive(Default)]
pub(in crate::workspace::catalog) struct Archives {
    tickets: Mutex<BTreeMap<String, Ticket>>,
    indexes: Mutex<BTreeMap<(String, String), Indexed>>,
    pub(super) waiting: Mutex<BTreeMap<String, String>>,
    pub(super) resumes: Mutex<BTreeMap<String, selection::Partial>>,
}
impl Archives {
    pub(in crate::workspace::catalog) fn expire(&self) {
        if let Ok(mut tickets) = self.tickets.try_lock() {
            tickets.retain(|_, entry| entry.issued.elapsed() < TTL);
        }
    }
    pub(in crate::workspace::catalog) fn release_client(&self, client: &str) {
        self.tickets
            .lock()
            .unwrap()
            .retain(|_, entry| entry.client != client);
    }
    fn issue(&self, client: &str, step: Step) -> Result<String> {
        self.expire();
        let mut tickets = self.tickets.lock().unwrap();
        require(tickets.len() < 16, BUSY)?;
        let ticket = id()?;
        tickets.insert(
            ticket.clone(),
            Ticket {
                issued: Instant::now(),
                client: client.into(),
                step,
            },
        );
        Ok(ticket)
    }
    fn take(&self, ticket: &str, client: &str) -> Result<Step> {
        let mut tickets = self.tickets.lock().unwrap();
        let entry = tickets.get(ticket).ok_or(DENIED)?;
        require(
            entry.client == client && entry.issued.elapsed() < TTL,
            DENIED,
        )?;
        Ok(tickets.remove(ticket).ok_or(DENIED)?.step)
    }
}

impl Incoming {
    pub(super) fn hash(&self) -> &str {
        &self.hash
    }
    pub(super) fn rebuilt(directory: Staging, generation: String, hash: &str) -> Result<Self> {
        let stamp = stamp(&directory.path.join("archive"))?;
        Ok(Self {
            directory,
            stamp,
            generation,
            hash: hash.into(),
        })
    }
    fn path(&self) -> PathBuf {
        self.directory.path.join("archive")
    }
    pub(super) fn verify(self, host: &Host, market: bool) -> Result<Verified> {
        let path = self.path();
        require(stamp(&path)? == self.stamp, CHANGED)?;
        let package = Arc::new(Package::open(&path, market)?);
        require(
            package.digest == self.hash && package.len() == self.stamp.length,
            CHANGED,
        )?;
        let result = Verified {
            package,
            source: self,
        };
        result.check(host)?;
        Ok(result)
    }
}
impl Verified {
    pub(super) fn check(&self, host: &Host) -> Result<()> {
        require(
            !host.closed.load(Ordering::Acquire)
                && host.root.ready_generation()?.generation == self.source.generation
                && stamp(&self.source.path())? == self.source.stamp,
            CHANGED,
        )
    }
}
impl Host {
    #[cfg(test)]
    pub(in crate::workspace::catalog) fn fixture_package(&self, bytes: &[u8]) -> Result<Verified> {
        self.incoming(None, bytes, false)?.verify(self, false)
    }
    pub(super) fn extension_folder(&self) -> Result<(PathBuf, String)> {
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        require(
            !stores.offline && !self.closed.load(Ordering::Acquire),
            DENIED,
        )?;
        Ok((
            stores.path.join("files/.platform"),
            stores.g.generation.clone(),
        ))
    }
    pub(super) fn incoming(
        &self,
        length: Option<u64>,
        mut source: impl Read,
        market: bool,
    ) -> Result<Incoming> {
        let (folder, generation) = self.extension_folder()?;
        let quota = if market {
            MARKET_BYTES
        } else {
            i64::MAX as u64
        };
        let limit = if market { QUOTA } else { SPACE };
        require(length.is_none_or(|n| n <= quota), limit)?;
        let directory = Staging::new(&folder)?;
        let path = directory.path.join("archive");
        let mut file = File::create_new(&path)?;
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buffer = vec![0; 256 << 10];
        let mut size = 0u64;
        let mut budget = 0;
        loop {
            if size >= budget {
                let free = snapshots::available(&folder)?.1.saturating_sub(16 << 20);
                require(length.unwrap_or(size).saturating_sub(size) <= free, SPACE)?;
                budget = size.saturating_add(free.min(16 << 20));
            }
            let n = source.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            let next = size.checked_add(n as u64).ok_or(limit)?;
            require(next <= quota, limit)?;
            require(
                length.is_none_or(|len| next <= len) && !self.closed.load(Ordering::Acquire),
                CHANGED,
            )?;
            if next > budget {
                require(
                    snapshots::available(&folder)?.1 >= (16 << 20) + n as u64,
                    SPACE,
                )?;
            }
            hash.update(&buffer[..n]);
            file.write_all(&buffer[..n])?;
            size = next;
        }
        require(size > 0 && length.is_none_or(|n| n == size), CHANGED)?;
        file.sync_all()?;
        drop(file);
        let stamp = stamp(&path)?;
        require(
            stamp.length == size && self.root.ready_generation()?.generation == generation,
            CHANGED,
        )?;
        Ok(Incoming {
            directory,
            stamp,
            hash: attachments::hex_digest(hash),
            generation,
        })
    }
    pub fn stage_extension(
        &self,
        client: &str,
        length: Option<u64>,
        source: impl Read,
    ) -> Result<Value> {
        require(
            (self.options.backend == "docker") != client.is_empty(),
            DENIED,
        )?;
        let incoming = self.incoming(length, source, false)?;
        Ok(json!({"ticket":self.archives.issue(client,Step::Uploaded(incoming))?}))
    }
    pub(super) fn install_package(
        self: &Arc<Self>,
        ctx: &Context,
        v: &Value,
        inspect: bool,
    ) -> Result<Value> {
        require(allowed(ctx, self.options.backend == "docker", true), DENIED)?;
        let client = ctx.view_client.as_deref().unwrap_or_default();
        require(
            is_id(string(v, "ticket")) && matches!(string(v, "kind"), "" | "plugin" | "theme"),
            INVALID,
        )?;
        if inspect {
            require(shape(v, "ticket", "kind"), INVALID)?;
            let Step::Uploaded(upload) = self.archives.take(string(v, "ticket"), client)? else {
                return Err(DENIED);
            };
            let verified = upload.verify(self, false)?;
            let mut result = self.apply_package(&verified, ctx, v, true, Source::Local)?;
            let key = verified.package.key();
            let prior = self.previous(key).unwrap_or_default();
            require(prior["revision"] == result["expectedRevision"], CONFLICT)?;
            result["ticket"] = json!(
                self.archives
                    .issue(client, Step::Inspected(verified, prior))?
            );
            return Ok(result);
        }
        require(
            shape(v, "ticket context key", "kind expectedRevision enable")
                && v.get("enable").is_none_or(Value::is_boolean)
                && v["context"] == self.context
                && plugin_key(string(v, "key")),
            INVALID,
        )?;
        let Step::Inspected(verified, prior) = self.archives.take(string(v, "ticket"), client)?
        else {
            return Err(DENIED);
        };
        require(
            verified.package.key() == string(v, "key")
                && self.previous(verified.package.key()).unwrap_or_default() == prior
                && prior["revision"] == v["expectedRevision"],
            CONFLICT,
        )?;
        verified.check(self)?;
        self.apply_package(&verified, ctx, v, false, Source::Local)
    }
    fn indexed(&self, record: &Value, path: &Path) -> Result<Option<Arc<Package>>> {
        let key = string(&record["descriptor"], "key");
        let current = stamp(path)?;
        let indexes = self.archives.indexes.lock().unwrap();
        Ok(indexes
            .get(&(key.to_owned(), string(record, "digest").to_owned()))
            .filter(|index| {
                index.installation == record["installationId"]
                    && index.package.digest == record["digest"]
                    && index.stamp == current
            })
            .map(|index| index.package.clone()))
    }
    pub(super) fn archive_current(&self, record: &Value) -> bool {
        self.archive(&record["descriptor"], string(record, "digest"))
            .and_then(|path| self.indexed(record, &path))
            .is_ok_and(|p| p.is_some())
    }
    pub(super) fn indexed_package(&self, record: &Value) -> Result<Arc<Package>> {
        require(record["installed"] == true, DENIED)?;
        let path = self.archive(&record["descriptor"], string(record, "digest"))?;
        if let Some(p) = self.indexed(record, &path)? {
            return Ok(p);
        }
        let before = stamp(&path)?;
        let package = Arc::new(Package::open(&path, record["origin"] == "marketplace")?);
        require(
            package.digest == record["digest"]
                && package.manifest == record["descriptor"]
                && stamp(&path)? == before,
            CHANGED,
        )?;
        self.remember(package.clone(), record, before);
        Ok(package)
    }
    fn remember(&self, package: Arc<Package>, record: &Value, stamp: Stamp) {
        self.archives.indexes.lock().unwrap().insert(
            (package.key().into(), package.digest.clone()),
            Indexed {
                package,
                stamp,
                installation: string(record, "installationId").into(),
            },
        );
    }
    pub(super) fn persist_package(&self, verified: &Verified, record: &Value) -> Result<()> {
        verified.check(self)?;
        let package = &verified.package;
        let path = self.archive(&package.manifest, &package.digest)?;
        let parent = path.parent().ok_or(BAD)?;
        backup::ensure_dir(parent)?;
        let pin = Pin::new(parent)?;
        if present(&path)? {
            open_file(&path)?;
        }
        fs::rename(verified.source.path(), &path)?;
        pin.sync()?;
        let current = stamp(&path)?;
        require(current == verified.source.stamp, CHANGED)?;
        package.set_cache_dir(parent);
        self.remember(package.clone(), record, current);
        Ok(())
    }
    pub(super) fn release_archive(&self, previous: &Value, next: &Value) -> Result<()> {
        if previous["source"] != "user"
            || previous["installed"] != true
            || next["installed"] == true && next["digest"] == previous["digest"]
        {
            return Ok(());
        }
        let key = string(&previous["descriptor"], "key");
        let hash = string(previous, "digest");
        self.archives
            .indexes
            .lock()
            .unwrap()
            .remove(&(key.to_owned(), hash.to_owned()));
        let path = self.archive(&previous["descriptor"], hash)?;
        let stores = self.root.inner.lock().unwrap();
        let used:bool=stores.db[0].query_row("SELECT EXISTS(SELECT 1 FROM app_settings WHERE setting_key=? AND json_extract(value_json,'$.installed')=1 AND json_extract(value_json,'$.digest')=?)",params![format!("plugin-installation:{key}"),hash],|r|r.get(0))?;
        if !used && present(&path)? {
            open_file(&path)?;
            fs::remove_file(&path)?;
        }
        Ok(())
    }
}

#[test]
fn upload_tickets_are_scoped_and_expire() -> Result<()> {
    crate::workspace::catalog::tests::resilience::with_extensions(|host, _| {
        let offer = || {
            host.archives.issue(
                "owner",
                Step::Uploaded(host.incoming(Some(5), &b"proof"[..], false)?),
            )
        };
        let first = offer()?;
        assert!(matches!(host.archives.take(&first, "other"), Err(DENIED)));
        host.archives.release_client("other");
        let Step::Uploaded(file) = host.archives.take(&first, "owner")? else {
            panic!()
        };
        assert!(matches!(host.archives.take(&first, "owner"), Err(DENIED)));
        fs::write(file.path(), b"changed")?;
        assert!(matches!(file.verify(host, false), Err(CHANGED)));
        let second = offer()?;
        host.archives
            .tickets
            .lock()
            .unwrap()
            .get_mut(&second)
            .unwrap()
            .issued -= TTL;
        assert!(matches!(host.archives.take(&second, "owner"), Err(DENIED)));
        host.archives.expire();
        assert!(host.archives.tickets.lock().unwrap().is_empty());
        let last = offer()?;
        host.close_view_client("owner");
        assert!(matches!(host.archives.take(&last, "owner"), Err(DENIED)));
        assert!(matches!(
            host.incoming(Some(6), &b"proof"[..], false),
            Err(CHANGED)
        ));
        assert!(matches!(
            host.incoming(Some(MARKET_BYTES + 1), &b""[..], true),
            Err(QUOTA)
        ));
        Ok(())
    })
}
