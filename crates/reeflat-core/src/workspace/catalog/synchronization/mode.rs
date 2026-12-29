use super::*;
const SWITCH: &str = "sync-mode-switch";
const UNSETTLED: Error = Error("sync_switch_unsettled");
fn count(db: &Connection, query: &str) -> Result<i64> {
    Ok(db.query_row(query, [], |r| r.get(0))?)
}
impl Root {
    pub(in crate::workspace) fn lan_enabled(&self) -> Result<bool> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        let enabled: Option<bool> = stores.db[0]
            .query_row(
                "SELECT CASE setting_key WHEN 'bucket-lan' THEN json_extract(value_json,'$.enabled') IS 1 ELSE json_extract(value_json,'$.noAcceleration') IS NOT 1 END FROM app_settings WHERE scope=? AND setting_key IN ('bucket-lan','s3-relay') ORDER BY setting_key LIMIT 1",
                [format!("device:{}", stores.g.device_id)],
                |row| row.get(0),
            )
            .optional()?;
        Ok(enabled.unwrap_or(true))
    }
}
pub(in crate::workspace::catalog) fn legacy_relay(s: &Stores) -> Result<bool> {
    s.check()?;
    if s.publication_configured {
        return Ok(false);
    }
    Ok(s.db[0].prepare_cached(
        "SELECT 1 FROM app_settings WHERE scope=? AND (
            setting_key='s3-relay' AND (coalesce(json_extract(value_json,'$.phase'),'')<>'' OR EXISTS(
                SELECT 1 FROM json_each(value_json) WHERE key NOT IN ('phase','epoch','noAcceleration','paused') AND value IS NOT NULL))
            OR setting_key='sync-mode-switch' AND (json_extract(value_json,'$.target')='s3' OR json_extract(value_json,'$.review.mode')='s3'))",
    )?.exists([format!("device:{}", s.g.device_id)])?)
}
pub(in crate::workspace::catalog) fn empty(s: &Stores) -> Result<bool> {
    s.check()?;
    if s.offline || legacy_relay(s)? {
        return Ok(false);
    }
    for (db, query) in [
        (
            &s.db[0],
            "SELECT count(*) FROM app_settings WHERE setting_key='sync-mode-switch' OR setting_key='sync-v1-binding' AND json_extract(value_json,'$.role') NOT IN ('client','receiver') OR setting_key='bucket-binding' AND json_extract(value_json,'$.phase')='ready'",
        ),
        (
            &s.db[1],
            "SELECT (SELECT count(*) FROM sparse_ids WHERE kind NOT IN ('dataset','collection','field') OR source NOT IN (SELECT source FROM record_collections))+(SELECT count(*) FROM sparse_replica)+(SELECT count(*) FROM sparse_journal)+(SELECT count(*) FROM workspace_panels)+(SELECT count(*) FROM managed_files)+(SELECT count(*) FROM sync_entity_clock)+(SELECT count(*) FROM sync_outbox)+(SELECT count(*) FROM workspaces)+(SELECT count(*) FROM hub_sync_log)+(SELECT count(*) FROM hub_sync_checkpoint WHERE checkpoint_seq>0)+(SELECT count(*) FROM file_objects)",
        ),
        (
            &s.db[3],
            "SELECT (SELECT count(*) FROM sparse_uploads)+(SELECT count(*) FROM sparse_import)+(SELECT count(*) FROM editor_recovery_drafts)+(SELECT count(*) FROM plugin_dialog_drafts)+(SELECT count(*) FROM plugin_data_write_intents)+(SELECT count(*) FROM plugin_file_write_intents)+(SELECT count(*) FROM platform_command_intents)+(SELECT count(*) FROM plugin_file_uploads)+(SELECT count(*) FROM document_stages)",
        ),
    ] {
        if count(db, query)? != 0 {
            return Ok(false);
        }
    }
    for parent in ["files", "plugins", "themes"] {
        for path in entries(&s.path.join(parent))? {
            let m = path.symlink_metadata()?;
            let name = path.file_name().and_then(|v| v.to_str());
            if !(name == Some(".nosync") && m.is_file()
                || parent == "files" && name == Some(".platform") && m.is_dir())
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
fn review(s: &Stores) -> Result<Value> {
    let scope = format!("device:{}", s.g.device_id);
    let mut mode = "none";
    let mut epoch = String::new();
    for (key, target) in [(BINDING, "hub"), (BUCKET, "bucket")] {
        let raw: Option<String> = s.db[0]
            .query_row(
                "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
                [&scope, key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = raw {
            let v: Value = serde_json::from_str(&raw)?;
            if target == "hub" && !v.is_null() || target != "hub" && v["phase"] == "ready" {
                mode = target;
                epoch = string(&v, "epoch").into()
            }
        }
    }
    let mut result = s.sync_counts(&epoch)?;
    result["mode"] = json!(mode);
    result["epoch"] = json!(epoch);
    Ok(result)
}
pub(super) fn settled(r: &Value, seal: bool) -> Result<()> {
    require(
        r["drafts"] == 0
            && r["unknown"] == 0
            && r["conflicts"] == 0
            && r["unprepared"] == 0
            && (seal || r["pending"] == 0),
        UNSETTLED,
    )
}
pub(in crate::workspace::catalog) fn progress(s: &Stores) -> Result<Value> {
    let r = review(s)?;
    let db = &s.db[1];
    let received = count(
        db,
        "SELECT count(*) FROM plugin_metadata WHERE plugin_key='platform' AND setting_key GLOB 'v2tx:*'",
    )?;
    let pending = count(
        db,
        "SELECT count(*) FROM plugin_metadata WHERE plugin_key='platform' AND setting_key GLOB 'v2tx:*' AND json_extract(value,'$.State')='waiting'",
    )?;
    let incoming = count(
        db,
        "SELECT coalesce(sum(latest_seq-visible_seq),0) FROM sync_cursor",
    )?;
    let attention = r["conflicts"]!=0 || s.db[0].prepare_cached("SELECT 1 FROM app_settings WHERE scope=? AND (setting_key='bucket-crossing' OR setting_key IN ('bucket-binding','sync-v1-binding') AND (json_extract(value_json,'$.revoked')=1 OR json_extract(value_json,'$.reason') IS NOT NULL OR json_extract(value_json,'$.spaceChanged')=1))")?.exists([format!("device:{}",s.g.device_id)])?;
    Ok(
        json!({"attention":attention,"protocol":2,"received":received,"pendingMaterialization":pending,"materialized":received-pending,"conflicts":r["conflicts"],"validationFailed":0,"pendingSend":number(&r,"pending")+number(&r,"unknown"),"pendingReceive":incoming,"owners":[]}),
    )
}
pub(super) fn put(db: &Connection, scope: &str, key: &str, v: &Value) -> Result<()> {
    if v.is_null() {
        db.execute(
            "DELETE FROM app_settings WHERE scope=? AND setting_key=?",
            [scope, key],
        )?;
    } else {
        db.execute(
            "INSERT OR REPLACE INTO app_settings VALUES(?,?,?,?)",
            params![scope, key, canonical(v)?, now()],
        )?;
    }
    Ok(())
}
impl Host {
    pub(in crate::workspace::catalog) fn initialize_hub(&self) -> Result<Value> {
        require(self.options.backend != "android", DENIED)?;
        let account = self.sync_access().map_err(|_| DENIED)?;
        let old = self.setting(SWITCH)?;
        let mut plan = match old.as_ref() {
            Some(existing) if existing["stage"] != "" => existing.clone(),
            _ => {
                let review = {
                    let stores = self.root.inner.lock().unwrap();
                    require(!legacy_relay(&stores)?, UNSETTLED)?;
                    review(&stores)?
                };
                require(review["mode"] == "none", CONFLICT)?;
                settled(&review, false)?;
                let mut plan = json!({"id":id()?,"target":"hub","stage":"","review":review,"expires":now()+600});
                if let Some(pin) = self.hosted_pin.get() {
                    plan["serverKey"] = json!(pin);
                }
                self.save(SWITCH, old.as_ref(), &plan)?;
                plan
            }
        };
        require(
            plan["target"] == "hub"
                && plan["review"]["mode"] == "none"
                && plan["serverKey"].as_str() == self.hosted_pin.get().map(String::as_str),
            CONFLICT,
        )?;
        let public = self.root.prepare_sync_identity()?;
        let mut s = self.root.inner.lock().unwrap();
        s.check()?;
        require(!s.offline && account.current(), DENIED)?;
        let scope = format!("device:{}", self.device);
        let epoch = string(&plan, "id").to_owned();
        require(is_id(&epoch), BAD)?;
        require(
            s.db[0]
                .prepare(
                    "SELECT 1 FROM app_settings WHERE scope=? AND setting_key=? AND value_json=?",
                )?
                .exists(params![scope, SWITCH, canonical(&plan)?])?,
            CONFLICT,
        )?;
        let current = review(&s)?;
        require(current["mode"] == "none" && !legacy_relay(&s)?, CONFLICT)?;
        settled(&current, false)?;
        if plan["stage"] == "" {
            require(
                current == plan["review"] && number(&plan, "expires") >= now(),
                CONFLICT,
            )?;
            plan["stage"] = json!("sealed");
            put(&s.db[0], &scope, SWITCH, &plan)?
        }
        if plan["stage"] == "sealed" {
            let db = s.db[1].transaction()?;
            let domain = format!("sealed:{epoch}");
            for (kind, table, fields) in [
                (
                    "hub-checkpoint",
                    "hub_sync_checkpoint",
                    "printf('%d:%s:%s:%s',checkpoint_seq,domain,type,entity_id),body",
                ),
                ("hub-log", "hub_sync_log", "CAST(server_seq AS TEXT),body"),
                (
                    "hub-receipt",
                    "hub_sync_receipts",
                    "writer_id||':'||request_id,json_object('digest',body_sha256,'receipt',json(CAST(result AS TEXT)),'sequence',server_seq)",
                ),
                (
                    "hub-outbox",
                    "sync_outbox",
                    "request_id,json_object('digest',body_sha256,'status',status,'batch',json(CAST(body AS TEXT)),'sequence',server_seq)",
                ),
                (
                    "hub-cursor",
                    "sync_cursor",
                    "epoch,json_object('after',last_applied_seq,'latest',latest_seq,'visible',visible_seq,'floor',floor_seq,'confirmedAt',last_confirmed_at,'hlcMs',hlc_ms,'hlcLogical',hlc_logical)",
                ),
            ] {
                let filter = if table == "hub_sync_checkpoint" {
                    " WHERE checkpoint_seq>0"
                } else {
                    ""
                };
                db.execute(&format!("INSERT OR IGNORE INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) SELECT 0,?,?,{fields} FROM {table}{filter}"),[domain.as_str(),kind])?;
                db.execute(&format!("DELETE FROM {table}{filter}"), [])?;
            }
            db.execute("INSERT OR REPLACE INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES (0,?,'switch','review',?)",params![domain,encode(&plan["review"])?])?;
            db.execute("INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) SELECT 1,domain,type,entity_id,CAST(json_object('domain',domain,'type',type,'entityId',entity_id,'revision',CAST(revision AS TEXT),'deleted',deleted,'fields',json(CAST(fields AS TEXT)),'blobs',json(CAST(blobs AS TEXT))) AS BLOB) FROM sync_entity_clock",[])?;
            let floor = i64::from(count(&db, "SELECT count(*) FROM sync_entity_clock")? > 0);
            db.execute("INSERT INTO sync_cursor(space_id,epoch,visible_seq,latest_seq,floor_seq) VALUES(?,?,?,?,?)",params![self.space,epoch,floor,floor,floor])?;
            db.commit()?;
            plan["stage"] = json!("prepared");
            put(&s.db[0], &scope, SWITCH, &plan)?
        }
        require(plan["stage"] == "prepared" && account.current(), DENIED)?;
        let boundary = local_history::latest(&s.db[1])?;
        let history_scope = s.history_scope();
        let db = s.db[0].transaction()?;
        db.execute(
            "INSERT INTO app_settings VALUES(?,?,?,?)",
            params![history_scope, epoch, boundary.to_string(), now()],
        )?;
        let pin = match self.hosted_pin.get() {
            Some(pin) => pin.clone(),
            None => sync::server_fingerprint(&B64.decode(&public).map_err(|_| BAD)?),
        };
        let binding = json!({"role":"hub","epoch":epoch,"serverKey":pin,"issuer":reeflat_contract::account::ISSUER,"accountId":account.account_id});
        put(
            &db,
            &format!("sync-v1-members:{epoch}"),
            &self.device,
            &json!({"generation":id()?,"publicKey":public,"revoked":false}),
        )?;
        put(&db, &scope, BINDING, &binding)?;
        put(&db, &scope, "sync-mode-generation", &json!(epoch))?;
        put(&db, &scope, SWITCH, &Value::Null)?;
        db.commit()?;
        self.hub_revision.fetch_add(1, Ordering::AcqRel);
        s.refresh_publication()?;
        s.changed();
        drop(s);
        self.root.sync_settings_changed();
        Ok(binding)
    }
}
