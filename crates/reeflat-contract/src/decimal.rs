use crate::Fault;
use bigdecimal::BigDecimal;
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    ops::{Add, Sub},
    str::FromStr,
};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ExactDecimal(BigDecimal);

impl FromStr for ExactDecimal {
    type Err = Fault;
    fn from_str(input: &str) -> Result<Self, Fault> {
        let unsigned = input.strip_prefix(['-', '+']).unwrap_or(input);
        let mut parts = unsigned.split('.');
        if !parts
            .by_ref()
            .take(2)
            .all(|part| !part.is_empty() && part.bytes().all(|digit| digit.is_ascii_digit()))
            || parts.next().is_some()
        {
            return Err(Fault::Invalid);
        }
        input
            .parse::<BigDecimal>()
            .map(|number| Self(number.normalized()))
            .map_err(|_| Fault::Invalid)
    }
}

impl TryFrom<String> for ExactDecimal {
    type Error = Fault;
    fn try_from(input: String) -> Result<Self, Fault> {
        input.parse()
    }
}

impl fmt::Display for ExactDecimal {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(&self.0.to_plain_string())
    }
}

impl From<ExactDecimal> for String {
    fn from(number: ExactDecimal) -> Self {
        number.to_string()
    }
}

impl Add for ExactDecimal {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self((self.0 + other.0).normalized())
    }
}

impl Sub for ExactDecimal {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self((self.0 - other.0).normalized())
    }
}

impl std::iter::Sum for ExactDecimal {
    fn sum<I: Iterator<Item = Self>>(values: I) -> Self {
        values.fold(Self(BigDecimal::from(0)), Self::add)
    }
}
