use super::*;
use zeroize::Zeroizing;

fn slot(g: &Generation, account: &Account<'_>, target: &str) -> Result<String> {
    Ok(digest(encode(&(
        "bucket-v1",
        &account.account,
        &g.space_id,
        &g.device_id,
        target,
    ))?))
}
fn writer_key(keys: &Keyring, writer: &str) -> String {
    format!("bucket-writer-tip:{}:{writer}", keys.incarnation())
}
fn mark_key(epoch: &str) -> String {
    format!("bucket-mark:{epoch}")
}
fn load(db: &Connection, epoch: &str) -> Result<Mark> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?",
            [mark_key(epoch)],
            |row| row.get(0),
        )
        .optional()?;
    raw.map(|v| serde_json::from_str(&v).map_err(Error::from))
        .unwrap_or(Ok(Mark::default()))
}
fn current_mark(db: &Connection, keys: &Keyring) -> Result<Mark> {
    let mark = load(db, keys.epoch())?;
    if mark.incarnation == keys.incarnation() {
        Ok(mark)
    } else {
        Ok(Mark::default())
    }
}
impl Root {
    pub(in crate::workspace) fn synchronize_bucket(&self, account: &Account<'_>) -> Result<bool> {
        let (endpoint, preview) = self.saved_bucket(account)?;
        Bucket {
            endpoint: &endpoint,
            keys: preview.keys,
            paused: None,
        }
        .step(self, account)
    }
    pub(super) fn writer_tip(
        &self,
        keys: &Keyring,
        mark: &Mark,
        writer: &str,
    ) -> Result<Option<Tip>> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        let db = &stores.db[1];
        require(current_mark(db, keys)?.hash == mark.hash, CONFLICT)?;
        let raw: Option<String> = db
            .query_row(
                "SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key=?",
                [writer_key(keys, writer)],
                |row| row.get(0),
            )
            .optional()?;
        raw.map(|v| serde_json::from_str(&v).map_err(Error::from))
            .transpose()
    }
    pub(super) fn bucket_available(&self) -> Result<()> {
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        stores.refresh_publication()?;
        require(!stores.publication_configured && !stores.offline, CONFLICT)
    }
    pub(super) fn bucket_binding(&self) -> Result<Value> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        let binding = stores.publication_binding()?.ok_or(STALE)?;
        require(binding["role"] == "bucket", CONFLICT)?;
        Ok(binding)
    }
    pub(super) fn check_bucket(&self, keys: &Keyring, account: &Account<'_>) -> Result<()> {
        let binding = self.bucket_binding()?;
        require(binding["revoked"] != true, REVOKED)?;
        require(
            binding["paused"] != true
                && binding["epoch"] == keys.epoch()
                && binding["slot"] == slot(&self.generation(), account, &keys.header.slot)?,
            STALE,
        )
    }
    pub(super) fn binding_for(&self, bucket: &Bucket<'_>, account: &Account<'_>) -> Result<Value> {
        let signing = self.signing_identity()?;
        let keys = &bucket.keys;
        let generation = self.generation();
        let scope = slot(&generation, account, &keys.header.slot)?;
        let protector = self.inner.lock().unwrap().secrets.clone();
        let mut material = Zeroizing::new(Vec::new());
        let credentials = &bucket.endpoint.settings;
        material.extend((credentials.len() as u64).to_be_bytes());
        material.extend(credentials.iter());
        material.extend(signing.as_bytes());
        material.extend(keys.unlock_material()?.iter());
        let protected = protector.protect(&scope, &material)?;
        let location: (Value, Value) = serde_json::from_slice(credentials)?;
        Ok(
            json!({"accountId":account.account,"slot":scope,"epoch":keys.epoch(),"memberGeneration":keys.epoch(),"role":"bucket","phase":"ready","protected":B64.encode(protected),"header":keys.header,"paused":false,"revoked":false,"kind":location.0["kind"],"generation":keys.header.generation,"incarnation":keys.incarnation()}),
        )
    }
    pub(super) fn connect_bucket(&self, bucket: &Bucket<'_>, account: &Account<'_>) -> Result<()> {
        let binding = self.binding_for(bucket, account)?;
        let generation = self.generation();
        let keys = &bucket.keys;
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        stores.refresh_publication()?;
        require(
            !stores.publication_configured
                && stores.g == generation
                && stores.g.space_id == keys.space()
                && !stores.offline,
            CONFLICT,
        )?;
        stores.db[0].execute(
            "INSERT INTO app_settings VALUES(?,?,?,?)",
            params![
                format!("device:{}", stores.g.device_id),
                "bucket-binding",
                canonical(&binding)?,
                now()
            ],
        )?;
        stores.refresh_publication()?;
        drop(stores);
        self.sync_settings_changed();
        Ok(())
    }
    pub(super) fn pause_bucket(
        &self,
        keys: &Keyring,
        error: Error,
        fork: Option<&Head>,
    ) -> Result<()> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        let mut binding = stores.publication_binding()?.ok_or(STALE)?;
        require(
            binding["role"] == "bucket" && binding["epoch"] == keys.epoch(),
            STALE,
        )?;
        if let Some(branch) = fork {
            binding["fork"] = json!(branch);
        }
        binding["paused"] = json!(true);
        binding["revoked"] = json!(error == REVOKED || binding["revoked"] == true);
        binding["reason"] = json!(error.0);
        stores.db[0].execute(
            "UPDATE app_settings SET value_json=? WHERE scope=? AND setting_key='bucket-binding'",
            params![
                canonical(&binding)?,
                format!("device:{}", stores.g.device_id)
            ],
        )?;
        drop(stores);
        self.sync_settings_changed();
        Ok(())
    }
    pub(super) fn bucket_mark(&self, keys: &Keyring) -> Result<Mark> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        current_mark(&stores.db[1], keys)
    }
    pub fn saved_bucket(&self, account: &Account<'_>) -> Result<(Endpoint, Preview)> {
        let binding = self.bucket_binding()?;
        require(binding["revoked"] != true, REVOKED)?;
        require(binding["paused"] != true, STALE)?;
        self.local_bucket(account, &binding)
    }
    pub(super) fn local_bucket(
        &self,
        account: &Account<'_>,
        binding: &Value,
    ) -> Result<(Endpoint, Preview)> {
        require(binding["revoked"] != true, REVOKED)?;
        let header: Header = serde_json::from_value(binding["header"].clone())?;
        let scope = slot(&self.generation(), account, &header.slot)?;
        require(binding["slot"] == scope, DENY)?;
        let secrets = self.inner.lock().unwrap().secrets.clone();
        let bytes = Zeroizing::new(secrets.unprotect(
            &scope,
            &B64.decode(text(binding, "protected")).map_err(|_| DENY)?,
        )?);
        let size = usize::try_from(u64::from_be_bytes(
            bytes.get(..8).ok_or(BAD)?.try_into().map_err(|_| BAD)?,
        ))
        .map_err(|_| LIMIT)?;
        let (settings, material) = bytes[8..].split_at_checked(size).ok_or(BAD)?;
        let (seed, material) = material.split_at_checked(32).ok_or(DENY)?;
        let signer = SigningKey::from_bytes(seed.try_into().map_err(|_| DENY)?);
        require(
            signer.verifying_key() == self.signing_identity()?.verifying_key(),
            DENY,
        )?;
        let (location, credentials): (Value, Value) = serde_json::from_slice(settings)?;
        let endpoint = Endpoint::new(&location, &credentials)?;
        let keys = Keyring::restore(header, material)?;
        require(keys.epoch() == binding["epoch"], STALE)?;
        let mark = self.bucket_mark(&keys)?;
        Ok((
            endpoint,
            Preview {
                space: keys.space().into(),
                updated: String::new(),
                revision: mark.revision,
                keys,
                hash: mark.hash,
            },
        ))
    }
    fn apply_bucket_page(
        &self,
        keys: &Keyring,
        prior: &Mark,
        mark: &Mark,
        batches: &[Batch],
        public: &[u8],
        permit: &mut authority::Reader<'_>,
    ) -> Result<()> {
        let epoch = keys.epoch();
        let cursor = self.drain_history(epoch)?;
        permit.renew(self)?;
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        permit.check(&stores)?;
        Self::history_drained(&stores, cursor)?;
        let binding = stores.publication_binding()?.ok_or(STALE)?;
        require(
            !stores.offline
                && binding["role"] == "bucket"
                && binding["epoch"] == epoch
                && binding["incarnation"] == keys.incarnation()
                && binding["paused"] != true,
            STALE,
        )?;
        let path = stores.path.clone();
        let db = stores.db[1].transaction()?;
        require(current_mark(&db, keys)?.hash == prior.hash, CONFLICT)?;
        let mut events = vec![];
        for batch in batches {
            events.extend(engine::accept_bucket_batch(
                &db,
                &path,
                keys.space(),
                epoch,
                batch,
                public,
            )?);
        }
        let (writer, tip) = mark.writers.first_key_value().ok_or(FORK)?;
        db.execute(
            "INSERT OR REPLACE INTO plugin_metadata VALUES('platform',?,?)",
            params![writer_key(keys, writer), serde_json::to_string(tip)?],
        )?;
        db.execute(
            "INSERT OR REPLACE INTO plugin_metadata VALUES('platform',?,?)",
            params![mark_key(epoch), serde_json::to_string(mark)?],
        )?;
        permit.valid()?;
        db.commit()?;
        stores.changed();
        drop(stores);
        self.committed(&events);
        Ok(())
    }
}
impl<'a> Bucket<'a> {
    pub fn resume(
        endpoint: &'a Endpoint,
        preview: Preview,
        root: &Root,
        account: &Account<'_>,
    ) -> Result<Self> {
        root.check_bucket(&preview.keys, account)?;
        let (stored, saved) = root.saved_bucket(account)?;
        require(
            saved.keys.header == preview.keys.header && stored.settings == endpoint.settings,
            DENY,
        )?;
        require(endpoint.probe()? == Grade::Strong, WEAK)?;
        Ok(Self {
            endpoint,
            keys: preview.keys,
            paused: None,
        })
    }
    pub(super) fn pull(
        &self,
        root: &Root,
        account: &Account<'_>,
        live: &Barrier,
    ) -> Result<(Mark, storage::Response)> {
        self.pull_as(root, root, account, live)
    }
    pub(super) fn pull_as(
        &self,
        root: &Root,
        principal: &Root,
        account: &Account<'_>,
        live: &Barrier,
    ) -> Result<(Mark, storage::Response)> {
        let mut mark = root.bucket_mark(&self.keys)?;
        let current = self.endpoint.head()?.ok_or(STALE)?;
        require(
            live.term >= mark.term && live.member_gen >= mark.members,
            STALE,
        )?;
        if digest(&current.body) == mark.hash {
            return Ok((mark, current));
        }
        self.keys.matches(&account.account, live)?;
        root.check_bucket(&self.keys, account)?;
        let mut permit = authority::Reader::admit(root, principal, account, live)?;
        let mut head = Head::parse(&current.body)?;
        if head.header != self.keys.header {
            head.check_rotation(&self.keys, account, live, &mark)?;
            return Err(UNLOCK_REQUIRED);
        }
        let base = root.inner.lock().unwrap().path.clone();
        let spool = Staging::new(&base.join("files/.platform/transfers"))?;
        let mut next = None;
        let mut count = 0u64;
        let mut barrier = live.clone();
        let mut reader = self.keys.duplicate()?;
        loop {
            reader.rewind(self.endpoint, &head.header)?;
            let verified = head.verify(&reader, account, &barrier, false, count > 0)?;
            barrier = verified.front.mode.clone();
            let front = &verified.front;
            if let Some((number, hash)) = next {
                require(verified.hash == hash && front.revision == number, STALE)?;
            }
            if front.revision <= mark.revision {
                if front.revision == mark.revision && front.writers != mark.writers {
                    root.pause_bucket(&self.keys, FORK, Some(&head))?;
                    return Err(FORK);
                }
                return Err(STALE);
            }
            let bytes = reader.download(self.endpoint, &front.page, None)?;
            let page: Page = serde_json::from_slice(&bytes)?;
            let sealed = self.keys.control(&bytes)?;
            let directory = self.keys.control(&reader.unlock_material()?)?;
            fs::write(
                spool.path.join(format!("{count}")),
                encode(&(head, sealed, directory))?,
            )?;
            count += 1;
            if front.revision == mark.revision + 1 {
                require(
                    front.previous == mark.hash
                        && page
                            .previous
                            .as_ref()
                            .map(|v| encode(v).map(digest))
                            .transpose()?
                            .unwrap_or_default()
                            == mark.hash,
                    STALE,
                )?;
                break;
            }
            next = Some((front.revision - 1, front.previous.clone()));
            let previous = page.previous.ok_or(STALE)?;
            require(
                previous.header.generation <= reader.header.generation
                    && reader.header.generation - previous.header.generation <= 1,
                STALE,
            )?;
            head = previous;
        }
        require(account.mode()? == *live, STALE)?;
        let mut download = lan::Download::new(
            root,
            &self.keys,
            account,
            live,
            digest(&current.body),
            std::ptr::eq(root, principal),
        )?;
        for index in (0..count).rev() {
            let (head, sealed, directory): (Head, String, String) =
                serde_json::from_slice(&fs::read(spool.path.join(index.to_string()))?)?;
            let material = Zeroizing::new(self.keys.read_control(&directory)?);
            let reader = Keyring::restore(head.header.clone(), &material)?;
            let verified = head.verify(&reader, account, live, false, index > 0)?;
            let bytes = self.keys.read_control(&sealed)?;
            let page: Page = serde_json::from_slice(&bytes)?;
            let front = &verified.front;
            let tip = next_tip(
                root.writer_tip(&self.keys, &mark, &verified.writer)?
                    .as_ref(),
                &bytes,
            )?;
            let writers = BTreeMap::from([(verified.writer.clone(), tip)]);
            if front.writers != writers {
                root.pause_bucket(&self.keys, FORK, Some(&head))?;
                return Err(FORK);
            }
            require(
                front.previous == mark.hash
                    && front.revision == mark.revision + 1
                    && (!mark.ready || front.ready),
                STALE,
            )?;
            require(mark.handover.is_none(), STALE)?;
            require(!mark.fenced || front.recycle_generation.is_some(), STALE)?;
            let owner = front.recycle_generation.map(|_| front.page.key.as_str());
            if page.index.is_some() {
                require(
                    owner.is_some()
                        && page.files.is_empty()
                        && page.handover.is_none()
                        && page.snapshot.is_none(),
                    INTEGRITY,
                )?;
            }
            if let Some(cut) = &page.handover {
                require(
                    index == 0
                        && mark.ready
                        && front.ready
                        && page.snapshot.is_none()
                        && page.batches.is_empty()
                        && page.files.is_empty(),
                    STALE,
                )?;
                cut.verify(&reader, &mark.hash)?;
            }
            if let Some(snapshot) = &page.snapshot {
                require(
                    mark.revision == 0
                        && front.revision == 1
                        && front.ready
                        && page.previous.is_none()
                        && page.batches.is_empty()
                        && page.files.is_empty()
                        && snapshot.digest()? == live.baseline,
                    STALE,
                )?;
                Bucket {
                    keys: reader.duplicate()?,
                    endpoint: self.endpoint,
                    paused: None,
                }
                .restore_snapshot(root, snapshot, &mut permit, &mut download)?;
            }
            require(page.batches.len() <= 16, LIMIT)?;
            for batch in &page.batches {
                require(
                    batch.epoch == self.keys.epoch() && batch.units.len() == 1,
                    INTEGRITY,
                )?;
                for unit in &batch.units {
                    require(
                        unit.transaction.request_id == batch.request_id
                            && unit.transaction.writer_id == verified.writer,
                        DENY,
                    )?;
                    unit.verify(self.keys.space(), self.keys.epoch(), &verified.public)?;
                }
            }
            let mut expected = blobs(&page.batches)?;
            if page.index.is_some() {
                Bucket {
                    keys: reader.duplicate()?,
                    endpoint: self.endpoint,
                    paused: None,
                }
                .receive_parts(
                    root,
                    &spool,
                    expected.values(),
                    page.index.clone(),
                    owner,
                    &mut download,
                )?;
                expected.clear();
            }
            for map in &page.files {
                for part in &map.parts {
                    collection::member(part, owner)?;
                }
                require(
                    expected.remove(&map.blob().sha256).as_ref() == Some(map.blob()),
                    INTEGRITY,
                )?;
                reader.receive(self.endpoint, map, root, &mut download)?;
            }
            require(expected.is_empty(), MISSING)?;
            for unit in page.batches.iter().flat_map(|batch| &batch.units) {
                engine::managed::references::preflight(&base, unit)?;
            }
            let updated = Mark {
                fenced: front.recycle_generation.is_some(),
                handover: page.handover,
                hash: verified.hash,
                revision: front.revision,
                writers,
                term: live.term,
                members: live.member_gen,
                incarnation: self.keys.incarnation().into(),
                ready: front.ready,
            };
            root.apply_bucket_page(
                &self.keys,
                &mark,
                &updated,
                &page.batches,
                &verified.public,
                &mut permit,
            )?;
            mark = updated
        }
        Ok((mark, current))
    }
}
