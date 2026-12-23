use crate::{
    identity::valid_id,
    wire::{Checked, SAFE, to_json},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use time::{PrimitiveDateTime, macros::format_description};

pub const INVALID: &str = "invalid_fact";
pub const DENIED: &str = "access_denied";
pub const REUSE: &str = "identity_reused";
pub const CONFLICT: &str = "revision_conflict";
pub const REQUIRED: &str = "required_on_create";
pub const SUCCESSOR: &str = "successor_required";
pub const BASIS: &str = "missing_read_basis";
pub const PARENT: &str = "missing_parent";
pub const MAX_OBJECT_BYTES: i64 = 64 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IdentityKind {
    Dataset,
    Collection,
    Field,
    Option,
    Element,
    Record,
    Attachment,
    Version,
    Object,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Identity {
    pub kind: IdentityKind,
    #[serde(rename = "ID")]
    pub id: String,
    pub source: String,
    pub parent: String,
    pub created_by: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Description {
    #[serde(flatten)]
    pub identity: Identity,
    pub title: String,
    pub position: i64,
    pub retired: bool,
}
#[derive(Default)]
pub struct Registry(BTreeMap<String, Identity>);

pub struct SourceBinding {
    pub source_id: String,
    pub installation_id: String,
}

impl SourceBinding {
    pub fn register(&self, registry: &mut Registry, next: Identity) -> Checked<()> {
        let installation = &self.installation_id;
        if !valid_id(&self.source_id)
            || self.source_id != next.source
            || !installation.is_empty()
                && (!valid_id(installation)
                    || installation == &self.source_id
                    || installation == &next.id)
        {
            return Err(DENIED);
        }
        registry.register(next)
    }
}

impl Registry {
    pub fn register(&mut self, next: Identity) -> Checked<()> {
        use IdentityKind::*;
        if ![&next.id, &next.created_by, &next.source]
            .iter()
            .all(|id| valid_id(id))
            || next.source == next.id
            || next.id == next.created_by
        {
            return Err(INVALID);
        }
        if let Some(prior) = self.0.get(&next.id) {
            return if prior == &next { Ok(()) } else { Err(REUSE) };
        }
        let parent = self.0.get(&next.parent).map(|item| &item.kind);
        let accepted = match next.kind {
            Dataset => next.parent.is_empty(),
            Collection | Attachment | Object => parent == Some(&Dataset),
            Field | Record => parent == Some(&Collection),
            Element | Option => parent == Some(&Field),
            Version => parent == Some(&Attachment),
        };
        if !accepted {
            return Err(INVALID);
        }
        self.0.insert(next.id.clone(), next);
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub attachment_id: String,
    pub version_id: String,
    pub object_id: String,
    pub sha256: String,
    pub layout: String,
    pub bytes: i64,
}
impl Manifest {
    pub fn validate(&self) -> Checked<()> {
        if self.bytes > MAX_OBJECT_BYTES {
            return Err("object_too_large");
        }
        let ids = BTreeSet::from([&self.attachment_id, &self.version_id, &self.object_id]);
        if self.layout != "whole"
            || self.bytes < 0
            || self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || ids.len() != 3
            || !ids.iter().all(|id| valid_id(id))
        {
            return Err(INVALID);
        }
        Ok(())
    }
}

pub fn check_features(
    entry: &str,
    raw: Option<&[u8]>,
    supported: &BTreeSet<String>,
) -> Checked<()> {
    if !matches!(entry, "open" | "backup" | "restore" | "sync") {
        return Err(DENIED);
    }
    let Some(raw) = raw else {
        return Ok(());
    };
    let malformed = "malformed_required_features";
    let names: Vec<String> = serde_json::from_slice(raw).map_err(|_| malformed)?;
    let mut seen = BTreeSet::new();
    for name in &names {
        let (key, version) = name.split_once('@').ok_or(malformed)?;
        if !(1..=63).contains(&key.len())
            || !key.as_bytes()[0].is_ascii_lowercase()
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !(1..=9).contains(&version.len())
            || version.starts_with('0')
            || !version.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(malformed);
        }
        if !seen.insert(name) {
            return Err("duplicate_required_feature");
        }
    }
    if !names.iter().all(|name| supported.contains(name)) {
        return Err("unsupported_required_feature");
    }
    Ok(())
}

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    #[serde(rename = "")]
    Missing,
    Null,
    Clear,
    Text,
    Boolean,
    Integer,
    Decimal,
    Instant,
    Reference,
    Sequence,
    Set,
    Struct,
}

#[derive(Default, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default, deny_unknown_fields)]
pub struct Measure {
    pub unit: String,
    pub currency: String,
    pub additive: bool,
    pub scale: u16,
}

#[derive(Default, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default, deny_unknown_fields)]
pub struct BusinessTime {
    #[serde(rename = "UTC")]
    pub utc: String,
    pub precision: i64,
    pub zone: String,
    pub day: String,
}

impl BusinessTime {
    fn valid(&self) -> bool {
        let Some(body) = self.utc.strip_suffix('Z') else {
            return false;
        };
        let (whole, fraction) = body.split_once('.').unwrap_or((body, ""));
        if !(0..=9).contains(&self.precision)
            || whole.len() != 19
            || fraction.len() != self.precision as usize
            || !fraction.bytes().all(|b| b.is_ascii_digit())
            || body.ends_with('.')
            || self.zone == "Local"
        {
            return false;
        }
        let Ok(instant) = PrimitiveDateTime::parse(
            whole,
            format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]"),
        ) else {
            return false;
        };
        if self.zone.is_empty() || self.zone == "UTC" {
            return self.day.is_empty() || self.day == whole[..10];
        }
        let Ok(zone) = jiff::tz::TimeZone::get(&self.zone) else {
            return false;
        };
        if zone.iana_name() != Some(&self.zone) {
            return false;
        }
        let Ok(timestamp) = jiff::Timestamp::from_second(instant.assume_utc().unix_timestamp())
        else {
            return false;
        };
        self.day.is_empty() || timestamp.to_zoned(zone).date().to_string() == self.day
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Item {
    #[serde(rename = "ID")]
    pub id: String,
    pub value: Value,
}

#[derive(Default, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default, deny_unknown_fields)]
pub struct Value {
    pub kind: Kind,
    pub scalar: String,
    pub measure: Measure,
    pub time: BusinessTime,
    pub items: Option<Vec<Item>>,
    pub members: Option<BTreeMap<String, Value>>,
}
#[derive(Default, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default, deny_unknown_fields)]
pub struct Cell {
    pub head: String,
    pub value: Value,
}

impl Cell {
    pub fn validate(&self) -> Checked<()> {
        if if self.value.kind == Kind::Missing {
            !self.head.is_empty()
        } else {
            !valid_id(&self.head)
        } {
            return Err(INVALID);
        }
        self.value.validate()
    }
}
impl Value {
    pub fn validate(&self) -> Checked<()> {
        self.validate_at(0)
    }
    fn validate_at(&self, depth: usize) -> Checked<()> {
        use Kind::*;
        if depth > 8
            || !matches!(self.kind, Text | Boolean | Reference | Integer | Decimal)
                && !self.scalar.is_empty()
            || !matches!(self.kind, Integer | Decimal) && self.measure != Measure::default()
            || self.kind != Instant && self.time != BusinessTime::default()
            || !matches!(self.kind, Sequence | Set) && self.items.is_some()
            || self.kind != Struct && self.members.is_some()
        {
            return Err(INVALID);
        }
        let valid = match self.kind {
            Missing | Clear => depth == 0,
            Null | Text => true,
            Boolean => matches!(self.scalar.as_str(), "true" | "false"),
            Reference => valid_id(&self.scalar),
            Instant => self.time.valid(),
            Integer | Decimal => {
                let digits = self.scalar.strip_prefix('-').unwrap_or(&self.scalar);
                let currency = &self.measure.currency;
                (self.scalar == "0"
                    || !digits.is_empty()
                        && !digits.starts_with('0')
                        && digits.bytes().all(|b| b.is_ascii_digit()))
                    && (currency.is_empty()
                        || currency.len() == 3 && currency.bytes().all(|b| b.is_ascii_uppercase()))
                    && (self.kind == Decimal
                        || self.measure.scale == 0
                            && self
                                .scalar
                                .parse::<i64>()
                                .is_ok_and(|n| (-SAFE..=SAFE).contains(&n)))
            }
            Sequence | Set => {
                let items = self.items.as_ref().ok_or(INVALID)?;
                let mut seen = BTreeSet::new();
                (self.kind != Set || items.windows(2).all(|pair| pair[0].id < pair[1].id))
                    && items.iter().all(|item| {
                        valid_id(&item.id)
                            && seen.insert(&item.id)
                            && item.value.validate_at(depth + 1).is_ok()
                    })
            }
            Struct => self.members.as_ref().is_some_and(|members| {
                members
                    .iter()
                    .all(|(id, v)| valid_id(id) && v.validate_at(depth + 1).is_ok())
            }),
        };
        valid.then_some(()).ok_or(INVALID)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default, deny_unknown_fields)]
pub struct Definition {
    #[serde(rename = "ID")]
    pub id: String,
    pub kind: Kind,
    pub measure: Measure,
    pub required: bool,
    pub retired: bool,
    pub default: Option<Value>,
}
impl Definition {
    pub fn validate(&self) -> Checked<()> {
        use Kind::*;
        if !valid_id(&self.id) {
            return Err(INVALID);
        }
        match self.kind {
            Integer | Decimal => Value {
                kind: self.kind,
                measure: self.measure.clone(),
                scalar: "0".into(),
                ..Value::default()
            }
            .validate()?,
            Text | Boolean | Reference | Instant | Sequence | Set | Struct
                if self.measure == Measure::default() => {}
            _ => return Err(INVALID),
        }
        if let Some(value) = &self.default {
            if value.kind != self.kind || value.measure != self.measure {
                return Err(INVALID);
            }
            value.validate()?;
        }
        Ok(())
    }
    pub fn resolve(&self, cell: &Cell, creating: bool) -> Checked<Value> {
        self.validate()?;
        cell.validate()?;
        let v = &cell.value;
        match v.kind {
            Kind::Missing | Kind::Clear if self.default.is_some() => {
                Ok(self.default.clone().unwrap_or_default())
            }
            Kind::Missing | Kind::Clear | Kind::Null if creating && self.required => Err(REQUIRED),
            Kind::Missing | Kind::Clear => Ok(Value::default()),
            Kind::Null => Ok(v.clone()),
            _ if v.kind == self.kind && v.measure == self.measure => Ok(v.clone()),
            _ => Err(INVALID),
        }
    }
    pub fn can_widen(&self, next: &Self) -> bool {
        use Kind::*;
        if self.validate().is_err()
            || next.validate().is_err()
            || self.id != next.id
            || !self.required && next.required
        {
            return false;
        }
        if next.kind == Sequence
            && matches!(
                self.kind,
                Integer | Decimal | Text | Boolean | Reference | Instant
            )
        {
            return true;
        }
        let mut before = self.measure.clone();
        if before.scale > next.measure.scale {
            return false;
        }
        before.scale = next.measure.scale;
        before == next.measure
            && (self.kind == next.kind || self.kind == Integer && next.kind == Decimal)
    }
    pub fn evolve(&self, next: &Self, confirmed: bool) -> Checked<()> {
        self.validate()?;
        next.validate()?;
        if self.id == next.id {
            if !self.can_widen(next) {
                return Err(SUCCESSOR);
            }
        } else if !confirmed {
            return Err("confirmation_required");
        }
        Ok(())
    }
    pub fn widen(&self, next: &Self, mut cell: Cell, element_id: &str) -> Checked<Cell> {
        if !self.can_widen(next) {
            return Err(SUCCESSOR);
        }
        self.resolve(&cell, false)?;
        if matches!(cell.value.kind, Kind::Missing | Kind::Null | Kind::Clear) {
            return Ok(cell);
        }
        if next.kind == Kind::Sequence && self.kind != Kind::Sequence {
            if !valid_id(element_id) {
                return Err(INVALID);
            }
            cell.value = Value {
                kind: Kind::Sequence,
                items: Some(vec![Item {
                    id: element_id.into(),
                    value: cell.value,
                }]),
                ..Value::default()
            };
        } else if next.kind == Kind::Decimal {
            if cell.value.scalar != "0" {
                cell.value
                    .scalar
                    .push_str(&"0".repeat((next.measure.scale - self.measure.scale).into()));
            }
            cell.value.kind = Kind::Decimal;
            cell.value.measure = next.measure.clone();
        }
        Ok(cell)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct UniqueKey {
    pub dataset: String,
    pub collection: String,
    pub field: String,
    pub normalized: String,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Claim {
    pub key: UniqueKey,
    pub record: String,
    pub request: String,
}
pub fn contenders(claims: &[Claim]) -> (Vec<Claim>, Checked<()>) {
    let invalid = (Vec::new(), Err(INVALID));
    let Some(first) = claims.first() else {
        return invalid;
    };
    let key = &first.key;
    if ![&key.dataset, &key.collection, &key.field]
        .iter()
        .all(|id| valid_id(id))
        || key.normalized.is_empty()
    {
        return invalid;
    }
    let mut requests = BTreeMap::new();
    let mut conflict = false;
    for claim in claims {
        if claim.key != *key || !valid_id(&claim.record) || !valid_id(&claim.request) {
            return invalid;
        }
        if requests
            .insert(&claim.request, claim)
            .is_some_and(|prior| prior != claim)
        {
            return (Vec::new(), Err(REUSE));
        }
        conflict |= claim.record != first.record;
    }
    (
        requests.into_values().cloned().collect(),
        if conflict { Err(CONFLICT) } else { Ok(()) },
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Scope {
    pub subject: String,
    pub dataset: String,
    pub field: String,
    pub purpose: String,
    pub channel: String,
}
pub type Grants = BTreeSet<Scope>;
impl Scope {
    pub fn allowed(&self, declared: &Grants, granted: &Grants) -> bool {
        if ![&self.subject, &self.dataset, &self.field]
            .iter()
            .all(|id| valid_id(id))
            || !declared.contains(self)
            || !granted.contains(self)
        {
            return false;
        }
        match self.channel.as_str() {
            "local" | "external-api" => matches!(self.purpose.as_str(), "read" | "write"),
            "cross-plugin" | "search-index" | "search-snippet" | "ai-local" | "ai-outbound" => {
                self.purpose == "read"
            }
            "agent-write" => self.purpose == "write",
            "ai-schema" => self.purpose == "describe",
            _ => false,
        }
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default, deny_unknown_fields)]
pub struct Snapshot {
    pub dataset: String,
    pub collection: String,
    pub record: String,
    pub catalog: String,
    pub revision: i64,
    pub fields: BTreeMap<String, Definition>,
    pub cells: BTreeMap<String, Cell>,
    pub applied: BTreeMap<String, [u8; 32]>,
}
impl Snapshot {
    pub fn read_field(&self, scope: &Scope, declared: &Grants, granted: &Grants) -> Checked<Value> {
        if scope.dataset != self.dataset
            || scope.purpose != "read"
            || !scope.allowed(declared, granted)
        {
            return Err(DENIED);
        }
        let field = self
            .fields
            .get(&scope.field)
            .filter(|d| d.id == scope.field && !d.retired)
            .ok_or(DENIED)?;
        field.resolve(
            self.cells.get(&scope.field).unwrap_or(&Cell::default()),
            false,
        )
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default, deny_unknown_fields)]
pub struct Patch {
    pub request: String,
    pub author: String,
    pub dataset: String,
    pub collection: String,
    pub record: String,
    pub catalog: String,
    pub channel: String,
    pub strict: bool,
    pub revision: i64,
    pub read_heads: Option<BTreeMap<String, String>>,
    pub writes: Option<BTreeMap<String, Value>>,
    pub parents: Option<Vec<String>>,
}

impl Patch {
    pub fn signing_bytes(&self) -> Checked<Vec<u8>> {
        let mut message = b"reeflat/field-patch/1\n".to_vec();
        message.extend(to_json(self).map_err(|_| INVALID)?);
        Ok(message)
    }
    fn matches(&self, s: &Snapshot) -> bool {
        self.dataset == s.dataset && self.collection == s.collection && self.record == s.record
    }
    pub fn validate(&self, basis: &Snapshot, declared: &Grants, granted: &Grants) -> Checked<()> {
        if ![
            &self.author,
            &self.request,
            &self.dataset,
            &self.collection,
            &self.record,
            &self.catalog,
        ]
        .iter()
        .all(|id| valid_id(id))
        {
            return Err(INVALID);
        }
        if !self.matches(basis) {
            return Err(DENIED);
        }
        if self.catalog != basis.catalog {
            return Err(PARENT);
        }
        if !(1..=SAFE).contains(&basis.revision) {
            return Err(INVALID);
        }
        if self.strict {
            if self.revision <= 0 {
                return Err(BASIS);
            }
            if self.revision != basis.revision {
                return Err(CONFLICT);
            }
        } else if self.revision != 0 {
            return Err(INVALID);
        }
        let writes = self
            .writes
            .as_ref()
            .filter(|w| !w.is_empty())
            .ok_or(INVALID)?;
        let mut required = BTreeSet::from([&self.catalog]);
        let heads = self.read_heads.as_ref().ok_or(BASIS)?;
        for (id, head) in heads {
            let scope = Scope {
                subject: self.author.clone(),
                dataset: self.dataset.clone(),
                field: id.clone(),
                purpose: if writes.contains_key(id) {
                    "write"
                } else {
                    "read"
                }
                .into(),
                channel: self.channel.clone(),
            };
            if !scope.allowed(declared, granted)
                || !basis
                    .fields
                    .get(id)
                    .is_some_and(|f| f.id == *id && !f.retired && f.validate().is_ok())
            {
                return Err(DENIED);
            }
            let missing = Cell::default();
            let cell = basis.cells.get(id).unwrap_or(&missing);
            if *head == self.request || *head != cell.head || cell.validate().is_err() {
                return Err(PARENT);
            }
            if !head.is_empty() {
                required.insert(head);
            }
        }
        for (id, value) in writes {
            if !heads.contains_key(id) {
                return Err(BASIS);
            }
            let field = &basis.fields[id];
            if value.kind == Kind::Missing {
                return Err(INVALID);
            }
            value.validate()?;
            if matches!(value.kind, Kind::Null | Kind::Clear) {
                if field.required {
                    return Err(REQUIRED);
                }
            } else if value.kind != field.kind || value.measure != field.measure {
                return Err(INVALID);
            }
        }
        if !self.parents.iter().flatten().eq(required) {
            return Err("invalid_dependencies");
        }
        Ok(())
    }
    pub fn apply(
        &self,
        current: &Snapshot,
        declared: &Grants,
        granted: &Grants,
    ) -> Checked<Snapshot> {
        self.validate(current, declared, granted)?;
        self.apply_checked(current)
    }
    fn apply_checked(&self, current: &Snapshot) -> Checked<Snapshot> {
        if !(1..SAFE).contains(&current.revision) {
            return Err(INVALID);
        }
        let mut next = current.clone();
        for (id, value) in self.writes.iter().flatten() {
            next.cells.insert(
                id.clone(),
                Cell {
                    head: self.request.clone(),
                    value: value.clone(),
                },
            );
        }
        next.revision += 1;
        Ok(next)
    }
}

pub struct Authority {
    pub author: String,
    pub key: Vec<u8>,
    pub declared: Grants,
    pub granted: Grants,
}
impl Authority {
    pub fn verify(&self, patch: &Patch, signature: &[u8], basis: &Snapshot) -> Checked<()> {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let bad = "invalid_signature";
        if patch.author != self.author {
            return Err(bad);
        }
        let key = VerifyingKey::from_bytes(self.key.as_slice().try_into().map_err(|_| bad)?)
            .map_err(|_| bad)?;
        let signature = Signature::from_slice(signature).map_err(|_| bad)?;
        key.verify(&patch.signing_bytes()?, &signature)
            .map_err(|_| bad)?;
        patch.validate(basis, &self.declared, &self.granted)
    }
    pub fn replay(
        &self,
        patch: &Patch,
        signature: &[u8],
        basis: &Snapshot,
        current: &Snapshot,
    ) -> Checked<Snapshot> {
        self.verify(patch, signature, basis)?;
        if !patch.matches(current) {
            return Err(DENIED);
        }
        let digest: [u8; 32] = Sha256::digest(patch.signing_bytes()?).into();
        if let Some(old) = current.applied.get(&patch.request) {
            return if *old == digest {
                Ok(current.clone())
            } else {
                Err(REUSE)
            };
        }
        if patch.strict && patch.revision != current.revision {
            return Err(CONFLICT);
        }
        let mut converted = patch.clone();
        for (id, head) in patch.read_heads.iter().flatten() {
            let cell = current.cells.get(id);
            if cell.map_or("", |c| c.head.as_str()) != head {
                return Err(CONFLICT);
            }
            let field = current
                .fields
                .get(id)
                .filter(|f| f.id == *id && f.validate().is_ok())
                .ok_or(PARENT)?;
            let prior = &basis.fields[id];
            if field.kind == prior.kind && field.measure == prior.measure {
                continue;
            }
            if !prior.can_widen(field) {
                return Err(SUCCESSOR);
            }
            let Some(value) = converted.writes.as_mut().and_then(|w| w.get_mut(id)) else {
                continue;
            };
            let element = if field.kind == Kind::Sequence {
                &cell
                    .and_then(|c| c.value.items.as_ref())
                    .filter(|items| items.len() == 1)
                    .ok_or(CONFLICT)?[0]
                    .id
            } else {
                ""
            };
            *value = prior
                .widen(
                    field,
                    Cell {
                        head: patch.request.clone(),
                        value: value.clone(),
                    },
                    element,
                )?
                .value;
        }
        let mut next = converted.apply_checked(current)?;
        next.applied.insert(patch.request.clone(), digest);
        Ok(next)
    }
}
