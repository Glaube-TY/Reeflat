use crate::Fault;
use serde::{Deserialize, Serialize};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub fn is_id(id: &str) -> bool {
    id.len() == 36
        && id.as_bytes()[14] == b'7'
        && matches!(id.as_bytes()[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B')
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

pub fn valid_id(id: &str) -> bool {
    is_id(id) && !id.bytes().any(|b| b.is_ascii_uppercase())
}

fn encode(stamp: u64, random: u64) -> String {
    let tail = (random & 0x3fff_ffff_ffff_ffff) | 0x8000_0000_0000_0000;
    format!(
        "{:08x}-{:04x}-7{:03x}-{:04x}-{:012x}",
        stamp >> 28,
        (stamp >> 12) & 65535,
        stamp & 4095,
        tail >> 48,
        tail & 0xffff_ffff_ffff
    )
}

pub fn ordered_id() -> Result<String, Fault> {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let random = getrandom::u64().map_err(|_| Fault::Storage)?;
    let clock = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Fault::ClockExhausted)?;
    let stamp =
        ((clock.as_millis() as u64) << 12) | ((clock.subsec_nanos() % 1_000_000) >> 8) as u64;
    let prior = LAST
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
            let next = stamp.max(last + 1);
            (next < 1 << 60).then_some(next)
        })
        .map_err(|_| Fault::ClockExhausted)?;
    Ok(encode(stamp.max(prior + 1), random))
}

#[derive(Default)]
pub struct FrontendIds(Option<(u64, u16)>);

impl FrontendIds {
    pub fn next_at(&mut self, millis: u64) -> Result<String, Fault> {
        let random = getrandom::u64().map_err(|_| Fault::Storage)?;
        let a = match self.0 {
            Some((last, seq)) if last == millis => (seq + 1) & 4095,
            _ => getrandom::u32().map_err(|_| Fault::Storage)? as u16 & 4095,
        };
        self.0 = Some((millis, a));
        Ok(encode(
            (millis & 0xffff_ffff_ffff) << 12 | u64::from(a),
            random,
        ))
    }
}

macro_rules! identities {
    ($($name:ident),*)=>{$(
        #[derive(Clone,Debug,Eq,PartialEq,Hash,Ord,PartialOrd,Serialize,Deserialize)]
        #[serde(try_from="String")]
        pub struct $name(String);
        impl $name {
            pub fn allocate()->Result<Self,Fault>{ordered_id().map(Self)}
            pub fn as_str(&self)->&str{&self.0}
        }
        impl TryFrom<String> for $name{
            type Error=Fault;
            fn try_from(value:String)->Result<Self,Self::Error>{
                valid_id(&value).then_some(Self(value)).ok_or(Fault::Invalid)
            }
        }
        impl std::str::FromStr for $name{
            type Err=Fault;
            fn from_str(value:&str)->Result<Self,Self::Err>{Self::try_from(value.to_owned())}
        }
        impl std::fmt::Display for $name{
            fn fmt(&self,out:&mut std::fmt::Formatter<'_>)->std::fmt::Result{out.write_str(&self.0)}
        }
    )*}
}
identities!(
    RequestId,
    EntityId,
    InstallationId,
    FileId,
    VersionId,
    ObjectId,
    DeviceId,
    SpaceId,
    DatasetId,
    CollectionId,
    FieldId,
    RecordId,
    SourceId,
    AttachmentId,
    ElementId,
    OptionId
);
