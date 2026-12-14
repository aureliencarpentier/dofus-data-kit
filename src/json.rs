use std::{collections::BTreeMap, io::Write};

use serde_json::{Number, value::RawValue};

use crate::{Result, invalid, json_error};

/// Encode the record's identifier as JSON, keeping string and numeric IDs distinct.
pub(crate) fn identity(record: &RawValue, field: &str) -> Result<String> {
    let fields: BTreeMap<String, &RawValue> =
        serde_json::from_str(record.get()).map_err(|error| json_error("record object", error))?;
    let value = fields
        .get(field)
        .ok_or_else(|| invalid(format!("record is missing identifier {field:?}")))?;
    let raw = value.get();
    if raw.starts_with('"') {
        return serde_json::from_str::<String>(raw)
            .and_then(|value| serde_json::to_string(&value))
            .map_err(|error| json_error("record identifier", error));
    }
    if raw
        .trim_start_matches('-')
        .bytes()
        .all(|c| c.is_ascii_digit())
    {
        return Ok(if raw == "-0" { "0" } else { raw }.into());
    }
    Err(invalid(format!(
        "identifier {field:?} must be a JSON string or integer"
    )))
}

/// Reformat whitespace outside string tokens. Numeric lexemes and object members
/// are emitted verbatim, including data under serde_json's private marker keys.
pub(crate) fn write_record(
    mut writer: impl Write,
    record: &RawValue,
    pretty: bool,
) -> std::io::Result<()> {
    let bytes = record.get().as_bytes();
    let mut string = false;
    let mut escaped = false;
    let mut depth = 1;
    let mut previous = 0;
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        if string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                string = false;
            }
            continue;
        }
        if byte.is_ascii_whitespace() {
            writer.write_all(&bytes[start..index])?;
            start = index + 1;
            continue;
        }
        if pretty {
            let close = matches!(byte, b'}' | b']');
            if close {
                depth -= 1;
            }
            let empty = matches!((previous, byte), (b'{', b'}') | (b'[', b']'));
            let new_line = !empty && (close || matches!(previous, b'{' | b'[' | b','));
            if new_line || previous == b':' {
                writer.write_all(&bytes[start..index])?;
                if new_line {
                    writer.write_all(b"\n")?;
                    for _ in 0..depth {
                        writer.write_all(b"  ")?;
                    }
                } else {
                    writer.write_all(b" ")?;
                }
                start = index;
            }
            if matches!(byte, b'{' | b'[') {
                depth += 1;
            }
        }
        string = byte == b'"';
        previous = byte;
    }
    writer.write_all(&bytes[start..])
}

pub(crate) fn equal(a: &RawValue, b: &RawValue) -> Result<bool> {
    fn decode<'a, T: serde::Deserialize<'a>>(value: &'a RawValue) -> Result<T> {
        serde_json::from_str(value.get()).map_err(|error| json_error("record comparison", error))
    }

    if a.get() == b.get() {
        return Ok(true);
    }
    let kinds = (a.get().as_bytes()[0], b.get().as_bytes()[0]);
    match kinds {
        (b'{', b'{') => {
            let left: BTreeMap<String, &RawValue> = decode(a)?;
            let right: BTreeMap<String, &RawValue> = decode(b)?;
            if left.len() != right.len() {
                return Ok(false);
            }
            for (key, value) in left {
                let Some(other) = right.get(&key) else {
                    return Ok(false);
                };
                if !equal(value, other)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (b'[', b'[') => {
            let left: Vec<&RawValue> = decode(a)?;
            let right: Vec<&RawValue> = decode(b)?;
            if left.len() != right.len() {
                return Ok(false);
            }
            for (value, other) in left.into_iter().zip(right) {
                if !equal(value, other)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (b'"', b'"') => Ok(decode::<String>(a)? == decode::<String>(b)?),
        (b'-' | b'0'..=b'9', b'-' | b'0'..=b'9') => {
            let left: Number = decode(a)?;
            let right: Number = decode(b)?;
            Ok(normalize_number(left.as_str()) == normalize_number(right.as_str()))
        }
        _ => Ok(false),
    }
}

// The exponent offset is bounded by the significand length. Add it using decimal
// digits so comparison also works for exponents outside machine integer ranges.
fn normalize_number(raw: &str) -> (bool, String, String) {
    let (mantissa, exponent) = raw.split_once(['e', 'E']).unwrap_or((raw, "0"));
    let unsigned = mantissa.trim_start_matches('-');
    let fraction = unsigned
        .split_once('.')
        .map_or(0, |(_, digits)| digits.len());
    let digits = unsigned.replace('.', "");
    let significant = digits.trim_start_matches('0').trim_end_matches('0');
    if significant.is_empty() {
        return (false, String::new(), "0".into());
    }
    let trailing = digits.len() - digits.trim_end_matches('0').len();
    (
        mantissa.starts_with('-'),
        significant.into(),
        shift_exponent(exponent, trailing as i128 - fraction as i128),
    )
}

fn shift_exponent(exponent: &str, shift: i128) -> String {
    if let Some(value) = exponent
        .parse::<i128>()
        .ok()
        .and_then(|value| value.checked_add(shift))
    {
        return value.to_string();
    }
    // Overflowed exponents have at least 38 decimal digits. The shift cannot
    // change their sign.
    let negative = exponent.starts_with('-');
    let mut carry = if negative { -shift } else { shift };
    let mut digits = Vec::new();
    for byte in exponent
        .trim_start_matches(['-', '+'])
        .trim_start_matches('0')
        .bytes()
        .rev()
    {
        carry += i128::from(byte - b'0');
        digits.push(char::from(b'0' + carry.rem_euclid(10) as u8));
        carry = carry.div_euclid(10);
    }
    while carry > 0 {
        digits.push(char::from(b'0' + (carry % 10) as u8));
        carry /= 10;
    }
    while digits.last() == Some(&'0') {
        digits.pop();
    }
    if negative {
        digits.push('-');
    }
    digits.into_iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(document: &str) -> &RawValue {
        serde_json::from_str(document).unwrap()
    }

    #[test]
    fn formatting_preserves_numeric_lexemes_escapes_and_unknown_members() {
        let original = raw(
            r#"{"\u0069d":999999999999999999999999999,"nested":[{"escape":" } \" x ","n":1e3000},[],null],"$serde_json::private::Number":"unknown"}"#,
        );
        let mut formatted = Vec::new();
        write_record(&mut formatted, original, true).unwrap();
        let pretty = String::from_utf8(formatted).unwrap();
        assert!(pretty.contains("\n    \"nested\": [\n"));
        assert!(pretty.contains("1e3000"));
        let read = raw(&pretty);
        assert!(equal(read, original).unwrap());
        assert_eq!(identity(read, "id").unwrap(), "999999999999999999999999999");
        let mut compact = Vec::new();
        write_record(&mut compact, read, false).unwrap();
        assert_eq!(compact, original.get().as_bytes());
    }

    #[test]
    fn comparison_covers_objects_arrays_and_huge_exact_decimals() {
        let a =
            raw(r#"{"a":{"z":null,"v":1e99999999999999999999999999999999999999999},"b":[1,-0,3]}"#);
        let b = raw(
            r#"{"b":[1.00,0e7,3],"a":{"v":10e99999999999999999999999999999999999999998,"z":null}}"#,
        );
        assert!(equal(a, b).unwrap());
        assert!(!equal(raw("[1,2]"), raw("[2,1]")).unwrap());
        assert!(
            !equal(
                raw("0.000000000000000000001"),
                raw("0.000000000000000000002")
            )
            .unwrap()
        );
    }
}
