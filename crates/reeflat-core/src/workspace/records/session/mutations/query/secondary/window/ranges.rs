use super::*;

#[derive(Clone, Eq, PartialEq, PartialOrd, Ord)]
enum Edge {
    Start,
    Number(i64, i8),
    Text(String, i8),
    End,
}
impl Edge {
    fn from(key: &Sql, side: i8) -> Result<Self> {
        Ok(match key {
            Sql::Integer(n) => Self::Number(*n, side),
            Sql::Text(text) => Self::Text(text.clone(), side),
            _ => return Err(ARG),
        })
    }
    fn append(&self, key: &str, lower: bool, sql: &mut String, args: &mut Vec<Sql>) {
        let (value, side) = match self {
            Self::Number(n, side) => (Sql::Integer(*n), *side),
            Self::Text(s, side) => (Sql::Text(s.clone()), *side),
            _ => return,
        };
        let op = match (lower, side < 0) {
            (true, true) => ">=",
            (true, false) => ">",
            (false, true) => "<",
            (false, false) => "<=",
        };
        sql.push_str(&format!(" AND {key}{op}?"));
        args.push(value);
    }
}
#[derive(Clone)]
struct Span {
    low: Edge,
    high: Edge,
}
impl Span {
    fn bound(&mut self, column: &Column, test: &Value) -> Result<()> {
        let Some((op, key)) = column.range(test) else {
            return Ok(());
        };
        let position = |side| {
            if column.id.starts_with('!') {
                let created = if side < 0 { i64::MIN } else { i64::MAX };
                Ok(Edge::Text(column.group_key(&test["value"], created)?, side))
            } else {
                Edge::from(&key, side)
            }
        };
        if matches!(op, "=" | ">" | ">=") {
            let edge = position(if op == ">" { 1 } else { -1 })?;
            if edge > self.low {
                self.low = edge;
            }
        }
        if matches!(op, "=" | "<" | "<=") {
            let edge = position(if op == "<" { -1 } else { 1 })?;
            if edge < self.high {
                self.high = edge;
            }
        }
        Ok(())
    }
}
pub(super) struct Ranges {
    spans: Vec<Span>,
    missing: bool,
}
impl Ranges {
    pub(super) fn plan(column: &Column, order: &str, request: &Value) -> Result<Self> {
        let grouped = column.id.starts_with('!');
        let mut spans = Vec::new();
        let mut missing = false;
        let groups = request["anyFilters"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        for branch in 0..groups.len().max(1) {
            let mut span = Span {
                low: Edge::Start,
                high: if grouped {
                    Edge::Text("z".into(), -1)
                } else {
                    Edge::End
                },
            };
            let mut accept_missing = true;
            let mut accept_present = true;
            let common = request["filters"].as_array().into_iter().flatten();
            let tests = groups
                .get(branch)
                .and_then(Value::as_array)
                .into_iter()
                .flatten();
            for test in common.chain(tests).filter(|f| f["field"] == order) {
                match string(test, "op") {
                    "eq" if test["value"].is_null() => accept_present = false,
                    "ne" if !test["value"].is_null() => (),
                    _ => {
                        accept_missing = false;
                        span.bound(column, test)?;
                    }
                }
            }
            missing |= accept_missing;
            if accept_present && span.low < span.high {
                spans.push(span);
            }
        }
        if grouped && missing {
            spans.push(Span {
                low: Edge::Text("z".into(), -1),
                high: Edge::End,
            });
            missing = false;
        }
        spans.sort_by(|a, b| a.low.cmp(&b.low));
        let mut merged: Vec<Span> = Vec::new();
        for span in spans {
            if let Some(last) = merged.last_mut()
                && last.high >= span.low
            {
                if span.high > last.high {
                    last.high = span.high;
                }
            } else {
                merged.push(span);
            }
        }
        Ok(Self {
            spans: merged,
            missing,
        })
    }
    pub(super) fn select(
        &self,
        key: &str,
        missing: bool,
        bound: Option<(&Sql, &str)>,
        inclusive: bool,
        descending: bool,
        args: &mut Vec<Sql>,
        mut select: impl FnMut(&str, &[Sql]) -> Result<()>,
    ) -> Result<()> {
        let op = if descending { "<" } else { ">" };
        let equal = if inclusive { "=" } else { "" };
        if missing {
            if self.missing {
                if let Some((_, id)) = bound {
                    args.push(Sql::Text(id.into()));
                    select(&format!(" AND entity_id{op}{equal}?"), args)?;
                } else {
                    select("", args)?;
                }
            }
            return Ok(());
        }
        let base = args.len();
        for position in 0..self.spans.len() {
            let mut span = self.spans[if descending {
                self.spans.len() - 1 - position
            } else {
                position
            }]
            .clone();
            if let Some((value, id)) = bound {
                let point = Edge::from(value, 0)?;
                if span.low < point && point < span.high {
                    args.push(value.clone());
                    args.push(Sql::Text(id.into()));
                    select(&format!(" AND {key}=? AND entity_id{op}{equal}?"), args)?;
                    args.truncate(base);
                }
                if descending {
                    span.high = span.high.min(Edge::from(value, -1)?);
                } else {
                    span.low = span.low.max(Edge::from(value, 1)?);
                }
            }
            if span.low >= span.high {
                continue;
            }
            let mut clause = String::new();
            span.low.append(key, true, &mut clause, args);
            span.high.append(key, false, &mut clause, args);
            select(&clause, args)?;
            args.truncate(base);
        }
        Ok(())
    }
}
