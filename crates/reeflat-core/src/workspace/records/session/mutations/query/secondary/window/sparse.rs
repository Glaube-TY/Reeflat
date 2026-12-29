use super::*;

const PROBE: usize = 64;

impl Seek<'_> {
    fn probe(&self, sql: &str, args: &[Sql]) -> Result<Option<Keys>> {
        let mut statement = self.db.prepare(sql)?;
        let mut ids = Keys::new();
        for id in statement.query_map(params_from_iter(args), |row| row.get::<_, String>(0))? {
            ids.insert(id?);
        }
        #[cfg(test)]
        {
            measurements::seek(&statement);
            measurements::explain(self.db, sql, params_from_iter(args))?;
        }
        Ok((ids.len() <= PROBE).then_some(ids))
    }
    fn candidates(&self, tests: &[Value], order: &str) -> Result<Option<Keys>> {
        let mut checked = Keys::new();
        for filter in tests {
            let name = string(filter, "field");
            let column = self.index.fields.get(name).ok_or(ARG)?;
            if filter["op"] == "contains"
                && !self.deleted
                && self.index.typed
                && self.index.fields.contains_key("createdAt")
                && self.index.fields.contains_key(&format!("@{}", column.id))
            {
                let phrase = search::substring(string(filter, "value"));
                if !phrase.is_empty() {
                    let query = format!(
                        "SELECT entity_id FROM record_search_fts WHERE record_search_fts MATCH ? AND collection=? AND field_id=? LIMIT {}",
                        PROBE + 1
                    );
                    let term = format!(
                        "z{} AND \"{phrase}\"",
                        self.index.group.replace('-', "").to_ascii_lowercase()
                    );
                    if let Some(ids) = self.probe(
                        &query,
                        &[
                            Sql::Text(term),
                            Sql::Text(self.index.group.clone()),
                            Sql::Text(column.id.clone()),
                        ],
                    )? {
                        return Ok(Some(ids));
                    }
                }
            }
            if name == order || !checked.insert(name.to_owned()) {
                continue;
            }
            let mut args = vec![
                Sql::Text(self.index.group.clone()),
                Sql::Text(column.id.clone()),
                Sql::Integer(self.deleted.into()),
            ];
            let (key, index) = if column.number() {
                ("number_key", "record_number_order")
            } else {
                ("text_key", "record_text_order")
            };
            let mut condition = String::new();
            let mut absent = false;
            for test in tests.iter().filter(|test| test["field"] == name) {
                if test["op"] == "eq" && test["value"].is_null() {
                    absent = true;
                } else if let Some((op, bound)) = column.range(test) {
                    args.push(bound);
                    condition.push_str(&format!(" AND {key}{op}?"));
                }
            }
            let (hint, where_clause) = if absent {
                if !condition.is_empty() {
                    return Ok(Some(Keys::new()));
                }
                (
                    "record_missing_order",
                    "number_key IS NULL AND text_key IS NULL".to_owned(),
                )
            } else if condition.is_empty() {
                continue;
            } else {
                (index, format!("{key} IS NOT NULL{condition}"))
            };
            let sql = format!(
                "SELECT entity_id FROM record_index_rows INDEXED BY {hint} WHERE collection=? AND field_id=? AND deleted=? AND {where_clause} LIMIT {}",
                PROBE + 1
            );
            if let Some(ids) = self.probe(&sql, &args)? {
                return Ok(Some(ids));
            }
        }
        Ok(None)
    }
    pub(super) fn sparse(&self, request: &Value, order: &str) -> Result<Option<Keys>> {
        if let Some(common) = request["filters"].as_array()
            && let Some(ids) = self.candidates(common, order)?
        {
            return Ok(Some(ids));
        }
        let Some(groups) = request["anyFilters"]
            .as_array()
            .filter(|groups| !groups.is_empty())
        else {
            return Ok(None);
        };
        let mut union = Keys::new();
        for group in groups {
            let Some(ids) = self.candidates(group.as_array().ok_or(ARG)?, order)? else {
                return Ok(None);
            };
            union.extend(ids);
            if union.len() > PROBE {
                return Ok(None);
            }
        }
        Ok(Some(union))
    }
    pub(super) fn shortlist(
        &self,
        candidates: Keys,
        anchor: Option<&str>,
        backward: bool,
        around: bool,
        limit: usize,
    ) -> Result<(Vec<String>, i64, bool)> {
        if candidates.is_empty() {
            return Ok((Vec::new(), 0, false));
        }
        let key = if self.column.number() && !self.column.id.starts_with('!') {
            "number_key"
        } else {
            "text_key"
        };
        let sql = format!(
            "SELECT entity_id,{key} FROM record_index_rows o WHERE collection=? AND field_id=? AND deleted=? AND entity_id IN ({}){}",
            vec!["?"; candidates.len()].join(","),
            self.predicate.expression
        );
        let mut args = vec![
            Sql::Text(self.index.group.clone()),
            Sql::Text(self.column.id.clone()),
            Sql::Integer(self.deleted.into()),
        ];
        args.extend(candidates.into_iter().map(Sql::Text));
        let values = || params_from_iter(args.iter().chain(&self.predicate.arguments));
        let mut statement = self.db.prepare(&sql)?;
        let mut matched = Vec::new();
        for entry in statement.query_map(values(), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Sql>(1)?))
        })? {
            matched.push(entry?);
        }
        #[cfg(test)]
        {
            measurements::seek(&statement);
            measurements::explain(self.db, &sql, values())?;
        }
        matched.sort_unstable_by(|(a, x), (b, y)| {
            let order = match (x, y) {
                (Sql::Null, Sql::Null) => Ordering::Equal,
                (Sql::Null, _) => return Ordering::Greater,
                (_, Sql::Null) => return Ordering::Less,
                (Sql::Integer(l), Sql::Integer(r)) => l.cmp(r),
                (Sql::Text(l), Sql::Text(r)) => l.cmp(r),
                _ => Ordering::Equal,
            }
            .then_with(|| a.cmp(b));
            if self.descending {
                order.reverse()
            } else {
                order
            }
        });
        let total = matched.len() as i64;
        let position = anchor.and_then(|key| matched.iter().position(|(id, _)| id == key));
        require(around || anchor.is_none() || position.is_some(), CONFLICT)?;
        let ids = if backward {
            matched[..position.ok_or(ARG)?]
                .iter()
                .rev()
                .take(limit)
                .map(|(id, _)| id.clone())
                .collect()
        } else {
            let start = position.map_or(0, |p| p + usize::from(!around));
            matched[start..]
                .iter()
                .take(limit)
                .map(|(id, _)| id.clone())
                .collect()
        };
        Ok((ids, total, position.is_some_and(|i| i > 0)))
    }
}
