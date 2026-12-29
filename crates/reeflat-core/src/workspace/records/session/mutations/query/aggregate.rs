use super::*;
use crate::workspace::AggregateTable;
use time::Date;
mod partition;
use partition::{Groups, emit, finish};
#[cfg(test)]
mod scale;

const OVERFLOW: Error = Error("numeric_overflow");
const FORMAT: &[time::format_description::FormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]");
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Calendar {
    field: String,
    interval: String,
    start: String,
    end: String,
    offset_minutes: Option<i32>,
}
fn day(text: &str) -> Result<Date> {
    let date = Date::parse(text, FORMAT).map_err(|_| ARG)?;
    require(date.format(FORMAT).map_err(|_| ARG)? == text, ARG)?;
    Ok(date)
}
impl Calendar {
    fn bounds(&self) -> Result<[Value; 2]> {
        let bound = |date: &str| -> Result<String> {
            match self.offset_minutes {
                Some(offset) => stamp(
                    day(date)?.midnight().assume_utc().unix_timestamp() - i64::from(offset) * 60,
                ),
                None => Ok(date.to_owned()),
            }
        };
        Ok([
            json!({"field":self.field,"op":"gte","value":bound(&self.start)?}),
            json!({"field":self.field,"op":"lt","value":bound(&self.end)?}),
        ])
    }
    fn bucket(&self, value: &Value) -> Result<Option<(i32, String)>> {
        if value.is_null() {
            return Ok(None);
        }
        let text = value.as_str().ok_or(ARG)?;
        let date = if let Some(minutes) = self.offset_minutes {
            let utc =
                time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
                    .map_err(|_| ARG)?;
            require(stamp(utc.unix_timestamp())? == text, ARG)?;
            utc.checked_add(time::Duration::minutes(minutes.into()))
                .ok_or(ARG)?
                .date()
        } else {
            day(text)?
        };
        let key = date.format(FORMAT).map_err(|_| ARG)?;
        if key < self.start || key >= self.end {
            return Ok(None);
        }
        let label = match self.interval.as_str() {
            "day" => key,
            "month" => date
                .format(time::macros::format_description!("[year]-[month]"))
                .map_err(|_| ARG)?,
            _ => {
                let (year, week, _) = date.to_iso_week_date();
                format!("{year:04}-W{week:02}")
            }
        };
        Ok(Some((date.year(), label)))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Metric {
    op: String,
    #[serde(default)]
    field: String,
    #[serde(rename = "as")]
    alias: String,
    unit_field: Option<String>,
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Accumulator {
    count: i64,
    pub(super) sum: i128,
    extreme: Value,
}
fn exact_integer(sum: i128) -> Value {
    if (-9007199254740991..=9007199254740991).contains(&sum) {
        json!(sum as i64)
    } else {
        json!(sum.to_string())
    }
}
impl Accumulator {
    pub(super) fn push(&mut self, m: &Metric, item: &Value) -> Result<()> {
        let value = &item[&m.field];
        if !m.field.is_empty() && value.is_null() {
            return Ok(());
        }
        self.count = self.count.checked_add(1).ok_or(OVERFLOW)?;
        match m.op.as_str() {
            "count" => {}
            "sum" | "avg" => {
                self.sum = self
                    .sum
                    .checked_add(value.as_i64().ok_or(ARG)?.into())
                    .ok_or(OVERFLOW)?
            }
            _ => self.compare_extreme(m, value),
        }
        Ok(())
    }
    fn compare_extreme(&mut self, metric: &Metric, value: &Value) {
        if !value.is_null()
            && (self.extreme.is_null()
                || if metric.op == "min" {
                    compare(value, &self.extreme).is_lt()
                } else {
                    compare(value, &self.extreme).is_gt()
                })
        {
            self.extreme = value.clone()
        }
    }
    fn finish(&self, op: &str) -> Value {
        match op {
            "count" => json!(self.count),
            _ if self.count == 0 => Value::Null,
            "sum" => exact_integer(self.sum),
            "avg" => json!({"sum":exact_integer(self.sum),"count":self.count}),
            _ => self.extreme.clone(),
        }
    }
}
pub(super) fn token(root: &Root, scope: &str, position: i64) -> String {
    let signature = ring::hmac::sign(&root.cursor_key, format!("{scope}/{position}").as_bytes());
    format!("{position}.{}", URL_SAFE.encode(signature))
}
pub(super) fn position(root: &Root, scope: &str, v: &Value) -> Result<i64> {
    let Some(cursor) = v["cursor"].as_str() else {
        return Ok(0);
    };
    let (raw, signature) = cursor.split_once('.').ok_or(ARG)?;
    let offset = raw.parse::<i64>().map_err(|_| ARG)?;
    require(
        offset > 0 && raw == offset.to_string() && signature.len() == 44,
        ARG,
    )?;
    ring::hmac::verify(
        &root.cursor_key,
        format!("{scope}/{offset}").as_bytes(),
        &URL_SAFE.decode(signature).map_err(|_| ARG)?,
    )
    .map_err(|_| CONFLICT)?;
    Ok(offset)
}
pub(super) fn scope(
    snapshot: &Snapshot,
    reader: &Session<'_>,
    v: &Value,
    shape: impl Serialize,
) -> Result<String> {
    let mut request = v.clone();
    request.as_object_mut().ok_or(ARG)?.remove("cursor");
    hash(&(
        &snapshot.generation,
        &reader.module,
        &reader.installation,
        reader.authority.reader(),
        snapshot.revision,
        request,
        shape,
    ))
}
impl Session<'_> {
    pub(super) fn aggregate(
        &self,
        snapshot: &Snapshot,
        v: &Value,
        plan: Option<&Value>,
        names: &Map<String>,
        project: impl Fn(&str, Stored) -> Result<Value>,
    ) -> Result<Value> {
        let key = string(v, "typeKey");
        let kind = |name: &str| -> Result<String> {
            require(self.authority.field(key, name, false), DENY)?;
            if matches!(name, "createdAt" | "updatedAt" | "deletedAt") {
                return Ok("timestamp".into());
            }
            if name == "revision" {
                return Ok("integer".into());
            }
            if name == plan.map_or("entityId", |p| string(p, "idKey")) {
                return Ok("text".into());
            }
            require(valid_field(name), ARG)?;
            let ty = plan.map_or_else(
                || self.authority.record_index_kind(key, name),
                |p| string(&p["fields"][name], "type"),
            );
            require(
                matches!(
                    ty,
                    "text" | "string" | "timestamp" | "integer" | "boolean" | "reference"
                ),
                ARG,
            )?;
            Ok(ty.to_owned())
        };
        let metrics: Vec<Metric> = serde_json::from_value(v["metrics"].clone()).map_err(|_| ARG)?;
        let dimensions: Vec<String> = v
            .get("groupBy")
            .map(|a| serde_json::from_value(a.clone()))
            .transpose()
            .map_err(|_| ARG)?
            .unwrap_or_default();
        let calendar: Option<Calendar> = v
            .get("date")
            .map(|a| serde_json::from_value(a.clone()))
            .transpose()
            .map_err(|_| ARG)?;
        let rows = v["maxRows"].as_u64();
        let capacity = v["maxGroups"].as_u64();
        let grouped = !dimensions.is_empty() || calendar.is_some();
        let filters = v["filters"].as_array().map_or(&[][..], Vec::as_slice);
        require(
            (1..=12).contains(&metrics.len())
                && dimensions.len() + usize::from(calendar.is_some()) <= 4,
            LIMIT,
        )?;
        let mut fields = Keys::new();
        for name in &dimensions {
            kind(name)?;
            require(fields.insert(name.clone()), ARG)?;
        }
        for filter in filters {
            let ty = kind(string(filter, "field"))?;
            let value = &filter["value"];
            require(
                if value.is_null() {
                    matches!(string(filter, "op"), "eq" | "ne")
                } else {
                    match ty.as_str() {
                        "integer" => value
                            .as_i64()
                            .is_some_and(|n| n.unsigned_abs() <= 9007199254740991),
                        "boolean" => {
                            value.is_boolean() && matches!(string(filter, "op"), "eq" | "ne")
                        }
                        _ => value.is_string(),
                    }
                },
                ARG,
            )?;
        }
        let mut aliases = Keys::new();
        let mut units = Keys::new();
        for m in &metrics {
            require(
                valid_field(&m.alias) && aliases.insert(m.alias.clone()),
                ARG,
            )?;
            let money = matches!(m.op.as_str(), "sum" | "avg");
            if !m.field.is_empty() {
                let ty = kind(&m.field)?;
                require(!money || ty == "integer", ARG)?;
            }
            require(
                m.op == "count"
                    || (!m.field.is_empty() && (money || matches!(m.op.as_str(), "min" | "max"))),
                ARG,
            )?;
            if let Some(unit) = &m.unit_field {
                require(
                    money && matches!(kind(unit)?.as_str(), "text" | "string" | "reference"),
                    ARG,
                )?;
                units.insert(unit.clone());
            }
            if money {
                for name in ["currency", "currencyCode", "unit", "unitCode"] {
                    if plan.is_some_and(|p| p["fields"].get(name).is_some())
                        || plan.is_none()
                            && (names.values().any(|n| n == name)
                                || !self.authority.record_index_kind(key, name).is_empty())
                    {
                        kind(name)?;
                        units.insert(name.to_owned());
                    }
                }
            }
        }
        let mut rules = Value::Null;
        if let Some(c) = &calendar {
            let ty = kind(&c.field)?;
            require(
                !fields.contains(&c.field)
                    && matches!(c.interval.as_str(), "day" | "week" | "month")
                    && match ty.as_str() {
                        "timestamp" => c.offset_minutes.is_some_and(|n| (-840..=840).contains(&n)),
                        "string" | "text" => c.offset_minutes.is_none(),
                        _ => false,
                    },
                ARG,
            )?;
            let span = (day(&c.end)? - day(&c.start)?).whole_days();
            require(span > 0, ARG)?;
            rules = json!({"range":v["date"],"bounds":"[start,end)","weekStart":"Monday","weekYear":"ISO-8601"});
        }
        let digest = scope(
            snapshot,
            self,
            v,
            ("aggregate", plan, names, &rules, &units),
        )?;
        let limit = v["limit"].as_u64().unwrap_or(128) as usize;
        if let Some(cursor) = v["cursor"].as_str() {
            let table = self
                .root
                .aggregate_pages
                .lock()
                .unwrap()
                .iter()
                .find(|t| t.scope == digest)
                .map(|t| t.table.clone())
                .ok_or(CONFLICT)?;
            return emit(self.root, &digest, &table, Some(cursor), limit, &metrics);
        }
        let mut totals = vec![Accumulator::default(); metrics.len()];
        let mut groups = grouped
            .then(|| Groups::new(self.root, &digest, &metrics, capacity))
            .transpose()?;
        let mut seen = Map::new();
        let mut mixed = false;
        let mut visited = 0u64;
        let mut matched = 0u64;
        let mut consume = |source: &rusqlite::Row<'_>| -> Result<()> {
            visited += 1;
            if visited.is_multiple_of(256) {
                self.check(false)?
            }
            let item = project(
                source.get_ref(5)?.as_str().map_err(|_| BAD)?,
                stored_row(source)?,
            )?;
            if !filters.iter().all(|filter| matches(&item, filter)) {
                return Ok(());
            }
            let mut group = json!({});
            if let Some(c) = &calendar {
                let Some((year, bucket)) = c.bucket(&item[&c.field])? else {
                    return Ok(());
                };
                if let Some(partition) = groups.as_mut() {
                    partition.year(year)?;
                }
                group[&c.field] = json!(bucket)
            }
            for name in &dimensions {
                group[name] = item[name].clone()
            }
            for unit in &units {
                let unit_value = item[unit].as_str().filter(|v| !v.is_empty()).ok_or(ARG)?;
                if seen
                    .entry(unit.clone())
                    .or_insert_with(|| unit_value.to_owned())
                    != unit_value
                {
                    require(fields.contains(unit), ARG)?;
                    mixed = true
                }
            }
            matched += 1;
            require(rows.is_none_or(|bound| matched <= bound), LIMIT)?;
            if !mixed {
                for (total, metric) in totals.iter_mut().zip(&metrics) {
                    total.push(metric, &item)?
                }
            }
            if let Some(partition) = groups.as_mut() {
                partition.push(&group, &item)?;
            }
            Ok(())
        };
        let collection = collection(&self.module, key);
        let deleted = v["deleted"] == true;
        let mut predicates = filters.to_vec();
        if let Some(calendar) = &calendar {
            predicates.extend(calendar.bounds()?);
        }
        predicates.sort_by_key(|filter| string(filter, "op") != "eq");
        let indexed = if predicates.is_empty() {
            None
        } else {
            let mut query = v.clone();
            query["filters"] = Value::Array(predicates);
            match self.filtered_source(snapshot, &query, plan) {
                Ok(source) => Some(source),
                Err(ARG) => None,
                Err(error) => return Err(error),
            }
        };
        if let Some((db, sql, args)) = &indexed {
            #[cfg(test)]
            scale::observe(db, sql, args)?;
            let mut stmt = db.prepare(sql)?;
            let mut ids = stmt.query(rusqlite::params_from_iter(args))?;
            let mut fetch=snapshot.state.prepare("SELECT revision,created_at,updated_at,deleted,payload,entity_id FROM json_each(?) j CROSS JOIN sparse_records r ON r.entity_id=j.value WHERE collection=? AND deleted=?")?;
            loop {
                let mut batch = Vec::new();
                while batch.len() < 512
                    && let Some(row) = ids.next()?
                {
                    batch.push(row.get::<_, String>(0)?)
                }
                if batch.is_empty() {
                    break;
                }
                let mut records = fetch.query(params![body(&batch)?, collection, deleted])?;
                for _ in batch {
                    consume(records.next()?.ok_or(CHANGED)?)?
                }
            }
            #[cfg(test)]
            {
                drop(ids);
                measurements::seek(&stmt);
            }
        } else {
            let mut stmt=snapshot.state.prepare("SELECT revision,created_at,updated_at,deleted,payload,entity_id FROM sparse_records WHERE collection=? AND deleted=?")?;
            let mut records = stmt.query(params![collection, deleted])?;
            while let Some(row) = records.next()? {
                consume(row)?;
            }
        }
        #[cfg(test)]
        measurements::visited(visited as usize, indexed.is_some());
        self.check(false)?;
        let summary = json!({"matched":matched,"totals":if mixed{Value::Null}else{finish(&metrics,&totals)},"groupCount":0,"calendar":rules,"groups":[],"nextCursor":null});
        let Some(groups) = groups else {
            require(encode(&summary)?.len() <= 15360, LIMIT)?;
            return Ok(summary);
        };
        let table = Arc::new(groups.complete(summary)?);
        let page = emit(self.root, &digest, &table, None, limit, &metrics)?;
        if !page["nextCursor"].is_null() {
            let mut cache = self.root.aggregate_pages.lock().unwrap();
            self.check(false)?;
            cache.retain(|entry| entry.scope != digest);
            cache.truncate(3);
            cache.push_front(crate::workspace::AggregatePage {
                scope: digest,
                table,
                owner: self.module.clone(),
                reader: self.authority.reader().0.into(),
            });
        }
        Ok(page)
    }
}
