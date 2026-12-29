use super::*;

pub(super) struct Groups<'a> {
    root: &'a Root,
    scope: &'a str,
    metrics: &'a [Metric],
    capacity: Option<u64>,
    index: Connection,
    distinct: u64,
    partition: Option<i32>,
    pending: Map<Vec<Accumulator>>,
    bytes: usize,
    rows: usize,
}

fn signature(root: &Root, scope: &str, key: &str) -> String {
    URL_SAFE.encode(ring::hmac::sign(
        &root.cursor_key,
        format!("{scope}/{key}").as_bytes(),
    ))
}

impl<'a> Groups<'a> {
    pub(super) fn new(
        root: &'a Root,
        scope: &'a str,
        metrics: &'a [Metric],
        capacity: Option<u64>,
    ) -> Result<Self> {
        let index = Connection::open("")?;
        index.execute_batch(
            "PRAGMA cache_size=-1024;
             PRAGMA temp_store=FILE;
             CREATE TABLE buckets(k TEXT PRIMARY KEY, marker TEXT UNIQUE, cells BLOB NOT NULL) WITHOUT ROWID;
             BEGIN",
        )?;
        Ok(Self {
            root,
            scope,
            metrics,
            capacity,
            index,
            distinct: 0,
            partition: None,
            pending: Map::new(),
            bytes: 0,
            rows: 0,
        })
    }

    pub(super) fn year(&mut self, year: i32) -> Result<()> {
        if self.partition != Some(year) {
            self.flush()?;
            self.partition = Some(year);
        }
        Ok(())
    }

    pub(super) fn push(&mut self, group: &Value, item: &Value) -> Result<()> {
        let key = canonical(group)?;
        let cells = self.pending.entry(key).or_insert_with_key(|key| {
            self.bytes += key.len() + std::mem::size_of::<Accumulator>() * self.metrics.len();
            vec![Accumulator::default(); self.metrics.len()]
        });
        for (cell, metric) in cells.iter_mut().zip(self.metrics) {
            let before = cell.extreme.as_str().map_or(0, str::len);
            cell.push(metric, item)?;
            self.bytes = self.bytes - before + cell.extreme.as_str().map_or(0, str::len);
        }
        self.rows += 1;
        if self.bytes >= 1024 * 1024 || self.rows >= 2048 || self.pending.len() >= 512 {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut find = self
            .index
            .prepare_cached("SELECT cells FROM buckets WHERE k=?")?;
        let mut save = self.index.prepare_cached(
            "INSERT INTO buckets VALUES(?1,?2,?3) ON CONFLICT(k) DO UPDATE SET cells=excluded.cells",
        )?;
        for (key, mut partial) in std::mem::take(&mut self.pending) {
            let previous: Option<Vec<u8>> = find.query_row([&key], |r| r.get(0)).optional()?;
            if let Some(previous) = previous {
                let saved: Vec<Accumulator> = serde_json::from_slice(&previous)?;
                require(saved.len() == partial.len(), BAD)?;
                for ((cell, other), metric) in partial.iter_mut().zip(saved).zip(self.metrics) {
                    cell.count = cell.count.checked_add(other.count).ok_or(OVERFLOW)?;
                    cell.sum = cell.sum.checked_add(other.sum).ok_or(OVERFLOW)?;
                    cell.compare_extreme(metric, &other.extreme);
                }
            } else {
                self.distinct += 1;
                require(self.capacity.is_none_or(|max| self.distinct <= max), LIMIT)?;
            }
            save.execute(params![
                key,
                signature(self.root, self.scope, &key),
                serde_json::to_vec(&partial)?
            ])?;
        }
        self.bytes = 0;
        self.rows = 0;
        Ok(())
    }

    pub(super) fn complete(mut self, mut summary: Value) -> Result<AggregateTable> {
        self.flush()?;
        self.index.execute_batch("COMMIT; PRAGMA query_only=ON")?;
        summary["groupCount"] = json!(self.distinct);
        Ok(AggregateTable {
            groups: std::sync::Mutex::new(self.index),
            summary,
        })
    }
}

pub(super) fn finish(metrics: &[Metric], cells: &[Accumulator]) -> Value {
    let mut result = json!({});
    for (metric, cell) in metrics.iter().zip(cells) {
        result[&metric.alias] = cell.finish(&metric.op);
    }
    result
}

pub(super) fn emit(
    root: &Root,
    scope: &str,
    table: &AggregateTable,
    cursor: Option<&str>,
    limit: usize,
    metrics: &[Metric],
) -> Result<Value> {
    let mut page = table.summary.clone();
    let mut bytes = encode(&page)?.len();
    require(bytes <= 15360, LIMIT)?;
    let index = table.groups.lock().unwrap();
    let mut last = String::new();
    if let Some(marker) = cursor {
        require(marker.len() == 44, ARG)?;
        last = index
            .query_row("SELECT k FROM buckets WHERE marker=?", [marker], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or(CONFLICT)?;
        require(signature(root, scope, &last) == marker, CONFLICT)?;
    }
    let mut seek =
        index.prepare_cached("SELECT k,cells,marker FROM buckets WHERE k>? ORDER BY k LIMIT ?")?;
    let mut rows = seek.query(params![last, limit + 1])?;
    let mut groups = Vec::new();
    let mut marker = String::new();
    while let Some(row) = rows.next()? {
        let key: Value = serde_json::from_str(row.get_ref(0)?.as_str().map_err(|_| BAD)?)?;
        let cells: Vec<Accumulator> =
            serde_json::from_slice(row.get_ref(1)?.as_blob().map_err(|_| BAD)?)?;
        require(cells.len() == metrics.len(), BAD)?;
        let group = json!({"key":key,"metrics":finish(metrics, &cells)});
        bytes += encode(&group)?.len() + 1;
        if groups.len() == limit || bytes + 46 > 15360 {
            require(!groups.is_empty(), LIMIT)?;
            page["nextCursor"] = json!(marker);
            break;
        }
        marker = row.get(2)?;
        groups.push(group);
    }
    require(cursor.is_none() || !groups.is_empty(), CONFLICT)?;
    page["groups"] = Value::Array(groups);
    require(encode(&page)?.len() <= 15360, LIMIT)?;
    Ok(page)
}
