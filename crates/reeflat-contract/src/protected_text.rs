use std::fmt::Write;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProtectedText(Vec<u16>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextFault {
    InvalidArgument,
    BodyTooLarge,
}

impl ProtectedText {
    pub fn decode(encoded: &[u8], maximum: usize) -> Result<Self, TextFault> {
        use TextFault::{BodyTooLarge, InvalidArgument};
        let encoded = encoded.trim_ascii();
        if encoded.len() > 8 * 1024 * 1024
            || encoded.len() < 2
            || encoded[0] != b'"'
            || encoded[encoded.len() - 1] != b'"'
        {
            return Err(InvalidArgument);
        }
        let source =
            std::str::from_utf8(&encoded[1..encoded.len() - 1]).map_err(|_| InvalidArgument)?;
        let mut characters = source.chars();
        let mut units = Vec::new();
        while let Some(character) = characters.next() {
            if character == '\\' {
                let escaped = match characters.next().ok_or(InvalidArgument)? {
                    '"' => 34,
                    '\\' => 92,
                    '/' => 47,
                    'b' => 8,
                    'f' => 12,
                    'n' => 10,
                    'r' => 13,
                    't' => 9,
                    'u' => {
                        let mut digit = 0;
                        for _ in 0..4 {
                            digit = digit * 16
                                + characters
                                    .next()
                                    .and_then(|hex| hex.to_digit(16))
                                    .ok_or(InvalidArgument)?
                                    as u16;
                        }
                        digit
                    }
                    _ => return Err(InvalidArgument),
                };
                units.push(escaped);
            } else {
                if character == '"' || character < ' ' {
                    return Err(InvalidArgument);
                }
                units.extend_from_slice(character.encode_utf16(&mut [0; 2]));
            }
            if units.len() > maximum {
                return Err(BodyTooLarge);
            }
        }
        Ok(Self(units))
    }

    pub fn splice(
        &self,
        start: usize,
        end: usize,
        insert: &Self,
        maximum: usize,
    ) -> Result<Self, TextFault> {
        if start > end || end > self.0.len() {
            return Err(TextFault::InvalidArgument);
        }
        let length = self.0.len() - (end - start) + insert.0.len();
        if length > maximum {
            return Err(TextFault::BodyTooLarge);
        }
        let mut units = Vec::with_capacity(length);
        units.extend_from_slice(&self.0[..start]);
        units.extend_from_slice(&insert.0);
        units.extend_from_slice(&self.0[end..]);
        Ok(Self(units))
    }

    pub fn encoded(&self) -> String {
        let mut encoded = String::from("\"");
        for decoded in char::decode_utf16(self.0.iter().copied()) {
            match decoded {
                Ok('"') => encoded.push_str("\\\""),
                Ok('\\') => encoded.push_str("\\\\"),
                Ok('\u{8}') => encoded.push_str("\\b"),
                Ok('\u{c}') => encoded.push_str("\\f"),
                Ok('\n') => encoded.push_str("\\n"),
                Ok('\r') => encoded.push_str("\\r"),
                Ok('\t') => encoded.push_str("\\t"),
                Ok(control) if control < ' ' => {
                    write!(encoded, "\\u{:04x}", control as u32).unwrap();
                }
                Ok(character) => encoded.push(character),
                Err(uncoupled) => {
                    write!(encoded, "\\u{:04x}", uncoupled.unpaired_surrogate()).unwrap();
                }
            }
        }
        encoded.push('"');
        encoded
    }

    pub fn utf8(&self) -> Result<String, TextFault> {
        String::from_utf16(&self.0).map_err(|_| TextFault::InvalidArgument)
    }

    pub fn as_units(&self) -> &[u16] {
        &self.0
    }

    pub fn units(&self) -> usize {
        self.0.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_utf16_stays_local_until_completed() {
        let original = ProtectedText::decode(br#""\ud83c""#, 2).unwrap();
        let tail = ProtectedText::decode(br#""\udf0a""#, 1).unwrap();
        assert_eq!(original.utf8(), Err(TextFault::InvalidArgument));
        assert_eq!(original.encoded(), r#""\ud83c""#);
        let complete = original.splice(1, 1, &tail, 2).unwrap();
        assert_eq!(complete.encoded(), "\"🌊\"");
        assert_eq!(complete.utf8().unwrap(), "🌊");
        assert_eq!(complete.units(), 2);
        assert_eq!(
            complete.splice(2, 2, &tail, 2),
            Err(TextFault::BodyTooLarge)
        );
        assert_eq!(
            complete.splice(3, 3, &tail, 8),
            Err(TextFault::InvalidArgument)
        );
    }

    #[test]
    fn rejecting_invalid_json_is_distinct_from_incomplete_utf16() {
        for invalid in [
            br#""x"y""#.as_slice(),
            br#""\q""#,
            br#""\u12z4""#,
            b"\"\n\"",
            b"not a string",
        ] {
            assert_eq!(
                ProtectedText::decode(invalid, 10),
                Err(TextFault::InvalidArgument)
            );
        }
        assert_eq!(
            ProtectedText::decode(br#""\u0000\t\\\"""#, 4)
                .unwrap()
                .encoded(),
            r#""\u0000\t\\\"""#
        );
    }
}
