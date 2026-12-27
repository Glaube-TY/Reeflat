use super::*;
use sync::Change;
mod manifest;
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
        check_import(&target.root, &batches()?)?;
        merge_pages(&source, &target.space, &target.root, &binding, || {
            panic!("duplicate page")
        })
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
        let initial = channel(&lease, SyncKey::import(&key.export())?, &binding)?;
        *host.channel.lock().unwrap() = Some(Arc::new(initial));
        assert!(host.channel.lock().unwrap().is_some());
        let mut changed = binding.clone();
        changed["spaceId"] = json!(id()?);
        assert_eq!(
            host.install_matching_channel(&Context::default(), &binding, &lease, &changed, key),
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
    fn candidate_rechecks_identity_and_approval_before_rename() -> Result<()> {
        let (dir, _proof, _root) = create()?;
        let original = dir.path().join("source");
        let candidate = dir.path().join("destination");
        write_new(&original, b"same")?;
        let checked =
            PreparedFile::inspect(original.clone(), candidate.clone(), &digest(b"same"), false)?;
        replace(&original, b"swap")?;
        assert_eq!(checked.install(), Err(CHANGED));
        assert!(!present(&candidate)?);
        assert_eq!(
            replace_checked(&original, b"join", || Err(DENIED)),
            Err(DENIED)
        );
        assert_eq!(read(&original, 16)?, b"swap");
        Ok(())
    }
    #[test]
    fn candidate_rechecks_lease_after_preparing_databases() -> Result<()> {
        let (dir, proof, root) = create()?;
        let old = root.generation();
        let stage = Staging::new(dir.path())?;
        let candidate = Root::open(&stage.path, Intent::Blank, proof)?;
        let next = candidate.generation();
        drop(candidate);
        let parent = root.inner.lock().unwrap().path.clone();
        let prepared = PreparedJoin::inspect(&parent, &stage, &next)?;
        let path = next.directory(&parent);
        assert!(present(&path)?);
        assert_eq!(root.generation(), old);
        let confirmations = std::cell::Cell::new(0);
        let mut stores = root.inner.lock().unwrap();
        let result = prepared.publish(&mut stores, || {
            confirmations.set(confirmations.get() + 1);
            require(confirmations.get() == 1, DENIED)
        });
        assert_eq!(result, Err(DENIED));
        assert_eq!(confirmations.get(), 2);
        assert!(!present(&path)?);
        assert_eq!(stores.g, old);
        stores.check()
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
        let staging = Staging::new(dir.path())?;
        let (manifest, mut source) = manifest::build(&host.root, &host.space, &staging.path)?;
        let mut snapshot = Snapshot {
            fence: sync::HubFence::default(),
            space: id()?,
            device: id()?,
            token: String::new(),
            previous: Value::Null,
            stamp: digest("initial"),
            summary: Value::Null,
            manifest,
        };
        let key = SyncKey::derive("truncated-upload", None)?;
        let account = host.sync_access().unwrap().account_id;
        let epoch = id()?;
        let binding = json!({"role":"hub","accountId":account,"epoch":epoch});
        host.store_key(&key, &account, "")?;
        host.save(BINDING, None, &binding)?;
        let scope = scope(&account, &host.vault()?.installation, &epoch)?;
        let state = host.root.read_workbench()?;
        let total = snapshot.manifest.bytes.0 as u64;
        let bytes = sync::read_part(&mut source, total, 0)?;
        let receipt = snapshot.receipt(&scope)?;
        let live = json!({"term":0,"memberGen":0,"accountId":account,"pending":null,"mode":"none"});
        snapshot.check_mode(&live, &account, "receiver")?;
        snapshot.fence.member_gen = 1;
        assert!(snapshot.check_mode(&live, &account, "receiver").is_err());
        assert_ne!(receipt, snapshot.receipt(&scope)?);
        snapshot.fence.member_gen = 0;
        snapshot.token = "renewed".to_string();
        assert_eq!(receipt, snapshot.receipt(&scope)?);
        snapshot.stamp = digest("changed");
        assert_ne!(receipt, snapshot.receipt(&scope)?);
        snapshot.stamp = digest("initial");
        let mut confirmed = 0;
        let mut writes = 0;
        upload_windows(&mut source, total, |offset, contents| {
            if let Some(position) = offset {
                assert_eq!(position, confirmed);
                writes += 1;
                confirmed += contents.len() as u64;
                return Err(Error("peer_unreachable"));
            }
            encode(&sync::Sequence(confirmed as i64))
        })?;
        assert_eq!((confirmed, writes), (total, 1));
        assert_eq!(
            upload_windows(&mut source, total, |_, _| Err(DENIED)),
            Err(DENIED)
        );
        let mut truncated =
            snapshot.packet(&key, &scope, Some(&snapshot.manifest), Some(0), &bytes)?;
        assert!(host.receive_space(&truncated).is_err());
        assert!(
            host.receive_space(&snapshot.packet(&key, &scope, None, None, &[])?)
                .is_err()
        );
        let blank = File::create_new(staging.path.join("empty"))?;
        drop(blank);
        assert!(manifest::contents(open_file(&staging.path.join("empty"))?, |_| Ok(())).is_err());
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
#[derive(Default)]
struct ImportCheck {
    current_file: Option<(String, bool)>,
}

impl ImportCheck {
    fn visit(&mut self, root: &Root, changes: &[Change]) -> Result<()> {
        require(!changes.is_empty(), INVALID)?;
        for (change, current) in changes.iter().zip(root.import_heads(changes)?) {
            if current["revision"] == "0" {
                continue;
            }
            if let Some(revision) = version(change) {
                if self
                    .current_file
                    .as_ref()
                    .is_some_and(|(file, _)| file != &change.entity_id)
                {
                    self.finish()?;
                    self.current_file = None;
                }
                let (_, matched) = self
                    .current_file
                    .get_or_insert_with(|| (change.entity_id.clone(), false));
                if current["fields"]["revision"]["value"] == revision
                    && same_content(change, &current)
                {
                    *matched = true;
                }
            } else {
                require(same_content(change, &current), COLLISION)?
            }
        }
        Ok(())
    }
    fn finish(&self) -> Result<()> {
        require(
            self.current_file
                .as_ref()
                .is_none_or(|(_, matched)| *matched),
            COLLISION,
        )
    }
}

#[cfg(test)]
fn check_import(root: &Root, batches: &Batches) -> Result<()> {
    require(!batches.is_empty(), INVALID)?;
    let mut check = ImportCheck::default();
    for (_, changes) in batches {
        check.visit(root, changes)?;
    }
    check.finish()
}

pub(super) fn merge_pages(
    source: &Host,
    space: &str,
    root: &Root,
    binding: &Value,
    mut flush: impl FnMut() -> Result<()>,
) -> Result<()> {
    if source.setting(BINDING)?.is_none() {
        source.root.preflight_workbench_baseline()?;
    }
    let (path, generation) = {
        let stores = source.root.inner.lock().unwrap();
        stores.check()?;
        (stores.path.clone(), stores.g.clone())
    };
    let reader = database::read_state(&path, &generation)?;
    let snapshot = reader.unchecked_transaction()?;
    database::verify_generation(&snapshot, 1, &generation)?;
    let mut check = ImportCheck::default();
    let mut any = false;
    Stores::visit_migration(&snapshot, &path, &generation, space, |_, changes| {
        any = true;
        check.visit(root, &changes)
    })?;
    require(any, INVALID)?;
    check.finish()?;
    Stores::visit_migration(&snapshot, &path, &generation, space, |request, changes| {
        for blob in changes.iter().flat_map(|change| &change.blobs) {
            root.store_sync_object(blob, source.root.sync_object(blob)?)?;
        }
        apply_import(root, binding, vec![(request, changes)], &mut flush)
    })?;
    snapshot.commit()?;
    require(source.root.generation() == generation, CONFLICT)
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
        let heads = root.import_heads(&changes)?;
        for (mut change, previous) in changes.into_iter().zip(heads) {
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
    fence: sync::HubFence,
    space: String,
    device: String,
    token: String,
    previous: Value,
    stamp: String,
    summary: Value,
    manifest: sync::Blob,
}
type Message = (Snapshot, Option<sync::Blob>, Option<sync::Sequence>);
impl Snapshot {
    fn check_mode(&self, live: &Value, account: &str, recipient: &str) -> Result<()> {
        require(
            sync::HubFence::from_mode(live)? == self.fence
                && live["accountId"] == account
                && live["pending"].is_null()
                && if self.previous.is_null() {
                    live["mode"] == "none"
                } else {
                    live["mode"] == "hub"
                        && live["hub"]["hubId"] == recipient
                        && live["hub"]["generation"] == self.previous
                },
            Error("hub_selection_changed"),
        )
    }
    fn receipt(&self, session: &[u8]) -> Result<String> {
        Ok(digest(encode(&(
            session,
            self.fence,
            &self.space,
            &self.device,
            &self.previous,
            &self.stamp,
            &self.manifest,
        ))?))
    }
    fn packet(
        &self,
        key: &SyncKey,
        scope: &[u8],
        object: Option<&sync::Blob>,
        offset: Option<u64>,
        bytes: &[u8],
    ) -> Result<Vec<u8>> {
        let header = serde_json::to_vec(&(self, object, offset.map(|o| sync::Sequence(o as i64))))?;
        require(
            header.len() <= 32768 && bytes.len() <= sync::WINDOW_BYTES,
            INVALID,
        )?;
        let mut contents = Vec::with_capacity(4 + header.len() + bytes.len());
        contents.extend_from_slice(&(header.len() as u32).to_be_bytes());
        contents.extend_from_slice(&header);
        contents.extend_from_slice(bytes);
        key.seal_frames(sync::TRANSFER, scope, &contents)
    }
}
fn upload_windows(
    file: &mut File,
    total: u64,
    mut exchange: impl FnMut(Option<u64>, &[u8]) -> Result<Vec<u8>>,
) -> Result<()> {
    let mut offset = None;
    let mut confirmed = 0;
    let mut failures = 0;
    loop {
        let bytes = match offset {
            Some(position) => sync::read_part(file, total, position)?,
            None => Vec::new(),
        };
        let response = match exchange(offset, &bytes) {
            Err(Error("peer_unreachable")) if failures < 4 => {
                offset = None;
                std::thread::sleep(Duration::from_millis(200 << failures));
                failures += 1;
                continue;
            }
            result => result?,
        };
        let next = serde_json::from_slice::<sync::Sequence>(&response)?.0 as u64;
        sync::part_size(total, next)?;
        require(next >= confirmed, CONFLICT)?;
        if let Some(position) = offset {
            require(
                next == position.checked_add(bytes.len() as u64).ok_or(INVALID)?,
                CONFLICT,
            )?;
        }
        if next == total {
            return Ok(());
        }
        if next > confirmed {
            failures = 0;
        }
        confirmed = next;
        offset = Some(next);
    }
}
fn scope(account: &str, installation: &str, epoch: &str) -> Result<Vec<u8>> {
    encode(&("space-transfer", account, installation, epoch))
}
impl Host {
    #[cfg(test)]
    fn import_batches(&self, space: &str) -> Result<Batches> {
        if self.setting(BINDING)?.is_none() {
            self.root.preflight_workbench_baseline()?;
        }
        self.root.inner.lock().unwrap().migration_batches(space)
    }
    pub(super) fn install_matching_channel(
        &self,
        ctx: &Context,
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
        self.install_channel(ctx, active, key, route)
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
        self.hub_revision.fetch_add(1, Ordering::AcqRel);
        tx.execute("DELETE FROM app_settings WHERE scope=? AND setting_key IN ('sync-v1-binding','sync-mode-switch')",[format!("device:{}",self.device)])?;
        tx.commit()?;
        stores.refresh_publication()?;
        stores.changed();
        drop(stores);
        self.channel.lock().unwrap().take();
        self.preview.lock().unwrap().take();
        self.root.sync_settings_changed();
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
        let revision = self.hub_revision.load(Ordering::Acquire);
        let account = string(route, "accountId");
        let recipient = string(route, "deviceId");
        let proof = self.sync_credentials(ctx, false)?;
        let live = self.cloud_mode(ctx)?;
        let mut issued = Instant::now();
        if self.setting(BINDING)?.is_none() {
            self.root.preflight_workbench_baseline()?;
        }
        let base = self.root.inner.lock().unwrap().path.clone();
        let stage = Staging::new(&base.join("files/.platform/transfers"))?;
        let (manifest, mut source) = manifest::build(&self.root, &self.space, &stage.path)?;
        let stores = self.root.inner.lock().unwrap();
        require(stores.db[1].total_changes() == stamp, CONFLICT)?;
        let mut snapshot = Snapshot {
            fence: sync::HubFence::from_mode(&live)?,
            space: self.space.clone(),
            device: self.device.clone(),
            token: string(&proof, "token").into(),
            previous: route["generation"].clone(),
            stamp: string(route, "stamp").to_owned(),
            summary: space_summary(&stores)?,
            manifest: manifest.clone(),
        };
        drop(stores);
        snapshot.check_mode(&live, account, recipient)?;
        let session = scope(account, recipient, string(route, "epoch"))?;
        let receipt = snapshot.receipt(&session)?;
        let client = sync::HubClient {
            address: string(route, "address").into(),
            remote_address: string(route, "remoteAddress").into(),
            server_key: string(route, "serverKey").into(),
            channel: None,
        };
        let mut transmit = client.transfer();
        let mut exchange =
            |object: Option<&sync::Blob>, offset: Option<u64>, bytes: &[u8]| -> Result<Vec<u8>> {
                ctx.check_current().map_err(|_| DENIED)?;
                require(
                    self.sync_access().map_err(failure)?.account_id == account
                        && self.hub_revision.load(Ordering::Acquire) == revision,
                    DENIED,
                )?;
                let renewed = issued.elapsed() >= Duration::from_secs(60) || object.is_none();
                if renewed {
                    snapshot.check_mode(&self.cloud_mode(ctx)?, account, recipient)?;
                    snapshot.token =
                        string(&self.sync_proof(ctx, false, true)?, "token").to_owned();
                    issued = Instant::now();
                }
                let packet = snapshot.packet(key, &session, object, offset, bytes)?;
                let response = transmit(&packet, renewed)?;
                key.open_frames(sync::CONFIRMATION, digest(&packet).as_bytes(), &response)
            };
        let mut upload = |blob: &sync::Blob, file: &mut File| {
            upload_windows(file, blob.bytes.0 as u64, |offset, bytes| {
                exchange(Some(blob), offset, bytes)
            })
        };
        upload(&manifest, &mut source)?;
        manifest::contents(open_file(&stage.path.join("manifest"))?, |blob| {
            upload(blob, &mut self.root.sync_object(blob)?)
        })?;
        require(
            self.root.inner.lock().unwrap().db[1].total_changes() == stamp,
            CONFLICT,
        )?;
        let epoch = match exchange(None, None, &[]) {
            Ok(bytes) => {
                let value = String::from_utf8(bytes).map_err(|_| BAD)?;
                require(is_id(&value), BAD)?;
                Some(value)
            }
            Err(Error("peer_unreachable")) => None,
            Err(error) => return Err(error),
        };
        let polls = if epoch.is_some() { 60 } else { 120 };
        for attempt in 0..polls {
            std::thread::sleep(Duration::from_millis(if attempt < 10 { 500 } else { 2000 }));
            ctx.check_current().map_err(|_| DENIED)?;
            if let Ok((next, _)) = self.preview_hub(ctx, "", Some(SyncKey::import(&key.export())?))
                && next["transferReceipt"] == receipt
                && epoch
                    .as_ref()
                    .is_none_or(|expected| next["epoch"] == *expected)
                && next["epoch"] != route["epoch"]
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
        let ctx = &Context::default();
        let access = self.sync_access().map_err(failure)?;
        let account = &access.account_id;
        let revision = self.hub_revision.load(Ordering::Acquire);
        let binding = self.setting(BINDING)?.ok_or(DENIED)?;
        require(
            binding["accountId"] == *account
                && binding["paused"] != true
                && binding["revoked"] != true
                && matches!(string(&binding, "role"), "receiver" | "hub"),
            DENIED,
        )?;
        let secret = self.local_secret(account)?;
        let key = SyncKey::import(string(&secret, "key"))?;
        let session = scope(
            account,
            &self.vault()?.installation,
            string(&binding, "epoch"),
        )?;
        let clear = key.open_frames(sync::TRANSFER, &session, packet)?;
        let length = u32::from_be_bytes(
            clear
                .get(..4)
                .ok_or(INVALID)?
                .try_into()
                .map_err(|_| INVALID)?,
        ) as usize;
        require(length <= 32768 && 4 + length <= clear.len(), INVALID)?;
        let (snapshot, object, offset): Message = serde_json::from_slice(&clear[4..4 + length])?;
        let bytes = &clear[4 + length..];
        require(
            is_id(&snapshot.device)
                && is_id(&snapshot.space)
                && valid_digest(&snapshot.stamp)
                && valid_digest(&snapshot.manifest.sha256)
                && snapshot.manifest.bytes.0 > 0
                && bytes.len() <= sync::WINDOW_BYTES
                && (offset.is_some() || bytes.is_empty()),
            INVALID,
        )?;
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
        let check_mode = || {
            snapshot.check_mode(&self.cloud_mode(ctx)?, account, &self.vault()?.installation)?;
            require(
                access.permits(snapshot.fence)
                    && self.hub_revision.load(Ordering::Acquire) == revision,
                CONFLICT,
            )
        };
        check_mode()?;
        let confirm = self.writer_confirmation(format!(
            "hub/devices?writer={}&spaceId={}&transfer={}",
            snapshot.device,
            snapshot.space,
            snapshot.previous.as_str().unwrap_or("new")
        ))?;
        let admission = digest(encode(&(
            account,
            &snapshot.device,
            snapshot.fence,
            &snapshot.space,
            &snapshot.previous,
            &snapshot.token,
            &binding,
        ))?);
        if object.is_none()
            || !self
                .transfer_grant
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|(key, issued)| {
                    key == &admission && issued.elapsed() < Duration::from_secs(1)
                })
        {
            confirm()?;
            *self.transfer_grant.lock().unwrap() = Some((admission, Instant::now()));
        }
        let unchanged = |stores: &Stores| -> Result<()> {
            stores.check()?;
            let counts = stores.sync_counts(string(&binding, "epoch"))?;
            require(
                stores.g.device_id == self.device
                    && access.permits(snapshot.fence)
                    && self.hub_revision.load(Ordering::Acquire) == revision
                    && transfer_stamp(stores)? == snapshot.stamp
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
        let (parent, secrets, target) = {
            let stores = self.root.inner.lock().unwrap();
            unchanged(&stores)?;
            (
                stores.path.clone(),
                stores.secrets.clone(),
                stores.g.generation.clone(),
            )
        };
        let scope = digest(encode(&(
            account,
            &self.device,
            snapshot.fence,
            &binding["epoch"],
            &snapshot.device,
            &snapshot.space,
            &snapshot.previous,
            target,
        ))?);
        let folder = parent
            .join("files/.platform/transfers")
            .join(format!("{scope}.migration"));
        if let Some(blob) = object {
            let next = self.root.receive_scoped_part(
                &scope,
                &blob,
                offset.map(|o| (o.0 as u64, bytes)),
                Some(&folder),
            )?;
            require(
                access.permits(snapshot.fence)
                    && self.hub_revision.load(Ordering::Acquire) == revision,
                DENIED,
            )?;
            return Ok(sync::Response {
                status: 200,
                media: "application/octet-stream",
                body: key.seal_frames(
                    sync::CONFIRMATION,
                    digest(packet).as_bytes(),
                    &encode(&sync::Sequence(next as i64))?,
                )?,
                stream: None,
            });
        }
        require(bytes.is_empty() && offset.is_none(), INVALID)?;
        manifest::contents(
            sync::verified_object(&folder, &snapshot.manifest)?,
            |blob| sync::verified_object(&folder, blob).map(drop),
        )?;
        let client = self.accounts.client.as_ref().ok_or(UNAVAILABLE)?;
        let credentials = client.session().map_err(failure)?;
        let stage = Staging::new(parent.parent().ok_or(UNSAFE)?)?;
        let mut rollback = manifest::Rollback {
            folder: &folder,
            candidate: &stage.path,
            manifest: &snapshot.manifest,
            committed: false,
        };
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
                let mut state = SessionState::acquire(&c.state);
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
            candidate["transferReceipt"] = json!(snapshot.receipt(&session)?);
            if !waiting {
                candidate["replaces"] = snapshot.previous.clone();
            }
            host.save(BINDING, Some(&original), &candidate)?;
            let (member, _) = host
                .authority()?
                .ok_or(DENIED)?
                .local_publication(timestamp_ms())?;
            candidate["memberGeneration"] = json!(member);
            manifest::install(&root, &folder, &snapshot.manifest, &candidate, || {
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
            }
            host.close();
        }
        let body = key.seal_frames(
            sync::CONFIRMATION,
            digest(packet).as_bytes(),
            epoch.as_bytes(),
        )?;
        let prepared = PreparedJoin::inspect(&parent, &stage, &generation)?;
        check_mode()?;
        let approved = confirm()?;
        let _guard = self.publishing.lock().unwrap();
        let _account = client.state.lock().unwrap();
        require(
            access.current() && client.session().map_err(failure)?.revision == credentials.revision,
            CONFLICT,
        )?;
        let mut stores = self.root.inner.lock().unwrap();
        unchanged(&stores)?;
        prepared.publish(&mut stores, || {
            require(
                access.permits(snapshot.fence)
                    && self.hub_revision.load(Ordering::Acquire) == revision,
                DENIED,
            )?;
            require(
                approved.elapsed() < Duration::from_millis(100),
                Error("sync_switch_pending"),
            )
        })?;
        rollback.committed = true;
        drop(stores);
        self.channel.lock().unwrap().take();
        self.transfer_grant.lock().unwrap().take();
        if let Ok(archived) = Staging::new(folder.parent().ok_or(UNSAFE)?) {
            let _ = fs::rename(&folder, archived.path.join("completed"));
        }
        Ok(sync::Response {
            status: 200,
            media: "application/octet-stream",
            body,
            stream: None,
        })
    }
}
