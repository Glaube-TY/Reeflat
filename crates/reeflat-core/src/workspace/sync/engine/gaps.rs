use super::*;

#[derive(Default)]
pub(super) struct Barrier {
    writes: BTreeSet<String>,
    reads: BTreeSet<String>,
    transactions: BTreeSet<String>,
    pub(super) sealed: bool,
    through: Option<i64>,
    notes_pending: bool,
    paged_pending: bool,
}

fn structural(unit: &Unit) -> bool {
    unit.file_resolution.is_some()
        || unit.changes.iter().any(|change| {
            change.op != "upsert"
                || matches!(
                    change.kind.as_str(),
                    "panel-clear" | "workspace" | "workspace-panel"
                )
                || change
                    .fields
                    .get("deletedAt")
                    .is_some_and(|v| !v.value.is_null())
                || change
                    .fields
                    .get("contentDeleted")
                    .is_some_and(|v| v.value == true || v.value == 1)
        })
}

impl Barrier {
    pub(super) fn from_history(root: &Root, cursor: Option<i64>) -> Result<Self> {
        let mut barrier = Self {
            through: cursor,
            ..Self::default()
        };
        if let Some(after) = cursor {
            let stores = root.inner.lock().unwrap();
            stores.check()?;
            if local_history::latest(&stores.db[1])? > after {
                let base = stores.path.clone();
                let generation = stores.g.clone();
                drop(stores);
                let reader = database::read_state(&base, &generation)?;
                database::verify_generation(&reader, 1, &generation)?;
                barrier.through =
                    Some(barrier.protect_local(&reader, &generation.device_id, after)?);
            }
        }
        Ok(barrier)
    }
    pub(super) fn catch_up(&mut self, stores: &Stores) -> Result<()> {
        if let Some(through) = self.through {
            self.protect_local(&stores.db[1], &stores.g.device_id, through)?;
        }
        Ok(())
    }
    fn protect_local(&mut self, db: &Connection, device: &str, cursor: i64) -> Result<i64> {
        let through = local_history::latest(db)?;
        require(cursor <= through, CONFLICT)?;
        if cursor == through || self.sealed {
            return Ok(through);
        }
        let mut query=db.prepare("SELECT c.owner_domain_key,e.entity_kind,e.result_json FROM local_commits c NOT INDEXED CROSS JOIN local_commit_edits e ON e.commit_seq=c.commit_seq WHERE c.device_id=? AND c.commit_seq>? AND c.commit_seq<=? AND c.finished=1 AND e.entity_kind IN ('record-values','workbench-values','managed-file-version') ORDER BY c.commit_seq,e.edit_seq")?;
        let mut rows = query.query(params![device, cursor, through])?;
        while let Some(row) = rows.next()? {
            let kind = row.get::<_, String>(1)?;
            if kind == "workbench-values" || self.writes.len() + self.reads.len() >= 8192 {
                self.sealed = true;
                break;
            }
            let owner: String = row.get(0)?;
            let record: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
            if kind == "managed-file-version" {
                for (key, field) in [
                    ("managed-file", "file_id"),
                    ("file-object", "object_id"),
                    ("managed-file-version", "version_id"),
                ] {
                    self.writes
                        .insert(format!("platform:{key}/{}", text(&record, field)));
                }
                if !self.notes_pending && owner == "notes" {
                    self.notes_pending=db.prepare_cached("SELECT 1 FROM managed_files WHERE file_id=? AND file_extension='md' AND logical_path NOT LIKE 'attachments/%'")?.exists([text(&record,"file_id")])?;
                }
                continue;
            }
            let command = &record["command"];
            let entity = text(command, "entityId");
            self.writes
                .insert(format!("{owner}:{}/{entity}", text(command, "typeKey")));
            self.writes
                .insert(format!("platform:entity-ownership/{entity}"));
            for (kind, id) in
                serde_json::from_value::<Vec<(String, String)>>(record["references"].clone())?
            {
                self.reads.insert(format!("{owner}:{kind}/{id}"));
            }
        }
        Ok(through)
    }
    pub(super) fn blocked(&self, unit: &Unit) -> bool {
        self.sealed
            || unit
                .changes
                .iter()
                .any(|c| c.fields.contains_key("assetReferencePages"))
                && self
                    .writes
                    .iter()
                    .any(|key| key.starts_with("platform:managed-file/"))
            || self.paged_pending
                && unit.changes.iter().any(|change| {
                    change.domain == "platform"
                        && change.kind == "managed-file"
                        && !change.fields.contains_key("assetReferences")
                })
            || self.notes_pending
                && unit
                    .changes
                    .iter()
                    .any(|change| change.kind == "managed-file")
            || (!self.transactions.is_empty() || !self.writes.is_empty()) && structural(unit)
            || unit.transaction.dependencies.iter().any(|dep| {
                self.transactions.contains(&dep.head)
                    || dep.readers.iter().any(|t| self.transactions.contains(t))
                    || self.writes.contains(&dep.key)
                    || dep.write && self.reads.contains(&dep.key)
            })
    }
    pub(super) fn defer(&mut self, unit: &Unit) {
        self.sealed |= structural(unit);
        self.paged_pending |= unit
            .changes
            .iter()
            .any(|c| c.fields.contains_key("assetReferencePages"));
        self.transactions.insert(unit.transaction.id.clone());
        for dep in &unit.transaction.dependencies {
            if dep.write {
                self.writes.insert(dep.key.clone());
            } else {
                self.reads.insert(dep.key.clone());
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Progress {
    fetched: Sequence,
    count: u64,
    digest: String,
}

fn progress(db: &Connection, space: &str, epoch: &str) -> Result<Option<Progress>> {
    let bytes: Option<Vec<u8>> = db
        .query_row(
            "SELECT pending_entry FROM sync_cursor WHERE space_id=? AND epoch=?",
            params![space, epoch],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    bytes
        .map(|raw| serde_json::from_slice(&raw).map_err(|_| CONFLICT))
        .transpose()
}

fn pending(
    db: &Connection,
    epoch: &str,
    mut visit: impl FnMut(Entry) -> Result<()>,
) -> Result<(u64, String)> {
    let mut statement=db.prepare("SELECT entity_id,body FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type='rx-gap' ORDER BY entity_id")?;
    let mut rows = statement.query([epoch])?;
    let mut sha = Sha256::new();
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let raw: Vec<u8> = row.get(1)?;
        let entry: Entry = serde_json::from_slice(&raw)?;
        require(
            row.get::<_, String>(0)? == format!("{:020}", entry.seq.0),
            INTEGRITY,
        )?;
        sha.update(digest(&raw).as_bytes());
        count += 1;
        visit(entry)?;
    }
    Ok((count, hex(&sha.finalize())))
}

impl Root {
    pub(in crate::workspace) fn replication_pending(&self, epoch: &str) -> Result<bool> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        Ok(stores.db[1].prepare("SELECT 1 FROM sync_outbox WHERE epoch=?1 AND status IN ('queued','sent') UNION ALL SELECT 1 FROM sync_cursor WHERE epoch=?1 AND pending_entry IS NOT NULL LIMIT 1")?.exists([epoch])?)
    }
    pub(in crate::workspace) fn fetch_after(&self, epoch: &str) -> Result<i64> {
        let stores = self.inner.lock().unwrap();
        stores.check()?;
        let db = &stores.db[1];
        let space = &stores.g.space_id;
        let after = cursor(db, space, epoch)?.2;
        Ok(progress(db, space, epoch)?.map_or(after, |p| p.fetched.0))
    }

    pub(in crate::workspace::sync) fn next_gap(&self, epoch: &str) -> Result<Option<Blob>> {
        let (path, g) = {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            (stores.path.clone(), stores.g.clone())
        };
        let reader = database::read_state(&path, &g)?;
        let raw:Option<Vec<u8>>=reader.query_row("SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type='rx-gap' ORDER BY entity_id LIMIT 1",[epoch],|r|r.get(0)).optional()?;
        if let Some(bytes) = raw {
            let entry: Entry = serde_json::from_slice(&bytes)?;
            for blob in generation::objects(&entry) {
                if !present(&object(&path, &blob.sha256)?)? {
                    return Ok(Some(blob.clone()));
                }
                verify_object(&path, blob)?;
            }
            for committed in &entry.units {
                managed::references::preflight(&path, &committed.original)?;
            }
        }
        Ok(None)
    }

    #[cfg(test)]
    pub(in crate::workspace::sync) fn receive_window(
        &self,
        epoch: &str,
        page: &Value,
        authors: &BTreeMap<String, Vec<u8>>,
    ) -> Result<()> {
        self.receive_window_checked(epoch, page, authors, &|| Ok(()))
    }
    pub(in crate::workspace::sync) fn receive_window_checked(
        &self,
        epoch: &str,
        page: &Value,
        authors: &BTreeMap<String, Vec<u8>>,
        current: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        require(
            page["epoch"] == epoch && encode(page)?.len() <= MAX_PULL,
            INVALID,
        )?;
        let entries = page["entries"].as_array().ok_or(INVALID)?;
        let consumed = self.drain_history(epoch)?;
        let mut stores = self.projection_slot();
        stores.check()?;
        let mut barrier = Barrier::default();
        let mut echo_only = false;
        if let Some(after) = consumed
            && local_history::latest(&stores.db[1])? > after
        {
            echo_only = !entries.is_empty()
                && entries
                    .iter()
                    .all(|item| item["writerId"] == stores.g.device_id)
                && progress(&stores.db[1], &stores.g.space_id, epoch)?.is_none();
            if !echo_only {
                let generation = stores.g.clone();
                drop(stores);
                barrier = Barrier::from_history(self, consumed)?;
                stores = self.projection_slot();
                stores.check()?;
                require(stores.g == generation, CONFLICT)?;
                barrier.catch_up(&stores)?;
            }
        }
        require(!stores.offline, DENY)?;
        if stores.baseline_has_local_edits(epoch)? {
            require(
                entries.iter().all(|v| v["writerId"] == stores.g.device_id),
                PENDING,
            )?;
        }
        let path = stores.path.clone();
        let space = stores.g.space_id.clone();
        let tx = stores.db[1].transaction()?;
        let saved = progress(&tx, &space, epoch)?;
        let (mut after, latest, floor) = validate_page(
            &tx,
            &space,
            epoch,
            page,
            saved.as_ref().map(|p| p.fetched.0),
        )?;
        let mut fetched = after;
        let mut events = Vec::new();
        let mut earliest = None;
        let mut accept = |entry: Entry, prior: bool| -> Result<()> {
            let key = decode(
                &entry
                    .units
                    .first()
                    .ok_or(INVALID)?
                    .original
                    .transaction
                    .public_key,
            )?;
            if !prior {
                require(authors.get(&entry.writer_id) == Some(&key), DENY)?;
            }
            let mut blocked = false;
            for committed in &entry.units {
                let unit = &committed.original;
                unit.verify(&space, epoch, &key)?;
                require(unit.transaction.writer_id == entry.writer_id, DENY)?;
                blocked |= barrier.blocked(unit);
            }
            for blob in generation::objects(&entry) {
                if !present(&object(&path, &blob.sha256)?)? {
                    blocked = true;
                }
            }
            let id = format!("{:020}", entry.seq.0);
            if blocked {
                earliest.get_or_insert(entry.seq.0);
                for unit in &entry.units {
                    barrier.defer(&unit.original);
                }
                if !prior {
                    tx.execute("INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(0,?,'rx-gap',?,?)",params![epoch,id,encode(&entry)?])?;
                }
            } else {
                events.extend(
                    replay(&tx, &path, &space, epoch, &entry, &key, echo_only).map_err(
                        |error| {
                            if echo_only && error == PENDING {
                                Error("local_history_pending")
                            } else {
                                error
                            }
                        },
                    )?,
                );
                if prior {
                    require(tx.execute("DELETE FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=? AND type='rx-gap' AND entity_id=?",params![epoch,id])?==1,CONFLICT)?;
                }
            }
            Ok(())
        };
        if let Some(marker) = saved {
            fetched = marker.fetched.0;
            require(fetched > after && fetched <= latest.0, CONFLICT)?;
            if floor.0 > after {
                let held:i64=tx.query_row("SELECT count(*) FROM (SELECT server_seq FROM hub_sync_log WHERE published=1 AND server_seq>?1 AND server_seq<=?2 UNION SELECT CAST(entity_id AS INTEGER) FROM hub_sync_checkpoint WHERE checkpoint_seq=0 AND domain=?3 AND type='rx-gap' AND CAST(entity_id AS INTEGER) BETWEEN ?1+1 AND ?2)",params![after,fetched,epoch],|r|r.get(0))?;
                require(held == fetched - after, INTEGRITY)?;
            }
            let (count, proof) = pending(&tx, epoch, |entry| {
                require(entry.seq.0 > after && entry.seq.0 <= fetched, INTEGRITY)?;
                accept(entry, true)
            })?;
            require(count == marker.count && proof == marker.digest, INTEGRITY)?;
        }
        for raw in entries {
            let entry: Entry = serde_json::from_value(raw.clone())?;
            fetched = fetched.checked_add(1).ok_or(LIMIT)?;
            require(entry.seq.0 == fetched && entry.seq <= latest, MISSING)?;
            accept(entry, false)?;
        }
        let through = earliest.map_or(fetched, |n| n - 1);
        if through > after {
            let count:i64=tx.query_row("SELECT count(*) FROM hub_sync_log WHERE server_seq>? AND server_seq<=? AND published=1",[after,through],|r|r.get(0))?;
            require(count == through - after, INTEGRITY)?;
            after = through;
        }
        let pending = if earliest.is_some() {
            let (count, digest) = pending(&tx, epoch, |_| Ok(()))?;
            Some(encode(&Progress {
                fetched: Sequence(fetched),
                count,
                digest,
            })?)
        } else {
            None
        };
        tx.execute("INSERT INTO sync_cursor(space_id,epoch,last_applied_seq,latest_seq,visible_seq,floor_seq,last_confirmed_at,pending_entry) VALUES(?1,?2,?3,?4,?3,?5,?6,?7) ON CONFLICT(space_id,epoch) DO UPDATE SET last_applied_seq=?3,latest_seq=?4,visible_seq=?3,floor_seq=?5,last_confirmed_at=?6,pending_entry=?7",params![space,epoch,after,latest.0,floor.0.min(after),now(),pending])?;
        current()?;
        tx.commit()?;
        stores.changed();
        drop(stores);
        self.committed(&events);
        Ok(())
    }
}
