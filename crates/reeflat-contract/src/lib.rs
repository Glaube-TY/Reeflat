use serde::{Deserialize, Serialize};
use time::{Date, macros::format_description};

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
}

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
    pub fn validate(&self) -> Result<(), Fault> {
        calendar_day(&self.day)?;
        if self.id.is_empty()
            || self.id.len() > 80
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || self.title.trim().is_empty()
            || self.title.chars().count() > 160
            || self.title.chars().any(char::is_control)
            || !(1..=1440).contains(&self.minutes)
        {
            return Err(Fault::Invalid);
        }
        Ok(())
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
