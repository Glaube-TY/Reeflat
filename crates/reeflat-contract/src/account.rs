use serde::{Deserialize, Serialize};

pub const PREVIEW: bool = option_env!("REEFLAT_PREVIEW_ISSUER").is_some();
pub const ISSUER: &str = match option_env!("REEFLAT_PREVIEW_ISSUER") {
    Some(host) => host,
    None => "api.reeflat.cn",
};
pub fn account_origin() -> String {
    format!("https://{ISSUER}")
}
pub const SYNC_CAPABILITY: &str = "selfHostedMultiDevice";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeySet {
    pub min_generation: u32,
    pub keys: Vec<IssuerKey>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssuerKey {
    pub purpose: String,
    pub key_id: String,
    pub algorithm: String,
    pub public_key: String,
    pub status: KeyStatus,
    pub generation: u32,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyStatus {
    Active,
    Revoked,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ticket {
    pub proof_version: u8,
    pub key_id: String,
    pub issuer: String,
    pub entitlement_id: String,
    pub account_id: String,
    pub device_id: String,
    pub data_space_id: String,
    pub capability: String,
    pub issued_at: i64,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub account_id: String,
    pub membership: String,
    pub membership_state: CoverageState,
    pub expires_at: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageState {
    None,
    Permanent,
    TermActive,
    TermExpired,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GrantHistory {
    pub account_id: String,
    pub effective_access: EffectiveAccess,
    pub grants: Vec<Grant>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub entitlement_key: String,
    pub grant_type: String,
    pub starts_at: String,
    pub ends_at: Option<String>,
    pub status: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveAccess {
    pub self_hosted_sync: Coverage,
    pub official_cloud_hub: Coverage,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub state: CoverageState,
    pub ends_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    #[default]
    SignedOut,
    Unavailable,
    Expired,
    Rejected,
    Verified,
    OnlineOnly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountSummary {
    pub signed_in: bool,
    pub self_hosted_sync: Access,
    pub official_cloud_hub: Access,
}
