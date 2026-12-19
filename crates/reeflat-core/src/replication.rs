use crate::{
    Space,
    blob::{BLOCK, Blob},
    sparse, storage,
};
use reeflat_contract::{Fault, SparseOp, canonical_json, now_ms, sha256};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs::File,
    io::{BufRead, BufReader, Seek, Write},
    sync::{
        Arc, Mutex,
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};

pub const PAGE: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub peer: String,
    pub watermark: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Segment {
    pub head: Head,
    pub start: u64,
    pub ops: Vec<SparseOp>,
    pub checksum: String,
}

impl Segment {
    fn hash(head: &Head, start: u64, ops: &[SparseOp]) -> Result<String, Fault> {
        sha256(canonical_json(&json!([head, start, ops]))?.as_slice())
    }

    pub fn verify(&self, head: &Head, start: u64) -> Result<u64, Fault> {
        let end = start
            .checked_add(self.ops.len() as u64)
            .ok_or(Fault::Invalid)?;
        if &self.head != head
            || self.start != start
            || self.ops.is_empty()
            || self.ops.len() > PAGE
            || end > head.watermark
            || Self::hash(head, start, &self.ops)? != self.checksum
        {
            return Err(Fault::Integrity);
        }
        Ok(end)
    }
}

impl Space {
    pub fn head(&self) -> Result<Head, Fault> {
        let watermark = self
            .stores
            .sync
            .query_row("SELECT COALESCE(MAX(rowid),0) FROM changes", [], |row| {
                row.get(0)
            })
            .map_err(storage)?;
        Ok(Head {
            peer: self.manifest.active.id.clone(),
            watermark,
        })
    }

    fn operations(&self, sql: &str, after: u64, limit: u64) -> Result<Vec<SparseOp>, Fault> {
        let mut ids = self.stores.sync.prepare_cached(sql).map_err(storage)?;
        let mut read = self
            .stores
            .records
            .prepare_cached("SELECT payload FROM operations WHERE op_id=?1")
            .map_err(storage)?;
        let mut ops = vec![];
        let mut size = 0;
        for id in ids
            .query_map([after, limit], |row| row.get::<_, String>(0))
            .map_err(storage)?
        {
            let payload: String = read
                .query_row([id.map_err(storage)?], |row| row.get(0))
                .map_err(storage)?;
            size += payload.len() + 1;
            if size > BLOCK && !ops.is_empty() {
                break;
            }
            if size > BLOCK {
                return Err(Fault::Invalid);
            }
            ops.push(serde_json::from_str(&payload).map_err(|_| Fault::Corrupt)?);
        }
        Ok(ops)
    }

    pub fn segment(&self, head: Head, start: u64) -> Result<Segment, Fault> {
        let current = self.head()?;
        if current.peer != head.peer
            || current.watermark < head.watermark
            || start >= head.watermark
        {
            return Err(Fault::Invalid);
        }
        let ops = self.operations(
            "SELECT op_id FROM changes WHERE rowid>?1 AND rowid<=?2 ORDER BY rowid LIMIT 64",
            start,
            head.watermark,
        )?;
        Ok(Segment {
            checksum: Segment::hash(&head, start, &ops)?,
            head,
            start,
            ops,
        })
    }

    pub fn outgoing(&mut self) -> Result<Vec<SparseOp>, Fault> {
        self.flush_changes()?;
        self.operations("SELECT op_id FROM outbox JOIN changes USING(op_id) WHERE changes.rowid>?1 ORDER BY changes.rowid LIMIT ?2",0,PAGE as u64)
    }

    pub fn cursor(&self, peer: &str) -> Result<Option<u64>, Fault> {
        self.stores
            .sync
            .query_row(
                "SELECT watermark FROM checkpoints WHERE peer=?1",
                [peer],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(storage)?
            .map(|s| s.parse().map_err(|_| Fault::Corrupt))
            .transpose()
    }

    fn acknowledge(&mut self, ops: &[SparseOp], head: Option<&Head>) -> Result<(), Fault> {
        let tx = self.stores.sync.transaction().map_err(storage)?;
        for op in ops {
            tx.execute("DELETE FROM outbox WHERE op_id=?1", [&op.op_id])
                .map_err(storage)?;
        }
        if let Some(head) = head {
            tx.execute(
                "INSERT OR REPLACE INTO checkpoints VALUES(?1,?2)",
                params![head.peer, head.watermark.to_string()],
            )
            .map_err(storage)?;
        }
        tx.commit().map_err(storage)
    }

    pub fn confirm(&mut self, ops: &[SparseOp]) -> Result<(), Fault> {
        self.acknowledge(ops, None)
    }

    fn receive(&mut self, ops: &[SparseOp], head: Option<&Head>) -> Result<(), Fault> {
        let objects = self.objects()?;
        for op in ops {
            if let Some(blob) = Blob::reference(op)? {
                objects.require(&blob)?
            }
        }
        self.merge_ops(ops)?;
        self.acknowledge(ops, head)
    }

    pub fn incremental(&mut self, page: &Segment) -> Result<(), Fault> {
        let mut head = page.head.clone();
        head.watermark = page.verify(&head, self.cursor(&head.peer)?.ok_or(Fault::Invalid)?)?;
        self.receive(&page.ops, Some(&head))
    }

    pub fn business_hash(&self) -> Result<String, Fault> {
        sha256(canonical_json(&json!([self.rows()?, self.conflicts()?]))?.as_slice())
    }

    fn audit(&self, event: &str, head: &Head) -> Result<(), Fault> {
        self.stores
            .local
            .execute(
                "INSERT INTO audit VALUES(?1,?2,?3)",
                params![
                    now_ms(),
                    format!("{event}:{}:{}", head.peer, head.watermark),
                    self.manifest.active.id
                ],
            )
            .map_err(storage)?;
        Ok(())
    }
}

pub struct ColdPack {
    head: Head,
    next: u64,
    staging: File,
    _path: crate::StagingPath,
}

impl ColdPack {
    pub fn request(space: &Space, head: Head) -> Result<Self, Fault> {
        space.audit("cold-request", &head)?;
        let (path, staging) = crate::StagingPath::create(&space.root)?;
        Ok(Self {
            head,
            next: 0,
            staging,
            _path: path,
        })
    }

    pub fn push(&mut self, page: &Segment) -> Result<(), Fault> {
        let next = page.verify(&self.head, self.next)?;
        serde_json::to_writer(&mut self.staging, page).map_err(storage)?;
        self.staging.write_all(b"\n").map_err(storage)?;
        self.next = next;
        Ok(())
    }

    pub fn publish(
        mut self,
        space: &mut Space,
        begin: impl FnOnce() -> Result<(), Fault>,
    ) -> Result<(), Fault> {
        if self.next != self.head.watermark
            || space
                .cursor(&self.head.peer)?
                .is_some_and(|prior| prior > self.next)
        {
            return Err(Fault::Integrity);
        }
        self.staging.rewind().map_err(storage)?;
        begin()?;
        space.publish_candidate("cold-pack", |candidate| {
            let mut next = 0;
            for line in BufReader::new(self.staging).lines() {
                let page: Segment =
                    serde_json::from_str(&line.map_err(storage)?).map_err(|_| Fault::Integrity)?;
                next = page.verify(&self.head, next)?;
                candidate.receive(&page.ops, None)?;
            }
            if next != self.next {
                return Err(Fault::Integrity);
            }
            candidate.acknowledge(&[], Some(&self.head))?;
            candidate.audit("cold-published", &self.head)
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Timing {
    pub count: usize,
    pub limit: usize,
    pub next_limit: usize,
    pub lock_us: u128,
    pub fsync_us: u128,
    pub total_us: u128,
}

struct Pending {
    ops: Vec<SparseOp>,
    reply: SyncSender<Result<(Head, Timing), Fault>>,
}

#[derive(Clone)]
pub struct Publisher(SyncSender<Pending>);

impl Publisher {
    pub fn start(space: Arc<Mutex<Space>>, budget: Duration) -> Self {
        let (sender, receiver) = mpsc::sync_channel::<Pending>(64);
        std::thread::spawn(move || {
            let mut limit = 16;
            while let Ok(first) = receiver.recv() {
                let start = Instant::now();
                let mut jobs = vec![first];
                while jobs.len() < limit {
                    let Some(left) = Duration::from_millis(2).checked_sub(start.elapsed()) else {
                        break;
                    };
                    let Ok(next) = receiver.recv_timeout(left) else {
                        break;
                    };
                    jobs.push(next);
                }
                let committed = space.lock().map_err(storage).and_then(|mut space| {
                    let locked = Instant::now();
                    let (head, results, fsync_us) = space.commit_group(&jobs)?;
                    let held = locked.elapsed();
                    drop(space);
                    let next_limit = if held > budget {
                        (limit / 2).max(1)
                    } else {
                        (limit + 1).min(16)
                    };
                    let timing = Timing {
                        limit,
                        count: jobs.len(),
                        next_limit,
                        lock_us: held.as_micros(),
                        fsync_us,
                        total_us: start.elapsed().as_micros(),
                    };
                    limit = next_limit;
                    Ok((head, results, timing))
                });
                if let Ok((head, results, timing)) = committed {
                    for (job, result) in jobs.into_iter().zip(results) {
                        let _ = job.reply.send(result.map(|_| (head.clone(), timing)));
                    }
                } else {
                    for job in jobs {
                        let _ = job.reply.send(Err(Fault::Storage));
                    }
                }
            }
        });
        Self(sender)
    }

    pub fn submit(&self, ops: Vec<SparseOp>) -> Result<(Head, Timing), Fault> {
        if ops.is_empty() || ops.len() > PAGE {
            return Err(Fault::Invalid);
        }
        let (reply, result) = mpsc::sync_channel(1);
        self.0
            .try_send(Pending { ops, reply })
            .map_err(|_| Fault::Busy)?;
        result.recv().map_err(storage)?
    }
}

type GroupResult = (Head, Vec<Result<(), Fault>>, u128);

impl Space {
    fn commit_group(&mut self, jobs: &[Pending]) -> Result<GroupResult, Fault> {
        let objects = self.objects()?;
        let mut tx = self.stores.records.transaction().map_err(storage)?;
        let mut results = vec![];
        for job in jobs {
            let mut save = tx.savepoint().map_err(storage)?;
            let result = (|| {
                for op in &job.ops {
                    if let Some(blob) = Blob::reference(op)? {
                        objects.require(&blob)?
                    }
                }
                sparse::apply(&save, &job.ops)
            })();
            if result.is_err() {
                save.rollback().map_err(storage)?
            }
            save.commit().map_err(storage)?;
            results.push(result);
        }
        tx.commit().map_err(storage)?;
        self.resume_log()?;
        let head = self.head()?;
        let wal = self
            .root
            .join("generations")
            .join(&self.manifest.active.id)
            .join(format!("{}-wal", self.manifest.active.sync));
        let file = File::options().write(true).open(wal).map_err(storage)?;
        let flushing = Instant::now();
        file.sync_all().map_err(storage)?;
        Ok((head, results, flushing.elapsed().as_micros()))
    }
}
