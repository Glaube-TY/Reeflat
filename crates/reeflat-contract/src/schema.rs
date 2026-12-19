use crate::wire::{Checked, SAFE, canonical, number_text};
use bigdecimal::BigDecimal;
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};

pub const INVALID_SCHEMA: &str = "invalid_operation_schema";
use serde::Serialize;

pub fn plugin_key(name: &str) -> bool {
    name.len() <= 128
        && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name.split(['.', '-', '_']).all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
        })
}
pub fn operation_id(name: &str) -> bool {
    name.split_once('/')
        .map_or_else(|| plugin_key(name), |(a, b)| plugin_key(a) && plugin_key(b))
}

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOperationPolicy {
    pub safety: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub outcome: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allocate: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub use_result: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub staging: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub preserve_request_id: bool,
}
impl AgentOperationPolicy {
    pub fn decode(raw: &Value, input: &OperationSchema) -> Option<Self> {
        let fields = raw.as_object()?;
        let safety = raw["safety"].as_str()?;
        if !matches!(safety, "routine" | "high-impact") {
            return None;
        }
        let mut policy = Self {
            safety: safety.into(),
            ..Self::default()
        };
        if let Some(use_result) = fields.get("useResult") {
            policy.staging = fields.contains_key("staging");
            if use_result != true
                || policy.staging && (raw["staging"] != true || safety != "routine")
                || fields.len() != 2 + usize::from(policy.staging)
            {
                return None;
            }
            policy.use_result = true;
            return Some(policy);
        }
        if fields.keys().any(|k| {
            !matches!(
                k.as_str(),
                "safety" | "outcome" | "preserveRequestId" | "allocate"
            )
        }) {
            return None;
        }
        policy.outcome = raw["outcome"].as_str()?.into();
        if !plugin_key(&policy.outcome) || input.properties.get("requestId")?.kind != "string" {
            return None;
        }
        if let Some(keep) = fields.get("preserveRequestId") {
            if keep != true || !input.required.iter().any(|key| key == "requestId") {
                return None;
            }
            policy.preserve_request_id = true;
        }
        if let Some(items) = fields.get("allocate") {
            policy.allocate = strings(items, 4)?;
            for name in &policy.allocate {
                if name == "requestId" || input.properties.get(name)?.kind != "string" {
                    return None;
                }
            }
        }
        Some(policy)
    }
}

#[derive(Default, Clone, Serialize)]
pub struct EnvironmentSupport {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub backends: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub frontends: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}
const BACKENDS: &[&str] = &[
    "windows", "linux", "darwin", "android", "ios", "harmony", "docker",
];
const FRONTENDS: &[&str] = &[
    "desktop",
    "mobile",
    "browser-desktop",
    "browser-mobile",
    "service",
];
impl EnvironmentSupport {
    pub fn preserves(&self, child: &Self, previous: &Self, previous_child: &Self) -> bool {
        let mut required = previous.capabilities.clone();
        required.extend_from_slice(&previous_child.capabilities);
        BACKENDS.iter().all(|backend| {
            FRONTENDS.iter().all(|frontend| {
                let supports =
                    |environment: &Self| environment.supports(backend, frontend, &required);
                !supports(previous)
                    || !supports(previous_child)
                    || supports(self) && supports(child)
            })
        })
    }
    pub fn decode(raw: &Value) -> Option<Self> {
        let fields = raw.as_object()?;
        if fields.is_empty() {
            return None;
        }
        let mut support = Self::default();
        for (name, items) in fields {
            let (slot, allowed): (_, &[&str]) = match name.as_str() {
                "backends" => (&mut support.backends, BACKENDS),
                "frontends" => (&mut support.frontends, FRONTENDS),
                "capabilities" => (&mut support.capabilities, &[]),
                _ => return None,
            };
            *slot = strings(items, 64)?;
            if slot.is_empty()
                || slot.iter().any(|n| {
                    !plugin_key(n) || !allowed.is_empty() && !allowed.contains(&n.as_str())
                })
            {
                return None;
            }
        }
        Some(support)
    }
    pub fn supports(&self, backend: &str, frontend: &str, capabilities: &[String]) -> bool {
        (self.backends.is_empty() || self.backends.iter().any(|v| v == backend))
            && (self.frontends.is_empty() || self.frontends.iter().any(|v| v == frontend))
            && self.capabilities.iter().all(|c| capabilities.contains(c))
    }
}

#[derive(Default, Debug)]
pub struct OperationSchema {
    source: Vec<u8>,
    kind: String,
    properties: BTreeMap<String, Arc<Self>>,
    required: Vec<String>,
    items: Option<Box<Self>>,
    entries: Vec<Value>,
    lower: Option<BigDecimal>,
    upper: Option<BigDecimal>,
    choices: Vec<Self>,
}

fn number(value: &Value) -> Option<BigDecimal> {
    number_text(value.as_number()?).parse().ok()
}
fn safe(n: &BigDecimal) -> bool {
    n.is_integer() && n >= &BigDecimal::from(-SAFE) && n <= &BigDecimal::from(SAFE)
}
fn equal(a: &Value, b: &Value) -> bool {
    if a.is_number() {
        b.is_number() && number(a) == number(b)
    } else {
        a == b
    }
}
fn strings(value: &Value, max: usize) -> Option<Vec<String>> {
    let items = value.as_array()?;
    if items.len() > max {
        return None;
    }
    let mut names = Vec::new();
    for item in items {
        let name = item.as_str()?.to_owned();
        if names.contains(&name) {
            return None;
        }
        names.push(name)
    }
    Some(names)
}
fn bounded(min: &Option<BigDecimal>, max: &Option<BigDecimal>) -> bool {
    matches!((min,max),(Some(a),Some(b)) if a>b)
}
fn within(a: &Option<BigDecimal>, b: &Option<BigDecimal>) -> bool {
    a.is_none() || b.is_some() && !bounded(a, b)
}
fn join(parent: &str, (child, rule): (String, &'static str)) -> (String, &'static str) {
    (
        if child.is_empty() {
            parent.into()
        } else {
            format!("{parent}.{child}")
        },
        rule,
    )
}

impl Serialize for OperationSchema {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let raw: &serde_json::value::RawValue =
            serde_json::from_slice(&self.source).map_err(serde::ser::Error::custom)?;
        raw.serialize(serializer)
    }
}
impl OperationSchema {
    pub fn from_source(source: &[u8]) -> Checked<Self> {
        Self::decode(&crate::wire::decode_value(source).map_err(|_| INVALID_SCHEMA)?)
    }
    pub fn decode(value: &Value) -> Checked<Self> {
        if canonical(value).map_err(|_| INVALID_SCHEMA)?.len() > 8192 {
            return Err(INVALID_SCHEMA);
        }
        Self::parse(value, 0, &mut 0).ok_or(INVALID_SCHEMA)
    }
    pub fn source(&self) -> &[u8] {
        &self.source
    }
    fn parse(value: &Value, depth: usize, nodes: &mut usize) -> Option<Self> {
        *nodes += 1;
        if depth > 8 || *nodes > 256 {
            return None;
        }
        let fields = value.as_object()?;
        let mut schema = Self {
            source: canonical(value).ok()?,
            kind: value["type"].as_str().unwrap_or_default().into(),
            ..Self::default()
        };
        let allowed: &[&str] = match schema.kind.as_str() {
            "" if !fields.contains_key("type") && fields.len() <= 1 => &["enum", "oneOf"],
            "object" => {
                let properties = value["properties"].as_object()?;
                if properties.len() > 64 || value["additionalProperties"] != false {
                    return None;
                }
                for (name, field) in properties {
                    if name.is_empty() || name.encode_utf16().count() > 128 {
                        return None;
                    }
                    schema.properties.insert(
                        name.clone(),
                        Arc::new(Self::parse(field, depth + 1, nodes)?),
                    );
                }
                schema.require(&value["required"])?;
                &[
                    "type",
                    "properties",
                    "required",
                    "additionalProperties",
                    "oneOf",
                ]
            }
            "array" => {
                schema.items = Some(Box::new(Self::parse(&value["items"], depth + 1, nodes)?));
                &["type", "items"]
            }
            "null" | "boolean" => &["type", "enum"],
            "string" | "number" | "integer" => {
                let length = schema.kind == "string";
                let keys = if length {
                    &["type", "enum", "minLength", "maxLength"]
                } else {
                    &["type", "enum", "minimum", "maximum"]
                };
                for (name, slot) in [(keys[2], &mut schema.lower), (keys[3], &mut schema.upper)] {
                    if let Some(raw) = fields.get(name) {
                        let n = number(raw)?;
                        if (schema.kind == "integer" && !safe(&n))
                            || length
                                && (!n.is_integer()
                                    || !(BigDecimal::from(0)..=BigDecimal::from(65536))
                                        .contains(&n))
                        {
                            return None;
                        }
                        *slot = Some(n)
                    }
                }
                if bounded(&schema.lower, &schema.upper) {
                    return None;
                }
                keys
            }
            _ => return None,
        };
        if fields.keys().any(|name| !allowed.contains(&name.as_str())) {
            return None;
        }
        if let Some(raw) = fields.get("enum") {
            let entries = raw.as_array()?;
            if !(1..=32).contains(&entries.len()) {
                return None;
            }
            for (index, item) in entries.iter().enumerate() {
                if item.is_array()
                    || item.is_object()
                    || !schema.accepts(item)
                    || entries[..index].iter().any(|old| equal(old, item))
                {
                    return None;
                }
            }
            schema.entries = entries.clone();
        }
        if let Some(raw) = fields.get("oneOf") {
            let options = raw.as_array()?;
            if !(2..=8).contains(&options.len()) {
                return None;
            }
            for option in options {
                let branch = if schema.kind.is_empty() {
                    Self::parse(option, depth + 1, nodes)?
                } else {
                    *nodes += 1;
                    let branch = option.as_object()?;
                    if *nodes > 256
                        || depth == 8
                        || branch.is_empty()
                        || branch
                            .keys()
                            .any(|k| !matches!(k.as_str(), "required" | "properties"))
                    {
                        return None;
                    }
                    let mut child = Self {
                        kind: "object".into(),
                        properties: schema.properties.clone(),
                        required: schema.required.clone(),
                        ..Self::default()
                    };
                    if let Some(required) = branch.get("required") {
                        child.require(required)?
                    }
                    if let Some(raw) = branch.get("properties") {
                        for (name, field) in raw.as_object()? {
                            let parent = child.properties.get(name)?;
                            let narrowed = Self::parse(field, depth + 2, nodes)?;
                            if !parent.includes(&narrowed) {
                                return None;
                            }
                            child.properties.insert(name.clone(), Arc::new(narrowed));
                        }
                    }
                    child
                };
                schema.choices.push(branch);
            }
        }
        Some(schema)
    }
    fn require(&mut self, value: &Value) -> Option<()> {
        for key in strings(value, self.properties.len())? {
            self.properties.get(&key)?;
            if !self.required.contains(&key) {
                self.required.push(key)
            }
        }
        Some(())
    }
    pub fn accepts(&self, value: &Value) -> bool {
        self.input_violation(value).is_none()
    }
    pub fn input_violation(&self, value: &Value) -> Option<(String, &'static str)> {
        let fail = |rule| Some((String::new(), rule));
        match self.kind.as_str() {
            "null" if !value.is_null() => return fail("type"),
            "boolean" if !value.is_boolean() => return fail("type"),
            "number" | "integer" | "string" => {
                let length = self.kind == "string";
                let n = if length {
                    let Some(text) = value.as_str() else {
                        return fail("type");
                    };
                    BigDecimal::from(text.chars().count() as u64)
                } else {
                    let Some(n) = number(value) else {
                        return fail("type");
                    };
                    if self.kind == "integer" && !safe(&n) {
                        return fail("type");
                    }
                    n
                };
                if self.lower.as_ref().is_some_and(|min| &n < min) {
                    return fail(if length { "minLength" } else { "minimum" });
                }
                if self.upper.as_ref().is_some_and(|max| &n > max) {
                    return fail(if length { "maxLength" } else { "maximum" });
                }
            }
            "array" => {
                let Some(items) = value.as_array() else {
                    return fail("type");
                };
                for (index, item) in items.iter().enumerate() {
                    if let Some(err) = self.items.as_ref()?.input_violation(item) {
                        return Some(join(&index.to_string(), err));
                    }
                }
            }
            "object" => {
                let Some(fields) = value.as_object() else {
                    return fail("type");
                };
                for name in &self.required {
                    if !fields.contains_key(name) {
                        return Some((name.clone(), "required"));
                    }
                }
                for (name, item) in fields {
                    let Some(field) = self.properties.get(name) else {
                        return Some((name.clone(), "additionalProperties"));
                    };
                    if let Some(err) = field.input_violation(item) {
                        return Some(join(name, err));
                    }
                }
            }
            _ => (),
        }
        if !self.entries.is_empty() && !self.entries.iter().any(|v| equal(v, value)) {
            return fail("enum");
        }
        if !self.choices.is_empty()
            && self
                .choices
                .iter()
                .filter(|choice| choice.accepts(value))
                .take(2)
                .count()
                != 1
        {
            return fail("oneOf");
        }
        None
    }
    pub fn includes(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) || !self.source.is_empty() && self.source == other.source {
            return true;
        }
        if !other.entries.is_empty() {
            return other.entries.iter().all(|v| self.accepts(v));
        }
        if !other.choices.is_empty() {
            return other.choices.iter().all(|c| self.includes(c));
        }
        if !self.choices.is_empty() {
            let mut found = false;
            for c in &self.choices {
                if !found && c.includes(other) {
                    found = true
                } else if !c.disjoint(other) {
                    return false;
                }
            }
            return found;
        }
        if !self.entries.is_empty() {
            return other.kind == "null" && self.accepts(&Value::Null)
                || other.kind == "boolean"
                    && self.accepts(&Value::Bool(true))
                    && self.accepts(&Value::Bool(false));
        }
        if self.kind.is_empty() {
            return true;
        }
        if self.kind != other.kind && !(self.kind == "number" && other.kind == "integer") {
            return false;
        }
        match self.kind.as_str() {
            "number" | "integer" | "string" => {
                within(&self.lower, &other.lower)
                    && (self.upper.is_none()
                        || other.upper.is_some() && !bounded(&other.upper, &self.upper))
            }
            "object" => {
                self.required.iter().all(|n| other.required.contains(n))
                    && other
                        .properties
                        .iter()
                        .all(|(n, p)| self.properties.get(n).is_some_and(|own| own.includes(p)))
            }
            "array" => self
                .items
                .as_ref()
                .zip(other.items.as_ref())
                .is_some_and(|(a, b)| a.includes(b)),
            _ => true,
        }
    }
    pub fn disjoint(&self, other: &Self) -> bool {
        if !self.entries.is_empty() {
            return self.entries.iter().all(|v| !other.accepts(v));
        }
        if !other.entries.is_empty() {
            return other.disjoint(self);
        }
        if !self.choices.is_empty() {
            return self.choices.iter().all(|c| c.disjoint(other));
        }
        if !other.choices.is_empty() {
            return other.disjoint(self);
        }
        if self.kind.is_empty() || other.kind.is_empty() {
            return false;
        }
        if self.kind != other.kind
            && !matches!(
                (self.kind.as_str(), other.kind.as_str()),
                ("integer", "number") | ("number", "integer")
            )
        {
            return true;
        }
        match self.kind.as_str() {
            "number" | "integer" | "string" => {
                bounded(&self.lower, &other.upper) || bounded(&other.lower, &self.upper)
            }
            "object" => [(self, other), (other, self)].iter().any(|(a, b)| {
                a.required.iter().any(|n| {
                    b.properties
                        .get(n)
                        .is_none_or(|field| a.properties[n].disjoint(field))
                })
            }),
            _ => false,
        }
    }
    pub fn matches_agent_receipt(&self, receipt: &Self) -> bool {
        receipt.properties.get("requestId").is_some_and(|id| {
            id.kind == "string"
                && self
                    .properties
                    .get("requestId")
                    .is_some_and(|from| id.includes(from))
        }) && receipt.required.iter().all(|n| {
            n == "requestId"
                || self.required.contains(n) && receipt.properties[n].includes(&self.properties[n])
        })
    }
}
