use super::*;
const HORIZON: i64 = 30 * 86400000;
fn ms() -> i64 {
    reeflat_contract::now_ms() as i64
}
#[derive(Default)]
pub(super) struct Reminders {
    started: i64,
    revision: u64,
    account: String,
    clicks: BTreeMap<String, (Instant, String, String, String)>,
    fallbacks: BTreeMap<String, (Instant, String, i64)>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    format: i64,
    enabled: bool,
    show_preview: bool,
    version: i64,
    enabled_at: i64,
}
#[derive(Serialize, Deserialize)]
struct DesktopClick {
    space: String,
    generation: String,
    account: String,
    job: String,
    state: String,
    version: i64,
    expires: i64,
}

impl ApplicationSettings {
    fn desktop_clicks<T>(
        &self,
        apply: impl FnOnce(&mut BTreeMap<String, DesktopClick>) -> (T, bool),
    ) -> Result<T> {
        self.change("desktop-notification-clicks", 16384, |raw| {
            let mut clicks = if raw.is_empty() {
                BTreeMap::new()
            } else {
                wire::decode(raw).map_err(|_| BAD)?
            };
            let (result, changed) = apply(&mut clicks);
            Ok((
                result,
                changed.then(|| serde_json::to_vec(&clicks)).transpose()?,
            ))
        })
    }

    pub fn desktop_notification_workspace(&self, token: &str) -> Result<Option<String>> {
        if !desktop_click_token(token) {
            return Ok(None);
        }
        let time = ms();
        self.desktop_clicks(|clicks| {
            let space = clicks
                .get(&digest(token))
                .filter(|click| click.expires > time)
                .map(|click| click.space.clone());
            (space, false)
        })
    }

    fn take_desktop_click(
        &self,
        token: &str,
        scope: (&str, &str, &str),
        time: i64,
    ) -> Result<DesktopClick> {
        require(desktop_click_token(token), INVALID)?;
        let policy = self.notification_policy(None)?;
        require(policy["enabled"] == true, MISSING)?;
        self.desktop_clicks(|clicks| {
            let hash = digest(token);
            let matches = clicks.get(&hash).is_some_and(|click| {
                click.expires > time
                    && (
                        click.space.as_str(),
                        click.generation.as_str(),
                        click.account.as_str(),
                    ) == scope
                    && click.version == number(&policy, "version")
            });
            let click = if matches { clicks.remove(&hash) } else { None };
            (click, matches)
        })?
        .ok_or(MISSING)
    }

    pub fn notification_policy(&self, change: Option<&Value>) -> Result<Value> {
        self.change("notifications", 512, |raw| {
            let mut p: Policy = if raw.is_empty() {
                Policy {
                    format: 1,
                    enabled: false,
                    show_preview: false,
                    version: 1,
                    enabled_at: 0,
                }
            } else {
                wire::decode(raw).map_err(|_| BAD)?
            };
            require(
                p.format == 1
                    && (1..=wire::SAFE).contains(&p.version)
                    && (0..=253402300799999).contains(&p.enabled_at)
                    && p.enabled == (p.enabled_at > 0),
                BAD,
            )?;
            let mut next = None;
            if let Some(v) = change {
                require(
                    shape(v, "enabled showPreview state", "") && valid_digest(string(v, "state")),
                    INVALID,
                )?;
                require(v["state"] == digest(raw), CONFLICT)?;
                let enabled = v["enabled"].as_bool().ok_or(INVALID)?;
                let preview = v["showPreview"].as_bool().ok_or(INVALID)?;
                if p.enabled != enabled || p.show_preview != preview {
                    require(p.version < wire::SAFE, BAD)?;
                    if p.enabled != enabled {
                        p.enabled_at = if enabled { ms() } else { 0 }
                    }
                    p.enabled = enabled;
                    p.show_preview = preview;
                    p.version += 1;
                    next = Some(serde_json::to_vec(&p)?);
                }
            }
            let mut result = json!(p);
            result["state"] = json!(digest(next.as_deref().unwrap_or(raw)));
            Ok((result, next))
        })
    }
}
fn job_state(id: &str, hash: &str, generation: i64) -> String {
    digest(format!("{id}:{hash}:{generation}"))
}
fn fire_at(v: &Value) -> Result<i64> {
    let micros = wire::parse_utc_time(string(v, "fireAt")).map_err(|_| INVALID)?;
    require(
        (0..=253402300799999000).contains(&micros) && micros % 1000 == 0,
        INVALID,
    )?;
    Ok(micros / 1000)
}
fn bounds(provider: usize, total: usize, bytes: usize) -> Result<()> {
    require(
        provider <= 256 && total <= 4096 && bytes <= 32 * 1024 * 1024,
        LARGE,
    )
}
fn reconcile(
    db: &Connection,
    install: &str,
    module: &str,
    items: &[(String, Value)],
    time: i64,
) -> Result<()> {
    bounds(items.len(), 0, 0)?;
    let tx = db.unchecked_transaction()?;
    let mut remaining = tx
        .prepare(
            "SELECT job_id FROM notification_jobs WHERE module_key=? AND schedule_state='planned'",
        )?
        .query_map([module], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    let mut seen = BTreeSet::new();
    for (source, v) in items {
        let id = string(v, "id");
        let occurrence = string(v, "occurrenceKey");
        let fire = fire_at(v)?;
        require(
            shape(v, "id occurrenceKey fireAt title body", "target")
                && is_id(id)
                && is_id(install)
                && reeflat_contract::schema::plugin_key(module)
                && reeflat_contract::schema::plugin_key(source)
                && !occurrence.contains('\0')
                && (1..=128).contains(&occurrence.encode_utf16().count())
                && seen.insert((id, occurrence)),
            INVALID,
        )?;
        for (key, limit) in [("title", 512), ("body", 1024)] {
            require(shape(&v[key], "zh en", ""), INVALID)?;
            for lang in ["zh", "en"] {
                let value = v[key][lang].as_str().ok_or(INVALID)?;
                require(
                    !value.contains('\0')
                        && (key == "body" || !value.trim().is_empty())
                        && value.encode_utf16().count() <= limit,
                    INVALID,
                )?;
            }
        }
        let key = digest(
            wire::marshal_json(&json!([install, module, id, occurrence, fire]))
                .map_err(|_| INVALID)?,
        );
        remaining.remove(&key);
        if fire < time - HORIZON {
            continue;
        }
        let payload = String::from_utf8(
            wire::marshal_json(&json!({"title":v["title"],"body":v["body"]}))
                .map_err(|_| INVALID)?,
        )
        .map_err(|_| INVALID)?;
        require(payload.len() <= 8192, LARGE)?;
        let target = v.get("target").map(canonical).transpose()?;
        let prev: Option<String> = tx
            .query_row(
                "SELECT source_key FROM notification_jobs WHERE job_id=?",
                [&key],
                |r| r.get(0),
            )
            .optional()?;
        require(prev.as_ref().is_none_or(|old| old == source), BAD)?;
        tx.execute("INSERT INTO notification_jobs VALUES(?,?,?,?,?,?,?,'planned',1,?,?,?,'none',NULL,NULL,NULL,?) ON CONFLICT(job_id) DO UPDATE SET schedule_generation=schedule_generation+1,schedule_state='planned',payload_json=excluded.payload_json,payload_hash=excluded.payload_hash,target_json=excluded.target_json,cleared_at=NULL,updated_at=excluded.updated_at WHERE delivery_state='none' AND (schedule_state!='planned' OR payload_hash!=excluded.payload_hash OR target_json IS NOT excluded.target_json)",params![key,install,module,source,id,occurrence,fire,payload,digest(&payload),target,time])?;
    }
    for key in remaining {
        tx.execute("UPDATE notification_jobs SET schedule_state='cancelled',cleared_at=coalesce(cleared_at,?),updated_at=? WHERE job_id=?",params![time,time,key])?;
    }
    tx.execute("DELETE FROM notification_jobs WHERE updated_at<? AND (schedule_state='cancelled' OR delivery_state!='none')",[time-HORIZON])?;
    let (total,bytes)=tx.query_row("SELECT count(*),coalesce(sum(length(cast(payload_json as blob))),0) FROM notification_jobs",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    bounds(items.len(), total, bytes)?;
    tx.commit()?;
    Ok(())
}
fn recover(db: &Connection) -> Result<()> {
    db.execute(
        "UPDATE notification_jobs SET delivery_state='unknown' WHERE delivery_state='dispatching'",
        [],
    )?;
    Ok(())
}
fn claim(db: &Connection, id: &str, generation: i64, cut: i64, now: i64) -> Result<bool> {
    let claimed=db.execute("UPDATE notification_jobs SET delivery_state=CASE WHEN fire_at<? THEN 'missed' ELSE 'dispatching' END,delivered_at=?,updated_at=? WHERE job_id=? AND schedule_generation=? AND schedule_state='planned' AND delivery_state='none' AND fire_at<=?",params![cut,now,now,id,generation,now])?;
    Ok(claimed == 1
        && db
            .prepare(
                "SELECT 1 FROM notification_jobs WHERE job_id=? AND delivery_state='dispatching'",
            )?
            .exists([id])?)
}
impl Host {
    pub(super) fn recover_notifications(&self) -> Result<()> {
        self.reminders.lock().unwrap().started = ms();
        let s = self.root.inner.lock().unwrap();
        if !s.offline {
            recover(&s.db[3])?
        }
        Ok(())
    }
    fn bindings_for_notifications(&self) -> Vec<Arc<Binding>> {
        if !self.accounts.notifications_available() {
            return Vec::new();
        }
        let sources: Vec<_> = self.bindings.lock().unwrap().values().cloned().collect();
        sources
            .into_iter()
            .filter(|b| {
                !array(&b.package.manifest, "notificationSources").is_empty() && b.current()
            })
            .collect()
    }
    fn policy(&self) -> Result<Value> {
        ApplicationSettings::open(&self.options.settings)?.notification_policy(None)
    }
    pub(super) fn notification_tick(self: &Arc<Self>) -> Result<()> {
        let account = self.accounts.notification_account();
        let previous = {
            let mut reminders = self.reminders.lock().unwrap();
            if reminders.account == account {
                None
            } else {
                reminders.clicks.clear();
                reminders.fallbacks.clear();
                reminders.revision = 0;
                Some(std::mem::replace(&mut reminders.account, account.clone()))
            }
        };
        if let Some(previous) = previous.as_deref()
            && self.options.backend == "windows"
            && !previous.is_empty()
        {
            ApplicationSettings::open(&self.options.settings)?.desktop_clicks(|clicks| {
                let count = clicks.len();
                clicks.retain(|_, click| click.space != self.space || click.account != previous);
                ((), clicks.len() != count)
            })?;
        }
        if previous.is_some()
            && let Some(platform) = &self.options.platform
        {
            platform.alarms(&self.policy()?, &Value::Null)?;
        }
        let sources = self.bindings_for_notifications();
        if sources.is_empty() || self.root.offline() {
            return Ok(());
        }
        let revision = self.revision.load(Ordering::Acquire);
        if revision != self.reminders.lock().unwrap().revision {
            for b in &sources {
                let mut items = vec![];
                for source in array(&b.package.manifest, "notificationSources") {
                    let mut args = json!({});
                    let mut cursors = BTreeSet::new();
                    let mut ctx = Context::default();
                    ctx.read_only = true;
                    loop {
                        let page = unpack(self.operation(
                            &ctx,
                            b,
                            string(source, "operation"),
                            Some(&raw(&args)?),
                        )?)?;
                        require(
                            shape(&page, "items nextCursor", "")
                                && page["items"].is_array()
                                && array(&page, "items").len() <= 5
                                && canonical(&page)?.len() <= 15360,
                            INVALID,
                        )?;
                        for item in array(&page, "items") {
                            if let Some(target) = item.get("target") {
                                require(
                                    array(&b.package.manifest, "entitySources")
                                        .iter()
                                        .any(|s| s["key"] == target["sourceKey"]),
                                    DENIED,
                                )?;
                            }
                            items.push((string(source, "key").to_string(), item.clone()));
                            bounds(items.len(), 0, 0)?;
                        }
                        if page["nextCursor"].is_null() {
                            break;
                        }
                        let cursor = page["nextCursor"].as_str().ok_or(INVALID)?;
                        require(
                            cursors.len() < 255 && cursors.insert(cursor.to_owned()),
                            INVALID,
                        )?;
                        args = json!({"cursor":cursor});
                    }
                }
                require(b.current(), DENIED)?;
                let stores = self.root.inner.lock().unwrap();
                stores.check()?;
                require(self.revision.load(Ordering::Acquire) == revision, CONFLICT)?;
                reconcile(&stores.db[3], &b.installation, b.key(), &items, ms())?;
            }
            self.reminders.lock().unwrap().revision = revision;
        }
        let policy = self.policy()?;
        if self.options.backend == "android"
            && let Some(platform) = &self.options.platform
        {
            let plan = self.alarm_plan(&sources, &policy, ms())?;
            require(
                self.revision.load(Ordering::Acquire) == revision && self.policy()? == policy,
                CONFLICT,
            )?;
            platform.alarms(&policy, &plan)?;
        }
        if policy["enabled"] != true {
            return Ok(());
        }
        let now = ms();
        let cut = self
            .reminders
            .lock()
            .unwrap()
            .started
            .max(number(&policy, "enabledAt"));
        for b in sources {
            let jobs = self.jobs_for(&b)?;
            for job in jobs
                .iter()
                .filter(|row| row["status"] == "planned" && number(row, "fireAt") <= now)
                .take(32)
            {
                let id = string(job, "jobId");
                let generation = number(job, "scheduleGeneration");
                if !b.current()
                    || !claim(
                        &self.root.inner.lock().unwrap().db[3],
                        id,
                        generation,
                        cut,
                        now,
                    )?
                {
                    continue;
                }
                let token = sync::B64.encode(random_token()?);
                let payload = json!({"title":job["payload"]["title"],"body":job["payload"]["body"],"token":token,"count":1,"showPreview":policy["showPreview"],"preview":policy["showPreview"],"version":policy["version"],"jobs":[{"jobId":id,"state":job["state"]}]});
                let current = b.current()
                    && account == self.accounts.notification_account()
                    && self.revision.load(Ordering::Acquire) == revision
                    && self.policy()? == policy;
                let result = if current && let Some(platform) = &self.options.platform {
                    let stored = if self.options.backend == "windows" {
                        let time = ms();
                        let click = DesktopClick {
                            space: self.space.clone(),
                            generation: self.root.generation().generation,
                            account: account.clone(),
                            job: id.into(),
                            state: string(job, "state").into(),
                            version: number(&policy, "version"),
                            expires: time + 600_000,
                        };
                        ApplicationSettings::open(&self.options.settings).and_then(|settings| {
                            settings.desktop_clicks(|clicks| {
                                let previous = clicks.len();
                                clicks.retain(|_, entry| entry.expires > time);
                                let key = digest(&token);
                                if clicks.contains_key(&key)
                                    || clicks.len() >= 32
                                    || clicks
                                        .values()
                                        .filter(|entry| entry.space == click.space)
                                        .count()
                                        >= 12
                                {
                                    return (false, clicks.len() != previous);
                                }
                                clicks.insert(key, click);
                                (true, true)
                            })
                        })
                    } else {
                        let mut reminders = self.reminders.lock().unwrap();
                        reminders.clicks.retain(|_, (start, _, _, _)| {
                            start.elapsed() < Duration::from_secs(600)
                        });
                        reminders.clicks.insert(
                            token.clone(),
                            (
                                Instant::now(),
                                id.into(),
                                string(job, "state").into(),
                                account.clone(),
                            ),
                        );
                        Ok(true)
                    };
                    if matches!(stored, Ok(true)) {
                        platform
                            .notify(&payload)
                            .unwrap_or_else(|_| "unknown".into())
                    } else {
                        "failed".into()
                    }
                } else {
                    "unavailable".into()
                };
                let outcome = match result.as_str() {
                    "accepted" | "failed" | "permission-denied" | "unavailable" => result.as_str(),
                    _ => "unknown",
                };
                let updated=self.root.inner.lock().unwrap().db[3].execute("UPDATE notification_jobs SET delivery_state=?,updated_at=? WHERE job_id=? AND delivery_state='dispatching' AND schedule_generation=?",params![outcome,ms(),id,generation])?;
                if updated == 1
                    && self.options.backend == "windows"
                    && outcome == "failed"
                    && policy["showPreview"] == true
                {
                    let mut reminders = self.reminders.lock().unwrap();
                    reminders
                        .fallbacks
                        .retain(|_, (since, _, _)| since.elapsed() < Duration::from_secs(15));
                    if reminders.account == account && reminders.fallbacks.len() < 12 {
                        reminders.fallbacks.insert(
                            id.to_owned(),
                            (
                                Instant::now(),
                                string(job, "state").into(),
                                number(&policy, "version"),
                            ),
                        );
                    }
                }
                self.wake.notify_all();
            }
        }
        Ok(())
    }
    fn jobs_for(&self, b: &Binding) -> Result<Vec<Value>> {
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        let mut stmt=s.db[3].prepare("SELECT * FROM notification_jobs WHERE installation_id=? AND module_key=? ORDER BY fire_at,job_id")?;
        let mut rows = stmt.query([&b.installation, b.key()])?;
        let mut items = vec![];
        while let Some(row) = rows.next()? {
            items.push(Self::decode_job(row)?);
        }
        Ok(items)
    }
    fn decode_job(row: &rusqlite::Row<'_>) -> Result<Value> {
        let get = |i: usize| row.get::<_, String>(i);
        let key = get(0)?;
        let hash = get(10)?;
        let generation = row.get::<_, i64>(8)?;
        let payload = get(9)?;
        require(hash == digest(&payload), BAD)?;
        let state = job_state(&key, &hash, generation);
        let delivery = get(12)?;
        let schedule = get(7)?;
        let read = row.get::<_, Option<i64>>(14)?;
        let status = if read.is_some() {
            "dismissed"
        } else if delivery == "none" {
            &schedule
        } else {
            &delivery
        };
        Ok(
            json!({"jobId":key,"installationId":get(1)?,"provider":get(2)?,"sourceKey":get(3)?,"notificationId":get(4)?,"occurrenceKey":get(5)?,"fireAt":row.get::<_,i64>(6)?,"payload":serde_json::from_str::<Value>(&payload)?,"state":state,"status":status,"updatedAt":row.get::<_,i64>(16)?,"scheduleState":schedule,"scheduleGeneration":generation,"deliveryState":delivery,"deliveredAt":row.get::<_,Option<i64>>(13)?,"readAt":read,"clearedAt":row.get::<_,Option<i64>>(15)?,"target":row.get::<_,Option<String>>(11)?.map(|v|serde_json::from_str::<Value>(&v)).transpose()?}),
        )
    }
    fn notification_job<'a>(
        &self,
        sources: &'a [Arc<Binding>],
        key: &str,
    ) -> Result<(Value, &'a Arc<Binding>)> {
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let mut query =
            stores.db[3].prepare_cached("SELECT * FROM notification_jobs WHERE job_id=?")?;
        let mut rows = query.query([key])?;
        let row = rows.next()?.ok_or(MISSING)?;
        let installation: String = row.get(1)?;
        let provider: String = row.get(2)?;
        let binding = sources
            .iter()
            .find(|binding| binding.installation == installation && binding.key() == provider)
            .ok_or(MISSING)?;
        let job = Self::decode_job(row)?;
        drop(rows);
        drop(query);
        drop(stores);
        require(binding.current(), MISSING)?;
        Ok((job, binding))
    }
    pub fn claim_desktop_toast(&self, key: &str) -> Result<bool> {
        require(self.options.backend == "windows", DENIED)?;
        let account = self.accounts.notification_account();
        let (since, state, version) = {
            let mut reminders = self.reminders.lock().unwrap();
            require(!account.is_empty() && reminders.account == account, DENIED)?;
            reminders.fallbacks.remove(key).ok_or(MISSING)?
        };
        let (job, _) = self.notification_job(&self.bindings_for_notifications(), key)?;
        let policy = self.policy()?;
        Ok(since.elapsed() < Duration::from_secs(15)
            && policy["enabled"] == true
            && policy["showPreview"] == true
            && number(&policy, "version") == version
            && job["status"] == "failed"
            && job["scheduleState"] == "planned"
            && job["state"] == state
            && self.accounts.notification_account() == account)
    }
    fn notification_action(
        &self,
        ctx: &Context,
        op: &str,
        v: &Value,
        account: &str,
        sources: &[Arc<Binding>],
    ) -> Result<Value> {
        let time = ms();
        let mut key = string(v, "jobId").to_owned();
        let mut expected = string(v, "state").to_owned();
        let mut policy_version = None;
        if op.ends_with(".open") {
            require(
                shape(v, "", "token jobId")
                    && key.is_empty() != string(v, "token").is_empty()
                    && string(v, "token").len() <= 64,
                INVALID,
            )?;
            require(
                !account.is_empty()
                    && ctx.session().is_none()
                    && self.options.frontend != "service",
                DENIED,
            )?;
            if key.is_empty() && self.options.backend == "windows" {
                require(ctx.transport.is_empty() && !ctx.external_agent, DENIED)?;
                let generation = self.root.generation().generation;
                let click = ApplicationSettings::open(&self.options.settings)?.take_desktop_click(
                    string(v, "token"),
                    (&self.space, &generation, account),
                    time,
                )?;
                key = click.job;
                expected = click.state;
                policy_version = Some(click.version);
            } else if key.is_empty() {
                let (created, id, state, owner) = self
                    .reminders
                    .lock()
                    .unwrap()
                    .clicks
                    .remove(string(v, "token"))
                    .ok_or(MISSING)?;
                require(
                    owner == account && created.elapsed() < Duration::from_secs(600),
                    MISSING,
                )?;
                key = id;
                expected = state;
            }
        }
        let (job, binding) = self.notification_job(sources, &key)?;
        require(self.accounts.notification_account() == account, DENIED)?;
        require(expected.is_empty() || job["state"] == expected, CONFLICT)?;
        if op.ends_with(".open") {
            let check_policy = || -> Result<()> {
                if let Some(version) = policy_version {
                    let policy = self.policy()?;
                    require(
                        policy["enabled"] == true && number(&policy, "version") == version,
                        MISSING,
                    )?;
                }
                Ok(())
            };
            require(job["scheduleState"] == "planned", MISSING)?;
            if !job["target"].is_null() {
                let target = &job["target"];
                let source = array(&binding.package.manifest, "entitySources")
                    .iter()
                    .find(|s| s["key"] == target["sourceKey"])
                    .ok_or(MISSING)?;
                self.check_entity(binding, source, string(target, "entityId"))?;
                require(
                    binding.current() && self.accounts.notification_account() == account,
                    MISSING,
                )?;
                check_policy()?;
                let open = &source["open"];
                return Ok(
                    json!({"jobId":key,"moduleKey":binding.key(),"viewKey":open["viewKey"],"detail":{"operationKey":open["operationKey"],"entityId":target["entityId"]}}),
                );
            }
            check_policy()?;
            return Ok(json!({"center":true,"jobId":key}));
        }
        require(valid_digest(&expected)&&self.root.inner.lock().unwrap().db[3].execute("UPDATE notification_jobs SET read_at=?,updated_at=? WHERE job_id=? AND schedule_generation=? AND delivery_state NOT IN ('none','dispatching')",params![time,time,key,number(&job,"scheduleGeneration")])?==1,CONFLICT)?;
        self.changed();
        Ok(json!(true))
    }
    pub(super) fn notifications(&self, ctx: &Context, op: &str, v: &Value) -> Result<Value> {
        let native = self.options.platform.is_some();
        if op == "platform.notifications.configure"
            && native
            && ctx.transport.is_empty()
            && ctx.session().is_none()
            && !ctx.read_only
        {
            let policy =
                ApplicationSettings::open(&self.options.settings)?.notification_policy(Some(v))?;
            if let Some(platform) = &self.options.platform {
                platform.alarms(&policy, &Value::Null)?;
            }
            self.wake.notify_all();
            return self.notifications(ctx, "platform.notifications.settings", &json!({}));
        }
        if op == "platform.notifications.configure" {
            return Err(DENIED);
        }
        if op == "platform.notifications.settings" {
            require(shape(v, "", ""), INVALID)?;
            let mut policy = self.policy()?;
            policy.as_object_mut().unwrap().remove("format");
            policy.as_object_mut().unwrap().extend(json!({"configurationState":"ready","supported":true,"nativeSupported":native,"permissionState":if native{"granted"}else{"not-applicable"},"mode":"while-running"}).as_object().unwrap().clone());
            return Ok(policy);
        }
        let mut jobs = vec![];
        let account = self.accounts.notification_account();
        let mut sources = self.bindings_for_notifications();
        if ctx.agent_provider.is_some() {
            let directory = self.api().discover(&Context::default());
            sources.retain(|source| {
                source.builtin
                    && directory.iter().any(|d| {
                        d.provider == source.key()
                            && d.domain_operation_key == "read"
                            && d.agent
                                .as_ref()
                                .is_some_and(|policy| policy.safety == "read")
                            && self.allows_plugin_api(source, &d.operation_key)
                    })
            });
        }
        if op.starts_with("notifications.") {
            let b = &caller(ctx)?.binding;
            sources.retain(|s| Arc::ptr_eq(s, b));
        }
        if matches!(
            op,
            "platform.notifications.dismiss" | "platform.notifications.open"
        ) {
            return self.notification_action(ctx, op, v, &account, &sources);
        }
        for b in &sources {
            jobs.extend(self.jobs_for(b)?)
        }
        require(
            self.accounts.notification_account() == account && sources.iter().all(|b| b.current()),
            DENIED,
        )?;
        jobs.sort_by_key(|j| (number(j, "fireAt"), string(j, "jobId").to_owned()));
        let time = ms();
        let until = time + HORIZON;
        match op {
            "notifications.status" => {
                require(v.is_null(), INVALID)?;
                let mut counts = BTreeMap::new();
                for job in jobs {
                    let status = if !job["readAt"].is_null() || !job["clearedAt"].is_null() {
                        "dismissed"
                    } else {
                        string(&job, "deliveryState")
                    };
                    *counts.entry(status.to_owned()).or_insert(0) += 1;
                }
                Ok(
                    json!({"enabled":self.policy()?["enabled"],"supported":true,"mode":"while-running","configurationState":"ready","counts":counts,"nativeSupported":native}),
                )
            }
            "notifications.conflicts" | "platform.notifications.conflicts" => {
                let width = v
                    .get("windowMinutes")
                    .map_or(1, |_| number(v, "windowMinutes"));
                require(
                    (1..=60).contains(&width)
                        && v.get("excludeProvider").is_some()
                            == v.get("excludeNotificationId").is_some(),
                    INVALID,
                )?;
                let width = width * 60000;
                let start = fire_at(v)? / width * width;
                jobs.retain(|j| {
                    j["status"] == "planned"
                        && (start..start + width).contains(&number(j, "fireAt"))
                        && !(j["notificationId"] == v["excludeNotificationId"]
                            && j["provider"] == v["excludeProvider"])
                });
                Ok(
                    json!({"bucketStart":start,"bucketEnd":start+width,"coverageUntil":until,"count":jobs.len(),"items":jobs}),
                )
            }
            "platform.notifications.list" => {
                let feed = v["feed"].as_str().unwrap_or("pending");
                let limit = v.get("limit").map_or(10, |_| number(v, "limit"));
                require(
                    matches!(feed, "pending" | "history" | "upcoming") && (1..=20).contains(&limit),
                    INVALID,
                )?;
                let pending = |j: &Value| {
                    !matches!(string(j, "deliveryState"), "none" | "dispatching")
                        && j["readAt"].is_null()
                        && j["clearedAt"].is_null()
                };
                let unread = jobs.iter().filter(|j| pending(j)).count();
                let unknown = jobs
                    .iter()
                    .filter(|j| pending(j) && j["deliveryState"] == "unknown")
                    .count();
                jobs.retain(|j| match feed {
                    "upcoming" => {
                        j["status"] == "planned" && (time..until).contains(&number(j, "fireAt"))
                    }
                    "pending" => pending(j),
                    _ => {
                        !matches!(string(j, "deliveryState"), "none" | "dispatching") && !pending(j)
                    }
                });
                if feed != "upcoming" {
                    jobs.reverse()
                }
                let total = jobs.len();
                let cursor = string(v, "cursor");
                if !cursor.is_empty() {
                    let at = jobs
                        .iter()
                        .position(|j| j["jobId"] == cursor)
                        .ok_or(INVALID)?;
                    jobs.drain(..=at);
                }
                let more = jobs.len() > limit as usize;
                jobs.truncate(limit as usize);
                let next = more.then(|| jobs.last().unwrap()["jobId"].clone());
                Ok(
                    json!({"items":jobs,"totalCount":total,"unreadCount":unread,"unconfirmedCount":unknown,"nextCursor":next,"coverageUntil":until,"errors":[]}),
                )
            }
            _ => Err(INVALID),
        }
    }
}
fn desktop_click_token(token: &str) -> bool {
    token.len() == 32
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn random_token() -> Result<[u8; 24]> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).map_err(|_| UNAVAILABLE)?;
    Ok(bytes)
}
fn alarm_slots(space: &str, account: &str, version: i64, jobs: &[Value], now: i64) -> Vec<Value> {
    let mut windows: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for job in jobs {
        let fire = number(job, "fireAt");
        if job["status"] == "planned" && fire > now && fire < now + 48 * 3600000 {
            windows.entry(fire / 15000).or_default().push(job);
        }
    }
    windows.into_values().take(16).map(|mut group|{
        group.sort_by(|a,b|(number(a,"fireAt"),string(a,"jobId")).cmp(&(number(b,"fireAt"),string(b,"jobId"))));
        group.truncate(32);
        let fire=number(group.last().unwrap(),"fireAt");
        let references:Vec<_>=group.iter().map(|job|json!({"jobId":job["jobId"],"state":job["state"]})).collect();
        let key=digest(format!(r#"{{"spaceId":"{space}","account":"{account}","Version":{version},"slotKey":"","fireAt":{fire},"jobs":{}}}"#,json!(references)));
        json!({"slotKey":key,"fireAt":fire,"jobs":references})
    }).collect()
}
impl Host {
    fn alarm_plan(&self, sources: &[Arc<Binding>], policy: &Value, now: i64) -> Result<Value> {
        let current = self.accounts.notification_account();
        if current.is_empty()
            || policy["enabled"] != true
            || self.setting("sync-mode-switch")?.is_some()
            || self.setting("bucket-crossing")?.is_some()
        {
            return Ok(Value::Null);
        }
        let space = digest(format!("{}:{}", self.space, self.device));
        let account = digest(&current);
        let mut jobs = vec![];
        for source in sources {
            require(source.current(), DENIED)?;
            jobs.extend(self.jobs_for(source)?);
        }
        let version = number(policy, "version");
        let mut fresh = now + 86400000;
        if let Some(binding) = self.setting("sync-v1-binding")? {
            if binding["accountId"] != current
                || binding["paused"] == true
                || binding["revoked"] == true
            {
                return Ok(Value::Null);
            }
            if binding["role"] == "client" {
                let stores = self.root.inner.lock().unwrap();
                let at:i64=stores.db[1].query_row("SELECT coalesce(last_confirmed_at,0) FROM sync_cursor WHERE space_id=? AND epoch=?",params![stores.g.space_id,string(&binding,"epoch")],|r|r.get(0)).optional()?.unwrap_or_default();
                fresh = at * 1000 + 86400000;
            }
        } else if let Some(binding) = self.setting("bucket-binding")? {
            if binding["accountId"] != current
                || binding["phase"] != "ready"
                || binding["paused"] == true
                || binding["revoked"] == true
            {
                return Ok(Value::Null);
            }
        } else if super::synchronization::mode::legacy_relay(&self.root.inner.lock().unwrap())? {
            return Ok(Value::Null);
        }
        require(current == self.accounts.notification_account(), DENIED)?;
        Ok(
            json!({"spaceId":space,"account":account,"policyVersion":version,"freshUntil":fresh,"slots":alarm_slots(&space,&account,version,&jobs,now)}),
        )
    }
}
#[cfg(test)]
pub(super) fn test_click(host: &Host, job: &Value, elapsed: u64, account: &str) -> Result<Value> {
    let token = id()?;
    host.reminders.lock().unwrap().clicks.insert(
        token.clone(),
        (
            Instant::now() - Duration::from_secs(elapsed),
            string(job, "jobId").into(),
            string(job, "state").into(),
            account.into(),
        ),
    );
    Ok(json!({"token":token}))
}
#[test]
fn alarm_window_and_slot_limits() {
    let cases = [15001, 29999, 30000]
        .map(|at| json!({"status":"planned","fireAt":at,"jobId":"task","state":"state"}));
    assert_eq!(
        json!(alarm_slots("space", "account", 7, &cases, 0)),
        json!([{"slotKey":"c2fb9491d6a502c70adad6cc1f8b6b3a06a1a46089df04b85ce56fdbb89c05a6","fireAt":29999,"jobs":[{"jobId":"task","state":"state"},{"jobId":"task","state":"state"}]},{"slotKey":"73ea51401ed1ba8eab083483027043d1a3b114c88b168316b95e817cbaafa9c2","fireAt":30000,"jobs":[{"jobId":"task","state":"state"}]}])
    );
    assert_eq!(
        job_state("task", "hash", 7),
        "8c5af1a3994b9b46ae7d0d81f06c0bf0681e43919a3d62167e65ca3a00e6992c"
    );
    let mut jobs = vec![];
    for index in 1..=20 {
        for id in 0..40 {
            jobs.push(json!({"status":"planned","fireAt":15000*index+id,"jobId":digest(id.to_string()),"state":digest("revision")}))
        }
    }
    let slots = alarm_slots("space", "account", 7, &jobs, 0);
    assert_eq!(slots.len(), 16);
    assert_eq!(slots[0]["fireAt"], 15031);
    assert_eq!(slots[0]["jobs"].as_array().unwrap().len(), 32);
    assert_ne!(
        slots[0]["slotKey"],
        alarm_slots("space", "account", 8, &jobs, 0)[0]["slotKey"]
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_activation_is_persistent_bounded_and_consumed_once() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let settings = ApplicationSettings::open(folder.path())?;
        let version = settings.notification_policy(None)?;
        let version = settings.notification_policy(Some(&json!({
            "enabled":true,"showPreview":false,"state":version["state"]
        })))?;
        let time = ms();
        let tokens = [
            sync::B64.encode(random_token()?),
            sync::B64.encode(random_token()?),
        ];
        for (position, token) in tokens.iter().enumerate() {
            settings.desktop_clicks(|clicks| {
                clicks.insert(
                    digest(token),
                    DesktopClick {
                        space: "space".into(),
                        generation: "generation".into(),
                        account: "account".into(),
                        state: "state".into(),
                        job: format!("reminder-{position}"),
                        version: number(&version, "version"),
                        expires: time + 600_000,
                    },
                );
                ((), true)
            })?;
        }
        drop(settings);
        let settings = ApplicationSettings::open(folder.path())?;
        let scope = ("space", "generation", "account");
        assert_eq!(settings.desktop_notification_workspace("invalid")?, None);
        assert!(settings.take_desktop_click("invalid", scope, time).is_err());
        assert_eq!(
            settings
                .desktop_notification_workspace(&tokens[1])?
                .as_deref(),
            Some("space")
        );
        assert!(
            settings
                .take_desktop_click(&tokens[0], ("other", "generation", "account"), time)
                .is_err()
        );
        assert!(
            settings
                .take_desktop_click(&tokens[0], ("space", "other", "account"), time)
                .is_err()
        );
        assert!(
            settings
                .take_desktop_click(&tokens[0], ("space", "generation", "other"), time)
                .is_err()
        );
        assert_eq!(
            settings.take_desktop_click(&tokens[1], scope, time)?.job,
            "reminder-1"
        );
        assert!(
            settings
                .take_desktop_click(&tokens[1], scope, time)
                .is_err()
        );
        assert!(
            settings
                .take_desktop_click(&tokens[0], scope, time + 600_000)
                .is_err()
        );
        let version = settings.notification_policy(None)?;
        settings.notification_policy(Some(&json!({
            "enabled":false,"showPreview":false,"state":version["state"]
        })))?;
        assert!(
            settings
                .take_desktop_click(&tokens[0], scope, time)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn notification_opens_only_current_target() -> Result<()> {
        use super::super::tests::services::{view_call, with_services};
        with_services(|host, api, _, tasks| {
            let owner = id()?;
            host.accounts.test_account(&owner);
            let target = id()?;
            let reminder = id()?;
            let due = (time::OffsetDateTime::now_utc() + time::Duration::minutes(30))
                .replace_nanosecond(0)
                .unwrap()
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap()
                .replace('Z', ".000Z");
            view_call(
                api,
                &tasks,
                "tasks/create",
                json!({"taskId":target,"requestId":id()?,"values":{"title":"计划","priorityKey":null,"startAt":null,"dueAt":due,"sortKey":0,"statusKey":"open"}}),
            )?;
            view_call(
                api,
                &tasks,
                "tasks/write-reminder",
                json!({"ownerKind":"task","ownerId":target,"reminderId":reminder,"requestId":id()?,"action":"create","expectedRevision":0,"values":{"anchorKind":"due","offsetSecondsBefore":600,"enabled":true}}),
            )?;
            host.notification_tick()?;
            let list = host.notifications(
                &Context::default(),
                "platform.notifications.list",
                &json!({"feed":"upcoming","limit":10}),
            )?;
            assert_eq!(list["totalCount"], 1);
            let mut agent = Context::default();
            agent.agent_provider = Some("reeflat/platform".into());
            let access = host.setting("plugin-api-access")?;
            let policy = json!({"enabled":true,"platformOperations":["platform.notifications.list"],"disabledInstallationIds":[host.binding("tasks")?.installation]});
            host.save("plugin-api-access", access.as_ref(), &policy)?;
            let filtered = host.notifications(
                &agent,
                "platform.notifications.list",
                &json!({"feed":"upcoming","limit":10}),
            )?;
            assert_eq!(filtered["totalCount"], 0);
            host.save("plugin-api-access", Some(&policy), &json!({"enabled":true}))?;
            let job = &list["items"][0];
            assert_eq!(job["notificationId"], reminder);
            assert_eq!(job["target"]["entityId"], target);
            let open =
                |v| host.notifications(&Context::default(), "platform.notifications.open", &v);
            let unrelated = digest("unrelated");
            host.root.inner.lock().unwrap().db[3].execute(
                "INSERT INTO notification_jobs SELECT ?,installation_id,module_key,source_key,notification_id,occurrence_key,fire_at,schedule_state,schedule_generation,payload_json,'broken',target_json,delivery_state,delivered_at,read_at,cleared_at,updated_at FROM notification_jobs WHERE job_id=?",
                params![unrelated,string(job,"jobId")],
            )?;
            assert_eq!(open(json!({"jobId":unrelated})), Err(BAD));
            let route = open(json!({"jobId":job["jobId"]}))?;
            host.root.inner.lock().unwrap().db[3]
                .execute("DELETE FROM notification_jobs WHERE job_id=?", [unrelated])?;
            assert_eq!(
                route,
                json!({"jobId":job["jobId"],"moduleKey":"tasks","viewKey":"main","detail":{"operationKey":"open-task","entityId":target}})
            );
            let ticket = |elapsed, account: &str| test_click(host, job, elapsed, account);
            assert_eq!(open(ticket(601, &owner)?), Err(MISSING));
            assert_eq!(open(ticket(0, &id()?)?), Err(MISSING));
            let mut stale = job.clone();
            stale["state"] = json!(digest("stale"));
            let invalid = test_click(host, &stale, 0, &owner)?;
            assert_eq!(open(invalid.clone()), Err(CONFLICT));
            assert_eq!(open(invalid), Err(MISSING));
            let current = ticket(0, &owner)?;
            assert_eq!(open(current.clone())?, route);
            assert_eq!(open(current), Err(MISSING));
            view_call(
                api,
                &tasks,
                "tasks/delete",
                json!({"taskId":target,"expectedRevision":1,"requestId":id()?}),
            )?;
            assert!(open(json!({"jobId":job["jobId"]})).is_err());
            host.accounts.invalidate();
            assert_eq!(open(json!({"jobId":job["jobId"]})), Err(DENIED));
            Ok(())
        })
    }
    #[test]
    fn notification_generation_limits_and_unknown_recovery() -> Result<()> {
        let (parent, _proof, root) = super::super::super::tests::create()?;
        let settings = ApplicationSettings::open(&parent.path().join("settings"))?;
        let off = settings.notification_policy(None)?;
        assert_eq!(off["enabled"], false);
        assert_eq!(off["version"], 1);
        let change = json!({"state":off["state"],"enabled":true,"showPreview":false});
        let enabled = settings.notification_policy(Some(&change))?;
        assert_eq!(enabled["version"], 2);
        assert_eq!(settings.notification_policy(Some(&change)), Err(CONFLICT));
        assert_eq!(bounds(256, 4096, 33554432), Ok(()));
        for (provider, total, bytes) in [(257, 0, 0), (0, 4097, 0), (0, 0, 33554433)] {
            assert_eq!(bounds(provider, total, bytes), Err(LARGE))
        }
        let install = id()?;
        let fire = "2026-01-01T00:00:00.000Z";
        let item = json!({"id":id()?,"occurrenceKey":"once","fireAt":fire,"title":{"zh":"提醒","en":"Reminder"},"body":{"zh":"","en":""}});
        let at = fire_at(&item)?;
        let jobs = vec![("reminders".into(), item)];
        let s = root.inner.lock().unwrap();
        let db = &s.db[3];
        reconcile(db, &install, "notes", &jobs, at)?;
        let key: String = db.query_row("SELECT job_id FROM notification_jobs", [], |r| r.get(0))?;
        assert!(claim(db, &key, 1, at, at)?);
        assert!(!claim(db, &key, 1, at, at)?);
        recover(db)?;
        reconcile(db, &install, "notes", &jobs, at)?;
        assert!(!claim(db, &key, 1, at, at)?);
        assert!(
            db.prepare("SELECT 1 FROM notification_jobs WHERE delivery_state='unknown'")?
                .exists([])?
        );
        reconcile(db, &install, "notes", &[], at)?;
        assert!(
            db.prepare("SELECT 1 FROM notification_jobs WHERE schedule_state='cancelled'")?
                .exists([])?
        );
        Ok(())
    }
}
