use super::*;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Handover {
    handover_id: String,
    source_epoch: String,
    target_hub_id: String,
    cut_digest: String,
}

impl Handover {
    pub(super) fn new(keys: &Keyring, hash: &str, operation: &str, target: &str) -> Result<Self> {
        require(
            is_id(operation) && hash_valid(hash) && !target.is_empty(),
            INVALID,
        )?;
        Ok(Self {
            handover_id: operation.into(),
            source_epoch: keys.epoch().into(),
            target_hub_id: target.into(),
            cut_digest: digest(encode(&(
                "sealed-bucket",
                keys.space(),
                keys.epoch(),
                keys.incarnation(),
                hash,
                operation,
                target,
            ))?),
        })
    }
    pub(super) fn verify(&self, keys: &Keyring, hash: &str) -> Result<()> {
        require(
            *self == Self::new(keys, hash, &self.handover_id, &self.target_hub_id)?,
            STALE,
        )
    }
    pub(super) fn authorize_retry(
        &self,
        root: &Root,
        account: &Account<'_>,
        mode: &Barrier,
    ) -> Result<()> {
        require(self.target_hub_id == account.installation, STALE)?;
        let permit = authority::Reader::admit(root, root, account, mode)?;
        require(account.mode()? == *mode, STALE)?;
        permit.check(&root.inner.lock().unwrap())
    }
}

impl Preview {
    pub(in crate::workspace) fn summary(&self) -> Value {
        json!({"space":self.space,"revision":self.revision,"updated":self.updated,"digest":self.hash})
    }
}

impl Root {
    pub(in crate::workspace) fn verify_bucket_secret(
        &self,
        binding: &Value,
        password: &str,
    ) -> Result<()> {
        let header: Header = serde_json::from_value(binding["header"].clone())?;
        let keys = header.open(password)?;
        require(
            keys.space() == self.generation().space_id && keys.epoch() == binding["epoch"],
            STALE,
        )
    }
    pub(in crate::workspace) fn stage_bucket(
        &self,
        endpoint: &Endpoint,
        account: &Account<'_>,
        password: &str,
        epoch: &str,
        through: Option<i64>,
    ) -> Result<Value> {
        require(!endpoint.inspect()?, CONFLICT)?;
        require(endpoint.probe()? == Grade::Strong, WEAK)?;
        require(!endpoint.inspect()?, CONFLICT)?;
        self.prepare_sync_identity()?;
        let mode = Barrier {
            generation: epoch.into(),
            baseline: digest(random::<32>()?),
            term: 0,
            member_gen: 0,
        };
        let keys = Keyring::create(
            password,
            &account.account,
            &self.generation().space_id,
            &mode,
        )?;
        let bucket = Bucket {
            endpoint,
            keys,
            paused: None,
        };
        let snapshot = through
            .map(|last| bucket.snapshot(self, last))
            .transpose()?;
        let cut = match &snapshot {
            Some(snapshot) => snapshot.digest()?,
            None => mode.baseline,
        };
        require(endpoint.head()?.is_none(), CONFLICT)?;
        Ok(json!({"digest":cut,"snapshot":snapshot,"binding":self.binding_for(&bucket,account)?}))
    }

    pub(in crate::workspace) fn activate_bucket(
        &self,
        account: &Account<'_>,
        password: &str,
        plan: &Value,
        generation: &str,
    ) -> Result<Value> {
        let mode = account.mode()?;
        require(
            mode.generation == generation && mode.baseline == plan["digest"],
            STALE,
        )?;
        let (endpoint, preview) = self.local_bucket(account, &plan["binding"])?;
        let mut keys = preview.keys.header.open(password)?;
        let epoch = keys.epoch().to_owned();
        let snapshot: Option<Snapshot> = serde_json::from_value(plan["snapshot"].clone())?;
        let ready = snapshot.is_some();
        if let Some(snapshot) = &snapshot {
            require(snapshot.digest()? == mode.baseline, STALE)?;
        }
        account.bind(self)?;
        if endpoint.head()?.is_none() {
            keys.bind_cut(password, &epoch, &mode)?;
            let bucket = Bucket {
                endpoint: &endpoint,
                keys,
                paused: None,
            };
            let page = Page {
                index: None,
                previous: None,
                batches: vec![],
                files: vec![],
                handover: None,
                snapshot,
            };
            require(
                bucket.publish(self, account, &mode, (&Mark::default(), None), page, ready)?,
                CONFLICT,
            )?;
        }
        let head = Head::parse(&endpoint.head()?.ok_or(DOWN)?.body)?;
        require(head.header.slot == preview.keys.header.slot, STALE)?;
        let keys = head.header.open(password)?;
        require(
            keys.space() == self.generation().space_id && keys.epoch() == epoch,
            STALE,
        )?;
        let verified = head.verify(&keys, account, &mode, false, false)?;
        require(
            (!ready || verified.front.ready) && account.mode()? == mode,
            STALE,
        )?;
        self.binding_for(
            &Bucket {
                endpoint: &endpoint,
                keys,
                paused: None,
            },
            account,
        )
    }

    fn validate_candidate(
        &self,
        endpoint: &Endpoint,
        preview: Preview,
        account: &Account<'_>,
    ) -> Result<()> {
        let (protector, folder) = {
            let stores = self.inner.lock().unwrap();
            (
                stores.secrets.clone(),
                stores.path.parent().ok_or(UNSAFE)?.to_path_buf(),
            )
        };
        let stage = Staging::new(&folder)?;
        require(endpoint.probe()? == Grade::Strong, WEAK)?;
        let candidate = Root::open(
            &stage.path,
            Intent::Join {
                space: &preview.space,
                device: &id()?,
            },
            protector,
        )?;
        let expected = preview.hash.clone();
        let bucket = endpoint.prepare_candidate(preview, account, &candidate)?;
        let mode = account.mode()?;
        let (mark, _) = bucket.pull_as(&candidate, self, account, &mode)?;
        require(
            mark.hash == expected && mark.handover.is_none() && mode == account.mode()?,
            STALE,
        )
    }

    pub(in crate::workspace) fn adopt_bucket(
        &self,
        endpoint: &Endpoint,
        account: &Account<'_>,
        password: &str,
        expected: &str,
        epoch: &str,
    ) -> Result<Value> {
        let preview = endpoint.preview(account, password)?;
        require(
            preview.hash == expected
                && preview.space == self.generation().space_id
                && (epoch.is_empty() || preview.keys.epoch() == epoch),
            STALE,
        )?;
        self.prepare_sync_identity()?;
        account.bind(self)?;
        self.validate_candidate(endpoint, preview, account)?;
        let preview = endpoint.preview(account, password)?;
        require(preview.hash == expected, STALE)?;
        self.binding_for(
            &Bucket {
                endpoint,
                keys: preview.keys,
                paused: None,
            },
            account,
        )
    }

    pub(in crate::workspace) fn stage_return(
        &self,
        account: &Account<'_>,
        password: &str,
        operation: &str,
    ) -> Result<Value> {
        let (endpoint, preview) = self.saved_bucket(account)?;
        let bucket = Bucket {
            endpoint: &endpoint,
            keys: preview.keys,
            paused: None,
        };
        let (mark, _) = bucket.pull(self, account, &account.mode()?)?;
        require(mark.ready && mark.handover.is_none(), STALE)?;
        let accepted = endpoint.preview(account, password)?;
        require(accepted.hash == mark.hash, STALE)?;
        self.validate_candidate(&endpoint, accepted, account)?;
        Ok(json!(Handover::new(
            &bucket.keys,
            &mark.hash,
            operation,
            &account.installation
        )?))
    }

    pub(in crate::workspace) fn seal_return(
        &self,
        account: &Account<'_>,
        plan: &Value,
        password: &str,
    ) -> Result<()> {
        let cut: Handover = serde_json::from_value(plan.clone())?;
        let (endpoint, preview) = self.saved_bucket(account)?;
        let bucket = Bucket {
            endpoint: &endpoint,
            keys: preview.keys.header.open(password)?,
            paused: None,
        };
        let mode = account.mode()?;
        let (mark, current) = bucket.pull(self, account, &mode)?;
        require(cut.target_hub_id == account.installation, STALE)?;
        if mark.handover.is_none() {
            cut.verify(&bucket.keys, &mark.hash)?;
            let page = Page {
                index: None,
                previous: Some(Head::parse(&current.body)?),
                snapshot: None,
                handover: Some(cut.clone()),
                batches: vec![],
                files: vec![],
            };
            require(
                bucket.publish(
                    self,
                    account,
                    &mode,
                    (&mark, Some(&current.tag)),
                    page,
                    true,
                )?,
                CONFLICT,
            )?;
        }
        require(
            bucket.pull(self, account, &mode)?.0.handover.as_ref() == Some(&cut),
            STALE,
        )?;
        if mark.handover.is_some() {
            cut.authorize_retry(self, account, &mode)?;
        }
        Ok(())
    }
    pub(in crate::workspace) fn superseded_return(
        &self,
        account: &Account<'_>,
        plan: &Value,
    ) -> Result<bool> {
        let cut: Handover = serde_json::from_value(plan.clone())?;
        let (endpoint, preview) = self.saved_bucket(account)?;
        let bucket = Bucket {
            endpoint: &endpoint,
            keys: preview.keys,
            paused: None,
        };
        let (mark, _) = bucket.pull(self, account, &account.mode()?)?;
        Ok(mark.handover.is_none() && cut.verify(&bucket.keys, &mark.hash) == Err(STALE))
    }
    pub(in crate::workspace) fn bucket_revision(
        &self,
        account: &Account<'_>,
        binding: &Value,
        check_location: bool,
    ) -> Result<u64> {
        let (endpoint, preview) = self.local_bucket(account, binding)?;
        if check_location {
            endpoint.head()?.ok_or(DOWN)?;
        }
        Ok(preview.revision)
    }
}
