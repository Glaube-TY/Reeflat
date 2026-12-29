use super::*;
fn due(job: &Value) -> Result<i64> {
    wire::parse_utc_time(string(job, "runAt")).map_err(|_| INVALID)
}
fn period(b: &Binding, key: &str) -> Duration {
    Duration::from_millis(
        array(&b.package.manifest, "intervals")
            .iter()
            .find(|i| i["key"] == key)
            .map_or(1000, |i| number(i, "periodMs") as u64),
    )
}
impl Host {
    fn queue(&self, b: &Binding) -> Result<(String, Option<Value>, Value)> {
        let key = format!("plugin-jobs:{}", b.installation);
        let old = self.setting(&key)?;
        let next = old.clone().unwrap_or_else(
            || json!({"format":1,"owner":b.key(),"installationId":b.installation,"jobs":[]}),
        );
        require(
            shape(&next, "format owner installationId jobs", "")
                && next["format"] == 1
                && next["owner"] == b.key()
                && next["installationId"] == b.installation
                && next["jobs"].is_array()
                && array(&next, "jobs").len() <= 64,
            BAD,
        )?;
        let mut ids = BTreeSet::new();
        for row in array(&next, "jobs") {
            require(
                shape(
                    row,
                    "requestId operationKey digest input runAt revision result error state",
                    "",
                ) && is_id(string(row, "requestId"))
                    && ids.insert(string(row, "requestId"))
                    && due(row).is_ok()
                    && plugin_key(string(row, "operationKey"))
                    && (1..=9007199254740991).contains(&number(row, "revision"))
                    && matches!(
                        string(row, "state"),
                        "queued" | "running" | "failed" | "cancelled" | "unknown" | "completed"
                    )
                    && canonical(&row["input"])?.len() <= 4096,
                BAD,
            )?
        }
        Ok((key, old, next))
    }
    pub(in crate::workspace::catalog) fn schedule(&self, b: &Arc<Binding>) {
        let Ok((key, old, mut next)) = self.queue(b) else {
            return;
        };
        for job in next["jobs"].as_array_mut().unwrap() {
            if job["state"] == "running" {
                job["state"] = json!("unknown");
                job["revision"] = json!(number(job, "revision") + 1)
            }
        }
        if old.as_ref().is_some_and(|v| v != &next) && self.save(&key, old.as_ref(), &next).is_err()
        {
            return;
        }
        let mut hub = self.hub.lock().unwrap();
        for item in array(&b.package.manifest, "intervals") {
            let name = string(item, "key");
            hub.intervals.insert(
                (b.key().into(), name.into()),
                Instant::now() + period(b, name),
            );
        }
        if array(&next, "jobs").iter().any(|j| j["state"] == "queued") {
            hub.jobs.insert(b.key().into(), 0);
        }
        self.wake.notify_all()
    }
    pub(in crate::workspace::catalog) fn jobs(
        &self,
        ctx: &Context,
        op: &str,
        v: &Value,
    ) -> Result<Value> {
        let actor = caller(ctx)?;
        let b = &actor.binding;
        let write = !matches!(op, "jobs.list" | "jobs.get");
        require(
            !write || !ctx.read_only && actor.stack.len() == 1 && actor.stack[0] == b.key(),
            DENIED,
        )?;
        let (key, old, mut next) = self.queue(b)?;
        let rows = next["jobs"].as_array_mut().unwrap();
        if op == "jobs.list" {
            require(v.is_null(), INVALID)?;
            let list=Value::Array(rows.iter().map(|row|json!({"requestId":row["requestId"],"operationKey":row["operationKey"],"state":row["state"],"runAt":row["runAt"],"revision":row["revision"]})).collect());
            require(canonical(&list)?.len() <= 16384, LARGE)?;
            return Ok(list);
        }
        require(
            shape(
                v,
                match op {
                    "jobs.enqueue" => "requestId operationKey runAt input",
                    "jobs.get" => "requestId",
                    _ => "requestId revision",
                },
                "",
            ) && is_id(string(v, "requestId")),
            INVALID,
        )?;
        let pos = rows.iter().position(|j| j["requestId"] == v["requestId"]);
        let result = if op == "jobs.enqueue" {
            due(v)?;
            require(canonical(&v["input"])?.len() <= 4096, LARGE)?;
            let target = b
                .package
                .operations
                .get(string(v, "operationKey"))
                .ok_or(INVALID)?;
            require(
                target
                    .input
                    .accepts(&json!({"jobId":v["requestId"],"input":v["input"]})),
                INVALID,
            )?;
            if let Some(i) = pos {
                let job = &rows[i];
                require(
                    job["digest"] == b.package.digest
                        && ["operationKey", "runAt", "input"]
                            .iter()
                            .all(|k| job[*k] == v[*k]),
                    CONFLICT,
                )?;
                return Ok(job.clone());
            }
            require(rows.len() < 64, Error("plugin_storage_quota_exceeded"))?;
            let job = json!({"requestId":v["requestId"],"input":v["input"],"operationKey":v["operationKey"],"runAt":v["runAt"],"digest":b.package.digest,"state":"queued","revision":1,"result":null,"error":null});
            rows.push(job.clone());
            job
        } else if op == "jobs.get" {
            return Ok(pos.map_or(Value::Null, |i| rows[i].clone()));
        } else {
            require(
                (1..=wire::SAFE).contains(&number(v, "revision"))
                    && (op == "jobs.forget" || number(v, "revision") < wire::SAFE),
                INVALID,
            )?;
            let i = pos.ok_or(MISSING)?;
            require(v["revision"].is_i64(), INVALID)?;
            require(rows[i]["revision"] == v["revision"], CONFLICT)?;
            if op == "jobs.forget" {
                require(
                    matches!(
                        string(&rows[i], "state"),
                        "completed" | "failed" | "cancelled"
                    ),
                    CONFLICT,
                )?;
                rows.remove(i)
            } else {
                require(rows[i]["state"] == "queued", CONFLICT)?;
                rows[i]["state"] = json!("cancelled");
                rows[i]["revision"] = json!(number(v, "revision") + 1);
                rows[i].clone()
            }
        };
        require(b.current(), DENIED)?;
        self.save(&key, old.as_ref(), &next)?;
        let mut h = self.hub.lock().unwrap();
        if b.live() {
            h.jobs.insert(b.key().into(), 0);
        }
        self.wake.notify_all();
        Ok(result)
    }
    pub(super) fn run_due(self: &Arc<Self>) -> bool {
        let now = elapsed().as_micros() as i64;
        let (key, interval) = {
            let mut h = self.hub.lock().unwrap();
            if let Some((k, _)) = h.intervals.iter().find(|(_, t)| **t <= Instant::now()) {
                let pair = k.clone();
                h.intervals.remove(&pair);
                (pair.0, Some(pair.1))
            } else if let Some((key, next)) = h.jobs.iter_mut().find(|(_, t)| **t <= now) {
                *next = now + 60000000;
                (key.clone(), None)
            } else {
                return false;
            }
        };
        let Ok(b) = self.binding(&key) else {
            self.retire();
            return true;
        };
        if let Some(interval) = interval {
            let actor = Caller {
                binding: b.clone(),
                stack: vec![key.clone()],
                callback: false,
                view: None,
                file_reader: None,
                dialog_delivery: None,
            };
            let result = self.guest(
                &Context::default(),
                actor,
                "interval",
                &interval,
                &Value::Null,
            );
            let mut h = self.hub.lock().unwrap();
            if matches!(result, Ok((Value::Bool(true), _))) && b.live() {
                let when = Instant::now() + period(&b, &interval);
                h.intervals.insert((key, interval), when);
            }
        } else if self.process_job(&b, now).is_err() {
            self.wake.notify_all()
        }
        true
    }
    fn process_job(self: &Arc<Self>, b: &Arc<Binding>, now: i64) -> Result<()> {
        let (key, old, mut next) = self.queue(b)?;
        let mut wake = now + 60000000;
        let selected = next["jobs"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .filter(|row| row["state"] == "queued" && row["digest"] == b.package.digest)
            .find(|row| {
                let when = due(row).unwrap();
                wake = wake.min(when);
                when <= now
            });
        let Some(row) = selected else {
            if let Some(t) = self.hub.lock().unwrap().jobs.get_mut(b.key())
                && *t > 0
            {
                *t = wake
            }
            return Ok(());
        };
        let revision = number(row, "revision");
        require(revision < 9007199254740990, CONFLICT)?;
        row["state"] = json!("running");
        row["revision"] = json!(revision + 1);
        let claim = row.clone();
        self.save(&key, old.as_ref(), &next)?;
        let input = json!({"jobId":claim["requestId"],"input":claim["input"]});
        let result = self
            .operation(
                &Context::default(),
                b,
                string(&claim, "operationKey"),
                Some(&raw(&input)?),
            )
            .and_then(unpack)
            .and_then(|v| {
                require(canonical(&v)?.len() <= 4096, LARGE)?;
                Ok(v)
            });
        for _ in 0..8 {
            let (_, old, mut next) = self.queue(b)?;
            let row = next["jobs"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|row| **row == claim)
                .ok_or(CONFLICT)?;
            row["revision"] = json!(revision + 2);
            match &result {
                Ok(v) => {
                    row["state"] = json!("completed");
                    row["result"] = v.clone()
                }
                Err(e) => {
                    row["state"] = json!("failed");
                    row["error"] = json!(e.0)
                }
            }
            match self.save(&key, old.as_ref(), &next) {
                Err(CONFLICT) => continue,
                result => result?,
            }
            if let Some(t) = self.hub.lock().unwrap().jobs.get_mut(b.key()) {
                *t = 0
            }
            self.changed();
            return Ok(());
        }
        Err(CONFLICT)
    }
}
