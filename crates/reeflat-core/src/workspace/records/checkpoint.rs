use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct SparseCheckpoint {
    #[serde(rename = "ExportSHA256")]
    pub export_sha256: String,
    pub hello: Hello,
    pub entries: Option<Vec<Envelope>>,
    pub watermark: usize,
    pub proof: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct SparsePack {
    pub hub: String,
    pub binding: String,
    pub base: String,
    pub checkpoint: SparseCheckpoint,
    pub signature: Option<String>,
}
pub struct SparseSeal {
    pub members: Map<Member>,
    pub cut: SparsePack,
}
#[derive(Clone)]
pub(super) struct Generation {
    pub(super) members: Map<Member>,
    pub(super) hello: Hello,
    pub(super) ids: Keys,
}
pub(super) fn export_hash(db: &Connection) -> Result<String> {
    struct ExportDigest(Sha256);
    impl Write for ExportDigest {
        fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
            self.0.update(part);
            Ok(part.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut sink = ExportDigest(Sha256::new());
    Root::emit_sparse(db, &mut sink, None)?;
    Ok(sink
        .0
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
impl SparsePack {
    pub fn signing_bytes(&self) -> Result<Vec<u8>> {
        let mut header = self.clone();
        let entries = header.checkpoint.entries.take().unwrap_or_default();
        header.signature = None;
        let mut hash = Sha256::new();
        hash.update(encode(&header)?);
        hash.update(b"\n");
        for (sequence, entry) in entries.iter().enumerate() {
            let bytes = encode(entry)?;
            require(bytes.len() <= 5 << 20, LARGE)?;
            #[derive(Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Part<'a> {
                cut: &'a str,
                sequence: usize,
                length: usize,
                #[serde(rename = "SHA256")]
                sha256: String,
            }
            hash.update(encode(&Part {
                cut: &self.checkpoint.proof,
                sequence,
                length: bytes.len(),
                sha256: digest(bytes),
            })?);
            hash.update(b"\n")
        }
        let mut proof = b"reeflat/sparse-records@1/checkpoint/segments\n".to_vec();
        proof.extend(hash.finalize());
        Ok(proof)
    }
}
impl Replica<'_> {
    pub(super) fn member_for(&self, t: &Transaction) -> Result<&Member> {
        let members = if t.authorization == self.hello.authorization {
            &self.members
        } else {
            &self.history.get(&t.authorization).ok_or(ACCESS)?.members
        };
        members.get(&t.author).ok_or(ACCESS)
    }
    fn verify_pack(&self, pack: &SparsePack) -> Result<()> {
        let member = self.members.get(&pack.hub).ok_or(SIGNATURE)?;
        require(
            member.hub
                && pack.binding == self.binding
                && encode(&self.hello)? == encode(&pack.checkpoint.hello)?,
            SIGNATURE,
        )?;
        let raw = STANDARD
            .decode(pack.signature.as_ref().ok_or(SIGNATURE)?)
            .map_err(|_| SIGNATURE)?;
        member
            .key
            .verify_strict(
                &pack.signing_bytes()?,
                &Signature::from_slice(&raw).map_err(|_| SIGNATURE)?,
            )
            .map_err(|_| SIGNATURE)
    }
    pub fn pack(
        &self,
        hub: &str,
        key: &SigningKey,
        base: Option<&SparsePack>,
    ) -> Result<SparsePack> {
        let s = self.root.inner.lock().unwrap();
        s.check()?;
        let db = s.db[1].unchecked_transaction()?;
        let (outcome, history) = self.load(&db)?;
        let (events, waiting) = self.graph(history)?;
        require(
            waiting.is_empty() && events.len() == outcome.watermark,
            PARENT,
        )?;
        let mut prior = String::new();
        let mut included = Keys::new();
        if let Some(cut) = base {
            self.verify_pack(cut)?;
            let entries = cut.checkpoint.entries.as_deref().unwrap_or_default();
            require(
                cut.base.is_empty() && entries.len() == cut.checkpoint.watermark,
                PARENT,
            )?;
            prior = cut.checkpoint.proof.clone();
            for e in entries {
                require(included.insert(hash(e)?), REUSE)?
            }
        }
        let mut entries = vec![];
        for event in events {
            if !included.remove(&hash(&event.envelope)?) {
                entries.push(event.envelope)
            }
        }
        require(included.is_empty(), PARENT)?;
        let checkpoint = SparseCheckpoint {
            export_sha256: export_hash(&db)?,
            hello: self.hello.clone(),
            entries: (!entries.is_empty() || base.is_some()).then_some(entries),
            watermark: outcome.watermark,
            proof: outcome.proof,
        };
        let mut result = SparsePack {
            hub: hub.into(),
            binding: self.binding.clone(),
            base: prior,
            checkpoint,
            signature: None,
        };
        result.signature = Some(STANDARD.encode(key.sign(&result.signing_bytes()?).to_bytes()));
        self.verify_pack(&result)?;
        require((self.authorize)(&self.hello), ACCESS)?;
        Ok(result)
    }
    pub(super) fn attach_history(&mut self, seals: &[SparseSeal]) -> Result<Option<String>> {
        let mut previous = None;
        for seal in seals {
            let cut = &seal.cut;
            let cp = &cut.checkpoint;
            let auth = &cp.hello.authorization;
            require(
                cp.hello.space == self.hello.space
                    && auth != &self.hello.authorization
                    && !self.history.contains_key(auth)
                    && cut.base.is_empty(),
                ACCESS,
            )?;
            let mut prior =
                self.root
                    .sparse_policy(cp.hello.clone(), seal.members.clone(), |_| true)?;
            prior.history = std::mem::take(&mut self.history);
            if let Some((binding, signature)) = &previous {
                prior.binding = hash(&(&prior.binding, binding, signature))?;
            }
            prior.verify_pack(cut)?;
            let mut included = Keys::new();
            let mut ids = Keys::new();
            for entry in cp.entries.iter().flatten() {
                let id = prior.verify(entry)?;
                require(included.insert(id.clone()), REUSE)?;
                if entry.transaction.authorization == *auth {
                    ids.insert(id);
                }
            }
            require(
                included.len() == cp.watermark
                    && prior.history.values().all(|p| p.ids.is_subset(&included)),
                PARENT,
            )?;
            previous = Some((prior.binding, cut.signature.clone().ok_or(SIGNATURE)?));
            self.history = prior.history;
            self.history.insert(
                auth.clone(),
                Generation {
                    members: prior.members,
                    hello: prior.hello,
                    ids,
                },
            );
        }
        if let Some((binding, signature)) = previous {
            self.binding = hash(&(&self.binding, &binding, signature))?;
            return Ok(Some(binding));
        }
        Ok(None)
    }
    pub(super) fn advance(&self, s: &Stores, seal: &SparseSeal) -> Result<()> {
        let cp = &seal.cut.checkpoint;
        let (events, waiting) = self.graph(cp.entries.clone().unwrap_or_default())?;
        require(waiting.is_empty() && events.len() == cp.watermark, PARENT)?;
        let db = s.db[1].unchecked_transaction()?;
        for pair in db
            .prepare("SELECT id,envelope FROM sparse_journal")?
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        {
            let (id, original) = pair?;
            if !self.history.values().any(|g| g.ids.contains(&id)) {
                db.execute(
                    "INSERT INTO plugin_metadata VALUES('platform',?,?)",
                    params![format!("sparse-review:{id}"), original],
                )?;
            }
        }
        for manifest in events
            .iter()
            .flat_map(|e| &e.envelope.transaction.operations)
            .filter_map(|op| op.manifest.as_ref())
        {
            require(
                recovery::hash_file(
                    &s.path
                        .join("files/.platform/attachments")
                        .join(&manifest.sha256),
                )? == (manifest.bytes as u64, manifest.sha256.clone()),
                BAD,
            )?
        }
        let (proof, _) = project(&db, &events)?;

        require(cp.proof == if events.is_empty() { "" } else { &proof }, REV)?;
        db.execute("DELETE FROM sparse_journal", [])?;
        for event in &events {
            db.execute(
                "INSERT INTO sparse_journal VALUES(?,?,?,0,?)",
                params![
                    event.id,
                    event.envelope.transaction.request,
                    body(&event.envelope)?,
                    event.blocked
                ],
            )?;
        }
        require(export_hash(&db)? == cp.export_sha256, REV)?;
        require(
            db.execute(
                "UPDATE sparse_replica SET binding=?,watermark=?,proof=? WHERE binding=?",
                params![self.binding, events.len(), cp.proof, seal.cut.binding],
            )? == 1,
            REV,
        )?;
        require((self.authorize)(&self.hello), ACCESS)?;
        db.commit()?;
        Ok(())
    }
}
impl Root {
    pub fn pending_sparse_review(&self) -> Result<Vec<Envelope>> {
        let s = self.inner.lock().unwrap();
        s.check()?;
        let mut stmt=s.db[1].prepare("SELECT value FROM plugin_metadata WHERE plugin_key='platform' AND setting_key GLOB 'sparse-review:*' ORDER BY setting_key")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .map(|v| Envelope::decode(v?.as_bytes()))
            .collect()
    }
}
impl Replica<'_> {
    pub fn import_sparse(
        &self,
        stage: &Root,
        cut: &SparsePack,
        tail: &SparsePack,
    ) -> Result<Outcome> {
        require(!std::ptr::eq(stage, self.root), INVALID_FACT)?;
        self.verify_pack(cut)?;
        self.verify_pack(tail)?;
        let first = &cut.checkpoint;
        let end = &tail.checkpoint;
        require(
            cut.base.is_empty()
                && tail.base == first.proof
                && first.watermark == first.entries.as_deref().unwrap_or_default().len()
                && first
                    .watermark
                    .checked_add(end.entries.as_deref().unwrap_or_default().len())
                    == Some(end.watermark),
            PARENT,
        )?;
        let (basis, origin, target) = {
            let s = self.root.inner.lock().unwrap();
            s.check()?;
            let (basis, rows) = self.load(&s.db[1])?;
            require(rows.len() == basis.watermark, PARENT)?;
            (
                basis.proof,
                s.path.join("files/.platform/attachments"),
                s.g.space_id.clone(),
            )
        };
        let isolated = Replica {
            root: stage,
            hello: self.hello.clone(),
            members: self.members.clone(),
            binding: self.binding.clone(),
            history: self.history.clone(),
            authorize: Box::new(|h| (self.authorize)(h)),
        };
        {
            let s = stage.inner.lock().unwrap();
            s.check()?;
            let db = &s.db[1];
            require(
                !s.offline
                    && !db
                        .prepare(
                            "SELECT 1 FROM sparse_journal UNION ALL SELECT 1 FROM sparse_replica",
                        )?
                        .exists([])?,
                REV,
            )?;
            require(db.execute("INSERT INTO sparse_replica SELECT 1,?,0,'' FROM sparse_clock WHERE NOT EXISTS(SELECT 1 FROM sparse_ids WHERE source NOT IN (SELECT source FROM record_collections))",[&self.binding])?==1,REV)?;
            s.db[3].execute(
                "INSERT INTO sparse_import VALUES(1,?,?,?,?,'building')",
                params![target, basis, first.proof, end.proof],
            )?;
        }
        let mut all = vec![];
        for (cp, phase, previous) in [
            (first, "tail", None),
            (end, "sealed", Some(first.proof.as_str())),
        ] {
            let entries = cp.entries.as_deref().unwrap_or_default();
            for e in entries {
                isolated.verify(e)?;
                for (index, op) in e.transaction.operations.iter().enumerate() {
                    if let Some(m) = &op.manifest {
                        require(valid_digest(&m.sha256), INVALID_FACT)?;
                        isolated.upload(e, index, 0, open_file(&origin.join(&m.sha256))?)?;
                    }
                }
            }

            isolated.accept_checkpoint(entries, previous, Some(cp))?;
            all.extend_from_slice(entries);
            let s = stage.inner.lock().unwrap();
            s.check()?;
            require(s.db[3].execute("UPDATE sparse_import SET phase=? WHERE target=? AND base=? AND cut=? AND endpoint=?",params![phase,target,basis,first.proof,end.proof])?==1,REV)?;
        }
        self.accept_checkpoint(&all, Some(&basis), Some(end))
    }
}
