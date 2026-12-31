use super::*;
#[cfg(test)]
mod windows;
const HORIZON: i64 = 30 * 86400000;
fn ms() -> i64 {
    reeflat_contract::now_ms() as i64
}
#[derive(Default)]
pub(super) struct Reminders {
    started: i64,
    edits: u64,
    totals: Option<NotificationTotals>,
    scans: BTreeMap<(String, String, String), SourceScan>,
    account: String,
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
struct NotificationClick {
    space: String,
    generation: String,
    account: String,
    jobs: Vec<Value>,
    version: i64,
    expires: i64,
}

impl ApplicationSettings {
    fn store_notification_click(&self, token: &str, click: &NotificationClick) -> Result<()> {
        let tx = self.notification_settings()?.unchecked_transaction()?;
        tx.execute("DELETE FROM application_settings WHERE setting_key GLOB 'notification-click/*' AND json_extract(value_json,'$.expires')<=?", [ms()])?;
        tx.execute(
            "INSERT INTO application_settings VALUES(?,?)",
            params![
                format!("notification-click/{}", digest(token)),
                serde_json::to_string(click)?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn notification_click(db: &Connection, token: &str) -> Result<Option<NotificationClick>> {
        if !notification_click_token(token) {
            return Ok(None);
        }
        let stored: Option<String> = db
            .query_row(
                "SELECT value_json FROM application_settings WHERE setting_key=?",
                [format!("notification-click/{}", digest(token))],
                |row| row.get(0),
            )
            .optional()?;
        stored
            .map(|raw| wire::decode(raw.as_bytes()).map_err(|_| BAD))
            .transpose()
    }

    pub fn desktop_notification_workspace(&self, token: &str) -> Result<Option<String>> {
        let policy = self.notification_policy(None)?;
        Ok(
            Self::notification_click(self.notification_settings()?, token)?
                .filter(|click| {
                    click.expires > ms()
                        && policy["enabled"] == true
                        && policy["version"] == click.version
                })
                .map(|click| click.space),
        )
    }

    fn take_notification_click(
        &self,
        token: &str,
        scope: (&str, &str, &str),
        time: i64,
    ) -> Result<NotificationClick> {
        require(notification_click_token(token), INVALID)?;
        let policy = self.notification_policy(None)?;
        require(policy["enabled"] == true, MISSING)?;
        let tx = self.notification_settings()?.unchecked_transaction()?;
        let click = Self::notification_click(&tx, token)?.ok_or(MISSING)?;
        require(
            click.expires > time
                && (
                    click.space.as_str(),
                    click.generation.as_str(),
                    click.account.as_str(),
                ) == scope
                && click.version == number(&policy, "version"),
            MISSING,
        )?;
        require(
            tx.execute(
                "DELETE FROM application_settings WHERE setting_key=?",
                [format!("notification-click/{}", digest(token))],
            )? == 1,
            MISSING,
        )?;
        tx.commit()?;
        Ok(click)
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
struct NotificationTotals {
    scope: String,
    stamp: u64,
    observed: i64,
    expires: i64,
    values: (i64, i64, i64, i64),
}

impl NotificationTotals {
    fn read(
        db: &Connection,
        cache: &Mutex<Reminders>,
        active: &str,
        time: i64,
    ) -> Result<(i64, i64, i64, i64)> {
        let stamp = db.total_changes();
        if let Some(previous) = &cache.lock().unwrap().totals
            && previous.scope == active
            && previous.stamp == stamp
            && (previous.observed..previous.expires).contains(&time)
        {
            return Ok(previous.values);
        }
        let (values,expires) = db.query_row(&format!("SELECT count(*) FILTER(WHERE {PENDING}),count(*) FILTER(WHERE {PENDING} AND delivery_state='unknown'),
            count(*) FILTER(WHERE {HISTORY}), count(*) FILTER(WHERE {UPCOMING}),
            min(CASE WHEN fire_at>=?3 THEN fire_at-?4+1 ELSE fire_at+1 END)
              FILTER(WHERE schedule_state='planned' AND delivery_state='none' AND fire_at>=?2)
            FROM notification_jobs WHERE {VISIBLE}"),
            params![active,time,time+HORIZON,HORIZON],|row|Ok(((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?),row.get::<_,Option<i64>>(4)?)))?;
        cache.lock().unwrap().totals = Some(Self {
            scope: active.to_owned(),
            stamp,
            observed: time,
            expires: expires.unwrap_or(i64::MAX),
            values,
        });
        Ok(values)
    }
}

#[derive(Default, Clone)]
struct SourceScan {
    generation: String,
    revision: u64,
    checked_at: i64,
    cursor: Option<String>,
    failure: Option<String>,
    complete: bool,
}

impl SourceScan {
    fn begin(&mut self, revision: u64, now: i64) -> bool {
        if self.revision == revision && now >= self.checked_at {
            if self.complete && now - self.checked_at < 86400000
                || self.failure.is_some() && now - self.checked_at < 5000
            {
                return false;
            }
            if self.cursor.is_some() && self.failure.is_none() {
                return true;
            }
        }
        *self = Self {
            revision,
            checked_at: now,
            ..Self::default()
        };
        true
    }
}

fn reconcile_page(
    db: &Connection,
    install: &str,
    module: &str,
    source: &str,
    items: &[Value],
    time: i64,
    prior: Option<&str>,
    next: Option<&str>,
) -> Result<bool> {
    let mut changed = 0;
    let tx = db.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS notification_arrivals(
        owner TEXT,source TEXT,job TEXT,identity TEXT,
        PRIMARY KEY(owner,source,job), UNIQUE(owner,source,identity)) WITHOUT ROWID;
        CREATE TEMP TABLE IF NOT EXISTS notification_due(
        owner TEXT, source TEXT, due INTEGER, job TEXT,
        PRIMARY KEY(due,job), UNIQUE(owner,source,job)) WITHOUT ROWID;
        CREATE TEMP TABLE IF NOT EXISTS notification_positions(
        owner TEXT,source TEXT,position TEXT,PRIMARY KEY(owner,source,position)) WITHOUT ROWID;",
    )?;
    let clear = || -> Result<()> {
        tx.execute(
            "DELETE FROM notification_arrivals WHERE owner=? AND source=?",
            [install, source],
        )?;
        tx.execute(
            "DELETE FROM notification_positions WHERE owner=? AND source=?",
            [install, source],
        )?;
        Ok(())
    };
    if prior.is_none() {
        clear()?;
        tx.execute(
            "DELETE FROM notification_due WHERE owner=? AND source=?",
            [install, source],
        )?;
    } else {
        require(
            tx.prepare(
                "SELECT 1 FROM notification_positions WHERE owner=? AND source=? AND position=?",
            )?
            .exists(params![install, source, prior.map(digest)])?,
            CONFLICT,
        )?;
    }
    if let Some(cursor) = next {
        require(
            !cursor.is_empty()
                && tx.execute(
                    "INSERT OR IGNORE INTO notification_positions VALUES(?,?,?)",
                    params![install, source, digest(cursor)],
                )? == 1,
            INVALID,
        )?;
    }
    for v in items {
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
                && (1..=128).contains(&occurrence.encode_utf16().count()),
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
        require(
            tx.execute(
                "INSERT OR IGNORE INTO notification_arrivals VALUES(?,?,?,?)",
                params![install, source, key, format!("{id}/{occurrence}")],
            )? == 1,
            INVALID,
        )?;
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
        changed += tx.execute("INSERT INTO notification_jobs VALUES(?,?,?,?,?,?,?,'planned',1,?,?,?,'none',NULL,NULL,NULL,?) ON CONFLICT(job_id) DO UPDATE SET schedule_generation=schedule_generation+1,schedule_state='planned',payload_json=excluded.payload_json,payload_hash=excluded.payload_hash,target_json=excluded.target_json,cleared_at=NULL,updated_at=excluded.updated_at WHERE delivery_state='none' AND (schedule_state!='planned' OR payload_hash!=excluded.payload_hash OR target_json IS NOT excluded.target_json)",params![key,install,module,source,id,occurrence,fire,payload,digest(&payload),target,time])?;
        tx.execute("INSERT OR IGNORE INTO notification_due SELECT installation_id,source_key,fire_at,job_id FROM notification_jobs WHERE job_id=? AND schedule_state='planned' AND delivery_state='none'",[&key])?;
    }
    if next.is_none() {
        changed += tx.execute("UPDATE notification_jobs SET schedule_state='cancelled',cleared_at=coalesce(cleared_at,?1),updated_at=?1
            WHERE installation_id=?2 AND module_key=?3 AND source_key=?4 AND schedule_state='planned'
            AND NOT EXISTS(SELECT 1 FROM notification_arrivals WHERE owner=?2 AND source=?4 AND job=job_id)", params![time,install,module,source])?;
        changed += tx.execute("DELETE FROM notification_jobs WHERE installation_id=? AND source_key=? AND updated_at<? AND (schedule_state='cancelled' OR delivery_state!='none')", params![install,source,time-HORIZON])?;
        clear()?;
    }
    tx.commit()?;
    Ok(changed > 0)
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
    fn read_notification_source(
        self: &Arc<Self>,
        binding: &Arc<Binding>,
        source: &Value,
        scan: &mut SourceScan,
    ) -> Result<bool> {
        let operation = string(source, "operation");
        let manifest = &binding.package.manifest;
        let filtered = array(manifest, "operations").iter().any(|spec| {
            spec["key"] == operation
                && spec["inputSchema"]["properties"]["fromMs"].is_object()
                && spec["inputSchema"]["properties"]["untilMs"].is_object()
        });
        let mut args = if filtered {
            json!({"fromMs":scan.checked_at-HORIZON,"untilMs":scan.checked_at+HORIZON+86400000})
        } else {
            json!({})
        };
        if let Some(cursor) = &scan.cursor {
            args["cursor"] = json!(cursor);
        }
        let mut ctx = Context::default();
        ctx.read_only = true;
        let page = unpack(self.operation(&ctx, binding, operation, Some(&raw(&args)?))?)?;
        let items = array(&page, "items");
        require(
            shape(&page, "items nextCursor", "")
                && page["items"].is_array()
                && items.len() <= 5
                && canonical(&page)?.len() <= 15360,
            INVALID,
        )?;
        for item in items {
            if let Some(target) = item.get("target") {
                require(
                    array(manifest, "entitySources")
                        .iter()
                        .any(|s| s["key"] == target["sourceKey"]),
                    DENIED,
                )?;
            }
        }
        let next = match &page["nextCursor"] {
            Value::Null => None,
            Value::String(cursor) => Some(cursor.clone()),
            _ => return Err(INVALID),
        };
        require(binding.current(), DENIED)?;
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        require(
            self.content_revision(binding.key()) == scan.revision,
            CONFLICT,
        )?;
        let changed = reconcile_page(
            &stores.db[3],
            &binding.installation,
            binding.key(),
            string(source, "key"),
            items,
            scan.checked_at,
            scan.cursor.as_deref(),
            next.as_deref(),
        )?;
        scan.complete = next.is_none();
        scan.cursor = next;
        Ok(changed)
    }

    fn advance_notifications(self: &Arc<Self>, sources: &[Arc<Binding>]) {
        let mut scans = self.reminders.lock().unwrap().scans.clone();
        let mut dirty = false;
        let now = ms();
        let mut active = BTreeMap::new();
        for binding in sources {
            for source in array(&binding.package.manifest, "notificationSources") {
                let key = (
                    binding.installation.clone(),
                    binding.key().to_owned(),
                    string(source, "key").to_owned(),
                );
                let mut scan = scans
                    .remove(&key)
                    .filter(|prior| prior.generation == binding.activation)
                    .unwrap_or_default();
                let revision = self.content_revision(binding.key());
                if binding.builtin && scan.cursor.is_some() && scan.failure.is_none() {
                    scan.revision = revision;
                }
                dirty |= scan.generation.is_empty();
                let failure = scan.failure.clone();
                if scan.begin(revision, now) {
                    scan.generation = binding.activation.clone();
                    for _ in 0..4 {
                        let page = self.read_notification_source(binding, source, &mut scan);
                        if let Err(error) = page {
                            if error == CONFLICT && scan.cursor.is_some() {
                                scan = SourceScan::default();
                                scan.begin(self.content_revision(binding.key()), ms());
                                scan.generation = binding.activation.clone();
                                continue;
                            }
                            scan.failure = Some(error.0.into());
                            scan.checked_at = ms();
                            break;
                        }
                        dirty |= page.unwrap_or_default();
                        if scan.complete {
                            break;
                        }
                    }
                }
                dirty |= failure != scan.failure;
                active.insert(key, scan);
            }
        }
        let mut reminders = self.reminders.lock().unwrap();
        if dirty || !scans.is_empty() {
            reminders.edits += 1;
        }
        reminders.scans = active;
    }

    pub(super) fn notification_revision(&self) -> String {
        self.reminders.lock().unwrap().edits.to_string()
    }

    pub(super) fn notification_pending(&self) -> bool {
        self.reminders
            .lock()
            .unwrap()
            .scans
            .values()
            .any(|scan| !scan.complete && scan.failure.is_none())
    }

    fn delivery_sources(&self, sources: &[Arc<Binding>]) -> BTreeSet<(String, String)> {
        let reminders = self.reminders.lock().unwrap();
        let mut ready = BTreeSet::new();
        for binding in sources {
            for source in array(&binding.package.manifest, "notificationSources") {
                let name = string(source, "key").to_owned();
                let key = (
                    binding.installation.clone(),
                    binding.key().to_owned(),
                    name.clone(),
                );
                if reminders.scans.get(&key).is_some_and(|scan| {
                    scan.failure.is_none()
                        && (scan.complete || scan.cursor.is_some())
                        && scan.revision == self.content_revision(binding.key())
                        && scan.generation == binding.activation
                }) {
                    ready.insert((binding.installation.clone(), name));
                }
            }
        }
        ready
    }

    fn deliver_notifications(
        &self,
        binding: &Binding,
        jobs: &[Value],
        account: &str,
        revision: u64,
        policy: &Value,
    ) -> Result<()> {
        let job = &jobs[0];
        let aggregate = jobs.len() > 1;
        let token = sync::B64.encode(random_token()?);
        let preview = !aggregate && policy["showPreview"] == true;
        let rows = jobs
            .iter()
            .map(|row| json!({"jobId":row["jobId"],"state":row["state"]}))
            .collect::<Vec<_>>();
        let payload = json!({"title":job["payload"]["title"],"body":job["payload"]["body"],"token":token,"count":jobs.len(),"showPreview":preview,"preview":preview,"version":policy["version"],"jobs":rows});
        let current = binding.current()
            && account == self.accounts.notification_account()
            && self.content_revision(binding.key()) == revision
            && self.policy()? == *policy;
        let result = if current && let Some(platform) = &self.options.platform {
            let click = NotificationClick {
                space: self.space.clone(),
                generation: self.root.generation().generation,
                account: account.to_owned(),
                jobs: rows,
                version: number(policy, "version"),
                expires: ms() + 600_000,
            };
            if ApplicationSettings::open(&self.options.settings)
                .and_then(|settings| settings.store_notification_click(&token, &click))
                .is_ok()
            {
                platform
                    .notify(&payload)
                    .unwrap_or_else(|_| "unknown".into())
            } else {
                eprintln!("notification route unavailable");
                "failed".into()
            }
        } else {
            "unavailable".into()
        };
        if result == "deferred" && self.options.backend == "android" {
            ApplicationSettings::open(&self.options.settings)?
                .notification_settings()?
                .execute(
                    "DELETE FROM application_settings WHERE setting_key=?",
                    [format!("notification-click/{}", digest(&token))],
                )?;
            let stores = self.root.inner.lock().unwrap();
            stores.db[3].execute("UPDATE notification_jobs SET delivery_state='none',delivered_at=NULL WHERE job_id=? AND delivery_state='dispatching' AND schedule_generation=?",params![string(job,"jobId"),number(job,"scheduleGeneration")])?;
            return Ok(());
        }
        let outcome = match result.as_str() {
            "accepted" | "failed" | "permission-denied" | "unavailable" => result.as_str(),
            _ => "unknown",
        };
        let rows = self.root.inner.lock().unwrap();
        let tx = rows.db[3].unchecked_transaction()?;
        for row in jobs {
            tx.execute("UPDATE notification_jobs SET delivery_state=?,updated_at=? WHERE job_id=? AND delivery_state='dispatching' AND schedule_generation=?",params![outcome,ms(),string(row,"jobId"),number(row,"scheduleGeneration")])?;
            tx.execute(
                "DELETE FROM notification_due WHERE due=? AND job=?",
                params![number(row, "fireAt"), string(row, "jobId")],
            )?;
        }
        tx.commit()?;
        drop(rows);
        if self.options.backend == "windows" && outcome == "failed" && preview {
            let mut reminders = self.reminders.lock().unwrap();
            reminders
                .fallbacks
                .retain(|_, (since, _, _)| since.elapsed() < Duration::from_secs(15));
            if reminders.account == account {
                reminders.fallbacks.insert(
                    string(job, "jobId").into(),
                    (
                        Instant::now(),
                        string(job, "state").into(),
                        number(policy, "version"),
                    ),
                );
            }
        }
        self.wake.notify_all();
        Ok(())
    }
    pub(super) fn notification_tick(self: &Arc<Self>) -> Result<()> {
        let account = self.accounts.notification_account();
        let previous = {
            let mut reminders = self.reminders.lock().unwrap();
            if reminders.account == account {
                None
            } else {
                reminders.fallbacks.clear();
                reminders.scans.clear();
                reminders.edits += 1;
                Some(std::mem::replace(&mut reminders.account, account.clone()))
            }
        };
        if let Some(previous) = previous.as_deref()
            && !previous.is_empty()
        {
            ApplicationSettings::open(&self.options.settings)?.notification_settings()?.execute(
                "DELETE FROM application_settings WHERE setting_key GLOB 'notification-click/*' AND json_extract(value_json,'$.space')=? AND json_extract(value_json,'$.account')=?",
                params![self.space, previous],
            )?;
        }
        if previous
            .as_ref()
            .is_some_and(|owner| !owner.is_empty() || account.is_empty())
            && let Some(platform) = &self.options.platform
        {
            platform.alarms(&self.policy()?, &Value::Null)?;
        }
        let sources = self.bindings_for_notifications();
        if self.root.offline() {
            return Ok(());
        }
        let revision = self.revision.load(Ordering::Acquire);
        self.advance_notifications(&sources);
        let policy = self.policy()?;
        if self.options.backend == "android"
            && let Some(platform) = &self.options.platform
        {
            let plan = self.alarm_plan(&sources, &policy, ms())?;
            require(
                self.revision.load(Ordering::Acquire) == revision && self.policy()? == policy,
                CONFLICT,
            )?;
            let foreground = platform.alarms(&policy, &plan)?;
            if !foreground {
                return Ok(());
            }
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
        for binding in sources {
            let revision = self.content_revision(binding.key());
            let active = self.delivery_sources(std::slice::from_ref(&binding));
            let keys = active
                .iter()
                .filter(|(owner, _)| owner == &binding.installation)
                .collect::<Vec<_>>();
            if keys.is_empty() || !binding.current() {
                continue;
            }
            let claimed = {
                let stores = self.root.inner.lock().unwrap();
                stores.check()?;
                let db = &stores.db[3];
                let jobs = Self::due_jobs(db, &serde_json::to_string(&keys)?, 0, now + 1)?;
                if jobs.is_empty() {
                    continue;
                }
                let tx = db.unchecked_transaction()?;
                let mut claimed = Vec::new();
                for job in jobs {
                    if claim(
                        &tx,
                        string(&job, "jobId"),
                        number(&job, "scheduleGeneration"),
                        cut,
                        now,
                    )? {
                        claimed.push(job);
                    } else {
                        tx.execute(
                            "DELETE FROM notification_due WHERE due=? AND job=?",
                            params![number(&job, "fireAt"), string(&job, "jobId")],
                        )?;
                    }
                }
                tx.commit()?;
                self.reminders.lock().unwrap().edits += 1;
                claimed
            };
            let batch = if self.options.backend == "windows" {
                32
            } else {
                1
            };
            for jobs in claimed.chunks(batch) {
                self.deliver_notifications(&binding, jobs, &account, revision, &policy)?;
            }
        }
        Ok(())
    }
    fn due_jobs(db: &Connection, keys: &str, start: i64, until: i64) -> Result<Vec<Value>> {
        let mut stmt = db.prepare_cached(
            "SELECT j.* FROM notification_due q CROSS JOIN notification_jobs j ON j.job_id=q.job
            WHERE due>=? AND due<? AND j.schedule_state='planned' AND j.delivery_state='none'
            AND (owner,source) IN (SELECT value->>0,value->>1 FROM json_each(?))
            ORDER BY due,job LIMIT 32",
        )?;
        let mut rows = stmt.query(params![start, until, keys])?;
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
    fn notification_route(
        &self,
        sources: &[Arc<Binding>],
        key: &str,
        expected: &str,
        account: &str,
    ) -> Result<Value> {
        let (job, binding) = self.notification_job(sources, key)?;
        require(self.accounts.notification_account() == account, DENIED)?;
        if !expected.is_empty() {
            require(job["state"] == expected, CONFLICT)?;
            require(
                job["readAt"].is_null() && job["clearedAt"].is_null(),
                MISSING,
            )?;
        }
        require(job["scheduleState"] == "planned", MISSING)?;
        let target = &job["target"];
        if target.is_null() {
            return Ok(json!({"center":true,"jobId":key}));
        }
        let source = array(&binding.package.manifest, "entitySources")
            .iter()
            .find(|s| s["key"] == target["sourceKey"])
            .ok_or(MISSING)?;
        self.check_entity(binding, source, string(target, "entityId"))?;
        require(
            binding.current() && self.accounts.notification_account() == account,
            MISSING,
        )?;
        let open = &source["open"];
        Ok(
            json!({"jobId":key,"moduleKey":binding.key(),"viewKey":open["viewKey"],"detail":{"operationKey":open["operationKey"],"entityId":target["entityId"]}}),
        )
    }

    fn clicked_jobs(
        &self,
        sources: &[Arc<Binding>],
        account: &str,
        jobs: &[Value],
        version: i64,
    ) -> Result<Value> {
        require((1..=32).contains(&jobs.len()), INVALID)?;
        let mut route = json!({"center":true});
        for row in jobs {
            let key = string(row, "jobId");
            let expected = string(row, "state");
            require(valid_digest(key) && valid_digest(expected), INVALID)?;
            let current = self.notification_route(sources, key, expected, account)?;
            if jobs.len() == 1 {
                route = current;
            }
        }
        let policy = self.policy()?;
        require(
            policy["enabled"] == true
                && number(&policy, "version") == version
                && self.accounts.notification_account() == account,
            MISSING,
        )?;
        Ok(route)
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
        let key = string(v, "jobId");
        let expected = string(v, "state");
        if op.ends_with(".open") {
            let token = string(v, "token");
            require(
                shape(v, "", "token jobId") && key.is_empty() != token.is_empty(),
                INVALID,
            )?;
            require(
                !account.is_empty()
                    && ctx.session().is_none()
                    && self.options.frontend != "service",
                DENIED,
            )?;
            if !key.is_empty() {
                return self.notification_route(sources, key, "", account);
            }
            require(
                ctx.transport.is_empty()
                    && !ctx.external_agent
                    && ctx.agent_provider.is_none()
                    && matches!(self.options.backend.as_str(), "windows" | "android"),
                DENIED,
            )?;
            let generation = self.root.generation().generation;
            let click = ApplicationSettings::open(&self.options.settings)?
                .take_notification_click(token, (&self.space, &generation, account), time)?;
            return self.clicked_jobs(sources, account, &click.jobs, click.version);
        }
        let (job, _) = self.notification_job(sources, key)?;
        require(self.accounts.notification_account() == account, DENIED)?;
        require(job["state"] == expected, CONFLICT)?;
        require(valid_digest(expected)&&self.root.inner.lock().unwrap().db[3].execute("UPDATE notification_jobs SET read_at=?,updated_at=? WHERE job_id=? AND schedule_generation=? AND delivery_state NOT IN ('none','dispatching')",params![time,time,key,number(&job,"scheduleGeneration")])?==1,CONFLICT)?;
        self.reminders.lock().unwrap().edits += 1;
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
        let mut scope = Vec::new();
        let mut errors = Vec::new();
        {
            let reminders = self.reminders.lock().unwrap();
            for binding in &sources {
                for source in array(&binding.package.manifest, "notificationSources") {
                    let key = (
                        binding.installation.clone(),
                        binding.key().to_owned(),
                        string(source, "key").to_owned(),
                    );
                    if let Some(error) = reminders
                        .scans
                        .get(&key)
                        .and_then(|scan| scan.failure.as_ref())
                    {
                        errors.push(json!({"provider":key.1,"source":key.2,"code":error}));
                    }
                    scope.push(key);
                }
            }
        }
        let active = serde_json::to_string(&scope)?;
        let time = ms();
        let until = time + HORIZON;
        let outcome = match op {
            "notifications.status" => {
                require(v.is_null(), INVALID)?;
                let mut counts = BTreeMap::new();
                let enabled = self.policy()?["enabled"].clone();
                let stores = self.root.inner.lock().unwrap();
                stores.check()?;
                let mut query = stores.db[3].prepare_cached(&format!("SELECT CASE WHEN read_at IS NOT NULL OR cleared_at IS NOT NULL THEN 'dismissed' ELSE delivery_state END AS status,count(*) FROM notification_jobs WHERE {VISIBLE} GROUP BY status"))?;
                let mut rows = query.query([&active])?;
                while let Some(row) = rows.next()? {
                    counts.insert(row.get::<_, String>(0)?, row.get::<_, i64>(1)?);
                }
                json!({"enabled":enabled,"supported":true,"mode":"while-running","configurationState":"ready","counts":counts,"nativeSupported":native,"errors":errors})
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
                let stores = self.root.inner.lock().unwrap();
                stores.check()?;
                let filter = format!(
                    "{VISIBLE} AND schedule_state='planned' AND delivery_state='none' AND fire_at>=?2 AND fire_at<?3 AND NOT(module_key=?4 AND notification_id=?5)"
                );
                let args = params![
                    active,
                    start,
                    start + width,
                    string(v, "excludeProvider"),
                    string(v, "excludeNotificationId")
                ];
                let db = &stores.db[3];
                let count: i64 = db.query_row(
                    &format!("SELECT count(*) FROM notification_jobs WHERE {filter}"),
                    args,
                    |row| row.get(0),
                )?;
                let mut query = db.prepare_cached(&format!(
                    "SELECT * FROM notification_jobs WHERE {filter} ORDER BY fire_at,job_id LIMIT 5"
                ))?;
                let mut rows = query.query(args)?;
                let mut jobs = vec![];
                while let Some(row) = rows.next()? {
                    jobs.push(Self::decode_job(row)?);
                }
                json!({"bucketStart":start,"bucketEnd":start+width,"coverageUntil":until,"count":count,"items":jobs,"hasMore":count>5})
            }
            "platform.notifications.list" => {
                let stores = self.root.inner.lock().unwrap();
                stores.check()?;
                let mut page =
                    Self::notification_page(&stores.db[3], &self.reminders, &active, v, time)?;
                if let Some(rows) = page["items"].as_array_mut() {
                    for entry in rows {
                        if let Some(provider) = sources
                            .iter()
                            .find(|binding| binding.key() == entry["provider"])
                        {
                            entry["providerLabel"] = provider.package.manifest["name"].clone();
                        }
                    }
                }
                page["errors"] = json!(errors);
                page
            }
            _ => return Err(INVALID),
        };
        require(
            self.accounts.notification_account() == account && sources.iter().all(|b| b.current()),
            DENIED,
        )?;
        Ok(outcome)
    }

    fn notification_page(
        db: &Connection,
        cache: &Mutex<Reminders>,
        active: &str,
        v: &Value,
        time: i64,
    ) -> Result<Value> {
        let until = time + HORIZON;
        let mut feed = v["feed"].as_str().unwrap_or("pending");
        let limit = v.get("limit").map_or(10, |_| number(v, "limit"));
        let around = string(v, "around");
        let cursor = string(v, "cursor");
        require(
            matches!(feed, "pending" | "history" | "upcoming")
                && (1..=20).contains(&limit)
                && (around.is_empty() || cursor.is_empty()),
            INVALID,
        )?;
        let previous = cursor.starts_with('-');
        let anchor = if around.is_empty() {
            cursor.trim_start_matches('-')
        } else {
            around
        };
        let position = if anchor.is_empty() {
            None
        } else {
            require(valid_digest(anchor), INVALID)?;
            let (fire, group) = db.query_row(&format!("SELECT fire_at, CASE WHEN {PENDING} THEN 'pending' WHEN {HISTORY} THEN 'history' WHEN {UPCOMING} THEN 'upcoming' ELSE '' END FROM notification_jobs WHERE {VISIBLE} AND job_id=?4"),
                params![active,time,until,anchor], |row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?))).optional()?.ok_or(MISSING)?;
            if !around.is_empty() {
                feed = match group.as_str() {
                    "history" => "history",
                    "pending" => "pending",
                    "upcoming" => "upcoming",
                    _ => return Err(MISSING),
                };
            }
            Some(fire)
        };
        let counts = NotificationTotals::read(db, cache, active, time)?;
        let (test, total) = match feed {
            "upcoming" => (UPCOMING, counts.3),
            "history" => (HISTORY, counts.2),
            _ => (PENDING, counts.0),
        };
        let ascending = (feed == "upcoming") ^ previous;
        let (order, op, bound) = if ascending {
            ("ASC", ">", -1)
        } else {
            ("DESC", "<", i64::MAX)
        };
        let inclusive = if around.is_empty() { "" } else { "=" };
        let mut query = db.prepare_cached(&format!(
            "SELECT * FROM notification_jobs INDEXED BY idx_notification_jobs_fire_at
            WHERE (fire_at,job_id){op}{inclusive}(?4,?5) AND {test} AND {VISIBLE}
            ORDER BY fire_at {order},job_id {order} LIMIT ?6"
        ))?;
        let mut rows = query.query(params![
            active,
            time,
            until,
            position.unwrap_or(bound),
            anchor,
            limit + 1
        ])?;
        let mut jobs = vec![];
        let mut length = 0;
        let mut more = false;
        while let Some(row) = rows.next()? {
            let job = Self::decode_job(row)?;
            length += serde_json::to_vec(&job)?.len();
            if jobs.len() == limit as usize || length > 14336 && !jobs.is_empty() {
                more = true;
                break;
            }
            jobs.push(job);
        }
        let continuing = more.then(|| jobs.last().unwrap()["jobId"].clone());
        let opposite = position.and_then(|_| jobs.first().map(|row| row["jobId"].clone()));
        let (prior, next) = if previous {
            jobs.reverse();
            (continuing, opposite)
        } else {
            (opposite, continuing)
        };
        let prior = prior.and_then(|key| key.as_str().map(|id| format!("-{id}")));
        Ok(
            json!({"feed":feed,"items":jobs,"totalCount":total,"unreadCount":counts.0,"unconfirmedCount":counts.1,"nextCursor":next,"previousCursor":prior,"coverageUntil":until}),
        )
    }
}
const VISIBLE: &str = "(installation_id,module_key,source_key) IN (SELECT value->>0,value->>1,value->>2 FROM json_each(?1))";
const PENDING: &str =
    "delivery_state NOT IN ('none','dispatching') AND read_at IS NULL AND cleared_at IS NULL";
const HISTORY: &str = "delivery_state NOT IN ('none','dispatching') AND (read_at IS NOT NULL OR cleared_at IS NOT NULL)";
const UPCOMING: &str =
    "schedule_state='planned' AND delivery_state='none' AND fire_at>=?2 AND fire_at<?3";
fn notification_click_token(token: &str) -> bool {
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
const ALARM_WINDOW_MS: i64 = 15_000;
const ALARM_DELAY_MS: i64 = 6 * 3_600_000;
const ALARM_WINDOWS: usize = 16;

fn alarm_slots(space: &str, account: &str, version: i64, jobs: &[Value], now: i64) -> Vec<Value> {
    let mut windows: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for job in jobs {
        let fire = number(job, "fireAt");
        if job["status"] == "planned"
            && fire > (now - ALARM_DELAY_MS).max(0)
            && fire < now + 48 * 3600000
        {
            windows.entry(fire / ALARM_WINDOW_MS).or_default().push(job);
        }
    }
    let mut delayed = 0;
    let mut future = 0;
    windows.into_values().filter_map(|mut group|{
        group.sort_by(|a,b|(number(a,"fireAt"),string(a,"jobId")).cmp(&(number(b,"fireAt"),string(b,"jobId"))));
        group.truncate(32);
        let fire=number(group.last().unwrap(),"fireAt");
        let used = if fire <= now { &mut delayed } else { &mut future };
        if *used >= ALARM_WINDOWS {
            return None;
        }
        *used += 1;
        let references:Vec<_>=group.iter().map(|job|json!({"jobId":job["jobId"],"state":job["state"]})).collect();
        let key=digest(format!(r#"{{"spaceId":"{space}","account":"{account}","Version":{version},"slotKey":"","fireAt":{fire},"jobs":{}}}"#,json!(references)));
        Some(json!({"slotKey":key,"fireAt":fire,"jobs":references}))
    }).collect()
}
impl Host {
    fn alarm_space(&self) -> String {
        digest(format!(
            "{}:{}:{}",
            self.space,
            self.device,
            self.root.generation().generation
        ))
    }

    pub fn android_notification_click(&self, token: &str) -> Result<Value> {
        require(self.options.backend == "android", DENIED)?;
        self.notifications(
            &Context::default(),
            "platform.notifications.open",
            &json!({"token":token}),
        )
    }

    pub fn android_alarm_click(&self, delivery: &Value) -> Result<Value> {
        require(self.options.backend == "android", DENIED)?;
        let account = self.accounts.notification_account();
        let delivered = number(delivery, "deliveredAt");
        let time = ms();
        require(
            !account.is_empty()
                && delivery["account"] == digest(&account)
                && delivery["spaceId"] == self.alarm_space()
                && delivery["outcome"] == "accepted"
                && notification_click_token(string(delivery, "token"))
                && valid_digest(string(delivery, "slotKey"))
                && delivered > time - 600_000
                && delivered <= time,
            MISSING,
        )?;
        let version = number(delivery, "policyVersion");
        let policy = self.policy()?;
        require(
            policy["enabled"] == true && number(&policy, "version") == version,
            MISSING,
        )?;
        self.clicked_jobs(
            &self.bindings_for_notifications(),
            &account,
            array(delivery, "jobs"),
            version,
        )
    }

    pub fn android_alarm_reconcile(&self, handoff: &Value) -> Result<()> {
        require(self.options.backend == "android", DENIED)?;
        let records = handoff["records"].as_array().ok_or(INVALID)?;
        require(records.len() <= 128, INVALID)?;
        let current = self.accounts.notification_account();
        if records.is_empty() || current.is_empty() {
            return Ok(());
        }
        let policy = self.policy()?;
        if policy["enabled"] != true {
            return Ok(());
        }
        let account = digest(&current);
        let space = self.alarm_space();
        let now = ms();
        let mut changed = 0;
        {
            let stores = self.root.inner.lock().unwrap();
            stores.check()?;
            let tx = stores.db[3].unchecked_transaction()?;
            let mut candidates=tx.prepare_cached(
                "SELECT payload_hash,schedule_generation FROM notification_jobs WHERE job_id=? AND schedule_state='planned' AND fire_at<=? AND delivery_state IN ('none','dispatching','missed')"
            )?;
            let mut delivered=tx.prepare_cached("UPDATE notification_jobs SET delivery_state=?,delivered_at=?,updated_at=? WHERE job_id=?")?;
            for record in records {
                let at = number(record, "deliveredAt");
                let outcome = string(record, "outcome");
                let jobs = array(record, "jobs");
                if record["spaceId"] != space
                    || record["account"] != account
                    || record["policyVersion"] != policy["version"]
                    || at > now
                    || at <= now - 48 * 3600000
                    || !(1..=32).contains(&jobs.len())
                    || !matches!(
                        outcome,
                        "accepted" | "permission-denied" | "failed" | "unknown"
                    )
                {
                    continue;
                }
                for row in jobs {
                    let key = string(row, "jobId");
                    let candidate: Option<(String, i64)> = candidates
                        .query_row(params![key, at], |r| Ok((r.get(0)?, r.get(1)?)))
                        .optional()?;
                    if let Some((hash, generation)) = candidate
                        && row["state"] == job_state(key, &hash, generation)
                    {
                        changed += delivered.execute(params![outcome, at, now, key])?;
                    }
                }
            }
            drop(candidates);
            drop(delivered);
            tx.commit()?;
        }
        if changed > 0 {
            self.reminders.lock().unwrap().edits += 1;
            self.changed();
        }
        Ok(())
    }

    fn alarm_plan(&self, sources: &[Arc<Binding>], policy: &Value, now: i64) -> Result<Value> {
        let current = self.accounts.notification_account();
        if current.is_empty()
            || policy["enabled"] != true
            || self.setting("sync-mode-switch")?.is_some()
            || self.setting("bucket-crossing")?.is_some()
        {
            return Ok(Value::Null);
        }
        let space = self.alarm_space();
        let account = digest(&current);
        let mut jobs = vec![];
        require(sources.iter().all(|source| source.current()), DENIED)?;
        let active = self.delivery_sources(sources);
        if !active.is_empty() {
            let keys = serde_json::to_string(&active)?;
            let stores = self.root.inner.lock().unwrap();
            let boundary = now / ALARM_WINDOW_MS * ALARM_WINDOW_MS;
            for (mut start, end, limit) in [
                (now - ALARM_DELAY_MS + 1, boundary, ALARM_WINDOWS),
                (boundary, now + 48 * 3600000, ALARM_WINDOWS + 1),
            ] {
                for _ in 0..limit {
                    let window = Self::due_jobs(&stores.db[3], &keys, start, end)?;
                    let Some(first) = window.first() else { break };
                    start = (number(first, "fireAt") / ALARM_WINDOW_MS + 1) * ALARM_WINDOW_MS;
                    jobs.extend(
                        window
                            .into_iter()
                            .take_while(|job| number(job, "fireAt") < start),
                    );
                }
            }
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
    let token = sync::B64.encode(random_token()?);
    let settings = ApplicationSettings::open(&host.options.settings)?;
    let mut policy = settings.notification_policy(None)?;
    if policy["enabled"] != true {
        policy = settings.notification_policy(Some(
            &json!({"enabled":true,"showPreview":false,"state":policy["state"]}),
        ))?;
    }
    settings.store_notification_click(
        &token,
        &NotificationClick {
            space: host.space.clone(),
            generation: host.root.generation().generation,
            account: account.into(),
            jobs: vec![json!({"jobId":job["jobId"],"state":job["state"]})],
            version: number(&policy, "version"),
            expires: ms() + 600_000 - elapsed as i64 * 1000,
        },
    )?;
    Ok(json!({"token":token}))
}
#[test]
fn delayed_alarm_keeps_exact_slot_until_timeout_without_displacing_future_jobs() {
    let start = 30_000_000;
    let mut jobs = vec![
        json!({"status":"planned","fireAt":start,"jobId":"first","state":"one"}),
        json!({"status":"planned","fireAt":start+9000,"jobId":"second","state":"two"}),
    ];
    let select = |jobs: &[Value], now| alarm_slots("space", "account", 7, jobs, now);
    let original = select(&jobs, start - 1);
    assert_eq!(original.len(), 1);
    assert_eq!(original, select(&jobs, start + 1));
    assert_eq!(original, select(&jobs, start + 9_000));
    assert_eq!(original, select(&jobs, start + 30_000));
    assert!(select(&jobs, start + 9_000 + ALARM_DELAY_MS).is_empty());
    jobs[0]["state"] = json!("rescheduled");
    assert_ne!(
        original[0]["slotKey"],
        select(&jobs, start + 30_000)[0]["slotKey"]
    );
    jobs[0]["status"] = json!("cancelled");
    jobs[1]["status"] = json!("cancelled");
    assert!(select(&jobs, start + 30_000).is_empty());
    let pending: Vec<_> = (-20_i64..=20)
        .map(|offset| json!({"status":"planned","fireAt":start+offset*ALARM_WINDOW_MS,"jobId":offset.to_string(),"state":"one"}))
        .collect();
    let slots = select(&pending, start);
    assert_eq!(slots.len(), 2 * ALARM_WINDOWS);
    assert_eq!(
        number(&slots[ALARM_WINDOWS], "fireAt"),
        start + ALARM_WINDOW_MS
    );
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
            settings.store_notification_click(
                token,
                &NotificationClick {
                    space: "space".into(),
                    generation: "generation".into(),
                    account: "account".into(),
                    jobs: vec![json!({"jobId":format!("reminder-{position}"),"state":"state"})],
                    version: number(&version, "version"),
                    expires: time + 600_000,
                },
            )?;
        }
        drop(settings);
        let settings = ApplicationSettings::open(folder.path())?;
        let scope = ("space", "generation", "account");
        assert_eq!(settings.desktop_notification_workspace("invalid")?, None);
        assert!(
            settings
                .take_notification_click("invalid", scope, time)
                .is_err()
        );
        assert_eq!(
            settings
                .desktop_notification_workspace(&tokens[1])?
                .as_deref(),
            Some("space")
        );
        assert!(
            settings
                .take_notification_click(&tokens[0], ("other", "generation", "account"), time)
                .is_err()
        );
        assert!(
            settings
                .take_notification_click(&tokens[0], ("space", "other", "account"), time)
                .is_err()
        );
        assert!(
            settings
                .take_notification_click(&tokens[0], ("space", "generation", "other"), time)
                .is_err()
        );
        assert_eq!(
            settings
                .take_notification_click(&tokens[1], scope, time)?
                .jobs[0]["jobId"],
            "reminder-1"
        );
        assert!(
            settings
                .take_notification_click(&tokens[1], scope, time)
                .is_err()
        );
        assert!(
            settings
                .take_notification_click(&tokens[0], scope, time + 600_000)
                .is_err()
        );
        let version = settings.notification_policy(None)?;
        settings.notification_policy(Some(&json!({
            "enabled":false,"showPreview":false,"state":version["state"]
        })))?;
        assert!(
            settings
                .take_notification_click(&tokens[0], scope, time)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn android_alarm_notification_reconciles_once_and_fences_scope() -> Result<()> {
        use super::super::tests::services::with_services;
        with_services(|host, _, _, _| {
            let account = id()?;
            host.accounts.test_account(&account);
            let settings = ApplicationSettings::open(&host.options.settings)?;
            let disabled = settings.notification_policy(None)?;
            let policy = settings.notification_policy(Some(
                &json!({"enabled":true,"showPreview":false,"state":disabled["state"]}),
            ))?;
            host.notification_tick()?;
            let binding = host.binding("tasks")?;
            let at = time::OffsetDateTime::now_utc()
                .replace_nanosecond(0)
                .unwrap()
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap()
                .replace('Z', ".000Z");
            let now = ms();
            let job = {
                let stores = host.root.inner.lock().unwrap();
                let db = &stores.db[3];
                let notice = json!({"id":id()?,"occurrenceKey":"one","fireAt":at,"title":{"zh":"出发","en":"Leave"},"body":{"zh":"","en":""}});
                reconcile_page(
                    db,
                    &binding.installation,
                    "tasks",
                    "ordinary",
                    &[notice],
                    now,
                    None,
                    None,
                )?;
                let mut query =
                    db.prepare("SELECT * FROM notification_jobs WHERE installation_id=?")?;
                let mut rows = query.query([&binding.installation])?;
                Host::decode_job(rows.next()?.unwrap())?
            };
            let delivery = json!({"spaceId":host.alarm_space(),"account":digest(&account),"policyVersion":policy["version"],"deliveredAt":now,"outcome":"accepted","token":sync::B64.encode(random_token()?),"slotKey":digest("slot"),"jobs":[{"jobId":job["jobId"],"state":job["state"]}]});
            let write =
                |delivery: &Value| host.android_alarm_reconcile(&json!({"records":[delivery]}));
            let state = || {
                host.notification_job(&host.bindings_for_notifications(), string(&job, "jobId"))
                    .map(|(job, _)| job)
            };
            for (key, value) in [
                ("spaceId", json!(digest("other"))),
                ("account", json!(digest("stale"))),
                ("policyVersion", json!(0)),
                ("deliveredAt", json!(now - 49 * 3_600_000)),
            ] {
                let mut denied = delivery.clone();
                denied[key] = value;
                write(&denied)?;
                assert_eq!(host.android_alarm_click(&denied), Err(MISSING));
            }
            let mut stale = delivery.clone();
            stale["jobs"][0]["state"] = json!(digest("stale"));
            write(&stale)?;
            assert_eq!(host.android_alarm_click(&stale), Err(CONFLICT));
            assert_eq!(state()?["deliveryState"], "none");
            write(&delivery)?;
            let edits = host.reminders.lock().unwrap().edits;
            write(&delivery)?;
            assert_eq!(edits, host.reminders.lock().unwrap().edits);
            let accepted = state()?;
            assert_eq!(accepted["deliveryState"], "accepted");
            assert_eq!(accepted["scheduleState"], "planned");
            assert!(accepted["clearedAt"].is_null());
            assert_eq!(
                host.android_alarm_click(&delivery),
                Ok(json!({"center":true,"jobId":job["jobId"]}))
            );
            binding.active.store(false, Ordering::Release);
            assert_eq!(host.android_alarm_click(&delivery), Err(MISSING));
            binding.active.store(true, Ordering::Release);
            Ok(())
        })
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
            let token = string(&current, "token");
            assert_eq!(host.android_notification_click(token)?, route);
            assert_eq!(host.android_notification_click(token), Err(MISSING));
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

        let install = id()?;
        let fire = "2026-01-01T00:00:00.000Z";
        let item = json!({"id":id()?,"occurrenceKey":"once","fireAt":fire,"title":{"zh":"提醒","en":"Reminder"},"body":{"zh":"","en":""}});
        let at = fire_at(&item)?;
        let jobs = vec![item];
        let s = root.inner.lock().unwrap();
        let db = &s.db[3];
        let reconcile = |db: &Connection, install: &str, module: &str, jobs: &[Value], at| {
            reconcile_page(db, install, module, "reminders", jobs, at, None, None)
        };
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
