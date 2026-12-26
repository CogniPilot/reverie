//! The console's schema rules over JSON as JavaScript reads and writes it.
use crate::uuid_wire;
use reverie_contracts::js_json::{Object, Value};
use reverie_core::docker_owner_resources::CpuList;
use std::ops::RangeInclusive;

pub(super) fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

pub(super) fn number(value: impl Into<f64>) -> Value {
    Value::Number(value.into())
}

pub(super) fn object(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut object = Object::default();
    for (key, value) in fields {
        object.set(key, value);
    }
    Value::Object(object)
}

pub(super) fn cpus(values: &[u16]) -> Value {
    Value::Array(values.iter().copied().map(number).collect())
}

pub(super) fn texts(values: &[&str]) -> Value {
    Value::Array(values.iter().copied().map(text).collect())
}

pub(super) fn nullable<T>(value: Option<T>, write: impl FnOnce(T) -> Value) -> Value {
    value.map_or(Value::Null, write)
}

/// An object with exactly these keys, as a strict schema requires.
pub(super) fn strict<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Object> {
    let Value::Object(object) = value else {
        return None;
    };
    (object.len() == keys.len() && keys.iter().all(|key| object.get(key).is_some()))
        .then_some(object)
}

pub(super) fn string(value: &Value) -> Option<String> {
    match value {
        Value::String(units) => String::from_utf16(units).ok(),
        _ => None,
    }
}

pub(super) fn literal(value: &Value, expected: &str) -> Option<()> {
    (string(value)? == expected).then_some(())
}

pub(super) fn integer(value: &Value, range: RangeInclusive<u64>) -> Option<u64> {
    let Value::Number(number) = value else {
        return None;
    };
    let whole = number.fract() == 0.0 && *number >= 0.0 && *number <= *range.end() as f64;
    // The range was just checked, so the conversion is exact.
    let integer = whole.then_some(*number as u64)?;
    range.contains(&integer).then_some(integer)
}

/// `null`, or what `read` accepts.
pub(super) fn optional<T>(
    value: &Value,
    read: impl FnOnce(&Value) -> Option<T>,
) -> Option<Option<T>> {
    match value {
        Value::Null => Some(None),
        value => read(value).map(Some),
    }
}

/// A lowercase UUID.
pub(super) fn revision(value: &Value) -> Option<String> {
    string(value).filter(|text| uuid_wire::canonical_lower(text))
}

/// A box identity: 64 lowercase hexadecimal digits.
pub(super) fn digest(value: &Value) -> Option<String> {
    string(value).filter(|text| super::box_identity(text))
}

/// The owner of a multi-user console, or `null` for the single owner.
pub(super) fn owner(value: &Value) -> Option<Option<String>> {
    optional(value, |value| match value {
        Value::String(units) if (1..=200).contains(&units.len()) => string(value),
        _ => None,
    })
}

pub(super) fn valid_owner(owner: Option<&str>) -> bool {
    owner.is_none_or(|owner| (1..=200).contains(&owner.encode_utf16().count()))
}

pub(super) fn cpu_list(value: &Value) -> Option<CpuList> {
    let Value::Array(items) = value else {
        return None;
    };
    let values: Option<Vec<u16>> = items
        .iter()
        .map(|item| integer(item, 0..=4095).and_then(|cpu| u16::try_from(cpu).ok()))
        .collect();
    CpuList::new(values?)
}
