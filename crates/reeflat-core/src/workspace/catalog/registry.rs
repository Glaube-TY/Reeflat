use super::*;
use std::ops::Bound::{Excluded, Included, Unbounded};

#[derive(Default)]
pub(super) struct Registry {
    values: BTreeMap<String, Value>,
    revision: u64,
    plugins: BTreeSet<String>,
    themes: BTreeSet<String>,
    surfaces: BTreeSet<String>,
    terms: BTreeMap<String, BTreeSet<String>>,
}

impl std::ops::Deref for Registry {
    type Target = BTreeMap<String, Value>;
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}

fn terms(text: &str) -> impl Iterator<Item = String> + '_ {
    text.char_indices().flat_map(move |(i, _)| {
        let suffix = &text[i..];
        suffix
            .char_indices()
            .take(3)
            .map(move |(end, c)| suffix[..end + c.len_utf8()].to_string())
    })
}

fn label(record: &Value, key: &str) -> String {
    let names = &record["descriptor"]["name"];
    format!(
        "{}{}\0{}{}",
        string(names, "zh"),
        key,
        string(names, "en"),
        key
    )
    .to_lowercase()
}

impl Registry {
    pub(super) fn insert(&mut self, key: String, value: Value) {
        self.remove(&key);
        self.revision += 1;
        if value["descriptor"]["runtime"] == "static" {
            self.themes.insert(key.clone());
        } else {
            self.plugins.insert(key.clone());
            if value["source"] == "bundled" {
                self.surfaces.insert(key.clone());
            }
        }
        for term in terms(&label(&value, &key)) {
            self.terms.entry(term).or_default().insert(key.clone());
        }
        self.values.insert(key, value);
    }
    pub(super) fn remove(&mut self, key: &str) {
        if let Some(entry) = self.values.remove(key) {
            self.revision += 1;
            self.themes.remove(key);
            self.plugins.remove(key);
            self.surfaces.remove(key);
            for term in terms(&label(&entry, key)) {
                if let Some(posting) = self.terms.get_mut(&term) {
                    posting.remove(key);
                    if posting.is_empty() {
                        self.terms.remove(&term);
                    }
                }
            }
        }
    }
}

pub(super) struct RegistryPage {
    pub(super) rows: Vec<(String, Value)>,
    pub(super) previous: Value,
    pub(super) next: Value,
    revision: u64,
    trusted: bool,
}

impl Host {
    pub(super) fn registry_page(
        &self,
        v: &Value,
        kind: &str,
        limit: usize,
    ) -> Result<RegistryPage> {
        let trusted = self.permitted();
        let registry = self.registry.lock().unwrap();
        let revision = registry.revision;
        let query = string(v, "query").trim().to_lowercase();
        let surfaces = v["surfaces"] == true;
        let key = string(v, "key");
        let locale = string(v, "locale");
        let scope = json!([
            "extensions",
            self.context,
            revision,
            trusted,
            kind,
            limit,
            query,
            surfaces,
            key,
            locale
        ]);
        let seek = self.root.page_seek(&scope, &v["cursor"])?;
        let around = string(v, "around");
        require(
            (around.is_empty() || seek.is_none())
                && (!surfaces || kind == "plugin")
                && (key.is_empty() || seek.is_none() && around.is_empty()),
            INVALID,
        )?;
        let index = if kind == "theme" {
            &registry.themes
        } else if surfaces {
            &registry.surfaces
        } else {
            &registry.plugins
        };
        let empty = BTreeSet::new();
        let keys = if query.is_empty() {
            index
        } else {
            registry
                .terms
                .get(&query.chars().take(3).collect::<String>())
                .unwrap_or(&empty)
        };
        let matches = |id: &&String| {
            index.contains(*id)
                && (query.is_empty()
                    || format!(
                        "{}{}",
                        string(&registry.values[*id]["descriptor"]["name"], locale),
                        id
                    )
                    .to_lowercase()
                    .contains(&query))
        };
        let mut selected = vec![];
        if !key.is_empty() {
            if let Some(found) = keys.get(key).filter(matches) {
                selected.push(found);
            }
        } else if let Some((last, reverse)) = seek {
            if reverse {
                selected.extend(
                    keys.range((Unbounded, Excluded(last)))
                        .rev()
                        .filter(matches)
                        .take(limit),
                );
                selected.reverse();
            } else {
                selected.extend(
                    keys.range((Excluded(last), Unbounded))
                        .filter(matches)
                        .take(limit),
                );
            }
        } else {
            if !around.is_empty() {
                selected.extend(
                    keys.range((Unbounded, Excluded(around.to_owned())))
                        .rev()
                        .filter(matches)
                        .take(limit / 2),
                );
                selected.reverse();
            }
            selected.extend(
                keys.range((Included(around.to_owned()), Unbounded))
                    .filter(matches)
                    .take(limit - selected.len()),
            );
        }
        let mut previous = Value::Null;
        let mut next = Value::Null;
        if key.is_empty() {
            if let Some(&first) = selected.first()
                && keys
                    .range((Unbounded, Excluded(first.clone())))
                    .rev()
                    .any(|id| matches(&id))
            {
                previous = self.root.page_ticket(&scope, first, true)?;
            }
            if let Some(&last) = selected.last()
                && keys
                    .range((Excluded(last.clone()), Unbounded))
                    .any(|id| matches(&id))
            {
                next = self.root.page_ticket(&scope, last, false)?;
            }
        }
        let rows = selected
            .into_iter()
            .map(|id| (id.clone(), registry.values[id].clone()))
            .collect();
        Ok(RegistryPage {
            rows,
            previous,
            next,
            revision,
            trusted,
        })
    }

    pub(super) fn registry_current(&self, page: &RegistryPage) -> Result<()> {
        require(
            page.trusted == self.permitted()
                && page.revision == self.registry.lock().unwrap().revision,
            CONFLICT,
        )
    }
}
