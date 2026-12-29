use super::*;
use base64::Engine;

const FORMAT: &str = "managed-merge-candidate-v1";
const TTL: Duration = Duration::from_secs(300);
pub(super) struct Candidate {
    path: Staging,
    owner: String,
    length: u64,
    hash: Context,
    completed: Option<Value>,
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().ok_or(INVALID)
}
fn offset(input: &Value) -> Result<u64> {
    if let Some(text) = input["offset"].as_str() {
        return attachment_length(text).ok_or(INVALID);
    }
    input["offset"]
        .as_u64()
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or(INVALID)
}
struct Scope {
    path: PathBuf,
    generation: String,
    grants: Grants,
    owner: String,
    base: String,
}
impl Stores {
    fn merge_scope(&self, principal: &str, input: &Value) -> Result<Scope> {
        self.check()?;
        let b = self.sync_binding()?;
        let epoch = field(&b, "epoch")?;
        require(
            !self.offline && b["revoked"] != true && b["paused"] != true && is_id(epoch),
            DENIED,
        )?;
        self.check_sync_write(epoch)?;
        let file = field(input, "fileId")?;
        let tx = field(input, "transactionId")?;
        require(
            is_id(file) && is_id(tx) && is_id(field(input, "requestId")?),
            INVALID,
        )?;
        let (current,local,bytes):(String,String,Vec<u8>)=self.db[1].query_row(
            "SELECT v.version_id,v.request_id,c.conflicts FROM managed_files f JOIN managed_file_versions v ON v.file_id=f.file_id AND v.revision=f.revision JOIN sync_entity_clock c ON c.entity_id=f.file_id AND c.domain='platform' AND c.type='managed-file' WHERE f.file_id=?",
            [file],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional()?.ok_or(CONFLICT)?;
        if input["action"] == "stage" {
            require(input["baseVersionId"] == current, CONFLICT)?;
        }
        let heads: Vec<Value> = serde_json::from_slice(&bytes)?;
        let fingerprint = format!("sha256:{}", digest(encode(&heads)?));
        require(
            !heads.is_empty()
                && input["conflictFingerprint"] == fingerprint
                && (local == tx || heads.iter().any(|v| v["requestId"] == tx)),
            CONFLICT,
        )?;
        let base = merge_base(&current, &local, &fingerprint)?;
        let owner = digest(encode(&(
            FORMAT,
            &self.g.generation,
            epoch,
            &b["role"],
            &b["accountId"],
            &b["memberGeneration"],
            principal,
            &input["requestId"],
            file,
            tx,
            &base,
        ))?);
        Ok(Scope {
            path: self.path.join("database"),
            generation: self.g.generation.clone(),
            grants: self.attachments.clone(),
            owner,
            base,
        })
    }
}
impl Scope {
    fn take(&self, token: &str, receipt: Option<&Value>) -> Result<Candidate> {
        let mut slots = self.grants.0.lock().unwrap();
        let Some((start, generation, Grant::Merge(active))) = slots.get(token) else {
            return Err(DENIED);
        };
        require(
            start.elapsed() < TTL
                && generation == &self.generation
                && active.owner == self.owner
                && active.completed.as_ref() == receipt,
            DENIED,
        )?;
        let Some((_, _, Grant::Merge(active))) = slots.remove(token) else {
            return Err(DENIED);
        };
        Ok(active)
    }
}
impl Root {
    pub(in crate::workspace) fn stage_merge(
        &self,
        principal: &str,
        input: &Value,
    ) -> Result<Value> {
        require(
            input["action"] == "stage" && input.get("candidate").is_none(),
            INVALID,
        )?;
        let scope = self.inner.lock().unwrap().merge_scope(principal, input)?;
        let start = offset(input)?;
        let finish = input["finish"].as_bool().ok_or(INVALID)?;
        let chunk = field(input, "chunk")?;
        require(chunk.len() <= 16384, INVALID)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(chunk)
            .map_err(|_| INVALID)?;
        require(
            (finish || !bytes.is_empty())
                && !bytes.contains(&0)
                && std::str::from_utf8(&bytes).is_ok(),
            INVALID,
        )?;
        let token = input
            .get("upload")
            .map(|v| v.as_str().ok_or(INVALID))
            .transpose()?
            .unwrap_or_default();
        let mut draft = if token.is_empty() {
            require(start == 0, INVALID)?;
            let path = Staging::new(&scope.path)?;
            File::create_new(path.path.join("body"))?;
            Candidate {
                path,
                owner: scope.owner.clone(),
                length: 0,
                hash: Context::new(&SHA256),
                completed: None,
            }
        } else {
            scope.take(token, None)?
        };
        require(draft.length == start, CONFLICT)?;
        let end = start
            .checked_add(bytes.len() as u64)
            .filter(|n| *n <= i64::MAX as u64)
            .ok_or(INVALID)?;
        let path = draft.path.path.join("body");
        if start == 0 || start >> 24 != end >> 24 {
            backup::check_space(&scope.path, bytes.len() as u64)?;
        }
        let key = file_id(&path)?;
        let mut output = File::options().append(true).open(&path)?;
        require(
            key == identity(&output)? && output.metadata()?.len() == start,
            CHANGED,
        )?;
        output.write_all(&bytes)?;
        draft.length = end;
        draft.hash.update(&bytes);
        let next = id()?;
        let reply = if finish {
            output.sync_all()?;
            require(identity(&output)? == file_id(&path)?, CHANGED)?;
            let seal = json!({"format":FORMAT,"ticket":next,"sha256":hex_digest(draft.hash.clone()),"bytes":end.to_string(),
                "heads":input["conflictFingerprint"],"baseFingerprint":scope.base});
            draft.completed = Some(seal.clone());
            json!({"candidate":seal,"offset":end.to_string()})
        } else {
            json!({"upload":next,"offset":end.to_string()})
        };
        drop(output);
        let mut slots = scope.grants.0.lock().unwrap();
        slots
            .retain(|_, (at, generation, _)| at.elapsed() < TTL && *generation == scope.generation);
        require(slots.len() < 128, Error("busy"))?;
        slots.insert(
            next,
            (Instant::now(), scope.generation, Grant::Merge(draft)),
        );
        Ok(reply)
    }
    pub(in crate::workspace) fn accept_merge(
        &self,
        principal: &str,
        input: &Value,
    ) -> Result<sync::Blob> {
        let scope = self.inner.lock().unwrap().merge_scope(principal, input)?;
        let seal = &input["candidate"];
        let draft = scope.take(field(seal, "ticket")?, Some(seal))?;
        let blob = sync::Blob {
            sha256: hex_digest(draft.hash),
            bytes: sync::Sequence(draft.length as i64),
        };
        let stream = open_file(&draft.path.path.join("body"))?;
        require(stream.metadata()?.len() == draft.length, CHANGED)?;
        self.store_sync_object(&blob, stream)?;
        require(
            self.inner
                .lock()
                .unwrap()
                .merge_scope(principal, input)?
                .owner
                == scope.owner,
            CONFLICT,
        )?;
        Ok(blob)
    }
}
