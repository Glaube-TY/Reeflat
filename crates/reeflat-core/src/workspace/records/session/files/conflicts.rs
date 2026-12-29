use super::*;
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Selection<'a> {
    conflict_fingerprint: &'a str,
    file_id: &'a str,
    transaction_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    blob: Option<Blob>,
}
#[derive(Serialize, Deserialize)]
struct Blob {
    sha256: String,
    bytes: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Unit<'a> {
    kind: &'static str,
    rule: &'static str,
    changes: Option<()>,
    file_resolution: Selection<'a>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Batch<'a> {
    epoch: &'a str,
    request_id: &'a str,
    units: [Unit<'a>; 1],
}
struct Branches {
    proof: String,
    versions: Vec<Value>,
    base: Option<Control>,
    remote: Map<String>,
}
impl Session<'_> {
    pub(super) fn has_conflict(&self, s: &Stores, file: &str) -> Result<bool> {
        Ok(s.db[1]
            .prepare_cached("SELECT 1 FROM file_conflicts WHERE file_id=?")?
            .exists([file])?)
    }
    pub(super) fn conflict_fingerprint(&self, s: &Stores, c: &Control) -> Result<String> {
        Ok(self.branches(s, c)?.proof)
    }
    fn branches(&self, s: &Stores, c: &Control) -> Result<Branches> {
        let db = &s.db[1];
        let (raw,revision):(Vec<u8>,i64)=db.query_row("SELECT conflicts,revision FROM sync_entity_clock WHERE domain='platform' AND type='managed-file' AND entity_id=?",[&c.file],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or(CONFLICT)?;
        let conflicts: Vec<Value> = serde_json::from_slice(&raw)?;
        require(!conflicts.is_empty(), CONFLICT)?;
        let mut versions = vec![
            json!({"transactionId":c.request,"versionId":c.version,"deviceId":s.g.device_id,"local":true,"revision":c.revision(),"size":c.size,"deleted":c.content_deleted}),
        ];
        let mut base = None;
        let mut remote = Map::new();
        for branch in conflicts {
            let uuid = string(&branch, "requestId");
            require(is_id(uuid), BAD)?;
            let incoming = &branch["incoming"];
            let text = &incoming["body"]["value"];
            if base.is_none()
                && let Some(hash) = text["baseSha256"].as_str()
                && valid_digest(hash)
            {
                let request:Option<String>=db.query_row("SELECT v.request_id FROM managed_file_versions v JOIN file_objects o USING(object_id) WHERE v.file_id=? AND o.content_hash=? AND v.content_deleted=0 ORDER BY v.revision DESC LIMIT 1",params![c.file,hash],|r|r.get(0)).optional()?;
                if let Some(request) = request {
                    base = self.committed(s, &request)?
                }
            }
            if uuid == c.request {
                continue;
            }
            let size = string(text, "bytes").parse::<u64>().unwrap_or_default();
            let deleted = branch["kind"] == "delete_edit"
                && incoming.as_object().is_none_or(|m| m.is_empty());
            versions.push(json!({"transactionId":uuid,"versionId":uuid,"deviceId":"","local":false,"revision":revision,"size":size,"deleted":deleted}));
            if !deleted {
                remote.insert(uuid.into(), string(text, "sha256").into());
            }
        }
        Ok(Branches {
            proof: format!("sha256:{}", digest(raw)),
            versions,
            base,
            remote,
        })
    }
    pub(in crate::workspace::records::session) fn merge_candidate(
        &self,
        v: &mut Value,
    ) -> Result<Option<Value>> {
        let staging = v["action"] == "stage";
        require(
            staging
                || [
                    "action",
                    "baseVersionId",
                    "chunk",
                    "offset",
                    "finish",
                    "upload",
                ]
                .iter()
                .all(|k| v.get(*k).is_none()),
            ARG,
        )?;
        if !staging && v.get("candidate").is_none() {
            return Ok(None);
        }
        self.check(false)?;
        {
            let s = self.root.inner.lock().unwrap();
            let current = self.current_file(&s, string(v, "fileId"))?.ok_or(MISS)?;
            require(s.sync_binding()?["role"] == "client", DENY)?;
            if !staging {
                let existing = self.resolution(&s, &current, v, false)?;
                if existing["selection"].is_object() {
                    let proof = &v["candidate"];
                    require(
                        proof["format"] == "managed-merge-candidate-v1"
                            && proof["heads"] == v["conflictFingerprint"]
                            && existing["selection"]["blob"]
                                == json!({"sha256":proof["sha256"],"bytes":proof["bytes"]}),
                        CONFLICT,
                    )?;
                    return Ok(Some(existing));
                }
            }
            require(
                self.branches(&s, &current)?.proof == v["conflictFingerprint"],
                CONFLICT,
            )?;
        }
        let owner = format!("plugin:{}:{}", self.module, self.installation);
        if staging {
            return self.root.stage_merge(&owner, v).map(Some);
        }
        v["blob"] = json!(self.root.accept_merge(&owner, v)?);
        self.check(true)?;
        Ok(None)
    }
    fn resolution(&self, s: &Stores, c: &Control, v: &Value, write: bool) -> Result<Value> {
        let fp = string(v, "conflictFingerprint");
        let transaction = string(v, "transactionId");
        let request = string(v, "requestId");
        require(
            fp.strip_prefix("sha256:").is_some_and(valid_digest),
            CONFLICT,
        )?;
        let mut result =
            json!({"requestId":request,"status":"unknown","selection":null,"published":false});
        let binding:Option<String>=s.db[0].query_row("SELECT value_json FROM app_settings WHERE scope=? AND setting_key='sync-v1-binding'",[format!("device:{}",s.g.device_id)],|r|r.get(0)).optional()?;
        let Some(raw) = binding.filter(|_| !s.offline) else {
            require(!write, DENY)?;
            return Ok(result);
        };
        let binding: Value = serde_json::from_str(&raw)?;
        let epoch = string(&binding, "epoch");
        let db = &s.db[1];
        let pending: Option<(Vec<u8>, String, Option<i64>)> = db
            .query_row(
                "SELECT body,status,server_seq FROM sync_outbox WHERE request_id=? AND epoch=?",
                params![request, epoch],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((raw, status, seq)) = pending {
            let batch: Value = serde_json::from_slice(&raw)?;
            let selected = &batch["units"][0]["fileResolution"];
            require(
                selected["fileId"] == c.file
                    && selected["transactionId"] == transaction
                    && selected["conflictFingerprint"] == fp,
                CONFLICT,
            )?;
            if write {
                require(
                    status != "blocked" && selected["blob"] == v["blob"],
                    CONFLICT,
                )?;
            }
            result["selection"] = selected.clone();
            if status=="blocked"{result["status"]=json!("rejected")}else if let Some(n)=seq&&db.prepare("SELECT 1 FROM sync_cursor WHERE space_id=? AND epoch=? AND last_applied_seq>=?")?.exists(params![s.g.space_id,epoch,n])?{
 result["status"]=json!("confirmed");result["published"]=json!(true)
 }
            return Ok(result);
        }
        if !write {
            result["status"] = json!("not-found");
            return Ok(result);
        }
        s.check_sync_write(epoch)?;
        require(
            binding["paused"] != true && binding["revoked"] != true,
            DENY,
        )?;
        require(binding["role"] != "hub", UNAVAILABLE)?;
        let branches = self.branches(s, c)?;
        require(
            fp == branches.proof
                && branches
                    .versions
                    .iter()
                    .any(|b| b["transactionId"] == transaction),
            CONFLICT,
        )?;
        if v.get("candidate").is_some() {
            require(
                v["candidate"]["baseFingerprint"]
                    == crate::workspace::attachments::merge_base(&c.version, &c.request, fp)?,
                CONFLICT,
            )?;
        }
        let blob = v
            .get("blob")
            .cloned()
            .map(serde_json::from_value::<Blob>)
            .transpose()?;
        let selection = Selection {
            conflict_fingerprint: fp,
            file_id: &c.file,
            transaction_id: transaction,
            blob,
        };
        result["selection"] = serde_json::to_value(&selection)?;
        let raw = encode(&Batch {
            epoch,
            request_id: request,
            units: [Unit {
                kind: "transaction",
                rule: "file-resolution",
                changes: None,
                file_resolution: selection,
            }],
        })?;
        self.check(true)?;
        db.execute("INSERT INTO sync_outbox(request_id,epoch,body,body_sha256,status) VALUES(?,?,?,?,'queued')",params![request,epoch,raw,digest(&raw)])?;
        Ok(result)
    }
    pub(super) fn conflicts(&self, s: &Stores, op: &str, v: &Value) -> Result<Value> {
        self.check(false)?;
        if op == "files.conflicts.list" {
            let limit = v["limit"].as_u64().unwrap_or(5) as usize;
            require(limit <= 5, ARG)?;
            let mut items = vec![];
            for file in ids(
                &s.db[1],
                "SELECT f.file_id FROM file_conflicts c JOIN managed_files f USING(file_id) WHERE f.module_key=? ORDER BY c.file_id",
                [&self.module],
            )? {
                let c = self.current_file(s, &file)?.ok_or(BAD)?;
                let b = self.branches(s, &c)?;
                items.push(json!({"fingerprint":b.proof,"fileId":file,"name":c.relative_path.rsplit('/').next().unwrap_or_default().chars().take(160).collect::<String>(),"versionCount":b.versions.len(),"base":b.base.map(|a|json!({"versionId":a.version,"revision":a.revision()}))}))
            }
            return index::page(items, v, &self.file_state(s)?, limit);
        }
        let c = self.current_file(s, string(v, "fileId"))?.ok_or(MISS)?;
        if matches!(op, "files.conflicts.outcome" | "files.conflicts.resolve") {
            return self.resolution(s, &c, v, op.ends_with("resolve"));
        }
        let b = self.branches(s, &c)?;
        require(v["fingerprint"] == b.proof, CONFLICT)?;
        if op == "files.conflicts.versions" {
            let limit = v["limit"].as_u64().unwrap_or(8) as usize;
            require(limit <= 8, ARG)?;
            return index::page(b.versions, v, &b.proof, limit);
        }
        let (c, remote) = self.conflict_source(s, v, c, b)?;
        let snapshot = if let Some(path) = remote {
            c.snapshot(self, file_cache::Source::Remote, || {
                let bytes = match database::payload(&s.db[1], &c.object)? {
                    Some(bytes) => bytes,
                    None => read(&path, c.size)?,
                };
                c.verify_content(bytes, c.size, EXTERNAL)
            })?
        } else {
            c.published(self, s)?
        };
        let mut info = c.metadata();
        chunk(&mut info, snapshot.bytes(), snapshot.text(), v, true, false)?;
        Ok(info)
    }
    pub(super) fn display_selection(&self, s: &Stores, c: &Control) -> Result<Value> {
        let branches = self.branches(s, c)?;
        if branches.base.is_some() {
            return Ok(json!({"fileId":c.file,"fingerprint":branches.proof,"base":true}));
        }
        let choice = branches
            .versions
            .iter()
            .find(|row| row["deleted"] == false)
            .ok_or(CONFLICT)?;
        Ok(
            json!({"fileId":c.file,"fingerprint":branches.proof,"transactionId":choice["transactionId"]}),
        )
    }
    pub(super) fn conflict_target(
        &self,
        s: &Stores,
        v: &Value,
    ) -> Result<(Control, Option<PathBuf>)> {
        let c = self.current_file(s, string(v, "fileId"))?.ok_or(MISS)?;
        let b = self.branches(s, &c)?;
        require(v["fingerprint"] == b.proof, CONFLICT)?;
        self.conflict_source(s, v, c, b)
    }
    fn conflict_source(
        &self,
        s: &Stores,
        v: &Value,
        mut c: Control,
        b: Branches,
    ) -> Result<(Control, Option<PathBuf>)> {
        let tx = string(v, "transactionId");
        require((v["base"] == true) == tx.is_empty(), ARG)?;
        if tx.is_empty() {
            return Ok((b.base.ok_or(MISS)?, None));
        }
        if tx == c.request {
            return Ok((c, None));
        }
        let hash = b.remote.get(tx).filter(|h| valid_digest(h)).ok_or(MISS)?;
        let row = b
            .versions
            .iter()
            .find(|v| v["transactionId"] == tx)
            .ok_or(MISS)?;
        let length = number(row, "size");
        require(length >= 0, ARG)?;
        c.version = tx.into();
        c.request = tx.into();
        c.content_hash = hash.clone();
        c.size = length as u64;
        c.content_deleted = false;
        c.expected_revision = number(row, "revision") - 1;

        let object:Option<(String,String)>=s.db[1].query_row("SELECT o.object_id,o.relative_path FROM (SELECT object_id FROM managed_file_versions WHERE file_id=?1 UNION ALL SELECT object_id FROM managed_file_branches WHERE file_id=?1) v JOIN file_objects o USING(object_id) WHERE o.content_hash=?2 AND o.size=?3 LIMIT 1",params![c.file,hash,length],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let path = if let Some((object, relative)) = object {
            c.object = object;
            require(relative == c.relative_object(), BAD)?;
            s.path.join("files").join(relative)
        } else {
            c.object = tx.into();
            s.path.join("files/.platform/sync-blobs/durable").join(hash)
        };
        Ok((c, Some(path)))
    }
}
