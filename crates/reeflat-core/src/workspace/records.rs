use super::*;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use reeflat_contract::foundation::{
    self as f, Cell, Definition, Grants, IdentityKind as Class, Kind, Manifest, Value as Fact,
};
use std::io::Write;
pub struct FileImport {
    pub file_id: String,
    pub request_id: String,
    pub path: String,
    pub content: Vec<u8>,
}
mod checkpoint;
pub use checkpoint::{SparseCheckpoint, SparsePack, SparseSeal};
mod export;
mod graph;
mod projection;
pub use export::*;
use graph::*;
pub use projection::{Record, Row};
use projection::{project, term};
type Map<T> = BTreeMap<String, T>;
type Keys = BTreeSet<String>;
type Catalog = Map<Descriptor>;
const INVALID_FACT: Error = Error(f::INVALID);
const DEP: Error = Error("invalid_dependencies");
const REUSE: Error = Error(f::REUSE);
const PARENT: Error = Error(f::PARENT);
const REV: Error = Error(f::CONFLICT);
const ACCESS: Error = Error(f::DENIED);
const SIGNATURE: Error = Error("invalid_signature");
const LARGE: Error = Error("object_too_large");
fn hash<T: Serialize>(item: &T) -> Result<String> {
    Ok(digest(encode(item)?))
}
fn body<T: Serialize>(item: &T) -> Result<String> {
    String::from_utf8(encode(item)?).map_err(|_| BAD)
}
fn derived(raw: &str) -> String {
    let h = digest(raw);
    format!(
        "{}-{}-7{}-8{}-{}",
        &h[..8],
        &h[8..12],
        &h[13..16],
        &h[17..20],
        &h[20..32]
    )
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Descriptor {
    #[serde(flatten)]
    pub description: f::Description,
    pub definition: Option<Definition>,
    pub timeline: bool,
    pub unique: bool,
    pub target: String,
    pub successor: String,
}
impl std::ops::Deref for Descriptor {
    type Target = f::Identity;
    fn deref(&self) -> &Self::Target {
        &self.description.identity
    }
}
impl Descriptor {
    fn field(&self) -> Result<&Definition> {
        self.definition.as_ref().ok_or(INVALID_FACT)
    }
    fn convert(&self, cell: &Cell) -> Result<Cell> {
        let field = self.field()?;
        let value = &cell.value;
        if matches!(value.kind, Kind::Missing | Kind::Clear | Kind::Null)
            || value.kind == field.kind && value.measure == field.measure
        {
            return Ok(cell.clone());
        }
        Definition {
            id: field.id.clone(),
            kind: value.kind,
            measure: value.measure.clone(),
            required: field.required,
            ..Default::default()
        }
        .widen(
            field,
            cell.clone(),
            &derived(&format!("{}/{}", cell.head, field.id)),
        )
        .map_err(Error)
    }
    fn validate(&self, catalog: &Catalog, reinstate: bool, confirmed: bool) -> Result<()> {
        let prior = catalog.get(&self.id);
        require(!self.description.title.trim().is_empty(), INVALID_FACT)?;
        if reinstate {
            require(
                prior.is_some_and(|d| d.description.retired && d.successor.is_empty())
                    && !self.description.retired,
                INVALID_FACT,
            )?
        } else {
            require(
                self.description.retired || prior.is_none_or(|d| !d.description.retired),
                INVALID_FACT,
            )?
        }
        if self.kind != Class::Field {
            return require(
                matches!(
                    self.kind,
                    Class::Dataset | Class::Collection | Class::Option
                ) && self.definition.is_none()
                    && !self.timeline
                    && !self.unique
                    && self.target.is_empty()
                    && self.successor.is_empty(),
                INVALID_FACT,
            );
        }
        let field = self.field()?;
        require(
            field.id == self.id
                && field.retired == self.description.retired
                && field.validate().is_ok()
                && (field.default.is_none()
                    || !self.unique && !self.timeline && self.target.is_empty()),
            INVALID_FACT,
        )?;
        if self.timeline {
            require(
                field.kind == Kind::Instant
                    && (field.retired
                        || !catalog.values().any(|d| {
                            d.timeline
                                && !d.description.retired
                                && d.parent == self.parent
                                && d.id != self.id
                        })),
                INVALID_FACT,
            )?
        }
        if self.unique {
            require(
                !matches!(field.kind, Kind::Struct | Kind::Sequence | Kind::Set),
                INVALID_FACT,
            )?
        }
        if !self.target.is_empty() {
            let target = catalog.get(&self.target).ok_or(INVALID_FACT)?;
            require(
                target.kind == Class::Collection
                    && !target.description.retired
                    && target.parent == catalog[&self.parent].parent
                    && matches!(field.kind, Kind::Reference | Kind::Sequence | Kind::Set),
                INVALID_FACT,
            )?
        }
        if !self.successor.is_empty() {
            let next = catalog.get(&self.successor).ok_or(INVALID_FACT)?;
            require(
                prior.is_some()
                    && field.retired
                    && next.id != self.id
                    && !next.description.retired
                    && next.parent == self.parent
                    && next.source == self.source,
                INVALID_FACT,
            )?;
            field
                .evolve(
                    next.field()?,
                    confirmed || prior.is_some_and(|p| p.successor == self.successor),
                )
                .map_err(Error)?
        }
        if let Some(old) = prior {
            require(
                old.unique == self.unique
                    && old.timeline == self.timeline
                    && old.target == self.target
                    && (old.successor.is_empty() || old.successor == self.successor),
                Error(f::SUCCESSOR),
            )?;
            old.field()?.evolve(field, confirmed).map_err(Error)?
        }
        Ok(())
    }
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Operation {
    pub action: String,
    pub collection: String,
    pub entity: String,
    pub descriptor: Option<Descriptor>,
    pub writes: Option<Map<Fact>>,
    pub reads: Option<Vec<String>>,
    pub strict: bool,
    pub manifest: Option<Manifest>,
    #[serde(
        rename = "predecessor",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub predecessor: String,
    #[serde(rename = "name", default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(rename = "mime", default, skip_serializing_if = "String::is_empty")]
    pub mime: String,
}
impl Operation {
    fn changes(&self) -> impl Iterator<Item = (&String, &Fact)> {
        self.writes.iter().flatten()
    }
    fn reads(&self) -> impl Iterator<Item = &String> {
        self.reads.iter().flatten()
    }
    fn lifecycle(&self) -> bool {
        matches!(self.action.as_str(), "create" | "delete" | "restore")
    }
}
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Transaction {
    pub space: String,
    pub epoch: String,
    pub authorization: String,
    pub author: String,
    pub request: String,
    pub dataset: String,
    pub parents: Option<Vec<String>>,
    pub operations: Vec<Operation>,
    pub dependencies: Vec<Option<Vec<String>>>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Envelope {
    pub transaction: Transaction,
    pub signature: String,
}
impl Transaction {
    pub fn signing_bytes(&self) -> Result<Vec<u8>> {
        let p = self.parents.as_deref().unwrap_or_default();
        require(
            [
                &self.space,
                &self.epoch,
                &self.authorization,
                &self.author,
                &self.request,
                &self.dataset,
            ]
            .iter()
            .all(|s| is_id(s) && s.to_ascii_lowercase() == **s)
                && (1..=256).contains(&self.operations.len())
                && self.operations.len() == self.dependencies.len()
                && p.len() <= 256
                && p.windows(2).all(|w| w[0] < w[1])
                && p.iter()
                    .all(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())),
            INVALID_FACT,
        )?;
        let bytes = encode(self)?;
        require(bytes.len() <= 4 << 20, INVALID_FACT)?;
        Ok([b"reeflat/sparse-records@1/transaction\n".as_slice(), &bytes].concat())
    }
    pub fn sign(self, key: &SigningKey) -> Result<Envelope> {
        let signature = STANDARD.encode(key.sign(&self.signing_bytes()?).to_bytes());
        Ok(Envelope {
            transaction: self,
            signature,
        })
    }
}
impl Envelope {
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        require(bytes.len() <= 5 << 20, INVALID_FACT)?;
        let value: Self = serde_json::from_slice(bytes).map_err(|_| INVALID_FACT)?;
        require(
            encode(&value)? == bytes && STANDARD.decode(&value.signature).is_ok(),
            INVALID_FACT,
        )?;
        Ok(value)
    }
    pub fn verify(&self, hello: &Hello, key: &VerifyingKey) -> Result<String> {
        let t = &self.transaction;
        require(
            t.space == hello.space
                && t.epoch == hello.epoch
                && t.authorization == hello.authorization,
            ACCESS,
        )?;
        let bytes = t.signing_bytes()?;
        let signature =
            Signature::from_slice(&STANDARD.decode(&self.signature).map_err(|_| SIGNATURE)?)
                .map_err(|_| SIGNATURE)?;
        key.verify(&bytes, &signature).map_err(|_| SIGNATURE)?;
        Ok(digest(bytes))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Hello {
    pub space: String,
    pub epoch: String,
    pub authorization: String,
    pub features: Vec<String>,
}
#[derive(Clone)]
pub struct Member {
    pub key: VerifyingKey,
    pub source: String,
    pub dataset: String,
    pub schema: bool,
    pub lifecycle: bool,
    pub hub: bool,
    pub declared: Grants,
    pub granted: Grants,
}
#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct Outcome {
    pub status: String,
    pub missing: Option<Vec<String>>,
    pub watermark: usize,
    pub proof: String,
}
pub struct Replica<'a> {
    root: &'a Root,
    history: Map<checkpoint::Generation>,
    hello: Hello,
    members: Map<Member>,
    binding: String,
    authorize: Box<dyn Fn(&Hello) -> bool + Send + Sync + 'a>,
}
impl Root {
    pub fn bind_sparse<'a>(
        &'a self,
        hello: Hello,
        members: Map<Member>,
        authorize: impl Fn(&Hello) -> bool + Send + Sync + 'a,
    ) -> Result<Replica<'a>> {
        self.bind_sparse_history(hello, members, authorize, &[])
    }
    fn sparse_policy<'a>(
        &'a self,
        hello: Hello,
        members: Map<Member>,
        authorize: impl Fn(&Hello) -> bool + Send + Sync + 'a,
    ) -> Result<Replica<'a>> {
        require(
            [&hello.space, &hello.epoch, &hello.authorization]
                .iter()
                .all(|s| is_id(s)),
            INVALID_FACT,
        )?;
        require(
            hello.features == [SPARSE_FORMAT],
            Error("unsupported_required_feature"),
        )?;
        require(!members.is_empty() && authorize(&hello), ACCESS)?;
        let mut fields = vec![body(&hello)?];
        for (author, m) in &members {
            fields.extend([
                body(author)?,
                body(&STANDARD.encode(m.key.as_bytes()))?,
                body(&m.source)?,
                body(&m.dataset)?,
                body(&m.schema)?,
                body(&m.lifecycle)?,
                body(&m.hub)?,
            ]);
            for grants in [&m.declared, &m.granted] {
                let mut names = grants.iter().map(body).collect::<Result<Vec<_>>>()?;
                names.sort();
                fields.push(body(&(!names.is_empty()).then_some(names))?)
            }
        }
        let binding = digest(format!("[{}]", fields.join(",")));
        Ok(Replica {
            root: self,
            hello,
            members,
            binding,
            history: Map::new(),
            authorize: Box::new(authorize),
        })
    }
    pub fn bind_sparse_history<'a>(
        &'a self,
        hello: Hello,
        members: Map<Member>,
        authorize: impl Fn(&Hello) -> bool + Send + Sync + 'a,
        seals: &[SparseSeal],
    ) -> Result<Replica<'a>> {
        let mut replica = self.sparse_policy(hello, members, authorize)?;
        let previous = replica.attach_history(seals)?;
        let binding = &replica.binding;
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        let db = &stores.db[1];
        let existing: Option<String> = db
            .query_row("SELECT binding FROM sparse_replica", [], |r| r.get(0))
            .optional()?;
        if let Some(b) = existing {
            if b != *binding {
                require(previous.as_deref() == Some(&b), ACCESS)?;
                let seal = seals.last().ok_or(ACCESS)?;
                drop(stores);
                let mut stores = replica.verified_stores(
                    seal.cut.checkpoint.entries.as_deref().unwrap_or_default(),
                    &b,
                )?;
                replica.advance(&stores, seal)?;
                stores.changed()
            }
        } else {
            require(db.execute("INSERT INTO sparse_replica SELECT 1,?,0,'' FROM sparse_clock WHERE NOT EXISTS(SELECT 1 FROM sparse_ids WHERE source NOT IN (SELECT source FROM record_collections))",[&binding])?==1,REV)?;
            stores.changed()
        }
        Ok(replica)
    }
}
impl Replica<'_> {
    fn load(&self, db: &Connection) -> Result<(Outcome, Vec<Envelope>)> {
        require((self.authorize)(&self.hello), ACCESS)?;
        let outcome = db
            .query_row(
                "SELECT watermark,proof FROM sparse_replica WHERE binding=?",
                [&self.binding],
                |r| {
                    Ok(Outcome {
                        status: "applied".into(),
                        missing: None,
                        watermark: r.get(0)?,
                        proof: r.get(1)?,
                    })
                },
            )
            .optional()?
            .ok_or(ACCESS)?;
        let mut stmt = db.prepare("SELECT id,request,envelope FROM sparse_journal ORDER BY id")?;
        let mut rows = stmt.query([])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            let entry = Envelope::decode(row.get::<_, String>(2)?.as_bytes())?;
            require(
                entry.transaction.request == row.get::<_, String>(1)?
                    && self.verify(&entry)? == row.get::<_, String>(0)?,
                BAD,
            )?;
            entries.push(entry)
        }
        Ok((outcome, entries))
    }
    fn verify(&self, e: &Envelope) -> Result<String> {
        if e.transaction.authorization != self.hello.authorization {
            let earlier = self
                .history
                .get(&e.transaction.authorization)
                .ok_or(ACCESS)?;
            let member = earlier.members.get(&e.transaction.author).ok_or(ACCESS)?;
            let id = e.verify(&earlier.hello, &member.key)?;
            require(earlier.ids.contains(&id), ACCESS)?;
            member.check(&e.transaction)?;
            return Ok(id);
        }
        let member = self.members.get(&e.transaction.author).ok_or(ACCESS)?;
        let id = e.verify(&self.hello, &member.key)?;
        member.check(&e.transaction)?;
        Ok(id)
    }
    pub fn prepare(
        &self,
        author: &str,
        request: &str,
        basis: &str,
        operations: Vec<Operation>,
    ) -> Result<Transaction> {
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let (outcome, entries) = self.load(&stores.db[1])?;
        if outcome.proof != basis {
            if let Some(e) = entries.iter().find(|e| e.transaction.request == request) {
                require(
                    e.transaction.author == author
                        && encode(&e.transaction.operations)? == encode(&operations)?,
                    REUSE,
                )?;
                return Ok(e.transaction.clone());
            }
            return Err(Error(f::BASIS));
        }
        let (events, _) = self.graph(entries)?;
        let member = self.members.get(author).ok_or(ACCESS)?;
        let mut t = Transaction {
            space: self.hello.space.clone(),
            epoch: self.hello.epoch.clone(),
            authorization: self.hello.authorization.clone(),
            author: author.into(),
            request: request.into(),
            dataset: member.dataset.clone(),
            parents: tips(&events),
            operations,
            dependencies: vec![],
        };
        member.check(&t)?;
        let mut access = Access::default();
        t.dependencies = derive(&events, &t, member, &mut access)?;
        t.signing_bytes()?;
        Ok(t)
    }
    pub fn receive(&self, entries: &[Envelope], basis: Option<&str>) -> Result<Outcome> {
        self.accept_checkpoint(entries, basis, None)
    }
    fn accept_checkpoint(
        &self,
        entries: &[Envelope],
        basis: Option<&str>,
        expected: Option<&SparseCheckpoint>,
    ) -> Result<Outcome> {
        let mut stores = self.verified_stores(entries, &self.binding)?;
        let db = stores.db[1].unchecked_transaction()?;
        let (mut outcome, mut old) = self.load(&db)?;
        let count = old.len();
        if basis.is_some_and(|b| b != outcome.proof) {
            require(
                entries.len() == 1 && old.iter().any(|e| e.signature == entries[0].signature),
                REV,
            )?
        }
        old.extend_from_slice(entries);
        let (events, pending) = self.graph(old)?;
        if !pending.is_empty() {
            require(basis.is_none(), PARENT)?;
            let known: Keys = events
                .iter()
                .map(|e| e.id.clone())
                .chain(pending.keys().cloned())
                .collect();
            let missing: Keys = pending
                .values()
                .flat_map(|e| e.transaction.parents.iter().flatten())
                .filter(|id| !known.contains(*id))
                .cloned()
                .collect();
            outcome.status = "pending".into();
            outcome.missing = Some(missing.into_iter().collect());
            for e in entries {
                db.execute(
                    "INSERT OR IGNORE INTO sparse_journal VALUES(?,?,?,1,'')",
                    params![self.verify(e)?, e.transaction.request, body(e)?],
                )?;
            }
            require(db.query_row("SELECT count(*)<=128 AND coalesce(sum(length(CAST(envelope AS BLOB))),0)<=8388608 FROM sparse_journal WHERE pending=1",[],|r|r.get(0))?,LARGE)?;
        } else {
            if events.iter().any(|e| !e.blocked.is_empty()) {
                outcome.status = "isolated".into()
            }
            if count == events.len() {
                outcome.status = "duplicate".into()
            }
            if events.len() != outcome.watermark {
                let (proof, conflicted) = project(&db, &events)?;
                outcome.proof = proof;
                outcome.watermark = events.len();
                if conflicted && outcome.status == "applied" {
                    outcome.status = "conflict".into()
                }
                for event in &events {
                    db.execute("INSERT INTO sparse_journal VALUES(?,?,?,0,?) ON CONFLICT(id) DO UPDATE SET isolation=excluded.isolation,pending=0",params![event.id,event.envelope.transaction.request,body(&event.envelope)?,event.blocked])?;
                }
                db.execute(
                    "UPDATE sparse_replica SET watermark=?,proof=?",
                    params![outcome.watermark, outcome.proof],
                )?;
            }
        }
        require((self.authorize)(&self.hello), ACCESS)?;
        if let Some(cp) = expected {
            require(
                outcome.status != "pending"
                    && outcome.watermark == cp.watermark
                    && outcome.proof == cp.proof
                    && checkpoint::export_hash(&db)? == cp.export_sha256,
                REV,
            )?;
        }
        db.commit()?;
        for envelope in entries {
            for manifest in envelope
                .transaction
                .operations
                .iter()
                .filter_map(|operation| operation.manifest.as_ref())
            {
                upload::finish(&stores.db[3], &envelope.transaction.request, manifest)?;
            }
        }
        if outcome.status != "duplicate" {
            stores.changed()
        }
        Ok(outcome)
    }
}
mod upload;
pub use upload::*;
mod session;
pub(in crate::workspace) use session::apply_replica;
pub(super) use session::validate_scoped_inputs;
pub use session::{Authority, Session};
mod local;
pub use local::*;
