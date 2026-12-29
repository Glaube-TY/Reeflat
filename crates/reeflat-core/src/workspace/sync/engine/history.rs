use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub(in crate::workspace) struct HistoryRecord(Entry);

impl HistoryRecord {
    pub(in crate::workspace) fn sequence(&self) -> i64 {
        self.0.seq.0
    }

    pub(in crate::workspace) fn request_id(&self) -> &str {
        &self.0.request_id
    }

    pub(in crate::workspace) fn blobs(&self) -> impl Iterator<Item = &Blob> {
        generation::objects(&self.0)
    }

    pub(in crate::workspace::sync) fn preflight(&self, path: &Path) -> Result<()> {
        for committed in &self.0.units {
            managed::references::preflight(path, &committed.original)?;
        }
        Ok(())
    }

    fn original(&self, space: &str, epoch: &str) -> Result<Batch> {
        let entry = &self.0;
        require(
            entry.seq.0 > 0 && is_id(&entry.writer_id) && is_id(self.request_id()),
            INVALID,
        )?;
        let public = decode(
            &entry
                .units
                .first()
                .ok_or(INVALID)?
                .original
                .transaction
                .public_key,
        )?;
        let mut units = Vec::with_capacity(entry.units.len());
        for committed in &entry.units {
            let unit = &committed.original;
            require(
                unit.transaction.writer_id == entry.writer_id
                    && unit.transaction.request_id == entry.request_id,
                DENY,
            )?;
            unit.verify(space, epoch, &public)?;
            units.push(unit.clone());
        }
        Ok(Batch {
            epoch: epoch.into(),
            request_id: entry.request_id.clone(),
            units,
        })
    }
}

fn logged(db: &Connection, epoch: &str, sequence: i64) -> Result<Vec<u8>> {
    let mut statement = db.prepare_cached(
        "SELECT body FROM hub_sync_log WHERE server_seq=?1 AND published=1
         UNION ALL SELECT body FROM hub_sync_checkpoint WHERE checkpoint_seq=0
         AND domain=?2 AND type='cold-log' AND entity_id=printf('%020d',?1)",
    )?;
    let mut rows = statement.query(params![sequence, epoch])?;
    let body: Vec<u8> = rows.next()?.ok_or(MISSING)?.get(0)?;
    require(
        rows.next()?.is_none() && body.len() < wire::FRAME,
        INTEGRITY,
    )?;
    Ok(body)
}

impl Root {
    pub(in crate::workspace) fn bucket_history(
        &self,
        epoch: &str,
        after: i64,
        through: i64,
    ) -> Result<Vec<HistoryRecord>> {
        require(is_id(epoch) && after >= 0 && through >= after, INVALID)?;
        let (base, origin) = {
            let stores = self.inner.lock().unwrap();
            stores.check()?;
            (stores.path.clone(), stores.g.clone())
        };
        let reader = database::read_state(&base, &origin)?;
        let snapshot = reader.unchecked_transaction()?;
        database::verify_generation(&snapshot, 1, &origin)?;
        let (visible, _, _) = cursor(&snapshot, &origin.space_id, epoch)?;
        require(through <= visible, MISSING)?;
        let mut bytes = 0;
        let mut records = Vec::new();
        for index in after..through.min(after.saturating_add(16)) {
            let body = logged(&snapshot, epoch, index + 1)?;
            bytes += body.len();
            if !records.is_empty() && bytes > MAX_BATCH {
                break;
            }
            let record: HistoryRecord = serde_json::from_slice(&body)?;
            require(
                record.sequence() == index + 1 && encode(&record)? == body,
                INTEGRITY,
            )?;
            let batch = record.original(&origin.space_id, epoch)?;
            let hash = digest(encode(&batch)?);
            require(
                snapshot.prepare_cached("SELECT 1 FROM hub_sync_receipts WHERE writer_id=? AND request_id=? AND server_seq=? AND body_sha256=?")?
                    .exists(params![record.0.writer_id, record.request_id(), record.sequence(), hash])?,
                INTEGRITY,
            )?;
            records.push(record);
        }
        drop(snapshot);
        require(self.generation() == origin, CONFLICT)?;
        Ok(records)
    }
}

pub(in crate::workspace) fn accept_history(
    db: &Connection,
    path: &Path,
    space: &str,
    epoch: &str,
    record: &HistoryRecord,
) -> Result<Vec<Value>> {
    let batch = record.original(space, epoch)?;
    let expected = record.sequence();
    let visible = cursor(db, space, epoch)?.0;
    require(expected <= visible.saturating_add(1), MISSING)?;
    let (seq, events) = commit_verified(db, path, space, &batch)?;
    require(
        seq == expected && logged(db, epoch, seq)? == encode(record)?,
        INTEGRITY,
    )?;
    Ok(events)
}

pub(in crate::workspace) fn accept_bucket_batch(
    db: &Connection,
    path: &Path,
    space: &str,
    epoch: &str,
    batch: &Batch,
    public: &[u8],
) -> Result<Vec<Value>> {
    require(batch.epoch == epoch && batch.units.len() == 1, INVALID)?;
    let unit = &batch.units[0];
    require(unit.transaction.request_id == batch.request_id, DENY)?;
    unit.verify(space, epoch, public)?;
    commit_verified(db, path, space, batch).map(|(_, events)| events)
}

fn commit_verified(
    db: &Connection,
    path: &Path,
    space: &str,
    batch: &Batch,
) -> Result<(i64, Vec<Value>)> {
    require(!db.is_autocommit(), DENY)?;
    let transaction = &batch.units.first().ok_or(INVALID)?.transaction;
    let writer = &transaction.writer_id;
    let epoch = &batch.epoch;
    let key = format!("bucket-writer:{epoch}:{writer}");
    if let Some(pinned) = graph_value(db, &key)? {
        require(pinned == transaction.public_key, DENY)?;
    } else {
        save_graph(db, &key, &json!(transaction.public_key))?;
    }
    let bytes = encode(batch)?;
    require(bytes.len() <= MAX_BATCH, LIMIT)?;
    let hash = digest(bytes);
    let previous: Option<(String, i64)> = db
        .prepare_cached("SELECT body_sha256,server_seq FROM hub_sync_receipts WHERE writer_id=? AND request_id=?")?
        .query_row(params![writer, batch.request_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let visible = cursor(db, space, epoch)?.0;
    let (seq, events) = if let Some((prior, seq)) = previous {
        require(prior == hash && seq > 0 && seq <= visible, CONFLICT)?;
        (seq, vec![])
    } else {
        let seq = visible.checked_add(1).ok_or(LIMIT)?;
        let (_, events) = hub::commit_entry(db, path, writer, batch, &hash, false, Sequence(seq))?;
        require(
            db.execute(
                "UPDATE hub_sync_log SET published=1 WHERE server_seq=? AND published=0",
                [seq],
            )? == 1,
            CONFLICT,
        )?;
        require(
            db.execute("INSERT INTO sync_cursor(space_id,epoch,visible_seq,latest_seq,last_applied_seq,last_confirmed_at) VALUES(?1,?2,?3,?3,?3,?4)
             ON CONFLICT(space_id,epoch) DO UPDATE SET visible_seq=?3,latest_seq=max(latest_seq,?3),last_applied_seq=?3,last_confirmed_at=?4
             WHERE visible_seq=?5 AND pending_entry IS NULL AND (held_entries IS NULL OR CAST(held_entries AS TEXT) IN ('[]','null'))",
                params![space, epoch, seq, now(), visible])? == 1,
            CONFLICT,
        )?;
        (seq, events)
    };
    if let Some(local_hash) = db
        .prepare_cached("SELECT body_sha256 FROM sync_outbox WHERE request_id=? AND epoch=?")?
        .query_row(params![batch.request_id, epoch], |r| r.get::<_, String>(0))
        .optional()?
    {
        require(local_hash == hash, CONFLICT)?;
        Root::apply_receipt(
            db,
            epoch,
            &json!({"requestId":batch.request_id,"serverSeq":Sequence(seq)}),
        )?;
    }
    Ok((seq, events))
}
