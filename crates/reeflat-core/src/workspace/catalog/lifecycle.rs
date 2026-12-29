use super::*;
mod market;
pub(super) use market::Market;
mod archives;
mod safety;
mod selection;
pub(super) use archives::Archives;
use archives::Verified;
pub(super) use selection::PendingSelections;
pub(super) enum Source {
    Market(Value),
    Bundled,
    Local,
}
pub(super) use safety::Safety;
struct PlatformFiles;

impl Package {
    pub fn supported_features() -> &'static [&'static str] {
        &FEATURES
    }

    pub fn check_installation(&self, previous: Option<&Package>) -> Result<()> {
        require(!reserved(self.key()), Error("reserved_key"))?;
        compatible(&self.manifest)?;
        if let Some(old) = previous {
            require(old.key() == self.key(), CONFLICT)?;
            Host::upgrade(&json!({"descriptor":old.manifest,"source":"user"}), self)?;
        }
        self.installation(
            "00000000-0000-7000-8000-000000000000",
            i64::from(previous.is_some()),
            Source::Local,
            true,
            true,
        )?;
        self.service(false)?;
        Ok(())
    }

    fn installation(
        &self,
        installation: &str,
        revision: i64,
        origin: Source,
        installed: bool,
        enabled: bool,
    ) -> Result<Value> {
        let source = origin.name();
        let mut value = json!({"format":1,"installationId":installation,"revision":revision,"descriptor":self.manifest,"digest":self.digest,"source":source,"installed":installed,"enabled":enabled});
        if matches!(origin, Source::Local) {
            value["origin"] = json!("local");
        } else if let Source::Market(proof) = origin {
            value["origin"] = json!("marketplace");
            value["proof"] = proof;
        }
        require(canonical(&value)?.len() <= 131072, PACKAGE)?;
        Ok(value)
    }
}

impl Source {
    fn proof(&self) -> Option<&Value> {
        if let Self::Market(proof) = self {
            Some(proof)
        } else {
            None
        }
    }
    fn name(&self) -> &'static str {
        if matches!(self, Self::Bundled) {
            "bundled"
        } else {
            "user"
        }
    }
}
fn reserved(key: &str) -> bool {
    matches!(
        key,
        "platform"
            | "reeflat-default"
            | "kestrel-web"
            | "reeflat-linear"
            | "welcome"
            | "notes"
            | "tasks"
            | "launcher"
            | "files"
            | "calendar"
            | "accounting"
            | "journal"
            | "capsules"
            | "assistant"
    )
}
impl records::Authority for PlatformFiles {
    fn current(&self) -> bool {
        true
    }
}
pub(super) fn management_write(op: &str) -> bool {
    matches!(
        op,
        "platform.plugins.install"
            | "platform.marketplace.install"
            | "platform.plugins.enable"
            | "platform.plugins.uninstall"
            | "platform.extensions.rescue"
            | "platform.extensions.trust.set"
    )
}
pub(super) fn allowed(ctx: &Context, docker: bool, write: bool) -> bool {
    ctx.session().is_none()
        && !ctx.external_agent
        && ctx.agent_provider.is_none()
        && ctx.agent_request.is_empty()
        && if docker {
            ctx.browser_session
                && ctx.transport == "http"
                && ctx.view_client.as_ref().is_some_and(|id| !id.is_empty())
                && (!write
                    || ctx
                        .extension_admin
                        .as_ref()
                        .is_some_and(|check| check(ctx).is_ok()))
        } else {
            !ctx.browser_session && ctx.transport.is_empty() && ctx.view_client.is_none()
        }
}
impl Host {
    pub(super) fn permitted(&self) -> bool {
        self.trusted.load(Ordering::Acquire) && !self.safety.lock().unwrap().safe()
    }
    fn trust(&self, update: Option<&Value>) -> Result<Value> {
        let affected=self.registry.lock().unwrap().iter().filter(|(_,r)|r["source"]=="user" && r["installed"]==true && r["enabled"]==true)
            .map(|(key,r)|json!({"key":key,"name":r["descriptor"]["name"],"version":r["descriptor"]["version"],"digest":r["digest"]})).collect::<Vec<_>>();
        let impact = digest(encode(&affected)?);
        let fingerprint = |bytes: &[u8]| digest(format!("{}:{}", digest(bytes), impact));
        let settings = ApplicationSettings::open(&self.options.settings)?;
        let key = format!(
            "third-party-trust/{}/{}",
            self.options.installation, self.space
        );
        settings.change(&key, 32, |bytes| {
            let mut value = if bytes.is_empty() {
                "unset".to_string()
            } else {
                serde_json::from_slice(bytes)?
            };
            let mut state = fingerprint(bytes);
            let mut next = None;
            if let Some(request) = update {
                require(
                    shape(request, "context state value", "")
                        && matches!(string(request, "value"), "trusted" | "declined" | "paused"),
                    INVALID,
                )?;
                require(
                    request["context"] == self.context
                        && request["state"] == state
                        && (request["value"] != "trusted" || !self.safety.lock().unwrap().safe())
                        && (request["value"] != "paused" || value == "trusted")
                        && (request["value"] != "declined" || bytes.is_empty()),
                    CONFLICT,
                )?;
                value = string(request, "value").into();
                let raw = encode(&value)?;
                state = fingerprint(&raw);
                next = Some(raw);
            }
            Ok((
                json!({"context":self.context,"state":state,"value":value,"affected":affected}),
                next,
            ))
        })
    }
    pub(super) fn setting(&self, key: &str) -> Result<Option<Value>> {
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        let raw: Option<String> = s.db[0]
            .query_row(
                "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
                params![format!("device:{}", self.device), key],
                |r| r.get(0),
            )
            .optional()?;
        raw.map(|r| wire::decode_value(r.as_bytes()).map_err(|_| BAD))
            .transpose()
    }
    pub(super) fn save(&self, key: &str, prev: Option<&Value>, value: &Value) -> Result<()> {
        let mut s = self.root.inner.lock().unwrap();
        s.check()?;
        let scope = format!("device:{}", self.device);
        let tx = s.db[0].unchecked_transaction()?;
        let stored: Option<String> = tx
            .query_row(
                "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
                params![scope, key],
                |r| r.get(0),
            )
            .optional()?;
        let old = stored
            .map(|r| wire::decode_value(r.as_bytes()).map_err(|_| BAD))
            .transpose()?;
        require(old.as_ref() == prev, CONFLICT)?;
        tx.execute(
            "INSERT OR REPLACE INTO app_settings VALUES(?,?,?,?)",
            params![scope, key, canonical(value)?, now()],
        )?;
        tx.commit().map_err(|_| UNKNOWN)?;
        if matches!(key, "sync-v1-binding" | "bucket-crossing") && old.as_ref() != Some(value) {
            self.hub_revision.fetch_add(1, Ordering::AcqRel);
        }
        if matches!(key, "sync-v1-binding" | "bucket-binding") {
            s.refresh_publication()?;
        }
        s.changed();
        drop(s);
        if matches!(
            key,
            "sync-v1-binding" | "bucket-binding" | "bucket-crossing"
        ) && old.as_ref().is_none_or(|prior| {
            [
                "role",
                "stage",
                "epoch",
                "kind",
                "accountId",
                "paused",
                "revoked",
                "reason",
                "spaceChanged",
                "incarnation",
                "generation",
                "memberGeneration",
            ]
            .iter()
            .any(|field| prior[*field] != value[*field])
        }) {
            self.root.sync_settings_changed();
        }
        Ok(())
    }
    fn archive(&self, m: &Value, hash: &str) -> Result<PathBuf> {
        require(valid_digest(hash), BAD)?;
        let key = string(m, "key");
        require(plugin_key(key) && leaf(key), BAD)?;
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        Ok(s.path
            .join(if m["runtime"] == "static" {
                "themes"
            } else {
                "plugins"
            })
            .join(key)
            .join(format!("{hash}.zip")))
    }
    pub(super) fn package(&self, record: &Value) -> Result<Arc<Package>> {
        let m = &record["descriptor"];
        let package = if record["source"] == "bundled" {
            self.builtins
                .get(string(m, "key"))
                .cloned()
                .ok_or(UNAVAILABLE)?
        } else {
            self.indexed_package(record)?
        };
        require(
            package.digest == record["digest"] && package.manifest == *m,
            PACKAGE,
        )?;
        Ok(package)
    }
    pub(super) fn platform_files(&self) -> Result<records::Session<'_>> {
        self.root
            .record_session("platform", &self.device, true, true, &PlatformFiles)
    }
    fn prepare_selection(
        &self,
        p: &Package,
        installed: bool,
        enabled: bool,
        previous: Option<&Value>,
        proof: Option<&Value>,
    ) -> Result<(String, i64, Vec<u8>)> {
        let s = self.platform_files()?;
        let key = p.key();
        let path = format!("extensions/{key}/selection.json");
        let old = s.extension_file(&path, None)?;
        let revision = old.as_ref().map_or(0, |s| s.1);
        if let Some((_, _, body)) = &old {
            let mut current = selection::current(body, key, previous.ok_or(CONFLICT)?)?;
            if current["installed"] == true
                && current["sha256"] == p.digest
                && current.get("proof") == proof
            {
                current["installed"] = json!(installed);
                current["enabled"] = json!(enabled);
                return Ok((path, revision, encode(&current)?));
            }
        } else {
            require(previous.is_none(), CONFLICT)?
        }
        let selection = selection::write(&s, p, installed, enabled, proof)?;
        Ok((path, revision, encode(&selection)?))
    }
    fn commit_selection(&self, (path, revision, body): (String, i64, Vec<u8>)) -> Result<()> {
        self.platform_files()?
            .extension_file(&path, Some((&body, revision)))?;
        Ok(())
    }
    pub(super) fn publish(
        &self,
        p: &Package,
        installed: bool,
        enabled: bool,
        previous: Option<&Value>,
        proof: Option<&Value>,
    ) -> Result<()> {
        self.commit_selection(self.prepare_selection(p, installed, enabled, previous, proof)?)
    }
    fn upgrade(r: &Value, p: &Package) -> Result<()> {
        let m = &r["descriptor"];
        let next = &p.manifest;
        require(
            r["source"] == "user"
                && m["runtime"] == next["runtime"]
                && number(m, "dataSchemaVersion").max(1)
                    == number(next, "dataSchemaVersion").max(1)
                && m["storage"] == next["storage"]
                && m["retiredFields"] == next["retiredFields"]
                && array(m, "datasets")
                    .iter()
                    .all(|v| array(next, "datasets").contains(v)),
            CONFLICT,
        )?;
        for (name, op) in &operations(&r["descriptor"])? {
            if op.descriptor.api_contract_key.is_empty() {
                continue;
            }
            let next = p.operations.get(name).ok_or(CONFLICT)?;
            require(
                next.descriptor.api_contract_key == op.descriptor.api_contract_key
                    && next.descriptor.domain_operation_key == op.descriptor.domain_operation_key
                    && next.input.includes(&op.input)
                    && op.output.includes(&next.output)
                    && next.collection == op.collection
                    && op
                        .descriptor
                        .transports
                        .iter()
                        .all(|t| next.descriptor.transports.contains(t)),
                CONFLICT,
            )?;
        }
        Ok(())
    }
    fn candidate(
        &self,
        p: &Package,
        origin: Source,
        old: Option<&Value>,
        installed: bool,
        enabled: bool,
    ) -> Result<Value> {
        let source = origin.name();
        if let Source::Market(proof) = &origin {
            selection::identity(old, proof)?;
            require(
                proof["key"] == p.key()
                    && proof["version"] == p.manifest["version"]
                    && proof["sha256"] == p.digest,
                PACKAGE,
            )?;
            if installed
                && old.is_none_or(|r| r["proof"] != *proof || enabled && r["enabled"] != true)
            {
                self.admit_release(p.key(), proof)?;
            }
            if let Some(previous) = old
                && previous["digest"] != p.digest
            {
                require(
                    backup::release(string(&p.manifest, "version"))?
                        > backup::release(string(&previous["descriptor"], "version"))?,
                    CONFLICT,
                )?;
            }
        } else if source == "user" {
            selection::local(old)?;
        }
        require(
            self.setting(&format!("plugin-installation:{}", p.key()))?
                .as_ref()
                == old,
            CONFLICT,
        )?;
        if source == "user" {
            if installed && old.is_none_or(|v| v["installed"] != true) {
                require(
                    self.registry.lock().unwrap().len() < 128,
                    Error("installation_limit"),
                )?;
            }
            if let Some(previous) = old
                && previous["digest"] != p.digest
            {
                Self::upgrade(previous, p)?;
            }
        }
        let (installation, revision) = if let Some(v) = old {
            require(v["source"] == source, CONFLICT)?;
            (
                string(v, "installationId").to_string(),
                number(v, "revision").checked_add(1).ok_or(CONFLICT)?,
            )
        } else {
            (id()?, 0)
        };
        p.installation(&installation, revision, origin, installed, enabled)
    }
    fn store(&self, old: Option<&Value>, value: Value) -> Result<Value> {
        let key = string(&value["descriptor"], "key");
        let installed = value["installed"] == true;
        self.save(&format!("plugin-installation:{key}"), old, &value)?;
        if installed {
            self.registry
                .lock()
                .unwrap()
                .insert(key.into(), value.clone());
        } else {
            self.registry.lock().unwrap().remove(key);
        }
        if let Some(prior) = old {
            self.release_archive(prior, &value)?;
        }
        if value["descriptor"]["runtime"] == "static" {
            self.theme_revision.fetch_add(1, Ordering::Release);
        }
        if !installed || old.is_some_and(|v| v["installed"] != true) {
            self.root
                .detach_file_bindings(key, string(&value, "installationId"))?
        }
        Ok(value)
    }
    pub(super) fn stage(
        &self,
        verified: &Verified,
        old: Option<&Value>,
        enabled: bool,
        origin: Source,
    ) -> Result<Value> {
        let p = &verified.package;
        let record = self.candidate(p, origin, old, true, enabled)?;
        self.persist_package(verified, &record)?;
        self.save("extension-intent",self.setting("extension-intent")?.as_ref(),&json!({"key":p.key(),"digest":p.digest,"revision":record["revision"],"enabled":enabled}))?;
        Ok(record)
    }
    fn finish_intent(&self) -> Result<()> {
        if let Some(intent) = self.setting("extension-intent")?
            && intent.get("key").is_some()
        {
            self.save("extension-intent", Some(&intent), &json!({}))?;
        }
        Ok(())
    }

    fn validate_record(key: &str, record: &Value) -> Result<()> {
        require(
            shape(
                record,
                "format installationId revision descriptor digest source installed enabled",
                "origin proof",
            ) && record["format"] == 1
                && (if record["origin"] == "marketplace" {
                    record["source"] == "user"
                        && record["proof"]["key"] == key
                        && record["proof"]["sha256"] == record["digest"]
                        && record["proof"]["version"] == record["descriptor"]["version"]
                } else {
                    record.get("proof").is_none()
                        && (record["source"] == "bundled" && record.get("origin").is_none()
                            || record["source"] == "user" && record["origin"] == "local")
                })
                && is_id(string(record, "installationId"))
                && record["descriptor"]["key"] == key
                && valid_digest(string(record, "digest"))
                && plugin_key(key)
                && (record["installed"] == true || record["enabled"] == false)
                && record["revision"].as_i64().is_some_and(|r| r >= 0)
                && record["installed"].is_boolean()
                && record["enabled"].is_boolean(),
            BAD,
        )?;
        Ok(())
    }
    pub(super) fn load(self: &Arc<Self>) -> Result<()> {
        let _ = self.load_market();
        let mut after = String::new();
        loop {
            let rows = {
                let s = self.root.inner.lock().unwrap();
                let mut q=s.db[0].prepare("SELECT setting_key,value_json FROM app_settings WHERE scope=? AND setting_key GLOB 'plugin-installation:*' AND setting_key>? ORDER BY setting_key LIMIT 32")?;
                q.query_map([format!("device:{}", self.device), after.clone()], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
            };
            if rows.is_empty() {
                break;
            }
            for (name, raw) in rows {
                after = name;
                let key = after.trim_start_matches("plugin-installation:");
                let record = wire::decode_value(raw.as_bytes())
                    .map_err(|_| BAD)
                    .and_then(|v| {
                        Self::validate_record(key, &v)?;
                        require(
                            (v["source"] == "bundled") == self.builtins.contains_key(key),
                            BAD,
                        )?;
                        Ok(v)
                    });
                match record {
                    Ok(v) if v["installed"] == true => {
                        self.registry.lock().unwrap().insert(key.into(), v);
                    }
                    Err(_) => {
                        self.hub
                            .lock()
                            .unwrap()
                            .issues
                            .insert(key.into(), "invalid_installation".into());
                    }
                    _ => {}
                }
            }
        }
        for (key, p) in &self.builtins {
            if self.hub.lock().unwrap().issues.contains_key(key) {
                continue;
            }
            let previous = self.previous(key);
            if previous.as_ref().is_none_or(|r| r["digest"] != p.digest) {
                let record = self.candidate(
                    p,
                    Source::Bundled,
                    previous.as_ref(),
                    true,
                    previous.as_ref().is_none_or(|r| r["enabled"] == true),
                )?;
                self.store(previous.as_ref(), record)?;
            }
        }
        self.trusted
            .store(self.trust(None)?["value"] == "trusted", Ordering::Release);
        self.reconcile()?;
        self.refresh();
        Ok(())
    }
    fn reconcile(&self) -> Result<()> {
        let mut after = String::new();
        loop {
            let paths = {
                let s = self.root.inner.lock().unwrap();
                let mut q=s.db[1].prepare("SELECT logical_path FROM managed_files WHERE module_key='platform' AND logical_path LIKE 'extensions/%/selection.json' AND deleted_at IS NULL AND logical_path>? ORDER BY logical_path LIMIT 32")?;
                q.query_map([&after], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            if paths.is_empty() {
                break;
            }
            for path in paths {
                after.clone_from(&path);
                self.reconcile_path(&path);
            }
        }
        self.finish_intent()
    }
    fn reconcile_path(&self, path: &str) {
        let key = path.split('/').nth(1).unwrap_or("");
        if !plugin_key(key) || reserved(key) || self.builtins.contains_key(key) {
            return;
        }
        match self.receive_selection(path) {
            Err(error)
                if matches!(
                    error,
                    selection::WAITING | CHANGED | Error("insufficient_space")
                ) =>
            {
                self.archives
                    .waiting
                    .lock()
                    .unwrap()
                    .insert(key.into(), error.0.into());
            }
            Err(error) => {
                self.hub
                    .lock()
                    .unwrap()
                    .issues
                    .insert(key.into(), error.0.into());
            }
            Ok(()) => {
                self.archives.waiting.lock().unwrap().remove(key);
                self.archives.resumes.lock().unwrap().remove(key);
                self.hub.lock().unwrap().issues.remove(key);
            }
        }
    }
    pub(super) fn reconcile_changes(self: &Arc<Self>, files: BTreeSet<String>) -> Result<()> {
        let mut roots = BTreeSet::new();
        {
            let stores = self.root.inner.lock().unwrap();
            let mut stmt=stores.db[1].prepare("SELECT logical_path FROM managed_files WHERE module_key='platform' AND file_id=? AND deleted_at IS NULL")?;
            for id in files {
                if let Some(path) = stmt.query_row([id], |r| r.get::<_, String>(0)).optional()?
                    && let Some((key, rest)) = path
                        .strip_prefix("extensions/")
                        .and_then(|s| s.split_once('/'))
                    && plugin_key(key)
                    && (rest == "selection.json"
                        || self.archives.waiting.lock().unwrap().contains_key(key))
                {
                    roots.insert(format!("extensions/{key}/selection.json"));
                }
            }
        }
        if !roots.is_empty() {
            let _guard = self.mutation.lock().unwrap();
            for path in roots {
                self.reconcile_path(&path);
            }
            self.refresh();
        }
        Ok(())
    }
    fn receive_selection(&self, path: &str) -> Result<()> {
        let s = self.platform_files()?;
        let (_, revision, bytes) = s.extension_file(path, None)?.ok_or(BAD)?;
        let key = path.split('/').nth(1).ok_or(BAD)?;
        require(
            plugin_key(key)
                && !reserved(key)
                && !self.builtins.contains_key(key)
                && path == format!("extensions/{key}/selection.json"),
            BAD,
        )?;
        let previous = self.previous(key);
        let v = selection::read(&bytes, key, previous.as_ref(), |proof| {
            self.admit_release(key, proof)
        })?;
        let hash = string(&v, "sha256");
        if v["installed"] == false
            && previous.as_ref().is_some_and(|r| {
                r["installed"] == false && r["digest"] == hash && r["origin"] == v["origin"]
            })
        {
            self.hub.lock().unwrap().issues.remove(key);
            return Ok(());
        }
        let same = previous.as_ref().is_some_and(|r| {
            r["installed"] == v["installed"]
                && r["enabled"] == v["enabled"]
                && r["digest"] == v["sha256"]
                && r["proof"] == v["proof"]
                && r["origin"] == v["origin"]
        });
        if same && self.package(previous.as_ref().ok_or(BAD)?).is_ok() {
            return Ok(());
        }
        let verified = selection::receive(self, &s, &v)?;
        let package = &verified.package;
        require(
            package.key() == key
                && s.extension_file(path, None)?
                    .is_some_and(|row| row.1 == revision),
            CHANGED,
        )?;
        if same {
            let record = previous.as_ref().ok_or(BAD)?;
            require(record["descriptor"] == package.manifest, PACKAGE)?;
            return self.persist_package(&verified, record);
        }
        if v["installed"] == true && self.permitted() {
            package.service(false)?;
        }
        let previous = previous.as_ref();
        let record = self.candidate(
            package,
            if v["origin"] == "marketplace" {
                Source::Market(v["proof"].clone())
            } else {
                Source::Local
            },
            previous,
            v["installed"] == true,
            v["enabled"] == true,
        )?;
        if v["installed"] == true {
            self.persist_package(&verified, &record)?;
        }
        self.store(previous, record)?;
        self.hub.lock().unwrap().issues.remove(key);
        Ok(())
    }
    pub(super) fn previous(&self, key: &str) -> Option<Value> {
        let entry = self.registry.lock().unwrap().get(key).cloned();
        entry.or_else(|| {
            self.setting(&format!("plugin-installation:{key}"))
                .ok()
                .flatten()
                .filter(|v| {
                    v["installed"] == false
                        && v["source"] == "user"
                        && Self::validate_record(key, v).is_ok()
                })
        })
    }
    pub(super) fn bound(&self, b: &Binding) -> bool {
        let Ok(Some(record)) = self.setting(&format!("plugin-installation:{}", b.key())) else {
            return false;
        };
        if record["revision"] != b.revision
            || record["installationId"] != b.installation
            || record["digest"] != b.package.digest
            || record["enabled"] != true
            || record["installed"] != true
            || record["descriptor"] != b.package.manifest
        {
            return false;
        }
        b.builtin || self.archive_current(&record)
    }
    pub(super) fn providers(&self, p: &Package) -> Result<Vec<Weak<Binding>>> {
        let mut result = vec![];
        for (group, key) in [("dependencies", "key"), ("apiDependencies", "provider")] {
            for dep in array(&p.manifest, group) {
                if dep["required"] != true {
                    continue;
                }
                let candidate = self.binding(string(dep, key)).ok().filter(|provider| {
                    provider.key() != p.key()
                        && (key == "key"
                            || provider.package.operations.values().any(|op| {
                                op.descriptor.api_contract_key == dep["apiContractKey"]
                                    && op.descriptor.domain_operation_key == dep["operationKey"]
                            }))
                });
                let provider = candidate.ok_or(UNAVAILABLE)?;
                if !result
                    .iter()
                    .any(|entry: &Weak<Binding>| entry.as_ptr() == Arc::as_ptr(&provider))
                {
                    result.push(Arc::downgrade(&provider));
                }
            }
        }
        Ok(result)
    }
    fn attach(self: &Arc<Self>, record: &Value) -> Result<()> {
        let builtin = record["source"] == "bundled";
        require(
            record["enabled"] == true
                && record["installed"] == true
                && (builtin || self.permitted()),
            DENIED,
        )?;
        if record["origin"] == "marketplace" {
            self.admit_release(string(&record["descriptor"], "key"), &record["proof"])?;
        }
        let p = self.package(record)?;
        compatible(&p.manifest)?;
        require(
            self.environment(EnvironmentSupport::decode(&p.manifest["environments"]).as_ref()),
            UNAVAILABLE,
        )?;
        let dependencies = self.providers(&p)?;
        if !p.manifest["storage"].is_null() {
            self.root
                .declare_records(p.key(), &encode(&p.manifest["storage"])?)?
        }
        let native_assistant = builtin
            && p.key() == "assistant"
            && p.operations.is_empty()
            && matches!(array(&p.manifest, "views"), [view] if view["key"] == "main")
            && p.manifest["storage"].is_null()
            && p.manifest["calendarSource"].is_null()
            && [
                "operations",
                "collections",
                "providedApis",
                "apiDependencies",
                "configuration",
                "intervals",
                "entitySources",
                "entitySourceIntents",
                "notificationSources",
                "searchSources",
            ]
            .iter()
            .all(|key| array(&p.manifest, key).is_empty());
        let service = if native_assistant {
            None
        } else {
            if !builtin {
                self.safety.lock().unwrap().mark(Some(&p))?
            }
            let service = p.service(builtin);
            if !builtin {
                self.safety.lock().unwrap().mark(None)?
            }
            service?
        };
        let b = Arc::new(Binding {
            activation: id()?,
            owner: Arc::downgrade(self),
            package: p,
            installation: string(record, "installationId").into(),
            revision: number(record, "revision"),
            builtin,
            file_reader: Default::default(),
            active: AtomicBool::new(true),
            service,
            registration: Mutex::default(),
            dependencies,
        });
        let mut defs = vec![];
        for o in b.package.operations.values() {
            let mut d = o.descriptor.clone();
            if !builtin && o.collection.is_some() && self.options.backend == "docker" {
                d.workbench_collection = Some(Arc::new(|ctx| allowed(ctx, true, false)));
            }
            let key = d.operation_key.clone();
            let weak = Arc::downgrade(&b);
            let env = d.environments.clone();
            let op = key.clone();
            d.available = Some(Arc::new(move |ctx| {
                weak.upgrade().is_some_and(|b| {
                    b.live()
                        && b.owner.upgrade().is_some_and(|h| {
                            h.environment(env.as_ref()) && h.external(ctx, &b, &op)
                        })
                })
            }));
            let weak = Arc::downgrade(&b);
            defs.push(Definition {
                descriptor: d,
                call: Arc::new(move |ctx, input| {
                    let Some(b) = weak.upgrade() else {
                        return CallEffect::failure(fault(DENIED));
                    };
                    let Some(h) = b.owner.upgrade() else {
                        return CallEffect::failure(fault(DENIED));
                    };
                    match h.operation(ctx, &b, &key, input) {
                        Ok(v) => v,
                        Err(e) => CallEffect::failure(fault(e)),
                    }
                }),
            });
        }
        if !defs.is_empty() {
            let weak = Arc::downgrade(&b);
            let reg = self
                .directory
                .register(
                    defs,
                    Some(Arc::new(move |_| {
                        checked(weak.upgrade().is_some_and(|b| b.current()))
                    })),
                )
                .map_err(|_| CONFLICT)?;
            *b.registration.lock().unwrap() = Some(reg);
        }
        self.bindings
            .lock()
            .unwrap()
            .insert(b.key().into(), b.clone());
        if record["descriptor"]["runtime"] == "static" {
            self.theme_revision.fetch_add(1, Ordering::Release);
        }
        self.schedule(&b);
        self.controls_changed();
        Ok(())
    }
    pub(super) fn detach_all(&self) {
        let old = std::mem::take(&mut *self.bindings.lock().unwrap());
        for binding in old.values() {
            binding.close()
        }
        self.views.lock().unwrap().clear();
        self.hub.lock().unwrap().reset();
        self.wake.notify_all()
    }
    pub(super) fn refresh(self: &Arc<Self>) {
        self.retire();
        let mut pending = self.registry.lock().unwrap().clone();
        pending.retain(|key, r| {
            r["installed"] == true
                && r["enabled"] == true
                && !self.bindings.lock().unwrap().contains_key(key)
                && !self.hub.lock().unwrap().issues.contains_key(key)
        });
        loop {
            let count = pending.len();
            pending.retain(|key, r| {
                let result = self.attach(r);
                let mut hub = self.hub.lock().unwrap();
                if let Err(e) = result {
                    hub.activation_errors.insert(key.clone(), e.0.into());
                    true
                } else {
                    hub.activation_errors.remove(key);
                    false
                }
            });
            if count == pending.len() {
                break;
            }
        }
        self.changed()
    }
    pub(super) fn retire(&self) {
        loop {
            let bindings = self.bindings.lock().unwrap().clone();
            let mut retired = false;
            for (key, b) in bindings {
                if b.current() && !self.hub.lock().unwrap().issues.contains_key(&key) {
                    continue;
                }
                b.close();
                self.bindings.lock().unwrap().remove(&key);
                self.views.lock().unwrap().retire(&key);
                self.hub.lock().unwrap().retire(&key);
                self.controls_changed();
                if b.package.manifest["runtime"] == "static" {
                    self.theme_revision.fetch_add(1, Ordering::Release);
                }
                retired = true;
            }
            if !retired {
                break;
            }
        }
    }
}
impl Host {
    pub fn shared_applied(self: &Arc<Self>) -> Result<()> {
        let _guard = self.mutation.lock().unwrap();
        self.reconcile()?;
        self.refresh();
        Ok(())
    }
    fn can_resume_builtin(&self, key: &str, record: &Value) -> bool {
        if record["source"] != "bundled"
            || record["installed"] != true
            || record["enabled"] != false
            || record["descriptor"]["key"] != key
            || self.hub.lock().unwrap().issues.contains_key(key)
        {
            return false;
        }
        let Ok(package) = self.package(record) else {
            return false;
        };
        {
            let safety = self.safety.lock().unwrap();
            let suspect = safety.suspect();
            if suspect["key"] == key && suspect["digest"] == package.digest {
                return false;
            }
        }
        compatible(&package.manifest).is_ok()
            && self
                .environment(EnvironmentSupport::decode(&package.manifest["environments"]).as_ref())
            && self.providers(&package).is_ok()
    }
    fn list(&self, v: &Value) -> Result<Value> {
        require(
            shape(v, "", "kind limit cursor")
                && matches!(string(v, "kind"), "" | "theme" | "plugin"),
            INVALID,
        )?;
        let kind = if v["kind"] == "theme" {
            "theme"
        } else {
            "plugin"
        };
        let limit = v["limit"].as_u64().unwrap_or(16) as usize;
        require((1..=16).contains(&limit), INVALID)?;
        let records = self.registry.lock().unwrap().clone();
        let registry = digest(encode(&records)?);
        let offset = if let Some(cursor) = v["cursor"].as_str() {
            let cursor: Value = serde_json::from_slice(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(cursor)
                    .map_err(|_| INVALID)?,
            )
            .map_err(|_| INVALID)?;
            require(
                cursor["context"] == self.context
                    && cursor["kind"] == kind
                    && cursor["registry"] == registry,
                CONFLICT,
            )?;
            cursor["offset"].as_u64().ok_or(INVALID)? as usize
        } else {
            0
        };
        let mut items = vec![];
        for (k, r) in records {
            let m = &r["descriptor"];
            if (kind == "theme") != (m["runtime"] == "static") {
                continue;
            }
            let active = self.binding(&k).is_ok();
            let bundled = r["source"] == "bundled";
            let available = active || self.can_resume_builtin(&k, &r);
            let mut views = array(m, "views").to_vec();
            for view in &mut views {
                view["available"] = json!(active)
            }
            let mut item = json!({"key":k,"kind":kind,"context":self.context,"installationId":r["installationId"],"revision":r["revision"],"format":1,"name":m["name"],"version":m["version"],"minAppVersion":m["minAppVersion"],"storedDataSchemaVersion":number(m,"dataSchemaVersion"),"installed":r["installed"],"enabled":r["enabled"],"bundled":bundled,"trustedBuiltin":bundled && available,"registered":active,"available":available,"views":views,"appearance":m["appearance"],"maxInstances":m["maxInstances"],"configurable":(!bundled || active) && !array(m,"configuration").is_empty()});
            if !bundled {
                item["hasCollections"] = json!(!array(m, "collections").is_empty());
                item["calendarSource"] = json!(!m["calendarSource"].is_null());
            }
            if active && m.get("searchSources").is_some() {
                let binding = self.binding(&k)?;
                let mut sources = vec![];
                for source in array(m, "searchSources") {
                    sources.push(self.search_preference(&binding, source, None, None)?);
                }
                item["searchSources"] = json!(sources);
            }
            for field in [
                "appIcon",
                "description",
                "defaultViewKey",
                "dataSchemaVersion",
                "environments",
            ] {
                if !m[field].is_null() {
                    item[field] = m[field].clone()
                }
            }
            if r["source"] == "user" && !self.permitted() {
                item["pendingTrust"] = json!(true)
            }
            let hub = self.hub.lock().unwrap();
            if let Some(issue) = self.archives.waiting.lock().unwrap().get(&k) {
                item["syncError"] = json!(issue);
            }
            if let Some(issue) = hub.issues.get(&k) {
                item["syncError"] = json!(issue);
                item["issue"] = json!(issue);
            } else if !active && r["enabled"] == true {
                item["issue"] = json!(
                    hub.activation_errors
                        .get(&k)
                        .map_or("not_registered", String::as_str)
                );
            }
            items.push(item)
        }
        require(offset == 0 || offset < items.len(), INVALID)?;
        let end = items.len().min(offset + limit);
        let next = if end < items.len() {
            json!(
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(encode(
                    &json!({"context":self.context,"kind":kind,"registry":registry,"offset":end})
                )?)
            )
        } else {
            Value::Null
        };
        Ok(json!({"items":items[offset..end],"nextCursor":next}))
    }

    fn apply_package(
        self: &Arc<Self>,
        verified: &Verified,
        ctx: &Context,
        v: &Value,
        inspect: bool,
        origin: Source,
    ) -> Result<Value> {
        let p = &verified.package;
        let m = &p.manifest;
        let key = p.key();
        let kind = if m["runtime"] == "static" {
            "theme"
        } else {
            "plugin"
        };
        require(string(v, "kind").is_empty() || v["kind"] == kind, INVALID)?;
        require(
            (string(v, "key").is_empty() || v["key"] == key)
                && !reserved(key)
                && !self.builtins.contains_key(key),
            CONFLICT,
        )?;
        let old = self.previous(key);
        let prev = old.as_ref().unwrap_or(&Value::Null);
        if inspect {
            let issue = compatible(m).err().map(|e| e.0);
            let mut result = json!({"format":1,"key":key,"name":m["name"],"version":m["version"],"kind":kind,"digest":p.digest,"minAppVersion":m["minAppVersion"],"storedDataSchemaVersion":number(&prev["descriptor"],"dataSchemaVersion"),"issue":issue,"context":self.context,"environments":m["environments"],"activationAvailable":issue.is_none()&&self.environment(EnvironmentSupport::decode(&m["environments"]).as_ref()),"selected":prev["installed"]==true&&prev["digest"]==p.digest,"expectedRevision":prev["revision"],"installed":prev["installed"]==true});
            if kind == "plugin" {
                result["dataSchemaVersion"] = json!(m["dataSchemaVersion"].as_i64().unwrap_or(1))
            } else {
                result["appearance"] = m["appearance"].clone()
            }
            return Ok(result);
        }
        require(self.permitted(), DENIED)?;
        require(prev["revision"] == v["expectedRevision"], CONFLICT)?;
        compatible(m)?;
        let enable = if prev["installed"] == true {
            prev["enabled"] == true
        } else {
            v["enable"] == true
        };
        if enable {
            let safety = self.safety.lock().unwrap();
            let suspect = safety.suspect();
            require(
                !(suspect["key"] == key && suspect["digest"] == p.digest),
                CONFLICT,
            )?;
            drop(safety);
            self.providers(&p)?;
        }
        p.service(false)?;
        p.copy_to(&mut std::io::sink())?;
        let plan = self.prepare_selection(p, true, enable, old.as_ref(), origin.proof())?;
        let _guard = self.mutation.lock().unwrap();
        require(
            allowed(ctx, self.options.backend == "docker", true) && self.permitted(),
            DENIED,
        )?;
        verified.check(self)?;
        if let Source::Market(proof) = &origin {
            self.confirm_catalog(key, proof, &v["floor"])?;
        }
        let record = self.stage(verified, old.as_ref(), enable, origin)?;
        self.commit_selection(plan)?;
        let record = self.store(old.as_ref(), record).map_err(|_| UNKNOWN)?;
        self.finish_intent().map_err(|_| UNKNOWN)?;
        self.hub.lock().unwrap().issues.remove(key);
        self.refresh();
        Ok(record)
    }
    fn switch(self: &Arc<Self>, op: &str, v: &Value) -> Result<Value> {
        require(
            plugin_key(string(v, "key"))
                && match op {
                    "platform.plugins.enable" => {
                        shape(v, "key revision enabled", "")
                            && v["revision"].is_i64()
                            && v["enabled"].is_boolean()
                    }
                    "platform.plugins.uninstall" => {
                        shape(v, "key revision", "") && v["revision"].is_i64()
                    }
                    _ => {
                        shape(v, "key context version", "uninstall")
                            && is_id(string(v, "version"))
                            && v.get("uninstall").is_none_or(Value::is_boolean)
                    }
                },
            INVALID,
        )?;
        let key = string(v, "key");
        let previous = self.previous(key).ok_or(MISSING)?;
        let installed = op != "platform.plugins.uninstall" && v["uninstall"] != true;
        let enabled = installed && v["enabled"] == true;
        let rescue = op == "platform.extensions.rescue";
        if rescue {
            require(
                v["context"] == self.context
                    && is_id(string(v, "version"))
                    && (self.safety.lock().unwrap().safe()
                        || self.hub.lock().unwrap().issues.contains_key(key)),
                CONFLICT,
            )?
        } else {
            require(
                previous["revision"] == v["revision"] && previous["installed"] == true,
                CONFLICT,
            )?
        }
        let user = previous["source"] == "user";
        require(user || installed, DENIED)?;
        if enabled {
            require(!user || self.permitted(), DENIED)?
        }
        let record = if rescue {
            let s = self.platform_files()?;
            let path = format!("extensions/{key}/selection.json");
            let (_, rev, bytes) = s.extension_file(&path, None)?.ok_or(MISSING)?;
            let ack = s.execute(
                "files.lookup",
                &encode(&json!({"path":path,"logicalOnly":true}))?,
            )?;
            require(ack["versionId"] == v["version"] && user, CONFLICT)?;
            let mut selection = selection::current(&bytes, key, &previous)?;
            selection["enabled"] = json!(false);
            selection["installed"] = json!(installed);
            let mut next = previous.clone();
            next["revision"] = json!(
                number(&previous, "revision")
                    .checked_add(1)
                    .ok_or(CONFLICT)?
            );
            next["installed"] = json!(installed);
            next["enabled"] = json!(false);
            require(canonical(&next)?.len() <= 131072, PACKAGE)?;
            s.extension_file(&path, Some((&encode(&selection)?, rev)))?;
            self.store(Some(&previous), next)?
        } else {
            let p = self.package(&previous)?;
            if enabled {
                compatible(&p.manifest)?;
                self.providers(&p)?;
            }
            let record = self.candidate(
                &p,
                if previous["origin"] == "marketplace" {
                    Source::Market(previous["proof"].clone())
                } else if user {
                    Source::Local
                } else {
                    Source::Bundled
                },
                Some(&previous),
                installed,
                enabled,
            )?;
            if user {
                self.publish(&p, installed, enabled, Some(&previous), record.get("proof"))?
            }
            self.store(Some(&previous), record)?
        };
        self.refresh();
        Ok(if rescue { json!({"ok":true}) } else { record })
    }
    pub(super) fn manage(self: &Arc<Self>, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        let _extension = (!matches!(
            op,
            "platform.plugins.list"
                | "platform.plugins.compatibility"
                | "platform.extensions.trust.status"
                | "platform.plugins.sync-status"
        ))
        .then(|| self.extension_control.lock().unwrap());
        if management_write(op) {
            require(
                !ctx.read_only && allowed(ctx, self.options.backend == "docker", true),
                DENIED,
            )?;
        }
        if matches!(op, "platform.plugins.inspect" | "platform.plugins.install") {
            return self.install_package(ctx, v, op.ends_with("inspect"));
        }
        let _guard = self.mutation.lock().unwrap();
        match op {
            "platform.plugins.list" => self.list(v),
            "platform.plugins.compatibility" => {
                require(shape(v, "", "minAppVersion"), INVALID)?;
                if v["minAppVersion"].is_null() {
                    let builtins=self.builtins.values().map(|package|{
                        let m=&package.manifest;
                        json!({"key":m["key"],"kind":if m["runtime"]=="static"{"theme"}else{"plugin"},"name":m["name"],"format":m["format"],"version":m["version"],"minAppVersion":m["minAppVersion"],"issue":compatible(m).err().map_or("",|e|e.0)})
                    }).collect::<Vec<_>>();
                    Ok(json!({"appVersion":APP_VERSION,"builtins":builtins}))
                } else {
                    require(v["minAppVersion"].is_string(), INVALID)?;
                    Ok(
                        json!({"appVersion":APP_VERSION,"issue":compatible(v).err().map_or("",|e|e.0)}),
                    )
                }
            }

            "platform.plugins.enable"
            | "platform.plugins.uninstall"
            | "platform.extensions.rescue" => self.switch(op, v),
            "platform.extensions.trust.status" => {
                require(shape(v, "", ""), INVALID)?;
                self.trust(None)
            }
            "platform.extensions.trust.set" => {
                if v["value"] == "trusted" {
                    self.reconcile()?;
                }
                let status = self.trust(Some(v))?;
                self.trusted
                    .store(status["value"] == "trusted", Ordering::Release);
                self.refresh();
                Ok(status)
            }
            "platform.plugins.sync-status" => {
                require(shape(v, "", ""), INVALID)?;
                let pending = self.platform_files()?.execute("files.pending", b"null")?;
                let issues = self.hub.lock().unwrap().issues.clone();
                Ok(
                    json!({"pendingRequests":pending,"issues":issues,"pendingSelections":self.archives.waiting.lock().unwrap().clone()}),
                )
            }
            "platform.plugins.report-failure" => {
                require(
                    shape(v, "key installationId revision stage code", "")
                        && matches!(string(v, "stage"), "load" | "run")
                        && matches!(
                            string(v, "code"),
                            "extension_timeout" | "runtime_failed" | "load_failed"
                        ),
                    INVALID,
                )?;
                let b = self.binding(string(v, "key"))?;
                require(
                    v["installationId"] == b.installation && v["revision"] == b.revision,
                    CONFLICT,
                )?;
                self.hub
                    .lock()
                    .unwrap()
                    .issues
                    .insert(b.key().into(), string(v, "code").into());
                self.retire();
                Ok(json!({"ok":true}))
            }
            op if op.starts_with("platform.safety.") => {
                self.safety
                    .lock()
                    .unwrap()
                    .status(self, op, v, ctx.browser_session)
            }
            _ => Err(UNAVAILABLE),
        }
    }
    pub(super) fn configuration(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        let managed = op.starts_with("platform.");
        let write = op.ends_with("write");
        if write || managed {
            let required = match (managed, write) {
                (true, true) => {
                    "context key installationId installationRevision requestId revision values"
                }
                (true, false) => "context key installationId installationRevision",
                _ => "requestId revision values",
            };
            require(shape(v, required, ""), INVALID)?
        }
        let b = if managed {
            let b = self.binding(string(v, "key"))?;
            require(
                v["context"] == self.context
                    && v["installationId"] == b.installation
                    && v["installationRevision"] == b.revision,
                CONFLICT,
            )?;
            b
        } else {
            caller(ctx)?.binding.clone()
        };
        if op == "platform.extensions.usage" {
            require(!b.builtin, DENIED)?;
            let manifest = &b.package.manifest;
            return Ok(
                json!({"collections":array(manifest,"collections"),"indexes":array(manifest,"recordIndexes"),"search":array(manifest,"recordSearch")}),
            );
        }
        let fields = array(&b.package.manifest, "configuration");
        require(!fields.is_empty(), DENIED)?;
        let key = format!("plugin-configuration:{}", b.installation);
        let old = self.setting(&key)?;
        let mut snapshot = old
            .clone()
            .unwrap_or_else(|| json!({"revision":0,"requestId":null,"values":{}}));
        let values = snapshot["values"].as_object_mut().ok_or(INVALID)?;
        for field in fields {
            values
                .entry(string(field, "key"))
                .or_insert_with(|| field["initial"].clone());
        }
        if let Some(map) = snapshot.as_object_mut() {
            for k in ["format", "owner", "installationId"] {
                map.remove(k);
            }
        }
        if !write {
            if !managed {
                require(v.is_null(), INVALID)?;
                return Ok(snapshot);
            }
            let mut entries = fields.to_vec();
            for f in &mut entries {
                f.as_object_mut().unwrap().remove("initial");
            }
            return Ok(json!({"fields":entries,"snapshot":snapshot}));
        }
        require(
            is_id(string(v, "requestId"))
                && v["values"]
                    .as_object()
                    .is_some_and(|a| a.len() == fields.len())
                && fields
                    .iter()
                    .all(|f| config_valid(f, &v["values"][string(f, "key")])),
            INVALID,
        )?;
        if v["requestId"] == snapshot["requestId"] {
            require(
                snapshot["values"] == v["values"]
                    && number(&snapshot, "revision") == number(v, "revision") + 1,
                CONFLICT,
            )?;
            return Ok(snapshot);
        }
        require(v["revision"] == snapshot["revision"], CONFLICT)?;
        snapshot = json!({"revision":number(v,"revision")+1,"requestId":v["requestId"],"values":v["values"]});
        let mut stored = snapshot.clone();
        stored["format"] = json!(1);
        stored["owner"] = json!(b.key());
        stored["installationId"] = json!(b.installation);
        require(canonical(&stored)?.len() <= 16384, LARGE)?;
        self.save(&key, old.as_ref(), &stored)?;
        require(b.current(), UNKNOWN)?;
        Ok(snapshot)
    }
}
