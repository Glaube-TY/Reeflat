use super::*;
use crate::workspace::catalog::synchronization::mode::empty;

impl Host {
    pub(in crate::workspace::catalog) fn adopt_blank_bucket(
        &self,
        ctx: &Context,
        endpoint: &sync::bucket::Endpoint,
        account: &sync::bucket::Account<'_>,
        password: &str,
        expected: &str,
    ) -> Result<()> {
        let access = self.sync_access().map_err(failure)?;
        let client = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let vault = &client.vault;
        let revision = self.hub_revision.load(Ordering::Acquire);
        require(
            access.account_id == account.account && vault.installation == account.installation,
            DENIED,
        )?;
        let (parent, secrets, old, stamp) = {
            let stores = self.root.inner.lock().unwrap();
            require(
                empty(&stores)?
                    && stores.sync_binding()?.is_null()
                    && !present(&stores.path.join(JOURNAL))?,
                Error("space_not_empty"),
            )?;
            (
                stores.path.clone(),
                stores.secrets.clone(),
                stores.g.clone(),
                stores.db[1].total_changes(),
            )
        };
        let preview = endpoint.preview(account, password)?;
        let space = preview.space.clone();
        require(
            preview.summary()["digest"] == expected && is_id(&space) && space != old.space_id,
            CONFLICT,
        )?;
        let session = vault.load(SESSION, "")?;
        let device = id()?;
        self.root.prepare_sync_identity()?;
        let signer = self.root.signing_identity()?;
        let stage = Staging::new(parent.parent().ok_or(UNSAFE)?)?;
        require(
            endpoint.probe()? == sync::bucket::Grade::Strong,
            Error("bucket_recovery_only"),
        )?;
        let mut generation;
        let mut barrier = None;
        {
            let candidate = Root::open(
                &stage.path,
                Intent::Join {
                    space: &space,
                    device: &device,
                },
                secrets.clone(),
            )?;
            generation = candidate.generation();
            {
                let stores = candidate.inner.lock().unwrap();
                store_identity(&stores.db[0], &generation, secrets.as_ref(), &signer)?;
            }
            let bucket = endpoint.prepare_candidate(preview, account, &candidate)?;
            require(
                generation.device_id == device
                    && candidate.signing_identity()?.verifying_key() == signer.verifying_key(),
                DENIED,
            )?;
            let binding = {
                let stores = candidate.inner.lock().unwrap();
                stores.check()?;
                let raw: String = stores.db[0].query_row(
                    "SELECT value_json FROM app_settings WHERE scope=? AND setting_key='bucket-binding'",
                    [format!("device:{device}")], |row| row.get(0),
                )?;
                let binding: Value = serde_json::from_str(&raw)?;
                require(
                    binding["role"] == "bucket" && binding["accountId"] == account.account,
                    DENIED,
                )?;
                vault.reseal(
                    &stores.db[0],
                    &generation,
                    SESSION,
                    &session.value,
                    secrets.as_ref(),
                )?;
                vault.reseal(
                    &stores.db[0],
                    &generation,
                    KEYS,
                    &json!(account.keys),
                    secrets.as_ref(),
                )?;
                binding
            };
            {
                let stores = self.root.inner.lock().unwrap();
                let target = candidate.inner.lock().unwrap();
                require(stores.g == old && empty(&stores)?, Error("space_not_empty"))?;
                for entry in stores.db[0].prepare("SELECT setting_key,value_json,updated_at FROM app_settings WHERE scope=? AND setting_key IN ('mobile-navigation','sidebar-widths')")?.query_map([format!("device:{}",old.device_id)],|row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?)))? {
            let (key,value,changed) = entry?;
            target.db[0].execute("INSERT INTO app_settings VALUES(?,?,?,?)",params![format!("device:{device}"),key,value,changed])?;
        }
            }
            self.queue_join(ctx, &space, &device, &binding, || {
                barrier = Some(bucket.finish_candidate(account, &candidate, expected)?);
                let (_, accepted) = candidate.saved_bucket(account)?;
                require(accepted.summary()["digest"] == expected, CONFLICT)?;
                let current = endpoint.preview(account, password)?;
                require(
                    current.summary()["digest"] == expected && current.space == space,
                    CONFLICT,
                )?;
                require(
                    access.current() && vault.load(SESSION, "")?.revision == session.revision,
                    DENIED,
                )
            })?;
        }
        let journal = parent.join(JOURNAL);
        let sealed = read(&journal, 16384)?;
        generation.join_receipt = digest(&sealed);
        let prepared = PreparedJoin::inspect(&parent, &stage, &generation)?;
        let barrier = barrier.ok_or(CONFLICT)?;
        let authorized = account.confirm_candidate(&generation, &signer, &barrier)?;
        let _account = client.state.lock().unwrap();
        require(
            access.current() && vault.load(SESSION, "")?.revision == session.revision,
            DENIED,
        )?;
        let mut stores = self.root.inner.lock().unwrap();
        require(
            stores.g == old
                && stores.db[1].total_changes() == stamp
                && empty(&stores)?
                && stores.sync_binding()?.is_null()
                && read(&journal, 16384)? == sealed,
            Error("space_not_empty"),
        )?;
        prepared.publish(&mut stores, || {
            ctx.check_current().map_err(|_| DENIED)?;
            require(
                !self.closed.load(Ordering::Acquire)
                    && self.hub_revision.load(Ordering::Acquire) == revision
                    && access.current(),
                CONFLICT,
            )?;
            authorized()
        })?;
        if self.options.backend == "windows" {
            WorkspaceIndex::open(&self.options.settings)?.remember(&parent, &stores.g.space_id)?;
        }
        fs::remove_file(journal)?;
        Ok(())
    }
}
