use super::*;
mod ranges;
mod sparse;
use ranges::Ranges;

impl Column {
    pub(super) fn range(&self, filter: &Value) -> Option<(&'static str, Sql)> {
        let op = match string(filter, "op") {
            "eq" => "=",
            "lt" => "<",
            "lte" => "<=",
            "gt" => ">",
            "gte" => ">=",
            _ => return None,
        };
        if self.kind == "boolean" && op != "=" {
            return None;
        }
        Some((op, self.key(&filter["value"])?))
    }
    pub(super) fn group_key(&self, value: &Value, created: i64) -> Result<String> {
        let major = if value.is_null() {
            "z".to_owned()
        } else {
            match self.key(value).ok_or(ARG)? {
                Sql::Integer(n) => format!("{:016x}", n ^ i64::MIN),
                Sql::Text(text) => {
                    use std::fmt::Write;
                    let mut key = String::with_capacity(text.len() * 2);
                    for byte in text.as_bytes() {
                        write!(key, "{byte:02x}").map_err(|_| BAD)?;
                    }
                    key
                }
                _ => return Err(ARG),
            }
        };
        Ok(format!("{major}.{:016x}", created ^ i64::MIN))
    }
}

#[derive(Default)]
struct Predicate {
    expression: String,
    arguments: Vec<Sql>,
}
impl Predicate {
    fn conjunction(&mut self, columns: &Map<Column>, tests: &[Value]) -> Result<String> {
        let mut clauses = Vec::new();
        for test in tests {
            let name = string(test, "field");
            let column = columns.get(name).ok_or(ARG)?;
            require(!name.starts_with(['!', '@']), ARG)?;
            self.arguments.push(Sql::Text(column.id.clone()));
            let key = if column.number() {
                "number_key"
            } else {
                "text_key"
            };
            let condition = match string(test, "op") {
                "eq" if test["value"].is_null() => format!("f.{key} IS NULL"),
                "ne" if test["value"].is_null() => format!("f.{key} IS NOT NULL"),
                "ne" => {
                    self.arguments.push(column.key(&test["value"]).ok_or(ARG)?);
                    format!("f.{key} IS NOT ?")
                }
                "contains" if !column.number() => {
                    self.arguments
                        .push(Sql::Text(string(test, "value").to_ascii_lowercase()));
                    "instr(lower(f.text_key),?)>0".to_owned()
                }
                _ => {
                    let (op, bound) = column.range(test).ok_or(ARG)?;
                    self.arguments.push(bound);
                    format!("f.{key}{op}?")
                }
            };
            clauses.push(format!("EXISTS(SELECT 1 FROM record_index_rows f WHERE f.collection=o.collection AND f.field_id=? AND f.entity_id=o.entity_id AND {condition})"));
        }
        Ok(clauses.join(" AND "))
    }
    fn build(index: &Index<'_>, v: &Value) -> Result<Self> {
        let mut predicate = Self::default();
        if let Some(common) = v["filters"].as_array().filter(|a| !a.is_empty()) {
            let condition = predicate.conjunction(&index.fields, common)?;
            predicate.expression.push_str(&format!(" AND {condition}"));
        }
        let mut branches = Vec::new();
        for group in v["anyFilters"].as_array().into_iter().flatten() {
            let condition = predicate.conjunction(&index.fields, group.as_array().ok_or(ARG)?)?;
            branches.push(format!("({condition})"));
        }
        if !branches.is_empty() {
            predicate
                .expression
                .push_str(&format!(" AND ({})", branches.join(" OR ")));
        }
        Ok(predicate)
    }
    fn relation(&mut self, index: &Index<'_>, relation: &Index<'_>, link: &Value) -> Result<()> {
        let source = string(link, "source");
        let owner = string(link, "owner");
        let until = string(link, "until");
        let prefix = link["prefix"].as_i64().ok_or(ARG)?;
        let field = string(link, "field");
        let value = string(link, "value");
        require(
            link.as_object().is_some_and(|m| m.len() == 7)
                && (1..=512).contains(&prefix)
                && is_id(value),
            ARG,
        )?;
        let column = |table: &Index<'_>, key: &str| -> Result<Sql> {
            let col = table.fields.get(key).ok_or(ARG)?;
            require(
                valid_field(key) && !key.starts_with(['!', '@']) && col.kind == "text",
                ARG,
            )?;
            Ok(Sql::Text(col.id.clone()))
        };
        self.arguments.extend([
            column(index, source)?,
            Sql::Text(value.into()),
            Sql::Text(relation.group.clone()),
            column(relation, owner)?,
            Sql::Integer(prefix),
            column(relation, until)?,
            column(relation, field)?,
            Sql::Text(value.into()),
        ]);
        self.expression.push_str(" AND EXISTS(SELECT 1 FROM record_index_rows s WHERE s.collection=o.collection AND s.field_id=? AND s.entity_id=o.entity_id AND (instr(s.text_key,?)>0 OR EXISTS(SELECT 1 FROM record_index_rows a INDEXED BY record_text_order CROSS JOIN record_index_rows e CROSS JOIN record_index_rows b WHERE a.collection=? AND a.field_id=? AND a.deleted=0 AND a.text_key IS NOT NULL AND a.text_key BETWEEN substr(s.text_key,1,?) AND s.text_key AND e.collection=a.collection AND e.field_id=? AND e.entity_id=a.entity_id AND e.text_key>s.text_key AND b.collection=a.collection AND b.field_id=? AND b.entity_id=a.entity_id AND instr(b.text_key,?)>0)))");
        Ok(())
    }
}

struct Seek<'a> {
    db: &'a Connection,
    index: &'a Index<'a>,
    column: &'a Column,
    predicate: Predicate,
    ranges: Ranges,
    deleted: bool,
    descending: bool,
}
impl Seek<'_> {
    fn query(
        &self,
        anchor: Option<&str>,
        backward: bool,
        inclusive: bool,
        limit: usize,
    ) -> Result<Vec<String>> {
        let mut output = Vec::with_capacity(limit);
        let column = self.column;
        let (key, hint) = if column.number() && !column.id.starts_with('!') {
            ("number_key", "record_number_order")
        } else {
            ("text_key", "record_text_order")
        };
        let bound = anchor
            .map(|entity| {
                self.db.query_row(
                    &format!("SELECT {key} FROM record_index_rows WHERE collection=? AND field_id=? AND entity_id=?"),
                    params![self.index.group,column.id,entity],
                    |r| r.get::<_, Sql>(0),
                )
            })
            .transpose()?;
        let dir = if self.descending ^ backward {
            "DESC"
        } else {
            "ASC"
        };
        for missing in [backward, !backward] {
            if output.len() >= limit {
                break;
            }
            let same = bound.as_ref().is_some_and(|v| (*v == Sql::Null) == missing);
            if bound.is_some() && !same && missing == backward {
                continue;
            }
            let (order_index, present, prefix) = if missing {
                (
                    "record_missing_order",
                    "number_key IS NULL AND text_key IS NULL".to_owned(),
                    String::new(),
                )
            } else {
                (hint, format!("{key} IS NOT NULL"), format!("{key} {dir},"))
            };
            let mut args = vec![
                Sql::Text(self.index.group.clone()),
                Sql::Text(column.id.clone()),
                Sql::Integer(self.deleted.into()),
            ];
            let select = |condition: &str, args: &[Sql]| -> Result<()> {
                if output.len() >= limit {
                    return Ok(());
                }
                let sql = format!(
                    "SELECT entity_id FROM record_index_rows o INDEXED BY {order_index} WHERE collection=? AND field_id=? AND deleted=? AND {present}{condition}{} ORDER BY {prefix}entity_id {dir} LIMIT {}",
                    self.predicate.expression,
                    limit - output.len()
                );
                let values = || params_from_iter(args.iter().chain(&self.predicate.arguments));
                let mut statement = self.db.prepare(&sql)?;
                for row in statement.query_map(values(), |r| r.get::<_, String>(0))? {
                    output.push(row?);
                }
                #[cfg(test)]
                {
                    measurements::seek(&statement);
                    super::super::measurements::explain(self.db, &sql, values())?;
                }
                Ok(())
            };
            self.ranges.select(
                key,
                missing,
                bound.as_ref().zip(anchor).filter(|_| same),
                inclusive,
                self.descending ^ backward,
                &mut args,
                select,
            )?;
        }
        Ok(output)
    }
    fn count(&self) -> Result<i64> {
        Ok(self.db.query_row(
            &format!("SELECT count(*) FROM record_index_rows o WHERE collection=? AND field_id=? AND deleted=?{}", self.predicate.expression),
            params_from_iter([
                Sql::Text(self.index.group.clone()),
                Sql::Text(self.column.id.clone()),
                Sql::Integer(self.deleted.into()),
            ].iter().chain(&self.predicate.arguments)),
            |r| r.get(0),
        )?)
    }
}

impl Session<'_> {
    pub(super) fn ordered_window(
        &self,
        index: &Index<'_>,
        v: &Value,
        anchor: Option<&Value>,
        identity: &str,
        exact: bool,
        backward: bool,
    ) -> Result<(Vec<String>, i64, bool)> {
        let order = v["orderBy"].as_str().unwrap_or("createdAt");
        let grouped = v["grouped"] == true;
        let name = if grouped {
            format!("!{order}")
        } else {
            order.to_owned()
        };
        let column = index.fields.get(&name).ok_or(ARG)?;
        let mut predicate = Predicate::build(index, v)?;
        let mut dependency = None;
        if let Some(link) = v.get("related") {
            let key = string(link, "typeKey");
            require(
                self.authority
                    .field(string(v, "typeKey"), string(link, "source"), false)
                    && self.authority.field(key, string(link, "owner"), false)
                    && self.authority.field(key, string(link, "until"), false)
                    && self.authority.field(key, string(link, "field"), false),
                DENY,
            )?;
            let plan = typed::schema(&index.snapshot.state, &self.module, key)?;
            let mut relation = self.secondary(index.snapshot, link, plan.as_ref())?;
            relation.revision = index.snapshot.related_revision.ok_or(ARG)?;
            predicate.relation(index, &relation, link)?;
            let (_, watermark) = relation.ready(self.root)?;
            dependency = Some((relation, watermark));
        }
        let (db, head) = index.ready(self.root)?;
        if let Some((relation, watermark)) = dependency {
            require(relation.read_head(&db)? == Some(watermark), CHANGED)?;
        }
        let seek = Seek {
            db: &db,
            index,
            column,
            predicate,
            ranges: Ranges::plan(column, order, v)?,
            deleted: v["deleted"] == true,
            descending: v["descending"] == true,
        };
        let anchor = anchor.map(|a| string(a, identity));
        let around = v["around"].is_string() && anchor.is_some();
        let limit = v["limit"].as_u64().unwrap_or(25) as usize + 1;
        if let Some(candidates) = seek.sparse(v, order)? {
            return seek.shortlist(candidates, anchor, backward, around, limit);
        }
        let total = if !exact {
            0
        } else if seek.predicate.expression.is_empty() {
            if seek.deleted {
                head.deleted
            } else {
                head.live
            }
        } else {
            seek.count()?
        };
        let prior = around && !seek.query(anchor, true, false, 1)?.is_empty();
        let mut ids = seek.query(anchor, backward, around, limit)?;
        if around && ids.is_empty() && prior {
            ids = seek.query(None, true, false, limit)?;
            ids.reverse();
            if ids.len() == limit {
                ids.remove(0);
            }
            return Ok((ids, total, prior));
        }
        Ok((ids, total, prior))
    }
}
