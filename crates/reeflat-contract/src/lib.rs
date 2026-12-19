use serde::{Deserialize, Serialize};
use time::{Date, macros::format_description};

pub mod account;
pub mod foundation;
pub mod identity;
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SparseOp {
    pub op_id: String,
    pub entity_type: String,
    pub entity_id: String,
    pub attr_key: String,
    pub element_id: Option<String>,
    pub value: serde_json::Value,
    pub deleted: bool,
    pub hlc: Hlc,
    #[serde(default)]
    pub seen: std::collections::BTreeMap<String, (u64, u32)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Conflict {
    pub winner_id: String,
    pub branch: SparseOp,
}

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

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub id: String,
    pub day: String,
    pub title: String,
    pub minutes: u16,
}

fn calendar_day(value: &str) -> Result<Date, Fault> {
    let format = format_description!("[year]-[month]-[day]");
    let day = Date::parse(value, format).map_err(|_| Fault::Invalid)?;
    if value.len() != 10 || day.year() < 1 || day.to_string() != value {
        return Err(Fault::Invalid);
    }
    Ok(day)
}

pub fn week_ending(end: &str) -> Result<[String; 7], Fault> {
    let end = calendar_day(end)?;
    let start = end
        .checked_sub(time::Duration::days(6))
        .filter(|day| day.year() > 0)
        .ok_or(Fault::Invalid)?;
    Ok(std::array::from_fn(|offset| {
        (start + time::Duration::days(offset as i64)).to_string()
    }))
}

impl Reading {
    pub fn valid_id(id: &str) -> bool {
        !id.is_empty()
            && id.len() <= 80
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }

    pub fn valid_day(day: &str) -> bool {
        calendar_day(day).is_ok()
    }

    pub fn valid_title(title: &str) -> bool {
        !title.trim().is_empty()
            && title.chars().count() <= 160
            && !title.chars().any(char::is_control)
    }

    pub fn valid_minutes(minutes: u64) -> bool {
        (1..=1440).contains(&minutes)
    }

    pub fn validate(&self) -> Result<(), Fault> {
        if Self::valid_id(&self.id)
            && Self::valid_day(&self.day)
            && Self::valid_title(&self.title)
            && Self::valid_minutes(self.minutes.into())
        {
            Ok(())
        } else {
            Err(Fault::Invalid)
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Record { reading: Reading },
    Week { end: String },
}

pub struct Operation {
    pub name: &'static str,
    pub writes: bool,
}

pub const OPERATIONS: [Operation; 2] = [
    Operation {
        name: "record",
        writes: true,
    },
    Operation {
        name: "week",
        writes: false,
    },
];

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Daily {
    pub day: String,
    pub minutes: u64,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Receipt {
    pub records: Vec<Reading>,
    pub days: Vec<Daily>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_dates_and_wire() {
        assert_eq!(APP_VERSION, "0.0.1");
        assert_eq!(week_ending("2024-03-06").unwrap()[0], "2024-02-29");
        for bad in ["2026-02-29", "2026-1-02", "0001-01-01"] {
            assert!(week_ending(bad).is_err());
        }
        for bad in [
            r#"{"op":"sql"}"#,
            r#"{"op":"week","end":"2026-01-01","path":"db"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(bad).is_err());
        }
        let request = Request::Week {
            end: "2026-01-01".into(),
        };
        assert_eq!(
            serde_json::to_value(request).unwrap()["op"],
            OPERATIONS[1].name
        );
    }
}
