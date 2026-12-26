use super::{BoardError, Object, Result, Value, js_json, malformed};
use sha2::{Digest, Sha256};

pub(super) fn parse(wire: &str, field: &str) -> Result<Object> {
    match js_json::parse(wire, 64) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(Value::Null) => Ok(Object::default()),
        _ => Err(BoardError::new(
            400,
            format!("{field}: Expected a JSON object"),
        )),
    }
}

pub(super) fn take_object(source: &mut Object, field: &str) -> Result<Option<Object>> {
    match source.remove_named(field) {
        None => Ok(None),
        Some(Value::Object(child)) => Ok(Some(child)),
        _ => Err(malformed(format!("{field}: Expected an object"))),
    }
}

pub(super) fn object<'a>(value: &'a Value, field: &str) -> Result<&'a Object> {
    match value {
        Value::Object(value) => Ok(value),
        _ => Err(malformed(format!("{field}: Expected an object"))),
    }
}

pub(super) fn string<'a>(value: &'a Value, field: &str) -> Result<&'a [u16]> {
    match value {
        Value::String(value) => Ok(value),
        _ => Err(malformed(format!("{field}: Expected text"))),
    }
}

pub(super) fn string_field<'a>(object: &'a Object, field: &str) -> Result<&'a [u16]> {
    let value = object
        .get(field)
        .ok_or_else(|| malformed(format!("{field}: Required")))?;
    string(value, field)
}

pub(super) fn optional_text<'a>(object: &'a Object, field: &str) -> Result<&'a [u16]> {
    match object.get(field) {
        Some(Value::Null) | None => Ok(&[]),
        Some(value) => string(value, field),
    }
}

pub(super) fn rows<'a>(object: &'a Object, field: &str) -> Result<&'a [Value]> {
    match object.get(field) {
        Some(Value::Array(rows)) => Ok(rows),
        None | Some(Value::Null) => Ok(&[]),
        _ => Err(malformed(format!("{field}: Expected a list"))),
    }
}

pub(super) fn number(value: &Value, field: &str) -> Result<f64> {
    match value {
        Value::Number(value) if value.is_finite() => Ok(*value),
        _ => Err(malformed(format!("{field}: Expected a number"))),
    }
}

pub(super) fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

pub(super) fn clipped(text: &[u16], length: usize) -> Value {
    Value::String(text[..text.len().min(length)].to_vec())
}

pub(super) fn id(prefix: char, values: &[&str]) -> Value {
    let mut hash = Sha256::new();
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            hash.update([0]);
        }
        hash.update(value.as_bytes());
    }
    let hash = crate::digest::hex(&hash.finalize().into());
    text(&format!("{prefix}-{}", &hash[..10]))
}
