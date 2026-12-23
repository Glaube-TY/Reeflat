use crate::{Fault, sha256};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Number, Value};
use std::{
    cmp::Ordering,
    io::{self, Write},
};

pub type Checked<T> = Result<T, &'static str>;
pub const INVALID: &str = "invalid_argument";
pub const FRAME: usize = 2 << 20;
pub const PACKAGE: usize = 6 << 20;
pub const SAFE: i64 = (1 << 53) - 1;

pub fn parse_utc_time(value: &str) -> Checked<i64> {
    let (whole, fraction) = value
        .strip_suffix('Z')
        .and_then(|s| s.split_once('.'))
        .ok_or(INVALID)?;
    if !whole.is_ascii()
        || !(19..=22).contains(&whole.len())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || !(fraction.len() == 3 || fraction.len() == 6 && !fraction.ends_with("000"))
    {
        return Err(INVALID);
    }
    let (year, timestamp) = whole.split_at(whole.len() - 15);
    let y = year.parse::<i32>().map_err(|_| INVALID)?;
    if !(-271821..=275760).contains(&y) {
        return Err(INVALID);
    }
    let spelling = if !(-9999..=9999).contains(&y) {
        format!("{y:+07}")
    } else if y < 0 {
        format!("{y:05}")
    } else {
        format!("{y:04}")
    };
    if year != spelling {
        return Err(INVALID);
    }
    let cycles = y.div_euclid(400);
    let date = format!("{:04}{timestamp}", y.rem_euclid(400));
    let seconds = time::PrimitiveDateTime::parse(
        &date,
        time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]"),
    )
    .map_err(|_| INVALID)?
    .assume_utc()
    .unix_timestamp()
        + i64::from(cycles) * 146097 * 86400;
    let micros = seconds * 1_000_000
        + fraction.parse::<i64>().map_err(|_| INVALID)?
            * if fraction.len() == 3 { 1000 } else { 1 };
    (micros.unsigned_abs() <= 8_640_000_000_000_000_000)
        .then_some(micros)
        .ok_or(INVALID)
}

pub fn key_order(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn float(n: f64, canonical: bool) -> String {
    let raw = Number::from_f64(n).expect("finite JSON number").to_string();
    let (unsigned, sign) = raw
        .strip_prefix('-')
        .map_or((raw.as_str(), ""), |tail| (tail, "-"));
    if n == 0.0 {
        return format!("{sign}0{}", if canonical { ".0" } else { "" });
    }
    let (mantissa, exponent) = unsigned.split_once('e').map_or((unsigned, 0), |(m, e)| {
        (m, e.parse::<i32>().expect("exponent"))
    });
    let point = mantissa.find('.').unwrap_or(mantissa.len()) as i32;
    let digits = mantissa.replace('.', "");
    let significant = digits.trim_start_matches('0');
    let position = point + exponent - (digits.len() - significant.len()) as i32;
    let significant = significant.trim_end_matches('0');
    let mut result = sign.to_owned();
    if !(1e-6..1e21).contains(&n.abs()) {
        result.push_str(&significant[..1]);
        if significant.len() > 1 {
            result.push('.');
            result.push_str(&significant[1..]);
        }
        result.push_str(&format!("e{:+}", position - 1));
    } else if position <= 0 {
        result.push_str("0.");
        result.push_str(&"0".repeat((-position) as usize));
        result.push_str(significant);
    } else if position as usize >= significant.len() {
        result.push_str(significant);
        result.push_str(&"0".repeat(position as usize - significant.len()));
        if canonical {
            result.push_str(".0");
        }
    } else {
        result.push_str(&significant[..position as usize]);
        result.push('.');
        result.push_str(&significant[position as usize..]);
    }
    result
}

pub fn number_text(n: &Number) -> String {
    if let Some(integer) = n.as_i64() {
        integer.to_string()
    } else {
        float(n.as_f64().expect("finite"), true)
    }
}

fn append(value: &Value, out: &mut Vec<u8>, depth: usize) -> Checked<()> {
    if depth > 128 {
        return Err("canonical JSON depth exceeded");
    }
    match value {
        Value::Object(fields) => {
            let mut pairs: Vec<_> = fields.iter().collect();
            pairs.sort_unstable_by(|a, b| key_order(a.0, b.0));
            out.push(b'{');
            for (i, (key, item)) in pairs.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                serde_json::to_writer(&mut *out, key).map_err(|_| INVALID)?;
                out.push(b':');
                append(item, out, depth + 1)?;
            }
            out.push(b'}');
        }
        Value::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                append(item, out, depth + 1)?;
            }
            out.push(b']');
        }
        Value::Number(n) => out.extend(number_text(n).bytes()),
        _ => serde_json::to_writer(out, value).map_err(|_| INVALID)?,
    }
    Ok(())
}

pub fn canonical(value: &Value) -> Checked<Vec<u8>> {
    let mut bytes = Vec::new();
    append(value, &mut bytes, 0)?;
    Ok(bytes)
}

pub fn canonical_json(value: &Value) -> Result<Vec<u8>, Fault> {
    canonical(value).map_err(|_| Fault::Invalid)
}

pub fn canonical_source(source: &[u8]) -> Checked<Vec<u8>> {
    canonical(&parse(source, 128, usize::MAX, false)?)
}

pub fn canonical_digest(source: &[u8]) -> Checked<String> {
    sha256(canonical_source(source)?.as_slice()).map_err(|_| INVALID)
}

pub fn ordered_object(fields: &[(&str, Value)]) -> Checked<Vec<u8>> {
    if fields
        .windows(2)
        .any(|p| key_order(p[0].0, p[1].0) != Ordering::Less)
    {
        return Err("invalid canonical field order");
    }
    canonical(&Value::Object(
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    ))
}

struct WireFormat;
impl serde_json::ser::Formatter for WireFormat {
    fn write_raw_fragment<W: Write + ?Sized>(
        &mut self,
        out: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        let mut quoted = false;
        let mut escape = false;
        let mut start = 0;
        for (i, b) in fragment.bytes().enumerate() {
            if escape {
                escape = false
            } else if quoted && b == b'\\' {
                escape = true
            } else if b == b'"' {
                quoted = !quoted
            } else if !quoted && b.is_ascii_whitespace() {
                out.write_all(&fragment.as_bytes()[start..i])?;
                start = i + 1;
            }
        }
        out.write_all(&fragment.as_bytes()[start..])
    }
    fn write_f64<W: Write + ?Sized>(&mut self, out: &mut W, value: f64) -> io::Result<()> {
        out.write_all(float(value, false).as_bytes())
    }
}

pub fn to_json<T: Serialize>(value: &T) -> Checked<Vec<u8>> {
    let mut bytes = Vec::new();
    value
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut bytes, WireFormat,
        ))
        .map_err(|_| INVALID)?;
    let text = String::from_utf8(bytes).map_err(|_| INVALID)?;
    Ok(text
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
        .into_bytes())
}

pub fn marshal_json<T: Serialize>(value: &T) -> Checked<Vec<u8>> {
    normalize_json(&to_json(value)?)
}

pub fn normalize_json(source: &[u8]) -> Checked<Vec<u8>> {
    let mut reader = Reader::new(source, 128, usize::MAX, true)?;
    reader.value(0)?;
    reader.output.ok_or(INVALID)
}

pub fn decode_value(source: &[u8]) -> Checked<Value> {
    check_frame(source, FRAME, 65536)
}

pub fn decode<T: DeserializeOwned>(source: &[u8]) -> Checked<T> {
    decode_with(source, FRAME, 65536)
}
pub fn decode_package_control<T: DeserializeOwned>(source: &[u8]) -> Checked<T> {
    decode_with(source, PACKAGE, 65536)
}
pub fn decode_control_metadata<T: DeserializeOwned>(source: &[u8]) -> Checked<T> {
    decode_with(source, 1 << 20, 524288)
}
fn decode_with<T: DeserializeOwned>(source: &[u8], limit: usize, nodes: usize) -> Checked<T> {
    check_frame(source, limit, nodes)?;
    serde_json::from_slice(source).map_err(|_| INVALID)
}
pub(crate) fn check_frame(source: &[u8], limit: usize, nodes: usize) -> Checked<Value> {
    if source.len() > limit {
        return Err(INVALID);
    }
    parse(source, 64, nodes, true)
}

fn parse(source: &[u8], depth: usize, nodes: usize, object: bool) -> Checked<Value> {
    let mut reader = Reader::new(source, depth, nodes, false)?;
    if object && reader.next() != Some(b'{') {
        return Err(INVALID);
    }
    let value = reader.value(0)?;
    if reader.next().is_some() {
        return Err("trailing_json_data");
    }
    Ok(value)
}

struct Reader<'a> {
    rest: &'a [u8],
    depth: usize,
    remaining: usize,
    output: Option<Vec<u8>>,
}

impl<'a> Reader<'a> {
    fn new(source: &'a [u8], depth: usize, remaining: usize, normalize: bool) -> Checked<Self> {
        std::str::from_utf8(source).map_err(|_| INVALID)?;
        Ok(Self {
            rest: source,
            depth,
            remaining,
            output: normalize.then(Vec::new),
        })
    }
    fn next(&mut self) -> Option<u8> {
        while matches!(self.rest.first(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.rest = &self.rest[1..];
        }
        self.rest.first().copied()
    }
    fn consume(&mut self, expected: u8) -> bool {
        if self.next() != Some(expected) {
            return false;
        }
        self.rest = &self.rest[1..];
        if let Some(out) = &mut self.output {
            out.push(expected);
        }
        true
    }
    fn string(&mut self) -> Checked<String> {
        if self.next() != Some(b'"') {
            return Err(INVALID);
        }
        let mut stream = serde_json::Deserializer::from_slice(self.rest).into_iter::<String>();
        let value = stream.next().ok_or(INVALID)?.map_err(|_| INVALID)?;
        self.rest = &self.rest[stream.byte_offset()..];
        if let Some(out) = &mut self.output {
            serde_json::to_writer(out, &value).map_err(|_| INVALID)?;
        }
        Ok(value)
    }
    fn value(&mut self, depth: usize) -> Checked<Value> {
        if depth > self.depth || self.remaining == 0 {
            return Err(if self.depth == 128 {
                "canonical JSON depth exceeded"
            } else {
                INVALID
            });
        }
        self.remaining -= 1;
        if self.consume(b'{') {
            let mut fields = Map::new();
            if !self.consume(b'}') {
                loop {
                    let key = self.string()?;
                    if self.output.is_none() && fields.contains_key(&key) {
                        return Err("duplicate_json_key");
                    }
                    if !self.consume(b':') {
                        return Err(INVALID);
                    }
                    fields.insert(key, self.value(depth + 1)?);
                    if self.consume(b'}') {
                        break;
                    }
                    if !self.consume(b',') {
                        return Err(INVALID);
                    }
                }
            }
            return Ok(Value::Object(fields));
        }
        if self.consume(b'[') {
            let mut items = Vec::new();
            if !self.consume(b']') {
                loop {
                    items.push(self.value(depth + 1)?);
                    if self.consume(b']') {
                        break;
                    }
                    if !self.consume(b',') {
                        return Err(INVALID);
                    }
                }
            }
            return Ok(Value::Array(items));
        }
        if self.next() == Some(b'"') {
            return self.string().map(Value::String);
        }
        let mut stream = serde_json::Deserializer::from_slice(self.rest)
            .into_iter::<&serde_json::value::RawValue>();
        let raw = stream.next().ok_or(INVALID)?.map_err(|_| INVALID)?.get();
        self.rest = &self.rest[stream.byte_offset()..];
        let value = match raw {
            "null" => Value::Null,
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => {
                if let Ok(i) = raw.parse::<i64>() {
                    Value::from(i)
                } else {
                    Value::Number(
                        Number::from_f64(raw.parse::<f64>().map_err(|_| INVALID)?)
                            .ok_or("non-finite JSON number")?,
                    )
                }
            }
        };
        if let Some(out) = &mut self.output {
            append(&value, out, 0)?;
        }
        Ok(value)
    }
}
