use super::{Problem, Result, as_object, string, text};
use crate::{
    board_issues::valid_id,
    js_json::{Object, Value},
};
use reverie_core::chat_message::{lowercase, trim};
use std::collections::HashSet;

pub(super) const MAX_INTEGER: f64 = 9_007_199_254_740_991.0;

pub(super) fn integer(value: &Value, field: &str) -> Result<Value> {
    match value {
        Value::Number(value) if (0.0..=MAX_INTEGER).contains(value) && value.fract() == 0.0 => {
            Ok(Value::Number(*value))
        }
        _ => Err(Problem::field(field, "expected a nonnegative safe integer")),
    }
}

pub(super) fn id(value: &Value) -> Result<Value> {
    let units = text(value).ok_or_else(|| Problem::field("id", "expected a string"))?;
    let id = String::from_utf16_lossy(units);
    if !valid_id(&id) {
        return Err(Problem::field(
            "id",
            "An id is 1-64 letters, digits or _ . : -",
        ));
    }
    Ok(value.clone())
}

pub(super) fn line(value: &Value, field: &str, min: usize, max: usize) -> Result<Value> {
    let units = trim(text(value).ok_or_else(|| Problem::field(field, "expected a string"))?);
    length(units, field, min, max)
}

fn length(units: &[u16], field: &str, min: usize, max: usize) -> Result<Value> {
    if !(min..=max).contains(&units.len()) {
        return Err(Problem::field(
            field,
            &format!("expected {min}–{max} characters"),
        ));
    }
    Ok(Value::String(units.to_vec()))
}

pub(super) fn options(value: &Value) -> Result<Value> {
    let Value::Array(values) = value else {
        return Err(Problem::field("options", "expected a list of choices"));
    };
    if values.len() < 2 {
        return Err(Problem::field(
            "options",
            "Give at least two decision options (CLI: repeat --option)",
        ));
    }
    if values.len() > 10 {
        return Err(Problem::field("options", "expected at most 10 choices"));
    }
    let values = values
        .iter()
        .enumerate()
        .map(|(index, value)| line(value, &format!("options.{index}"), 1, 200))
        .collect::<Result<Vec<_>>>()?;
    let keys: HashSet<_> = values.iter().filter_map(text).map(lowercase).collect();
    if keys.len() != values.len() {
        return Err(Problem::field(
            "options",
            "Decision options must be distinct",
        ));
    }
    Ok(Value::Array(values))
}

pub(super) fn only(object: &Object, allowed: &[&str], path: &str) -> Result<()> {
    let unexpected = object
        .entries()
        .iter()
        .filter(|(key, _)| {
            !key.iter().copied().eq("__proto__".encode_utf16())
                && !allowed
                    .iter()
                    .any(|field| key.iter().copied().eq(field.encode_utf16()))
        })
        .map(|(key, _)| format!("{:?}", String::from_utf16_lossy(key)))
        .collect::<Vec<_>>();
    match unexpected.as_slice() {
        [] => Ok(()),
        [key] => Err(Problem::field(path, &format!("Unrecognized key: {key}"))),
        _ => Err(Problem::field(
            path,
            &format!("Unrecognized keys: {}", unexpected.join(", ")),
        )),
    }
}

pub(super) fn required<'a>(object: &'a Object, key: &str, field: &str) -> Result<&'a Value> {
    object
        .get(key)
        .ok_or_else(|| Problem::field(field, "required"))
}

pub(super) fn optional(
    source: &Object,
    target: &mut Object,
    field: &str,
    parse: impl FnOnce(&Value) -> Result<Value>,
) -> Result<()> {
    if let Some(value) = source.get(field) {
        target.set(field, parse(value)?);
    }
    Ok(())
}

pub(crate) fn note(source: &Object, allow_null: bool) -> Result<Object> {
    let mut result = Object::default();
    optional(source, &mut result, "summary", |value| {
        note_line(value, "summary", allow_null)
    })?;
    optional(source, &mut result, "recommendation", |value| {
        if allow_null && *value == Value::Null {
            return Ok(Value::Null);
        }
        recommendation(value, allow_null)
    })?;
    optional(source, &mut result, "tradeoff", |value| {
        note_line(value, "tradeoff", allow_null)
    })?;
    Ok(result)
}

fn note_line(value: &Value, field: &str, allow_null: bool) -> Result<Value> {
    if allow_null && *value == Value::Null {
        return Ok(Value::Null);
    }
    line(value, field, 0, 300)
}

fn recommendation(value: &Value, optional_author: bool) -> Result<Value> {
    let source =
        as_object(value).ok_or_else(|| Problem::field("recommendation", "expected an object"))?;
    let mut result = Object::default();
    let option = required(source, "option", "recommendation.option")?;
    result.set("option", line(option, "recommendation.option", 1, 200)?);
    let reason = source.get("reason").map_or_else(
        || Ok(string("")),
        |value| line(value, "recommendation.reason", 0, 300),
    )?;
    result.set("reason", reason);
    match source.get("by") {
        Some(value) => result.set("by", line(value, "recommendation.by", 1, 100)?),
        None if !optional_author => return Err(Problem::field("recommendation.by", "required")),
        None => {}
    }
    only(source, &["option", "reason", "by"], "recommendation")?;
    Ok(Value::Object(result))
}

/// This field order and these defaults are part of existing decision keys.
pub(crate) fn canonical(source: &Object) -> Result<Object> {
    let mut result = Object::default();
    result.set("id", id(required(source, "id", "id")?)?);
    leading(source, &mut result)?;
    append_note(&mut result, note(source, false)?);
    optional(source, &mut result, "options", options)?;
    optional(source, &mut result, "chosen", |value| {
        line(value, "chosen", 1, 200)
    })?;
    result.set("at", integer(required(source, "at", "at")?, "at")?);
    optional(source, &mut result, "clearedAt", |value| {
        integer(value, "clearedAt")
    })?;
    optional(source, &mut result, "clearedBy", |value| {
        let units = text(value).ok_or_else(|| Problem::field("clearedBy", "expected a string"))?;
        length(units, "clearedBy", 0, 100)
    })?;
    only(
        source,
        &[
            "id",
            "text",
            "where",
            "summary",
            "recommendation",
            "tradeoff",
            "options",
            "chosen",
            "at",
            "clearedAt",
            "clearedBy",
        ],
        "decision",
    )?;
    Ok(result)
}

pub(super) fn leading(source: &Object, result: &mut Object) -> Result<()> {
    result.set(
        "text",
        line(required(source, "text", "text")?, "text", 1, 500)?,
    );
    let where_ = source
        .get("where")
        .map_or_else(|| Ok(string("")), |value| line(value, "where", 0, 200))?;
    result.set("where", where_);
    Ok(())
}

pub(super) fn append_note(target: &mut Object, source: Object) {
    for (name, value) in source.entries() {
        target.insert(name.clone(), value.clone());
    }
}
