use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signature, VerifyingKey};
use reeflat_contract::{Fault, account::*, sha256};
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

fn public_key(key: &IssuerKey) -> Result<VerifyingKey, Fault> {
    let raw = URL_SAFE_NO_PAD
        .decode(&key.public_key)
        .map_err(|_| Fault::Integrity)?;
    let bytes: [u8; 32] = raw.try_into().map_err(|_| Fault::Integrity)?;
    let verifier = VerifyingKey::from_bytes(&bytes).map_err(|_| Fault::Integrity)?;
    if key.purpose != "account-entitlement"
        || key.algorithm != "Ed25519"
        || verifier.is_weak()
        || !(1..=i32::MAX as u32).contains(&key.generation)
        || key.key_id != format!("reeflat-{}", &sha256(bytes.as_slice())?[..32])
    {
        return Err(Fault::Integrity);
    }
    Ok(verifier)
}

#[derive(Default, Serialize, Deserialize)]
pub struct KeyHistory {
    minimum: u32,
    active: BTreeSet<String>,
    seen: BTreeMap<String, IssuerKey>,
}

impl KeyHistory {
    pub fn rotate(&mut self, ring: KeySet) -> Result<(), Fault> {
        if ring.min_generation == 0
            || ring.min_generation < self.minimum
            || !(1..=32).contains(&ring.keys.len())
        {
            return Err(Fault::Integrity);
        }
        let mut ids = BTreeSet::new();
        let mut active = BTreeSet::new();
        for key in &ring.keys {
            public_key(key)?;
            if !ids.insert(key.key_id.as_str())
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
            || claims.entitlement_id != binding.device_id
            || !binding.valid()
            || !(0..=now.saturating_add(30)).contains(&claims.issued_at)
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
