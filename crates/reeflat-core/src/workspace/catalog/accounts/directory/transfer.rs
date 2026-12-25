use super::*;
use sync::Change;
type Batches = Vec<(String, Vec<Change>)>;
const COLLISION: Error = Error("merge_identity_conflict");

#[cfg(test)]
mod tests {
    use super::super::super::tests::migration_host;
    use super::*;
    use crate::workspace::tests::create;

    fn workspace(host: &Host, name: &str) -> Result<String> {
        let key = id()?;
        let input = json!({"action":"create","name":name,"workspaceId":key,"context":host.context(),"requestId":id()?,"state":host.root.read_workbench()?["state"]});
        let reply=json!(host.api().handle_frame(&Context::default(),&encode(&json!({"format":1,"id":"create","operationId":"platform.workspaces.change","input":input}))?));
        assert_eq!(reply["ok"], true, "{reply}");
        Ok(key)
    }
    #[test]
    fn interrupted_merge_continues_and_collision_never_overwrites() -> Result<()> {
        let (source_dir, proof, _) = create()?;
        let source = Root::open(&source_dir.path().join("blank"), Intent::Blank, proof)?;
        let source = migration_host(source, &source_dir.path().join("settings"))?;
        workspace(&source, "Coast")?;
        workspace(&source, "Marina")?;
        workspace(&source, "Ship")?;
        let (target_dir, _target_proof, target) = create()?;
        let target = migration_host(target, &target_dir.path().join("settings"))?;
        let original = source.root.generation();
        let epoch = target.prepare_hosted_candidate()?;
        let (member, _) = target
            .authority()?
            .ok_or(DENIED)?
            .local_publication(timestamp_ms())?;
        let binding = json!({"epoch":epoch,"memberGeneration":member});
        let batches = || source.import_batches(&target.space);
        let counts = || space_summary(&target.root.inner.lock().unwrap());
        let interrupted = apply_import(&target.root, &binding, batches()?, || {
            target.flush_hosted(&binding)?;
            Err(UNAVAILABLE)
        });
        assert_eq!(interrupted, Err(UNAVAILABLE));
        assert_eq!(counts()?["workspaces"], 2);
        assert_eq!(original.space_id, source.root.generation().space_id);
        let retry = batches()?;
        check_import(&target.root, &retry)?;
        let mut writes = 0;
        apply_import(&target.root, &binding, retry, || {
            writes += 1;
            target.flush_hosted(&binding)
        })?;
        assert_eq!(writes, 2);
        assert_eq!(counts()?["workspaces"], 4);
        let mut repeated = batches()?;
        check_import(&target.root, &repeated)?;
        apply_import(&target.root, &binding, batches()?, || {
            panic!("duplicate batch")
        })?;
        repeated[0].1[0].fields.get_mut("name").unwrap().value = json!("Unexpected");
        assert_eq!(check_import(&target.root, &repeated), Err(COLLISION));
        assert_eq!(counts()?["workspaces"], 4);
        check_import(&target.root, &batches()?)
    }
    #[test]
    fn mismatched_channel_is_dropped_and_detach_preserves_local_space() -> Result<()> {
        let (dir, _proof, root) = create()?;
        let host = migration_host(root, &dir.path().join("settings"))?;
        workspace(&host, "Harbor")?;
        let state = host.root.read_workbench()?;
        let account = host.sync_access().unwrap().account_id;
        let binding = json!({"role":"client","accountId":account,"epoch":id()?,"spaceId":host.space,"serverKey":digest("pin"),"deviceId":id()?});
        let lease = json!({"term":1,"generation":id()?,"hubId":binding["deviceId"],"phase":"active","hubIdentity":identity(&binding)?,"leaseUntil":timestamp_ms()+30000});
        let key = SyncKey::derive("locally-retained", None)?;
        host.install_matching_channel(&binding, &lease, &binding, SyncKey::import(&key.export())?)?;
        assert!(host.channel.lock().unwrap().is_some());
        let mut changed = binding.clone();
        changed["spaceId"] = json!(id()?);
        assert_eq!(
            host.install_matching_channel(&binding, &lease, &changed, key),
            Err(Error("hub_space_changed"))
        );
        assert!(host.channel.lock().unwrap().is_none());
        let mut paused = binding;
        paused["spaceChanged"] = json!(true);
        paused["paused"] = json!(true);
        host.save(BINDING, None, &paused)?;
        host.detach_changed_space()?;
        assert!(host.setting(BINDING)?.is_none());
        assert_eq!(state, host.root.read_workbench()?);
        Ok(())
    }
    #[test]
    fn incomplete_or_corrupt_snapshot_cannot_activate() -> Result<()> {
        let (dir, _proof, root) = create()?;
        let host = super::super::super::tests::migration_endpoint(
            root,
            &dir.path().join("settings"),
            "docker",
        )?;
        workspace(&host, "Retained")?;
        let before = host.root.generation();
        let mut batches = host.import_batches(&host.space)?;
        let hash = digest("blue");
        batches[0].1[0].blobs.push(sync::Blob {
            sha256: hash.clone(),
            bytes: sync::Sequence(4),
        });
        let mut snapshot = Snapshot {
            space: id()?,
            device: id()?,
            token: String::new(),
            previous: Value::Null,
            stamp: 0,
            summary: Value::Null,
            batches,
            objects: BTreeMap::new(),
        };
        let key = SyncKey::derive("truncated-upload", None)?;
        let account = host.sync_access().unwrap().account_id;
        let epoch = id()?;
        let binding = json!({"role":"hub","accountId":account,"epoch":epoch});
        host.store_key(&key, &account, "")?;
        host.save(BINDING, None, &binding)?;
        let scope = scope(&account, &host.vault()?.installation, &epoch)?;
        let packet = |snapshot: &Snapshot| key.seal(&scope, &serde_json::to_vec(snapshot)?);
        let state = host.root.read_workbench()?;
        assert_eq!(host.receive_space(&packet(&snapshot)?).err(), Some(MISSING));
        snapshot.objects.insert(hash.clone(), B64.encode("teal"));
        assert_eq!(
            host.receive_space(&packet(&snapshot)?).err(),
            Some(CONFLICT)
        );
        snapshot.objects.insert(hash, B64.encode("blue"));
        snapshot.verify()?;
        let mut truncated = packet(&snapshot)?;
        truncated.pop();
        assert!(host.receive_space(&truncated).is_err());
        assert_eq!(host.root.generation().space_id, before.space_id);
        assert_eq!(host.setting(BINDING)?, Some(binding));
        assert_eq!(state, host.root.read_workbench()?);
        Ok(())
    }
}
fn same_content(change: &Change, stored: &Value) -> bool {
    stored["deleted"] != true
        && stored["conflicts"] == json!([])
        && change.op == "upsert"
        && change
            .fields
            .iter()
            .all(|(field, expected)| stored["fields"][field]["value"] == expected.value)
        && stored["blobs"] == json!(change.blobs)
}
fn version(change: &Change) -> Option<i64> {
    (change.domain == "platform" && change.kind == "managed-file")
        .then(|| change.fields.get("revision")?.value.as_i64())
        .flatten()
}
pub(super) fn check_import(root: &Root, batches: &Batches) -> Result<()> {
    require(!batches.is_empty(), INVALID)?;
    let mut matched = BTreeSet::new();
    let mut pending = BTreeSet::new();
    for (_, changes) in batches {
        require(!changes.is_empty(), INVALID)?;
        for change in changes {
            let current = root.entity(&change.domain, &change.kind, &change.entity_id)?;
            if current["revision"] == "0" {
                continue;
            }
            if let Some(revision) = version(change) {
                pending.insert(&change.entity_id);
                if current["fields"]["revision"]["value"] == revision
                    && same_content(change, &current)
                {
                    matched.insert(&change.entity_id);
                }
            } else {
                require(same_content(change, &current), COLLISION)?
            }
        }
    }
    require(pending == matched, COLLISION)
}
pub(super) fn apply_import(
    root: &Root,
    binding: &Value,
    batches: Batches,
    mut flush: impl FnMut() -> Result<()>,
) -> Result<()> {
    let epoch = string(binding, "epoch");
    let member = string(binding, "memberGeneration");
    for (request, changes) in batches {
        let mut missing = Vec::new();
        for mut change in changes {
            let previous = root.entity(&change.domain, &change.kind, &change.entity_id)?;
            if previous["revision"] != "0" {
                if same_content(&change, &previous) {
                    continue;
                }
                let revision = version(&change).ok_or(COLLISION)?;
                let head = previous["fields"]["revision"]["value"]
                    .as_i64()
                    .ok_or(COLLISION)?;
                if revision < head {
                    continue;
                }
                require(revision == head + 1, COLLISION)?;
                change.base_revision = Some(serde_json::from_value(previous["revision"].clone())?);
                for (field, value) in &mut change.fields {
                    if let Some(clock) = previous["fields"][field].get("clock") {
                        value.base = Some(serde_json::from_value(clock.clone())?)
                    }
                }
            }
            missing.push(change);
        }
        if !missing.is_empty() {
            root.enqueue(epoch, member, &request, missing)?;
            flush()?;
        }
    }
    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    space: String,
    device: String,
    token: String,
    previous: Value,
    stamp: u64,
    summary: Value,
    batches: Batches,
    objects: BTreeMap<String, String>,
}
impl Snapshot {
    fn verify(&self) -> Result<()> {
        require(
            is_id(&self.space) && is_id(&self.device) && !self.batches.is_empty(),
            INVALID,
        )?;
        let mut seen = BTreeSet::new();
        for blob in self
            .batches
            .iter()
            .flat_map(|(_, changes)| changes)
            .flat_map(|change| &change.blobs)
        {
            let bytes = B64
                .decode(self.objects.get(&blob.sha256).ok_or(MISSING)?)
                .map_err(|_| INVALID)?;
            require(
                bytes.len() as i64 == blob.bytes.0 && digest(bytes) == blob.sha256,
                CONFLICT,
            )?;
            seen.insert(&blob.sha256);
        }
        require(seen.len() == self.objects.len(), INVALID)
    }
}
fn scope(account: &str, installation: &str, epoch: &str) -> Result<Vec<u8>> {
    encode(&("space-transfer", account, installation, epoch))
}
impl Host {
    pub(super) fn import_batches(&self, space: &str) -> Result<Batches> {
        if self.setting(BINDING)?.is_none() {
            self.root.preflight_workbench_baseline()?;
        }
        self.root.inner.lock().unwrap().migration_batches(space)
    }
    pub(super) fn install_matching_channel(
        &self,
        binding: &Value,
        active: &Value,
        route: &Value,
        key: SyncKey,
    ) -> Result<()> {
        if route["epoch"] != binding["epoch"]
            || route["spaceId"] != self.space
            || route["accountId"] != binding["accountId"]
        {
            self.channel.lock().unwrap().take();
            return Err(Error("hub_space_changed"));
        }
        self.install_channel(active, key, route)
    }
    pub(in crate::workspace::catalog) fn detach_changed_space(&self) -> Result<Value> {
        let mut stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let binding = stores.sync_binding()?;
        require(
            binding["role"] == "client"
                && binding["spaceChanged"] == true
                && binding["paused"] == true,
            DENIED,
        )?;
        let tx = stores.db[0].transaction()?;
        tx.execute("DELETE FROM app_settings WHERE scope=? AND setting_key IN ('sync-v1-binding','sync-mode-switch')",[format!("device:{}",self.device)])?;
        tx.commit()?;
        stores.refresh_publication()?;
        stores.changed();
        drop(stores);
        self.channel.lock().unwrap().take();
        self.preview.lock().unwrap().take();
        self.hosting_status()
    }
    pub(in crate::workspace::catalog) fn prepare_receiver(
        &self,
        ctx: &Context,
        v: &Value,
    ) -> Result<Value> {
        let account = self.sync_access().map_err(failure)?.account_id;
        require(
            self.options.backend == "docker"
                && self.setting(BINDING)?.is_none()
                && super::super::super::synchronization::mode::empty(
                    &self.root.inner.lock().unwrap(),
                )?,
            DENIED,
        )?;
        require(
            self.hub_request(ctx, "hub/selection", None)?["selection"].is_null(),
            CONFLICT,
        )?;
        let remote = string(v, "remoteAddress");
        if !remote.is_empty() {
            hub_origin(remote)?;
        }
        let key = SyncKey::derive(string(v, "password"), None)?;
        let receiver = json!({"role":"receiver","accountId":account,"epoch":id()?,"serverKey":self.hosted_pin.get().ok_or(DENIED)?});
        ctx.check_current().map_err(|_| DENIED)?;
        self.sync_credentials(ctx, false)?;
        self.store_key(&key, &account, remote)?;
        self.save(BINDING, None, &receiver)?;
        self.refresh_receiver(ctx, &receiver)?;
        self.hosting_status()
    }
    pub(in crate::workspace::catalog) fn refresh_receiver(
        &self,
        ctx: &Context,
        binding: &Value,
    ) -> Result<()> {
        require(
            binding["accountId"] == self.sync_access().map_err(failure)?.account_id,
            DENIED,
        )?;
        self.advertise(ctx, &self.candidate_route(binding)?)
    }
    pub(super) fn push_space(
        &self,
        ctx: &Context,
        route: &Value,
        key: &SyncKey,
        stamp: u64,
    ) -> Result<Value> {
        let account = string(route, "accountId");
        let recipient = string(route, "deviceId");
        let proof = self.sync_credentials(ctx, false)?;
        let batches = self.import_batches(&self.space)?;
        let mut objects = BTreeMap::new();
        for blob in batches
            .iter()
            .flat_map(|(_, changes)| changes)
            .flat_map(|change| &change.blobs)
        {
            if objects.contains_key(&blob.sha256) {
                continue;
            }
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut self.root.sync_object(blob)?, &mut bytes)?;
            objects.insert(blob.sha256.clone(), B64.encode(bytes));
        }
        let stores = self.root.inner.lock().unwrap();
        require(stores.db[1].total_changes() == stamp, CONFLICT)?;
        let snapshot = Snapshot {
            space: self.space.clone(),
            device: self.device.clone(),
            token: string(&proof, "token").into(),
            previous: route["generation"].clone(),
            stamp: route["stamp"].as_u64().ok_or(BAD)?,
            summary: space_summary(&stores)?,
            batches,
            objects,
        };
        drop(stores);
        snapshot.verify()?;
        let packet = key.seal(
            &scope(account, recipient, string(route, "epoch"))?,
            &serde_json::to_vec(&snapshot)?,
        )?;
        let client = sync::HubClient {
            address: string(route, "address").into(),
            remote_address: string(route, "remoteAddress").into(),
            server_key: string(route, "serverKey").into(),
            channel: None,
        };
        ctx.check_current().map_err(|_| DENIED)?;
        let reply = client.transfer(&packet)?;
        let epoch =
            String::from_utf8(key.open(digest(&packet).as_bytes(), &reply)?).map_err(|_| BAD)?;
        require(is_id(&epoch), BAD)?;
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(500));
            ctx.check_current().map_err(|_| DENIED)?;
            if let Ok((next, _)) = self.preview_hub(ctx, "", Some(SyncKey::import(&key.export())?))
                && next["epoch"] == epoch
                && next["spaceId"] == self.space
                && next["deviceId"] == recipient
            {
                return Ok(next);
            }
        }
        Err(UNAVAILABLE)
    }
    pub fn receive_space(&self, packet: &[u8]) -> Result<sync::Response> {
        require(self.options.backend == "docker", DENIED)?;
        let _guard = self.publishing.lock().unwrap();
        let ctx = &Context::default();
        let access = self.sync_access().map_err(failure)?;
        let account = &access.account_id;
        let binding = self.setting(BINDING)?.ok_or(DENIED)?;
        require(
            binding["accountId"] == *account
                && matches!(string(&binding, "role"), "receiver" | "hub"),
            DENIED,
        )?;
        let secret = self.local_secret(account)?;
        let key = SyncKey::import(string(&secret, "key"))?;
        let clear = key.open(
            &scope(
                account,
                &self.vault()?.installation,
                string(&binding, "epoch"),
            )?,
            packet,
        )?;
        let snapshot: Snapshot = serde_json::from_slice(&clear)?;
        snapshot.verify()?;
        let waiting = binding["role"] == "receiver";
        require(
            snapshot.space != self.space
                && if waiting {
                    snapshot.previous.is_null()
                } else {
                    is_id(snapshot.previous.as_str().unwrap_or_default())
                },
            CONFLICT,
        )?;
        let claims = self
            .accounts
            .signing_history()?
            .verify(
                &snapshot.token,
                &AccountBinding {
                    account_id: account.clone(),
                    device_id: snapshot.device.clone(),
                    data_space_id: snapshot.space.clone(),
                },
                now(),
            )
            .map_err(|_| DENIED)?;
        require(claims.issued_at + 120 > now(), DENIED)?;
        let confirm = self.writer_confirmation(format!(
            "hub/devices?writer={}&spaceId={}&transfer={}",
            snapshot.device,
            snapshot.space,
            snapshot.previous.as_str().unwrap_or("new")
        ))?;
        confirm()?;
        let unchanged = |stores: &Stores| -> Result<()> {
            stores.check()?;
            let counts = stores.sync_counts(string(&binding, "epoch"))?;
            require(
                stores.g.device_id == self.device
                    && stores.db[1].total_changes() == snapshot.stamp
                    && stores.sync_binding()? == binding
                    && counts["unknown"] == 0
                    && counts["drafts"] == 0,
                CONFLICT,
            )?;
            if waiting {
                require(
                    super::super::super::synchronization::mode::empty(stores)?,
                    CONFLICT,
                )?
            }
            Ok(())
        };
        let (parent, secrets) = {
            let stores = self.root.inner.lock().unwrap();
            unchanged(&stores)?;
            (stores.path.clone(), stores.secrets.clone())
        };
        let client = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let credentials = client.session().map_err(failure)?;
        let stage = Staging::new(parent.parent().ok_or(UNSAFE)?)?;
        let generation;
        let epoch;
        {
            let root = Arc::new(Root::open(
                &stage.path,
                Intent::Join {
                    space: &snapshot.space,
                    device: &id()?,
                },
                secrets,
            )?);
            generation = root.generation();
            let host = Host::with_account(
                root.clone(),
                self.options.clone(),
                builtin_packages()?,
                Some(client.transport.clone()),
            )?;
            let c = host.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
            {
                let mut state = c.state.lock().unwrap();
                let mut flow = Flow {
                    h: &host,
                    c,
                    ctx,
                    detail: &mut None,
                    state: &mut state,
                    stored: c.session().map_err(failure)?,
                };
                flow.save(credentials.value).map_err(failure)?;
            }
            c.vault.save(
                KEYS,
                "",
                &c.vault.load(KEYS, "")?,
                json!(self.accounts.signing_history()?),
                None,
            )?;
            host.configure_hosted_hub(self.hosted_pin.get().ok_or(DENIED)?.clone())?;
            host.store_key(&key, account, string(&secret, "remoteAddress"))?;
            epoch = host.prepare_hosted_candidate()?;
            let original = host.setting(BINDING)?.ok_or(DENIED)?;
            let mut candidate = original.clone();
            if !waiting {
                candidate["replaces"] = snapshot.previous;
                host.save(BINDING, Some(&original), &candidate)?;
            }
            let (member, _) = host
                .authority()?
                .ok_or(DENIED)?
                .local_publication(timestamp_ms())?;
            candidate["memberGeneration"] = json!(member);
            for blob in snapshot
                .batches
                .iter()
                .flat_map(|(_, changes)| changes)
                .flat_map(|change| &change.blobs)
            {
                let bytes = B64
                    .decode(snapshot.objects.get(&blob.sha256).ok_or(MISSING)?)
                    .map_err(|_| INVALID)?;
                root.store_sync_object(blob, bytes.as_slice())?;
            }
            apply_import(&root, &candidate, snapshot.batches, || {
                host.flush_hosted(&candidate)
            })?;
            {
                let stores = root.inner.lock().unwrap();
                stores.verified_cut(&epoch)?;
                let actual = space_summary(&stores)?;
                require(
                    ["workspaces", "panels", "records", "files"]
                        .iter()
                        .all(|field| actual[*field] == snapshot.summary[*field]),
                    CONFLICT,
                )?;
                recovery::references(&stores.path, &stores.db[1])?;
            }
            host.close();
        }
        let body = key.seal(digest(packet).as_bytes(), epoch.as_bytes())?;
        let _account = client.state.lock().unwrap();
        require(
            access.current() && client.session().map_err(failure)?.revision == credentials.revision,
            CONFLICT,
        )?;
        let mut stores = self.root.inner.lock().unwrap();
        unchanged(&stores)?;
        confirm()?;
        commit_candidate(&mut stores, &stage, generation)?;
        drop(stores);
        self.channel.lock().unwrap().take();
        Ok(sync::Response {
            status: 200,
            media: "application/octet-stream",
            body,
            stream: None,
        })
    }
}
