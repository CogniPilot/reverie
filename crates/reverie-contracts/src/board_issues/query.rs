use super::{BoardError, ISSUE_STATUSES, Units, as_object, text};
use crate::js_json::{self, Object, Value};
use reverie_core::chat_message::trim;
use std::collections::HashSet;

const PARAMETERS: &[&str] = &["mine", "owner", "status", "tag", "fields"];
const FIELDS: &[&str] = &[
    "id",
    "title",
    "description",
    "acceptance",
    "owner",
    "ownerLabel",
    "requester",
    "source",
    "status",
    "reason",
    "tags",
    "milestoneId",
    "links",
    "start",
    "end",
    "scale",
    "createdAt",
    "updatedAt",
    "doneAt",
    "track",
];

#[derive(Default)]
pub(super) struct Query {
    pub(super) mine: bool,
    pub(super) owners: Vec<Units>,
    pub(super) statuses: Vec<Units>,
    pub(super) tags: Vec<Units>,
    pub(super) fields: Vec<Units>,
}

impl Query {
    pub(super) fn parse(wire: &str) -> Result<Self, BoardError> {
        let value = js_json::parse(wire, 3).map_err(|_| bad("body", "Invalid Board query"))?;
        let object = as_object(&value).ok_or_else(|| bad("body", "Invalid Board query"))?;
        let query = Self {
            mine: mine(object)?,
            owners: list(object, "owner", |text| text.len() <= 100)?,
            statuses: list(object, "status", |text| allowed(text, &ISSUE_STATUSES))?,
            tags: list(object, "tag", |text| text.len() <= 40)?,
            fields: list(object, "fields", |text| allowed(text, FIELDS))?,
        };
        let unknown: Vec<_> = object
            .entries()
            .iter()
            .map(|(key, _)| key)
            .filter(|key| !allowed(key, PARAMETERS))
            .map(|key| format!("{:?}", String::from_utf16_lossy(key)))
            .collect();
        match unknown.as_slice() {
            [] => Ok(query),
            [key] => Err(bad("body", &format!("Unrecognized key: {key}"))),
            _ => Err(bad(
                "body",
                &format!("Unrecognized keys: {}", unknown.join(", ")),
            )),
        }
    }
}

fn mine(object: &Object) -> Result<bool, BoardError> {
    let Some(value) = object.get("mine") else {
        return Ok(false);
    };
    match text(Some(value)) {
        Some(value) if equal(value, "true") => Ok(true),
        Some(value) if equal(value, "false") => Ok(false),
        _ => Err(bad("mine", "Expected true or false")),
    }
}

fn list(
    query: &Object,
    key: &str,
    validate: impl Fn(&[u16]) -> bool,
) -> Result<Vec<Units>, BoardError> {
    let Some(value) = query.get(key) else {
        return Ok(vec![]);
    };
    let parts: Vec<_> = match value {
        Value::Array(values) => values.iter().map(|value| text(Some(value))).collect(),
        _ => vec![text(Some(value))],
    };
    let parts = parts
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| bad(key, "Expected a comma-separated string"))?;
    let joined_length =
        parts.iter().map(|value| value.len()).sum::<usize>() + parts.len().saturating_sub(1);
    if joined_length > 2000 {
        return Err(bad(key, "Must contain at most 2000 characters"));
    }
    let mut seen = HashSet::new();
    let values: Vec<_> = parts
        .into_iter()
        .flat_map(|value| value.split(|&unit| unit == u16::from(b',')))
        .map(trim)
        .filter(|value| !value.is_empty() && seen.insert(*value))
        .map(<[u16]>::to_vec)
        .collect();
    if values.is_empty() {
        return Err(bad(key, "needs at least one value"));
    }
    if let Some(index) = values.iter().position(|value| !validate(value)) {
        return Err(bad(&format!("{key}.{index}"), "Invalid filter value"));
    }
    Ok(values)
}

fn allowed(value: &[u16], options: &[&str]) -> bool {
    options.iter().any(|candidate| equal(value, candidate))
}

pub(super) fn equal(value: &[u16], candidate: &str) -> bool {
    value.iter().copied().eq(candidate.encode_utf16())
}

fn bad(path: &str, description: &str) -> BoardError {
    BoardError::new(400, format!("{path}: {description}"))
}
