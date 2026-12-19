use super::*;
impl Host {
    fn difference(&self, op: &str, v: &Value) -> Result<Value> {
        let key = if op == "export" {
            id()?
        } else {
            string(v, "id").into()
        };
        require(is_id(&key), INVALID)?;
        let name = format!("sync-difference:{key}");
        let old = self.setting(&name)?;
        let mut bytes = if let Some(blob) = &old {
            STANDARD.decode(string(blob, "chunk")).map_err(|_| BAD)?
        } else {
            vec![]
        };
        let offset = usize::try_from(number(v, "offset")).map_err(|_| INVALID)?;
        match op {
            "export" => {
                let s = self.root.inner.lock().unwrap();
                s.check()?;
                let mut stmt = s.db[1].prepare(
                    "SELECT body FROM sync_outbox WHERE status<>'terminal' ORDER BY local_order",
                )?;
                for row in stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))? {
                    bytes.extend(row?);
                    bytes.push(b'\n');
                    require(bytes.len() <= 16 << 20, LARGE)?
                }
            }
            "upload" => {
                require(bytes.len() == offset, CONFLICT)?;
                bytes.extend(STANDARD.decode(string(v, "chunk")).map_err(|_| INVALID)?);
                require(bytes.len() <= 16 << 20, LARGE)?
            }
            "read" => {
                require(old.is_some() && offset <= bytes.len(), MISSING)?;
                let end = bytes.len().min(offset + 8192);
                return Ok(
                    json!({"id":key,"offset":offset,"chunk":STANDARD.encode(&bytes[offset..end]),"nextOffset":(end<bytes.len()).then_some(end)}),
                );
            }
            "import" => {
                require(
                    old.is_some()
                        && self.setting("sync-maintenance")?.is_some_and(|p| {
                            p["decisionId"] == v["decisionId"] && p["stage"] == "sealed"
                        }),
                    CONFLICT,
                )?;
                let binding = self.setting(BINDING)?.ok_or(DENIED)?;
                let epoch = string(&binding, "epoch");
                let mut s = self.root.inner.lock().unwrap();
                s.check()?;
                let [core, state, _, _] = &mut s.db;
                let tx = state.transaction()?;
                for line in bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
                    let batch: sync::Batch = serde_json::from_slice(line)?;
                    require(
                        batch.epoch == epoch
                            && !batch.units.is_empty()
                            && line.len() <= sync::MAX_BATCH,
                        INVALID,
                    )?;
                    for unit in &batch.units {
                        let writer = &unit.transaction.writer_id;
                        let raw: String = core.query_row(
                            "SELECT value_json FROM app_settings WHERE scope=? AND setting_key=?",
                            params![format!("sync-v1-members:{epoch}"), writer],
                            |r| r.get(0),
                        )?;
                        let m: Value = serde_json::from_str(&raw)?;
                        require(
                            m["revoked"] == false
                                && m["generation"] == unit.transaction.member_generation,
                            DENIED,
                        )?;
                        unit.verify(
                            &self.space,
                            epoch,
                            &B64.decode(string(&m, "publicKey")).map_err(|_| BAD)?,
                        )?;
                    }
                    tx.execute("INSERT OR IGNORE INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(0,?,'difference',?,?)",params![format!("sealed:{epoch}"),batch.request_id,line])?;
                }
                tx.commit()?;
            }
            _ => return Err(INVALID),
        }
        if op != "import" {
            self.save(
                &name,
                old.as_ref(),
                &json!({"chunk":STANDARD.encode(&bytes)}),
            )?
        }
        Ok(
            json!({"id":key,"deviceId":self.device,"count":bytes.split(|b|*b==b'\n').filter(|l|!l.is_empty()).count(),"hash":digest(bytes)}),
        )
    }
    pub(super) fn maintenance(&self, kind: &str, v: &Value) -> Result<Value> {
        let op = string(v, "action");
        require((kind == "read") == op.is_empty(), INVALID)?;
        if kind == "read" && v.get("id").is_some() {
            return self.difference("read", v);
        }
        let binding = self.setting(BINDING)?.unwrap_or_default();
        let epoch = string(&binding, "epoch");
        let hub = binding["role"] == "hub";
        let key = "sync-maintenance";
        let previous = self.setting(key)?;
        let mut result = previous
            .clone()
            .unwrap_or(json!({"stage":"active","decisionId":"","sealSeq":"0","sealHash":""}));
        let review = self.mode("mode-review", v)?;
        if kind == "change" {
            require(!binding.is_null() && (hub || op == "export"), DENIED)?;
            match op {
                "export" | "import" | "upload" => return self.difference(op, v),
                "seal" => {
                    require(
                        result["stage"] == "active" && review["unknown"] == 0,
                        CONFLICT,
                    )?;
                    let seq = Sequence(self.root.watermark(epoch)?.0);
                    result = json!({"stage":"sealed","decisionId":id()?,"sealSeq":seq,"sealHash":digest(encode(&(epoch,seq,&review))?)})
                }
                "retire" | "activate" => {
                    require(
                        result["decisionId"] == v["decisionId"] && result["stage"] == "sealed",
                        CONFLICT,
                    )?;
                    if op == "retire" {
                        self.members("devices.revoke", v, &binding)?;
                    } else {
                        require(
                            review["pending"] == 0
                                && review["unknown"] == 0
                                && review["conflicts"] == 0
                                && review["drafts"] == 0,
                            CONFLICT,
                        )?;
                        result["stage"] = json!("active")
                    }
                }
                _ => return Err(INVALID),
            }
            self.save(key, previous.as_ref(), &result)?
        }
        for key in ["pending", "unknown", "conflicts", "drafts"] {
            result[key] = review[key].clone()
        }
        result["members"] = if hub {
            self.members("devices.members", v, &binding)?
        } else {
            json!([])
        };
        result["imports"] = json!([]);
        result["protocol"] = json!(1);
        result["epoch"] = json!(epoch);
        result["role"] = json!(binding["role"].as_str().unwrap_or("none"));
        result["canManage"] = json!(hub);
        Ok(result)
    }
    pub(super) fn conflicts(&self, kind: &str, v: &Value) -> Result<Value> {
        require(v["surfaceId"].is_null(), DENIED)?;
        if kind == "list" {
            return self.root.file_conflicts(&v["target"]);
        }
        if kind == "version" {
            use std::io::{Seek, SeekFrom};
            let list = self.root.file_conflicts(&Value::Null)?;
            let file = array(&list, "items")
                .iter()
                .find(|i| i["fingerprint"] == v["fingerprint"])
                .ok_or(CONFLICT)?;
            let choice = json!({"fileId":file["fileId"],"conflictFingerprint":v["fingerprint"],"transactionId":v["transactionId"]});
            let blob = self.root.file_choice(&choice)?;
            let offset = u64::try_from(number(v, "offset")).map_err(|_| INVALID)?;
            require(offset <= blob.bytes.0 as u64, INVALID)?;
            let mut stream = self.root.sync_object(&blob)?;
            stream.seek(SeekFrom::Start(offset))?;
            let mut piece = vec![];
            stream.take(65536).read_to_end(&mut piece)?;
            let end = offset + piece.len() as u64;
            return Ok(
                json!({"contentBase64":STANDARD.encode(piece),"offset":offset,"size":blob.bytes.0,"fileId":file["fileId"],"nextOffset":(end<blob.bytes.0 as u64).then_some(end)}),
            );
        }
        let request = string(v, "requestId");
        require(
            is_id(request) && is_id(string(v, "fileId")) && is_id(string(v, "transactionId")),
            CONFLICT,
        )?;
        let mut selected = json!({"fileId":v["fileId"],"transactionId":v["transactionId"],"conflictFingerprint":v["conflictFingerprint"]});
        let replacement = if let Some(raw) = v["sourceBase64"].as_str() {
            require(raw.len() <= ((4usize << 20).div_ceil(3)) * 4, LARGE)?;
            let bytes = STANDARD.decode(raw).map_err(|_| INVALID)?;
            require(
                (1..=4 << 20).contains(&bytes.len())
                    && !bytes.contains(&0)
                    && std::str::from_utf8(&bytes).is_ok(),
                INVALID,
            )?;
            let blob = sync::Blob {
                sha256: digest(&bytes),
                bytes: Sequence(bytes.len() as i64),
            };
            selected["blob"] = json!(blob);
            Some((blob, bytes))
        } else {
            None
        };
        let result = |status: &str, selection: Value| json!({"status":status,"requestId":request,"selection":selection,"published":status=="confirmed"});
        let Some(binding) = self.setting(BINDING)? else {
            return Ok(result("unknown", Value::Null));
        };
        let epoch = string(&binding, "epoch");
        {
            let s = self.root.inner.lock().unwrap();
            s.check()?;
            let db = &s.db[1];
            let existing = db
                .query_row(
                    "SELECT body,server_seq FROM sync_outbox WHERE request_id=? AND epoch=?",
                    params![request, epoch],
                    |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<i64>>(1)?)),
                )
                .optional()?;
            if let Some((raw, seq)) = existing {
                let batch: sync::Batch = serde_json::from_slice(&raw)?;
                let choice = batch
                    .units
                    .first()
                    .and_then(|u| u.file_resolution.clone())
                    .ok_or(CONFLICT)?;
                require(
                    ["fileId", "transactionId", "conflictFingerprint"]
                        .iter()
                        .all(|k| choice[k] == selected[k])
                        && (kind == "outcome" || selected == choice),
                    CONFLICT,
                )?;
                let published=seq.is_some_and(|n|db.query_row("SELECT EXISTS(SELECT 1 FROM hub_sync_log WHERE server_seq=? AND request_id=? AND published=1)",params![n,request],|r|r.get::<_,bool>(0)).unwrap_or(false));
                return Ok(result(
                    if published { "confirmed" } else { "unknown" },
                    choice,
                ));
            }
        }
        if kind == "outcome" {
            return Ok(result("not-found", Value::Null));
        }
        let generation = self
            .root
            .member_generation(epoch)?
            .or_else(|| binding["memberGeneration"].as_str().map(str::to_owned))
            .ok_or(DENIED)?;
        if let Some((blob, bytes)) = replacement {
            self.root.store_sync_object(&blob, &bytes[..])?
        }
        self.root
            .queue_choice(epoch, &generation, request, selected.clone())?;
        Ok(result("unknown", selected))
    }
}
