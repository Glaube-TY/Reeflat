use super::super::tests::services::with_platform;
use super::*;

fn future_notice(at: &str) -> Result<Value> {
    Ok(
        json!({"id":id()?,"occurrenceKey":"one","fireAt":at,"title":{"zh":"相约","en":"Appointment"},"body":{"zh":"","en":""}}),
    )
}

#[test]
fn notification_windows_survive_large_sources_interruption_and_same_time_delivery() -> Result<()> {
    let db = Connection::open_in_memory()?;
    let schema = include_str!("../../runtime.sql");
    let start = schema.find("CREATE TABLE notification_jobs").unwrap();
    let end = schema
        .find("CREATE TABLE plugin_file_write_intents")
        .unwrap();
    db.execute_batch(&schema[start..end])?;
    let installation = id()?;
    let mut notice = future_notice("2026-01-01T00:00:00.000Z")?;
    let start = fire_at(&notice)?;
    let incoming = |items: &[Value], prior: Option<&str>, next: Option<&str>| {
        reconcile_page(
            &db,
            &installation,
            "notes",
            "alerts",
            items,
            start,
            prior,
            next,
        )
    };
    let planned = || {
        db.query_row(
            "SELECT count(*) FROM notification_jobs WHERE schedule_state='planned'",
            [],
            |row| row.get::<_, i64>(0),
        )
    };
    notice["title"] = json!({"zh":"字".repeat(320),"en":"t".repeat(256)});
    notice["body"] = json!({"zh":"文".repeat(950),"en":"語".repeat(950)});
    let mut cursor = None;
    let total = 4864;
    for seq in 0..total {
        notice["id"] = json!(id()?);
        let next = (seq + 1 < total).then(|| seq.to_string());
        incoming(
            std::slice::from_ref(&notice),
            cursor.as_deref(),
            next.as_deref(),
        )?;
        cursor = next;
    }
    assert_eq!(planned()?, total);
    let bytes = db.query_row(
        "SELECT sum(length(cast(payload_json AS blob))) FROM notification_jobs",
        [],
        |row| row.get::<_, i64>(0),
    )?;
    assert!(bytes > 32 * 1024 * 1024);
    let keys = json!([[installation, "alerts"]]).to_string();
    let due = Host::due_jobs(&db, &keys, start, start + 1)?;
    assert_eq!(due.len(), 32);
    incoming(std::slice::from_ref(&notice), None, Some("resume"))?;
    let active_arrivals = Host::due_jobs(&db, &keys, start, start + 1)?;
    assert_eq!(active_arrivals.len(), 1);
    assert_eq!(active_arrivals[0]["notificationId"], notice["id"]);
    assert_eq!(incoming(&[], Some("resume"), Some("resume")), Err(INVALID));
    assert_eq!(incoming(&[json!({})], Some("resume"), None), Err(INVALID));
    assert_eq!(planned()?, total);
    let other = future_notice("2026-01-01T00:00:00.000Z")?;
    reconcile_page(
        &db,
        &installation,
        "notes",
        "secondary",
        &[other],
        start,
        None,
        None,
    )?;
    assert_eq!(planned()?, total + 1);
    let active = json!([[installation, "notes", "alerts"]]).to_string();

    let changed = db.execute("UPDATE notification_jobs SET delivery_state='accepted',delivered_at=?,read_at=? WHERE source_key='alerts'",params![start,start])?;
    assert_eq!(changed as i64, total);
    let cache = Mutex::new(Reminders::default());
    let page = |v| Host::notification_page(&db, &cache, &active, &v, start);
    let target:String=db.query_row("SELECT job_id FROM notification_jobs WHERE source_key='alerts' ORDER BY fire_at DESC,job_id DESC LIMIT 1 OFFSET 3877",[],|row|row.get(0))?;
    let middle = page(json!({"around":target}))?;
    assert_eq!(middle["feed"], "history");
    assert_eq!(middle["totalCount"], total);
    assert_eq!(middle["items"][0]["jobId"], target);
    let after = page(json!({"feed":"history","cursor":middle["nextCursor"]}))?;
    let previous = page(json!({"feed":"history","cursor":after["previousCursor"]}))?;
    assert_eq!(previous["items"], middle["items"]);
    assert_eq!(
        Host::notification_page(&db, &cache, "[]", &json!({"around":target}), start),
        Err(MISSING)
    );
    incoming(&[], Some("resume"), None)?;
    assert_eq!(planned()?, 2);
    println!(
        "NOTIFICATION_WINDOWS {}",
        json!({"oneSource":total,"history":middle["totalCount"],"bytes":bytes,"cursors":total-1,"dueQueue":due.len(),"aroundRank":3878,"partialCancelled":0,"admittedBeforeComplete":active_arrivals.len(),"plannedAfterResume":planned()?})
    );
    Ok(())
}

#[derive(Default)]
struct DesktopReminders(Mutex<Vec<Value>>);

impl Platform for DesktopReminders {
    fn supports(&self, _: &str) -> bool {
        false
    }
    fn select(&self, _: &str, _: &str) -> Result<Option<PathBuf>> {
        Err(DENIED)
    }
    fn open_file(&self, _: &Path, _: &str, _: u64) -> Result<()> {
        Err(DENIED)
    }
    fn dispatch(&self, _: &str, _: &str, _: &Value) -> Result<Value> {
        Err(DENIED)
    }
    fn notify(&self, payload: &Value) -> Result<String> {
        self.0.lock().unwrap().push(payload.clone());
        Ok("accepted".into())
    }
}

#[test]
fn notification_desktop_tickets_and_aggregate_do_not_limit_delivery() -> Result<()> {
    let platform = Arc::new(DesktopReminders::default());
    with_platform(Some(platform.clone()), |host, _, _, _| {
        let account = id()?;
        host.accounts.test_account(&account);
        let settings = ApplicationSettings::open(&host.options.settings)?;
        let off = settings.notification_policy(None)?;
        let policy = settings.notification_policy(Some(
            &json!({"state":off["state"],"enabled":true,"showPreview":true}),
        ))?;
        host.notification_tick()?;
        let binding = host.binding("tasks")?;
        let owner = &binding.installation;
        let now = ms();
        let at = time::OffsetDateTime::now_utc()
            .replace_nanosecond(0)
            .unwrap()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap()
            .replace('Z', ".000Z");
        let jobs = {
            let stores = host.root.inner.lock().unwrap();
            let db = &stores.db[3];
            let mut prior = None;
            for seq in 0..12 {
                let next = (seq < 11).then(|| seq.to_string());
                let batch = (0..5)
                    .map(|_| future_notice(&at))
                    .collect::<Result<Vec<_>>>()?;
                reconcile_page(
                    db,
                    owner,
                    "tasks",
                    "ordinary",
                    &batch,
                    now,
                    prior.as_deref(),
                    next.as_deref(),
                )?;
                prior = next;
            }
            let mut query = db.prepare(
                "SELECT * FROM notification_jobs WHERE installation_id=? ORDER BY fire_at,job_id",
            )?;
            let mut rows = query.query([owner])?;
            let mut jobs = Vec::new();
            while let Some(row) = rows.next()? {
                jobs.push(Host::decode_job(row)?);
            }
            for job in &jobs {
                assert!(claim(db, string(job, "jobId"), 1, 0, now + 1000)?);
            }
            jobs
        };
        assert_eq!(jobs.len(), 60);
        let deliver = |batch: &[Value]| {
            host.deliver_notifications(
                &binding,
                batch,
                &account,
                host.content_revision(binding.key()),
                &policy,
            )
        };
        for notice in &jobs[..36] {
            deliver(std::slice::from_ref(notice))?;
        }
        deliver(&jobs[36..])?;
        let token = sync::B64.encode(random_token()?);
        settings.store_notification_click(
            &token,
            &NotificationClick {
                space: host.space.clone(),
                generation: host.root.generation().generation,
                account: account.clone(),
                jobs: jobs[36..]
                    .iter()
                    .map(|row| json!({"jobId":row["jobId"],"state":row["state"]}))
                    .collect(),
                version: number(&policy, "version"),
                expires: ms() + 600_000,
            },
        )?;
        let replay = || {
            host.notifications(
                &Context::default(),
                "platform.notifications.open",
                &json!({"token":token}),
            )
        };
        let payloads = platform.0.lock().unwrap();
        assert_eq!(payloads.len(), 37);
        for toast in payloads.iter() {
            assert_eq!(
                settings.desktop_notification_workspace(string(toast, "token"))?,
                Some(host.space.clone())
            );
        }
        assert_eq!(payloads[36]["count"], 24);
        assert_eq!(payloads[36]["showPreview"], false);
        let resolve = |index: usize| {
            host.notifications(
                &Context::default(),
                "platform.notifications.open",
                &json!({"token":payloads[index]["token"]}),
            )
        };
        assert_eq!(resolve(36)?, json!({"center":true}));
        assert_eq!(resolve(36), Err(MISSING));
        assert_eq!(resolve(35)?["jobId"], jobs[35]["jobId"]);
        let pending = || {
            host.notifications(
                &Context::default(),
                "platform.notifications.list",
                &json!({"feed":"pending"}),
            )
        };
        let listed = pending()?;
        assert_eq!(listed["totalCount"], 60);
        let healthy: i64 = host.root.inner.lock().unwrap().db[3].query_row(
            "SELECT count(*) FROM notification_jobs WHERE delivery_state='accepted'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(healthy, 60);
        binding.active.store(false, Ordering::Release);
        assert_eq!(pending()?["totalCount"], 0);
        assert_eq!(replay(), Err(MISSING));
        assert_eq!(resolve(9), Err(MISSING));
        binding.active.store(true, Ordering::Release);
        assert_eq!(replay(), Err(MISSING));
        assert_eq!(resolve(9), Err(MISSING));
        assert_eq!(pending()?["totalCount"], 60);
        let retired = host.bindings.lock().unwrap().remove(binding.key()).unwrap();
        assert_eq!(pending()?["totalCount"], 0);
        host.bindings
            .lock()
            .unwrap()
            .insert(binding.key().into(), retired);
        assert_eq!(pending()?["totalCount"], 60);
        println!(
            "NOTIFICATION_TICKETS {}",
            json!({"sameSpace":payloads.len(),"global":payloads.len(),"aggregate":payloads[36]["count"],"accepted":healthy,"failed":60-healthy,"center":listed["totalCount"],"inactive":0,"unbound":0})
        );
        Ok(())
    })
}
