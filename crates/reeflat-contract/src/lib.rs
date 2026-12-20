use serde::{Deserialize, Serialize};

pub mod account;
pub mod dialog;
pub mod foundation;
pub mod identity;
pub mod protected_text;
pub use identity::ordered_id;
pub mod broker;
pub mod schema;
pub mod trust;
pub mod wire;
pub use wire::canonical_json;
mod decimal;
pub use decimal::ExactDecimal;
mod primitives;
pub use primitives::*;

pub const SPARSE_FORMAT: &str = "sparse-records@1";

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Ed25519TrustKey {
    pub id: String,
    pub public_key: [u8; 32],
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Fault {
    Invalid,
    Conflict,
    Busy,
    Storage,
    Corrupt,
    RecoveryRequired,
    Integrity,
    ClockExhausted,
}

impl std::fmt::Display for Fault {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = serde_json::to_value(self).map_err(|_| std::fmt::Error)?;
        output.write_str(code.as_str().ok_or(std::fmt::Error)?)
    }
}

impl std::error::Error for Fault {}
