use crate::protected_text::ProtectedText;
use crate::{
    identity::is_id,
    schema::plugin_key,
    wire::{decode_value, parse_utc_time},
};
use serde::de::{self, MapAccess, Visitor};
use serde_json::{Map, Number, Value, json, value::RawValue};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct Prompt {
    encoded: Value,
}

fn shape(value: &Value, required: &str, optional: &str) -> bool {
    value.as_object().is_some_and(|fields| {
        required
            .split_ascii_whitespace()
            .all(|name| fields.contains_key(name))
            && fields.keys().all(|name| {
                required
                    .split_ascii_whitespace()
                    .chain(optional.split_ascii_whitespace())
                    .any(|allowed| allowed == name)
            })
    })
}
fn short(value: &Value, limit: usize) -> bool {
    value
        .as_str()
        .is_some_and(|text| text.encode_utf16().count() <= limit)
}
fn labels(value: &Value, limit: usize) -> bool {
    shape(value, "en zh", "")
        && ["en", "zh"].iter().all(|key| {
            short(&value[key], limit) && !value[key].as_str().unwrap_or("").trim().is_empty()
        })
}
fn optional(value: &Value, key: &str, test: impl FnOnce(&Value) -> bool) -> bool {
    value.get(key).is_none_or(test)
}
fn key(value: &Value) -> bool {
    value.as_str().is_some_and(plugin_key)
}
fn within(value: &Value, lo: u64, hi: u64) -> bool {
    value.as_u64().is_some_and(|n| (lo..=hi).contains(&n))
}
fn date(value: &str) -> bool {
    value.len() <= 32 && (value.is_empty() || parse_utc_time(value).is_ok())
}
fn editor(value: &Value) -> bool {
    optional(value, "editorProfile", |field| {
        matches!(field.as_str(), Some("compact" | "full" | "input"))
    }) && optional(value, "editorOptions", |options| {
        shape(options, "", "mode toolbar placeholder")
            && optional(options, "mode", |field| {
                matches!(
                    field.as_str(),
                    Some("source" | "live" | "preview" | "split")
                )
            })
            && optional(options, "toolbar", Value::is_boolean)
            && optional(options, "placeholder", |field| short(field, 512))
    })
}
fn finite(value: &Value) -> bool {
    value
        .as_f64()
        .is_some_and(|n| n.is_finite() && n.abs() <= 1e12)
}
fn valid_field(field: &Value) -> bool {
    if !shape(
        field,
        "key label kind initial",
        "choices editorProfile editorOptions reminder",
    ) || !key(&field["key"])
        || !labels(&field["label"], 128)
    {
        return false;
    }
    let initial = &field["initial"];
    let Some(kind) = field["kind"].as_str() else {
        return false;
    };
    if (kind != "markdown"
        && (field.get("editorProfile").is_some() || field.get("editorOptions").is_some()))
        || !editor(field)
    {
        return false;
    }
    if !optional(field, "reminder", |r| {
        kind == "dateTime"
            && shape(r, "enabledBy provider notificationId registered", "")
            && key(&r["enabledBy"])
            && key(&r["provider"])
            && r["notificationId"].as_str().is_some_and(is_id)
            && r["registered"].is_boolean()
    }) {
        return false;
    }
    if kind != "choice" && field.get("choices").is_some() {
        return false;
    }
    match kind {
        "text" => short(initial, 512),
        "markdown" => short(initial, 8192),
        "toggle" => initial.is_boolean(),
        "number" => finite(initial),
        "dateTime" => initial.as_str().is_some_and(date),
        "choice" => {
            short(initial, 128)
                && field["choices"].as_array().is_some_and(|items| {
                    let mut keys = BTreeSet::new();
                    (1..=32).contains(&items.len())
                        && items.iter().all(|item| {
                            shape(item, "key label", "")
                                && key(&item["key"])
                                && keys.insert(item["key"].as_str().unwrap_or(""))
                                && labels(&item["label"], 128)
                        })
                        && keys.contains(initial.as_str().unwrap_or(""))
                })
        }
        _ => false,
    }
}
impl Prompt {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > 16384 {
            return None;
        }
        let encoded = decode_value(bytes).ok()?;
        let (required, allowed) = match encoded["kind"].as_str()? {
            "alert" | "confirm" => ("kind title message", ""),
            "form" => ("kind title fields", "message"),
            "editor" => (
                "kind title source",
                "editorProfile editorOptions documentTitle",
            ),
            "markdown" => ("kind title source", "editorProfile editorOptions"),
            _ => return None,
        };
        if !shape(&encoded, required, allowed)
            || !labels(&encoded["title"], 128)
            || !optional(&encoded, "message", |label| labels(label, 2048))
            || !optional(&encoded, "documentTitle", |title| short(title, 512))
            || !editor(&encoded)
        {
            return None;
        }
        if !optional(&encoded, "source", |source| {
            shape(source, "fileId revision", "offset")
                && source["fileId"].as_str().is_some_and(is_id)
                && within(&source["revision"], 1, 9007199254740990)
                && optional(source, "offset", |n| {
                    within(n, 0, 9007199254740991)
                        || n.as_str().is_some_and(|s| {
                            s.parse::<i64>()
                                .is_ok_and(|value| value >= 0 && value.to_string() == s)
                        })
                })
        }) {
            return None;
        }
        if let Some(raw) = encoded.get("fields") {
            let fields = raw.as_array()?;
            let mut seen = BTreeSet::new();
            if !(1..=12).contains(&fields.len())
                || !fields.iter().all(|field| {
                    valid_field(field) && seen.insert(field["key"].as_str().unwrap_or(""))
                })
            {
                return None;
            }
            for field in fields {
                if let Some(reminder) = field.get("reminder")
                    && !fields.iter().any(|peer| {
                        peer["kind"] == "toggle" && peer["key"] == reminder["enabledBy"]
                    })
                {
                    return None;
                }
            }
        }
        Some(Self { encoded })
    }
    pub fn as_value(&self) -> &Value {
        &self.encoded
    }
    pub fn initial(&self) -> Value {
        let mut inputs = Map::new();
        if let Some(title) = self.encoded.get("documentTitle") {
            inputs.insert("title".into(), title.clone());
        }
        for field in self.encoded["fields"].as_array().into_iter().flatten() {
            let initial = field["initial"].clone();
            inputs.insert(
                field["key"].as_str().unwrap_or("").into(),
                if field["kind"] == "number" {
                    Value::String(initial.to_string())
                } else {
                    initial
                },
            );
        }
        Value::Object(inputs)
    }
    pub fn pending_form(&self, encoded: &[u8]) -> bool {
        let Some(fields) = draft_fields(encoded) else {
            return false;
        };
        let Some(specifications) = self.encoded["fields"].as_array() else {
            return false;
        };
        if fields.len() != specifications.len() {
            return false;
        }
        specifications.iter().all(|field| {
            let Some(raw) = field["key"].as_str().and_then(|key| fields.get(key)) else {
                return false;
            };
            match field["kind"].as_str() {
                Some("text") => ProtectedText::decode(raw.get().as_bytes(), 512).is_ok(),
                Some("markdown") => ProtectedText::decode(raw.get().as_bytes(), 8192).is_ok(),
                Some("number") => serde_json::from_str::<String>(raw.get())
                    .is_ok_and(|value| value.encode_utf16().count() <= 32),
                Some("toggle") => serde_json::from_str::<bool>(raw.get()).is_ok(),
                Some("dateTime") => {
                    serde_json::from_str::<String>(raw.get()).is_ok_and(|value| date(&value))
                }
                Some("choice") => serde_json::from_str::<String>(raw.get()).is_ok_and(|value| {
                    field["choices"]
                        .as_array()
                        .is_some_and(|choices| choices.iter().any(|choice| choice["key"] == value))
                }),
                _ => false,
            }
        })
    }
    pub fn form_values(&self, fields: &Value, typed: bool) -> Option<Value> {
        let specifications = self.encoded["fields"].as_array()?;
        if fields.as_object()?.len() != specifications.len() {
            return None;
        }
        let mut result = Map::new();
        for field in specifications {
            let name = field["key"].as_str()?;
            let kind = field["kind"].as_str()?;
            let value = fields.get(name)?;
            let parsed = match kind {
                "toggle" if value.is_boolean() => value.clone(),
                "number" if short(value, 32) => {
                    if typed {
                        Value::Number(dialog_number(value.as_str()?)?)
                    } else {
                        value.clone()
                    }
                }
                "dateTime" if value.as_str().is_some_and(date) => value.clone(),
                "choice"
                    if field["choices"]
                        .as_array()?
                        .iter()
                        .any(|choice| &choice["key"] == value) =>
                {
                    value.clone()
                }
                "text" if short(value, 512) => value.clone(),
                "markdown" if short(value, 8192) => value.clone(),
                _ => return None,
            };
            result.insert(name.into(), parsed);
        }
        Some(Value::Object(result))
    }
    pub fn callback_input(
        &self,
        request: &str,
        context: &Value,
        confirmed: bool,
        fields: &Value,
    ) -> Option<Value> {
        let mut result = json!({"requestId":request,"confirmed":confirmed,"context":context});
        if confirmed {
            match self.encoded["kind"].as_str()? {
                "form" => result["values"] = self.form_values(fields, true)?,
                "editor" => result["values"] = fields.clone(),
                _ => {}
            }
        }
        (serde_json::to_vec(&result).ok()?.len() <= 16384).then_some(result)
    }
}
pub fn draft_fields(encoded: &[u8]) -> Option<BTreeMap<String, Box<RawValue>>> {
    struct UniqueFields;
    impl<'de> Visitor<'de> for UniqueFields {
        type Value = BTreeMap<String, Box<RawValue>>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("bounded protected fields")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut fields = BTreeMap::new();
            while let Some((name, field)) = access.next_entry()? {
                if fields.len() >= 32 || fields.insert(name, field).is_some() {
                    return Err(de::Error::custom("invalid protected fields"));
                }
            }
            Ok(fields)
        }
    }
    use serde::Deserializer as _;
    if encoded.len() > 65536 {
        return None;
    }
    let mut parser = serde_json::Deserializer::from_slice(encoded);
    let fields = parser.deserialize_map(UniqueFields).ok()?;
    parser.end().ok()?;
    Some(fields)
}
fn dialog_number(text: &str) -> Option<Number> {
    let trimmed = text.trim();
    let (sign, digits) = trimmed
        .strip_prefix('-')
        .map_or((1, trimmed.strip_prefix('+').unwrap_or(trimmed)), |s| {
            (-1, s)
        });
    if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        if hex.is_empty() || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let n = i64::from_str_radix(hex, 16).ok()?.checked_mul(sign)?;
        return (n.unsigned_abs() <= 1000000000000).then(|| n.into());
    }
    if let Ok(n) = trimmed.parse::<i64>() {
        return (n.unsigned_abs() <= 1000000000000).then(|| n.into());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_digit() || b".eE+-".contains(&b))
    {
        return None;
    }
    let n = trimmed.parse::<f64>().ok()?;
    if n.abs() > 1e12 {
        return None;
    }
    Number::from_f64(n)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn form_is_typed_only_at_confirmation() {
        let labels = json!({"en":"Name","zh":"标题"});
        let form = json!({"kind":"form","title":labels,"fields":[{"key":"amount","kind":"number","initial":3,"label":labels},{"key":"enabled","kind":"toggle","initial":false,"label":labels}]});
        let prompt = Prompt::parse(&serde_json::to_vec(&form).unwrap()).unwrap();
        assert_eq!(prompt.initial(), json!({"amount":"3","enabled":false}));
        let pending = json!({"amount":"-","enabled":true});
        assert_eq!(prompt.form_values(&pending, false), Some(pending.clone()));
        assert!(prompt.form_values(&pending, true).is_none());
        assert_eq!(
            prompt.form_values(&json!({"amount":"-0x10","enabled":true}), true),
            Some(json!({"amount":-16,"enabled":true}))
        );
        assert!(
            prompt
                .callback_input("id", &Value::Null, false, &pending)
                .unwrap()
                .get("values")
                .is_none()
        );
        let mut duplicate = form.clone();
        duplicate["fields"][1]["key"] = json!("amount");
        assert!(Prompt::parse(&serde_json::to_vec(&duplicate).unwrap()).is_none());
    }

    #[test]
    fn pending_text_preserves_incomplete_utf16_and_rejects_duplicate_fields() {
        let prompt = Prompt::parse(br#"{"kind":"form","title":{"en":"Draft","zh":"Draft"},"fields":[{"key":"name","kind":"text","initial":"","label":{"en":"Name","zh":"Name"}}]}"#).unwrap();
        let encoded = br#"{"name":"\ud83d"}"#;
        assert!(prompt.pending_form(encoded));
        assert!(serde_json::from_slice::<Value>(encoded).is_err());
        assert!(!prompt.pending_form(br#"{"name":"one","name":"two"}"#));
        assert!(!prompt.pending_form(br#"{"name":42}"#));
    }
}
