use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signature, VerifyingKey};
use reeflat_contract::{
    Fault,
    account::*,
    trust::{select_trust_key, valid_trust_id},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub fn timestamp(value: &str) -> Result<i64, Fault> {
    let seconds = OffsetDateTime::parse(value, &Rfc3339)
        .map_err(|_| Fault::Invalid)?
        .unix_timestamp();
    if seconds < 0 {
        return Err(Fault::Invalid);
    }
    Ok(seconds)
}

pub(crate) fn public_key(key: &IssuerKey) -> Result<VerifyingKey, Fault> {
    let raw = URL_SAFE_NO_PAD
        .decode(&key.public_key)
        .map_err(|_| Fault::Integrity)?;
    let bytes: [u8; 32] = raw.try_into().map_err(|_| Fault::Integrity)?;
    let verifier = VerifyingKey::from_bytes(&bytes).map_err(|_| Fault::Integrity)?;
    if key.purpose != "account-entitlement"
        || key.algorithm != "Ed25519"
        || verifier.is_weak()
        || !(1..=i32::MAX as u32).contains(&key.generation)
        || !valid_trust_id(&key.key_id)
    {
        return Err(Fault::Integrity);
    }
    Ok(verifier)
}

fn claim(value: &str) -> bool {
    (1..=256).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@+._:-".contains(&b))
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyHistory {
    minimum: u32,
    active: BTreeSet<String>,
    seen: BTreeMap<String, IssuerKey>,
}

impl KeyHistory {
    pub(crate) fn anchor(&self, id: &str) -> Option<&IssuerKey> {
        self.seen.get(id)
    }
    pub(crate) fn known(&self, id: &str) -> bool {
        self.active.contains(id)
            || self
                .seen
                .get(id)
                .is_some_and(|k| k.status == KeyStatus::Revoked || k.generation < self.minimum)
    }

    pub(crate) fn validate(&self, prior: Option<&Self>) -> Result<(), Fault> {
        let mut materials = BTreeSet::new();
        if self.minimum == 0
            || self.minimum > i32::MAX as u32
            || !(1..=32).contains(&self.active.len())
            || self.seen.len() > 1024
            || self.active.iter().any(|id| {
                self.seen
                    .get(id)
                    .is_none_or(|k| k.status != KeyStatus::Active || k.generation < self.minimum)
            })
            || self.seen.iter().any(|(id, k)| {
                *id != k.key_id
                    || !valid_trust_id(id)
                    || k.algorithm != "Ed25519"
                    || k.purpose != "account-entitlement"
                    || !(1..=i32::MAX as u32).contains(&k.generation)
                    || URL_SAFE_NO_PAD
                        .decode(&k.public_key)
                        .map_or(true, |v| v.len() != 32)
                    || !materials.insert(&k.public_key)
            })
            || prior.is_some_and(|previous| {
                previous.minimum > self.minimum
                    || previous.seen.iter().any(|(id, k)| {
                        self.seen.get(id).is_none_or(|next| {
                            next.public_key != k.public_key
                                || next.generation != k.generation
                                || k.status == KeyStatus::Revoked
                                    && next.status != KeyStatus::Revoked
                        })
                    })
            })
        {
            return Err(Fault::Integrity);
        }
        Ok(())
    }

    pub fn rotate(&mut self, ring: KeySet) -> Result<(), Fault> {
        if !self.seen.is_empty() {
            self.validate(None)?;
        }
        if ring.min_generation == 0
            || ring.min_generation > i32::MAX as u32
            || ring.min_generation < self.minimum
            || !(1..=32).contains(&ring.keys.len())
        {
            return Err(Fault::Integrity);
        }
        let mut ids = BTreeSet::new();
        let mut active = BTreeSet::new();
        let chosen = ring
            .keys
            .iter()
            .find(|k| k.status == KeyStatus::Active && k.generation >= ring.min_generation)
            .ok_or(Fault::Integrity)?;
        select_trust_key(
            &ring.keys,
            "account-entitlement",
            &chosen.key_id,
            ring.min_generation,
        )
        .map_err(|_| Fault::Integrity)?;
        let materials: BTreeMap<_, _> = self
            .seen
            .iter()
            .map(|(id, k)| (&k.public_key, id))
            .collect();
        for key in &ring.keys {
            if !ids.insert(key.key_id.as_str())
                || materials
                    .get(&key.public_key)
                    .is_some_and(|id| **id != key.key_id)
                || self.seen.get(&key.key_id).is_some_and(|old| {
                    old.generation != key.generation
                        || old.public_key != key.public_key
                        || old.status == KeyStatus::Revoked && key.status != KeyStatus::Revoked
                })
            {
                return Err(Fault::Integrity);
            }
            if key.status == KeyStatus::Active && key.generation >= ring.min_generation {
                active.insert(key.key_id.clone());
            }
        }
        if active.is_empty()
            || self.seen.len()
                + ids
                    .iter()
                    .filter(|id| !self.seen.contains_key(**id))
                    .count()
                > 1024
        {
            return Err(Fault::Integrity);
        }
        for key in ring.keys {
            self.seen.insert(key.key_id.clone(), key);
        }
        self.active = active;
        self.minimum = ring.min_generation;
        Ok(())
    }

    pub fn verify(&self, token: &str, binding: &Binding, now: i64) -> Result<Ticket, Fault> {
        self.validate(None)?;
        if token.len() > 16384 {
            return Err(Fault::Invalid);
        }
        let (body, signature) = token.split_once('.').ok_or(Fault::Invalid)?;
        let payload = URL_SAFE_NO_PAD.decode(body).map_err(|_| Fault::Integrity)?;
        let signature = URL_SAFE_NO_PAD
            .decode(signature)
            .map_err(|_| Fault::Integrity)?;
        let claims: Ticket = serde_json::from_slice(&payload).map_err(|_| Fault::Invalid)?;
        let key = self.seen.get(&claims.key_id).ok_or(Fault::Integrity)?;
        if !self.active.contains(&claims.key_id)
            || key.status != KeyStatus::Active
            || key.generation < self.minimum
        {
            return Err(Fault::Integrity);
        }
        public_key(key)?
            .verify_strict(
                &payload,
                &Signature::from_slice(&signature).map_err(|_| Fault::Integrity)?,
            )
            .map_err(|_| Fault::Integrity)?;
        if claims.proof_version != 1
            || claims.issuer != ISSUER
            || claims.capability != SYNC_CAPABILITY
            || claims.account_id != binding.account_id
            || claims.device_id != binding.device_id
            || claims.data_space_id != binding.data_space_id
            || ![
                &claims.key_id,
                &claims.issuer,
                &claims.entitlement_id,
                &claims.account_id,
                &claims.device_id,
                &claims.data_space_id,
            ]
            .into_iter()
            .all(|v| claim(v))
            || !(0..=now.saturating_add(30).min(253402300799)).contains(&claims.issued_at)
        {
            return Err(Fault::Integrity);
        }
        Ok(claims)
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub account_id: String,
    pub device_id: String,
    pub data_space_id: String,
}

impl Binding {
    pub fn valid_device(device: &str, space: &str) -> bool {
        device != space && uuid_v7(device) && uuid_v7(space)
    }

    pub fn valid(&self) -> bool {
        uuid_v7(&self.account_id) && Self::valid_device(&self.device_id, &self.data_space_id)
    }
}

fn uuid_v7(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            14 => b == b'7',
            19 => matches!(b, b'8' | b'9' | b'a' | b'b'),
            _ => b.is_ascii_hexdigit() && !b.is_ascii_uppercase(),
        })
}

fn coverage(state: CoverageState, ends: Option<&str>, now: i64) -> Access {
    match (state, ends) {
        (CoverageState::Permanent, None) => Access::Verified,
        (CoverageState::TermActive, Some(end)) => match timestamp(end) {
            Ok(expiry) if now < expiry.saturating_add(30) => Access::Verified,
            Ok(_) => Access::Expired,
            Err(_) => Access::Rejected,
        },
        (CoverageState::TermExpired, _) => Access::Expired,
        (CoverageState::None, None) => Access::Unavailable,
        _ => Access::Rejected,
    }
}

#[derive(Serialize, Deserialize)]
pub struct Authorization {
    pub account: Profile,
    pub entitlements: Vec<String>,
    pub grants: GrantHistory,
    pub binding: Binding,
    pub proof: Option<String>,
}

impl Authorization {
    pub fn summary(&self, keys: &KeyHistory, current: &Binding, now: i64) -> AccountSummary {
        let mut status = AccountSummary {
            signed_in: true,
            self_hosted_sync: Access::Rejected,
            official_cloud_hub: Access::Rejected,
        };
        if &self.binding != current
            || !current.valid()
            || self.account.account_id != current.account_id
            || self.grants.account_id != current.account_id
        {
            return status;
        }
        let effective = &self.grants.effective_access;
        let cloud = &effective.official_cloud_hub;
        status.official_cloud_hub = match coverage(cloud.state, cloud.ends_at.as_deref(), now) {
            Access::Verified => Access::OnlineOnly,
            state => state,
        };
        let sync = &effective.self_hosted_sync;
        let member = &self.account;
        if !matches!(
            (member.membership.as_str(), member.membership_state),
            ("permanent", CoverageState::Permanent)
                | (
                    "term",
                    CoverageState::TermActive | CoverageState::TermExpired
                )
                | ("none", CoverageState::None)
        ) {
            return status;
        }
        for state in [
            coverage(member.membership_state, member.expires_at.as_deref(), now),
            coverage(sync.state, sync.ends_at.as_deref(), now),
        ] {
            if state != Access::Verified {
                status.self_hosted_sync = state;
                return status;
            }
        }
        if self.entitlements.iter().any(|s| s == SYNC_CAPABILITY)
            && self
                .proof
                .as_ref()
                .is_some_and(|proof| keys.verify(proof, current, now).is_ok())
        {
            status.self_hosted_sync = Access::Verified
        }
        status
    }
}
