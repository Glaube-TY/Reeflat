use super::*;
pub(super) const RETIRED: Error = Error("device_retired");
pub(super) const PENDING: Error = Error("sync_switch_pending");
pub(super) const UNSETTLED: Error = Error("sync_switch_unsettled");

fn position_hash(db: &Connection, space: &str, epoch: &str, seq: i64) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(format!(
        "reeflat-workspace-sync:2:seal\n{space}\n{epoch}\n{seq}\n"
    ));
    let mut stmt=db.prepare("SELECT domain,type,entity_id,revision,deleted,tombstone_stamp,fields,opaque,blobs,conflicts FROM sync_entity_clock ORDER BY domain,type,entity_id")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        hash.update(format!(
            "{}:{}:{}:{}:{}\n",
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, i64>(4)?
        ));
        for i in 5..10 {
            let part = match row.get_ref(i)? {
                rusqlite::types::ValueRef::Null => &[][..],
                rusqlite::types::ValueRef::Text(b) | rusqlite::types::ValueRef::Blob(b) => {
                    match b {
                        b"null" | b"[]" | b"{}" => &[],
                        _ => b,
                    }
                }
                _ => return Err(BAD),
            };
            hash.update(format!("{}:", part.len()));
            hash.update(part);
        }
    }
    Ok(hex(&hash.finalize()))
}
fn clean(v: &Value) -> bool {
    v["pending"] == v["unprepared"] && v["unknown"] == 0 && v["conflicts"] == 0
}
fn ready(d: &Value) -> bool {
    d["members"].as_array().is_some_and(|members| {
        members
            .iter()
            .all(|m| matches!(text(m, "state"), "confirmed" | "retired"))
    })
}
fn seal_fields(d: &Value) -> Value {
    json!({"stage":d["stage"],"decisionId":d["decisionId"],"sealSeq":d["sealSeq"],"sealHash":d["sealHash"],"memberGeneration":d["memberGeneration"]})
}
fn valid_seal(v: &Value) -> bool {
    is_id(text(v, "decisionId"))
        && hash_valid(text(v, "sealHash"))
        && serde_json::from_value::<Sequence>(v["sealSeq"].clone()).is_ok_and(|n| n.0 >= 0)
}
pub(super) fn decision(db: &Connection, epoch: &str, role: &str) -> Result<Value> {
    require(is_id(epoch) && matches!(role, "hub" | "client"), BAD)?;
    if let Some(d) = graph_value(db, &format!("sync-maintenance:{epoch}"))? {
        require(
            d["protocol"] == 2
                && d["role"] == role
                && d["epoch"] == epoch
                && valid_seal(&d)
                && matches!(text(&d, "stage"), "active" | "sealed" | "retired")
                && d["members"].is_array()
                && d["imports"].is_array(),
            BAD,
        )?;
        return Ok(d);
    }
    Ok(
        json!({"role":role,"epoch":epoch,"protocol":2,"stage":"pending","sealSeq":"0","sealHash":"","decisionId":"","memberGeneration":"","members":[],"imports":[]}),
    )
}
impl Stores {
    pub(in crate::workspace) fn sync_binding(&self) -> Result<Value> {
        let raw:Option<String>=self.db[0].query_row("SELECT value_json FROM app_settings WHERE scope=? AND setting_key='sync-v1-binding'",[format!("device:{}",self.g.device_id)],|r|r.get(0)).optional()?;
        Ok(serde_json::from_str(raw.as_deref().unwrap_or("null"))?)
    }
    pub(in crate::workspace) fn sync_counts(&self, epoch: &str) -> Result<Value> {
        let (drafts,unknown):(i64,i64)=self.db[3].query_row("SELECT (SELECT count(*) FROM editor_recovery_drafts)+(SELECT count(*) FROM plugin_dialog_drafts WHERE phase='waiting'),(SELECT count(*) FROM plugin_data_write_intents WHERE outcome='unknown')+(SELECT count(*) FROM plugin_file_write_intents)+(SELECT count(*) FROM document_stages)+(SELECT count(*) FROM plugin_dialog_drafts WHERE phase IN ('submitting','unknown'))+(SELECT count(*) FROM platform_command_intents)",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let (pending,sent,conflicts):(i64,i64,i64)=self.db[1].query_row("SELECT (SELECT count(*) FROM sync_outbox WHERE epoch=?1 AND status IN ('queued','blocked')),(SELECT count(*) FROM sync_outbox WHERE epoch=?1 AND status='sent')+(SELECT count(*) FROM hub_sync_log WHERE published=0),(SELECT count(*) FROM sync_cursor WHERE epoch=?1 AND (pending_entry IS NOT NULL OR held_entries IS NOT NULL AND CAST(held_entries AS TEXT) NOT IN ('[]','null')))+(SELECT count(*) FROM sync_entity_clock WHERE json_array_length(CAST(conflicts AS TEXT))>0)",[epoch],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let unprepared = self.unprepared_history(epoch)?;
        Ok(
            json!({"drafts":drafts,"pending":pending+unprepared,"unprepared":unprepared,"unknown":unknown+sent,"conflicts":conflicts}),
        )
    }
    pub(in crate::workspace) fn check_sync_write(&self, epoch: &str) -> Result<()> {
        let b = self.sync_binding()?;
        if b.is_null() {
            return Ok(());
        }
        require(b["epoch"] == epoch, CONFLICT)?;
        require(
            decision(&self.db[1], epoch, text(&b, "role"))?["stage"] == "active",
            PENDING,
        )
    }
    pub(super) fn administrator(&self, epoch: &str) -> Result<String> {
        let m = hub::member(&self.db[0], epoch, &self.g.device_id)?.ok_or(DENY)?;
        require(!m.revoked, DENY)?;
        let msg = format!(
            "reeflat-workspace-sync:2:authority\n{}\n{epoch}\n{}",
            self.g.space_id, m.generation
        );
        verify_signature(
            &B64.decode(&m.public_key).map_err(|_| DENY)?,
            msg.as_bytes(),
            &self.sync_key()?.sign(msg.as_bytes()).to_bytes(),
        )?;
        Ok(m.generation)
    }
    pub(super) fn check_peer(&self, epoch: &str, device: &str) -> Result<Value> {
        let b = self.sync_binding()?;
        require(
            b.is_null() || b["role"] == "hub" && b["epoch"] == epoch,
            CONFLICT,
        )?;
        let d = decision(&self.db[1], epoch, "hub")?;
        require(
            !d["members"]
                .as_array()
                .ok_or(BAD)?
                .iter()
                .any(|m| m["deviceId"] == device && m["state"] == "retired"),
            RETIRED,
        )?;
        Ok(d)
    }
    pub(super) fn mutate_decision(
        &self,
        epoch: &str,
        role: &str,
        work: impl FnOnce(&mut Value, &Value) -> Result<()>,
    ) -> Result<Value> {
        self.check()?;
        require(!self.offline, DENY)?;
        let binding = self.sync_binding()?;
        require(
            binding["epoch"] == epoch && binding["role"] == role
                || binding.is_null() && role == "hub",
            CONFLICT,
        )?;
        let tx = self.db[1].unchecked_transaction()?;
        let mut d = decision(&tx, epoch, role)?;
        let old = d.clone();
        work(&mut d, &self.sync_counts(epoch)?)?;
        if old != d {
            require(d["stage"] != "pending" && valid_seal(&d), BAD)?;
            save_graph(&tx, &format!("sync-maintenance:{epoch}"), &d)?;
        }
        tx.commit()?;
        Ok(d)
    }
    pub(super) fn seal(&self, d: &mut Value, counts: &Value, newcomer: &str) -> Result<()> {
        if d["stage"] != "pending" {
            return Ok(());
        }
        require(clean(counts), UNSETTLED)?;
        let epoch = text(d, "epoch").to_owned();
        if !self.sync_binding()?.is_null() {
            self.administrator(&epoch)?;
        }
        let db = &self.db[1];
        let (visible, floor, latest): (i64, i64, i64) = db.query_row(
            "SELECT visible_seq,floor_seq,latest_seq FROM sync_cursor WHERE space_id=? AND epoch=?",
            params![self.g.space_id, epoch],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let count:i64=db.query_row("SELECT count(*) FROM hub_sync_log WHERE server_seq>? AND server_seq<=? AND published=1",[floor,latest],|r|r.get(0))?;
        require(
            visible == latest && floor >= 0 && latest >= floor && latest - floor == count,
            UNSETTLED,
        )?;
        d["decisionId"] = json!(id()?);
        d["sealSeq"] = json!(Sequence(visible));
        d["sealHash"] = json!(position_hash(db, &self.g.space_id, &epoch, visible)?);
        let mut stmt = self.db[0].prepare(
            "SELECT setting_key,value_json FROM app_settings WHERE scope=? ORDER BY setting_key",
        )?;
        let mut rows = stmt.query([format!("sync-v1-members:{epoch}")])?;
        while let Some(r) = rows.next()? {
            let device: String = r.get(0)?;
            let m: Value = serde_json::from_str(&r.get::<_, String>(1)?)?;
            if device != self.g.device_id && device != newcomer && m["revoked"] != true {
                require(is_id(&device) && is_id(text(&m, "generation")), BAD)?;
                d["members"].as_array_mut().ok_or(BAD)?.push(json!({"deviceId":device,"generation":m["generation"],"platform":text(&m,"platform"),"state":"waiting"}));
            }
        }
        d["stage"] = json!(if ready(d) { "active" } else { "sealed" });
        Ok(())
    }
    fn activate(&self, d: &mut Value, counts: &Value) -> Result<()> {
        require(ready(d) && clean(counts), UNSETTLED)?;
        let seq: Sequence = serde_json::from_value(d["sealSeq"].clone())?;
        require(
            d["sealHash"] == position_hash(&self.db[1], &self.g.space_id, text(d, "epoch"), seq.0)?,
            CONFLICT,
        )?;
        d["stage"] = json!("active");
        Ok(())
    }
    pub(in crate::workspace) fn change_maintenance(&self, epoch: &str, v: &Value) -> Result<Value> {
        self.mutate_decision(epoch, "hub", |d, counts| {
            self.administrator(epoch)?;
            if v["action"] == "seal" {
                return self.seal(d, counts, "");
            }
            require(
                d["stage"] == "sealed" && d["decisionId"] == v["decisionId"],
                CONFLICT,
            )?;
            match text(v, "action") {
                "retire" => {
                    require(v["deviceId"] != self.g.device_id, CONFLICT)?;
                    let m = d["members"]
                        .as_array_mut()
                        .ok_or(BAD)?
                        .iter_mut()
                        .find(|m| m["deviceId"] == v["deviceId"] && m["state"] == "waiting")
                        .ok_or(CONFLICT)?;
                    m["state"] = json!("retired");
                    Ok(())
                }
                "activate" => self.activate(d, counts),

                _ => Err(INVALID),
            }
        })
    }
    pub(in crate::workspace) fn maintenance_review(
        &self,
        b: &Value,
        manage: bool,
    ) -> Result<Value> {
        if b.is_null() {
            return Ok(
                json!({"stage":"active","role":"none","epoch":"","protocol":2,"sealSeq":"0","sealHash":"","decisionId":"","members":[],"imports":[],"pending":0,"unknown":0,"conflicts":0,"drafts":0,"canManage":false}),
            );
        }
        let epoch = text(b, "epoch");
        let mut d = decision(&self.db[1], epoch, text(b, "role"))?;
        d.as_object_mut()
            .ok_or(BAD)?
            .extend(self.sync_counts(epoch)?.as_object().ok_or(BAD)?.clone());
        d["canManage"] = json!(manage && self.administrator(epoch).is_ok());
        Ok(d)
    }
    pub(super) fn handshake_seal(
        &self,
        epoch: &str,
        device: &str,
        generation: &str,
        after: Sequence,
        position: &Value,
        admitting: bool,
    ) -> Result<Value> {
        let mut receipt = Value::Null;
        let d=self.mutate_decision(epoch,"hub",|d,counts|{
 self.seal(d,counts,if admitting{device}else{""})?;
 require(text(position,"decisionId").is_empty()||position["decisionId"]==d["decisionId"],Error("epoch_mismatch"))?;
 let matches=position["ready"]==true&&position["decisionId"]==d["decisionId"]&&position["sealHash"]==d["sealHash"]&&position["positionHash"]==d["sealHash"]&&d["sealSeq"]==json!(after);
 let active=d["stage"]=="active";
 if let Some(m)=d["members"].as_array_mut().ok_or(BAD)?.iter_mut().find(|m|m["deviceId"]==device){
 require(m["state"]!="retired",RETIRED)?;
 require(active||m["generation"]==generation,CONFLICT)?;
 if m["state"]=="waiting"&&matches{
 m["state"]=json!("confirmed");m["positionHash"]=position["positionHash"].clone();
 if ready(d)&&clean(counts){self.activate(d,counts)?;}
 }
 }
 let request=text(position,"requestId");
 if !request.is_empty(){
 require(is_id(request)&&hash_valid(text(position,"requestHash")),DENY)?;
 if let Some((old,raw))=self.db[1].query_row("SELECT body_sha256,result FROM hub_sync_receipts WHERE writer_id=? AND request_id=?",[device,request],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?))).optional()?{
 require(position["requestHash"]==old,CONFLICT)?;
 receipt=parse(&raw)?;
 }
 }
 Ok(())
 })?;
        let mut seal = seal_fields(&d);
        seal["memberGeneration"] = json!(generation);
        if !receipt.is_null() {
            seal["receipt"] = receipt
        }
        Ok(seal)
    }
    pub(in crate::workspace) fn missing_history(&self, epoch: &str) -> Result<Vec<Blob>> {
        let mut missing = BTreeMap::new();
        self.check()?;
        let db = &self.db[1];
        let (visible, _, _) = cursor(db, &self.g.space_id, epoch)?;
        require(
            db.prepare("SELECT 1 FROM sync_cursor WHERE epoch=? AND visible_seq=latest_seq")?
                .exists([epoch])?,
            UNSETTLED,
        )?;
        let base = generation::history_base(db, epoch)?;
        generation::visit_history(db, epoch, base, visible, |entry, _| {
            for blob in generation::objects(entry) {
                match verify_object(&self.path, blob) {
                    Ok(()) => (),
                    Err(MISSING) => {
                        missing.insert(blob.sha256.clone(), blob.clone());
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        })?;
        Ok(missing.into_values().collect())
    }
    pub(in crate::workspace) fn verified_cut(&self, epoch: &str) -> Result<String> {
        require(self.missing_history(epoch)?.is_empty(), MISSING)?;
        let db = &self.db[1];
        let (visible, _, _) = cursor(db, &self.g.space_id, epoch)?;
        recovery::references(&self.path, db)?;
        position_hash(db, &self.g.space_id, epoch, visible)
    }
    pub(in crate::workspace) fn restore_sync_role(&self, epoch: &str, role: &str) -> Result<()> {
        require(matches!(role, "hub" | "client"), INVALID)?;
        if let Some(prior) = graph_value(&self.db[1], &format!("sync-maintenance:{epoch}"))? {
            if prior["role"] != role {
                self.change_replica_role(epoch, role)?;
            }
        } else if role == "hub" && hub::member(&self.db[0], epoch, &self.g.device_id)?.is_none() {
            let public = B64.encode(self.sync_key()?.verifying_key().as_bytes());
            self.db[0].execute(
                "INSERT INTO app_settings VALUES(?,?,?,?)",
                params![
                    format!("sync-v1-members:{epoch}"),
                    self.g.device_id,
                    canonical(&json!({"generation":id()?,"publicKey":public,"revoked":false}))?,
                    now()
                ],
            )?;
        }
        if role == "hub" {
            self.administrator(epoch)?;
        }
        Ok(())
    }
    pub(in crate::workspace) fn change_replica_role(
        &self,
        epoch: &str,
        role: &str,
    ) -> Result<String> {
        self.check()?;
        let generation = self.administrator(epoch)?;
        let tx = self.db[1].unchecked_transaction()?;
        let key = format!("sync-maintenance:{epoch}");
        let mut decision = graph_value(&tx, &key)?.ok_or(BAD)?;
        require(
            decision["stage"] == "active" && valid_seal(&decision),
            UNSETTLED,
        )?;
        decision["role"] = json!(role);
        decision["memberGeneration"] = json!(generation);
        save_graph(&tx, &key, &decision)?;
        tx.execute(
            "UPDATE sync_cursor SET last_applied_seq=visible_seq WHERE epoch=?",
            [epoch],
        )?;
        tx.commit()?;
        Ok(generation)
    }
    pub(super) fn position(&self, epoch: &str, after: i64) -> Result<Option<Value>> {
        let b = self.sync_binding()?;
        if b["role"] != "client" || b["epoch"] != epoch {
            return Ok(None);
        }
        let db = &self.db[1];
        let d = decision(db, epoch, "client")?;
        require(d["stage"] != "retired", RETIRED)?;
        let ready = clean(&self.sync_counts(epoch)?);
        let mut p = json!({"ready":ready});
        if d["stage"] != "pending" {
            p["decisionId"] = d["decisionId"].clone();
            p["sealHash"] = d["sealHash"].clone();
        }
        if let Some((request,hash))=db.query_row("SELECT request_id,body_sha256 FROM sync_outbox WHERE epoch=? AND status='sent' ORDER BY local_order LIMIT 1",[epoch],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?{
 p["requestId"]=json!(request);p["requestHash"]=json!(hash);
 }
        if ready && d["stage"] == "sealed" && d["sealSeq"] == json!(Sequence(after)) {
            p["positionHash"] = json!(position_hash(db, &self.g.space_id, epoch, after)?)
        }
        Ok(Some(p))
    }
}
pub(super) fn retirement_details(db: &Connection, epoch: &str) -> Result<Value> {
    Ok(seal_fields(&decision(db, epoch, "hub")?))
}
impl Root {
    #[cfg(test)]
    pub(in crate::workspace) fn accept_seal(
        &self,
        epoch: &str,
        server: &str,
        seal: &Value,
        position: &Value,
        retired: bool,
    ) -> Result<()> {
        self.accept_seal_checked(epoch, server, seal, position, retired, &|| Ok(()))
    }
    pub(in crate::workspace) fn accept_seal_checked(
        &self,
        epoch: &str,
        server: &str,
        seal: &Value,
        position: &Value,
        retired: bool,
        current: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        current()?;
        require(!s.offline, DENIED)?;
        let binding = s.sync_binding()?;
        require(
            binding["serverKey"] == server
                && binding["epoch"] == epoch
                && binding["role"] == "client",
            CONFLICT,
        )?;
        require(
            valid_seal(seal)
                && matches!(text(seal, "stage"), "sealed" | "active")
                && if retired {
                    seal["receipt"].is_null()
                } else {
                    is_id(text(seal, "memberGeneration"))
                },
            BAD,
        )?;
        if !retired {
            s.ensure_history_boundary(epoch)?;
        }
        let receipt = &seal["receipt"];
        if !receipt.is_null() {
            let seq: Sequence = serde_json::from_value(receipt["serverSeq"].clone())?;
            require(
                receipt["requestId"] == position["requestId"]
                    && receipt["results"].as_array().is_some_and(|a| !a.is_empty())
                    && seq.0 > 0,
                INVALID,
            )?;
            require(s.db[1].execute("UPDATE sync_outbox SET status='terminal',server_seq=? WHERE epoch=? AND request_id=? AND body_sha256=? AND status='sent'",params![seq.0,epoch,text(position,"requestId"),text(position,"requestHash")])?==1,CONFLICT)?;
        }
        let d = s.mutate_decision(epoch, "client", |d, counts| {
            require(
                d["stage"] == "pending"
                    || ["decisionId", "sealHash", "sealSeq"]
                        .iter()
                        .all(|k| d[*k] == seal[*k]),
                CONFLICT,
            )?;
            if !retired {
                require(
                    d["stage"] != "retired"
                        && (d["stage"] != "active" || seal["stage"] == "active"),
                    DENY,
                )?;
                if d["stage"] != "active" && seal["stage"] == "active"
                    || !text(d, "memberGeneration").is_empty()
                        && d["memberGeneration"] != seal["memberGeneration"]
                {
                    require(clean(counts), UNSETTLED)?;
                }
                d["memberGeneration"] = seal["memberGeneration"].clone();
            }
            for key in ["stage", "decisionId", "sealHash", "sealSeq"] {
                d[key] = seal[key].clone()
            }
            if retired {
                d["stage"] = json!("retired")
            }
            Ok(())
        })?;
        if !retired && let Some(peers) = seal["peers"].as_array() {
            require(peers.len() <= 128, LIMIT)?;
            let tx = s.db[0].unchecked_transaction()?;
            for peer in peers {
                let device = text(peer, "device");
                let membership = text(peer, "membership");
                let member: hub::Member = serde_json::from_str(membership)?;
                require(
                    is_id(device)
                        && is_id(&member.generation)
                        && B64.decode(&member.public_key).is_ok_and(|k| k.len() == 32),
                    INVALID,
                )?;
                if device == s.g.device_id {
                    require(
                        !member.revoked
                            && member.generation == seal["memberGeneration"]
                            && member.public_key
                                == B64.encode(s.sync_key()?.verifying_key().as_bytes()),
                        DENIED,
                    )?;
                }
                let scope = format!("sync-v1-members:{epoch}");
                tx.execute("INSERT INTO app_settings VALUES(?,?,?,?) ON CONFLICT(scope,setting_key) DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at WHERE value_json<>excluded.value_json",params![scope,device,membership,now()])?;
            }
            tx.commit()?;
        }
        if !retired && binding["memberGeneration"] != d["memberGeneration"] {
            s.db[0].execute("UPDATE app_settings SET value_json=json_set(value_json,'$.memberGeneration',?) WHERE scope=? AND setting_key='sync-v1-binding'",params![text(&d,"memberGeneration"),format!("device:{}",s.g.device_id)])?;
        }
        Ok(())
    }
}
