//! Session manager search and paging on the merged wire rows.
use super::{object, text};
use reverie_contracts::js_json::{Object, Value};

const SEARCH_FIELDS: &[&str] = &[
    "name",
    "firstPrompt",
    "lastPrompt",
    "workingDir",
    "sessionId",
    "worktreeName",
    "gitBranch",
];

pub fn filter_and_paginate(
    rows: Vec<Value>,
    query: &[u16],
    offset: Option<f64>,
    limit: Option<f64>,
) -> Object {
    let query = fold(trim_query(query));
    let mut hits = rows
        .into_iter()
        .filter(|row| query.is_empty() || object(row).is_some_and(|row| matches(row, &query)))
        .collect::<Vec<_>>();
    let total = hits.len();
    let offset = offset.unwrap_or(0.0);
    let limit = limit.unwrap_or(100.0);
    if offset.is_nan() || limit.is_nan() {
        hits.clear();
    } else {
        let start = (offset.floor().max(0.0) as usize).min(total);
        let count = limit.floor().clamp(1.0, 500.0) as usize;
        hits.truncate(start.saturating_add(count));
        hits.drain(..start);
    }
    let mut result = Object::default();
    result.set("sessions", Value::Array(hits));
    result.set("total", Value::Number(total as f64));
    result
}

fn matches(row: &Object, query: &[u16]) -> bool {
    let combined = SEARCH_FIELDS
        .iter()
        .filter_map(|field| text(row, field))
        .collect::<Vec<_>>()
        .join(&[0x20][..]);
    fold(&combined)
        .windows(query.len())
        .any(|window| window == query)
}

fn trim_query(query: &[u16]) -> &[u16] {
    let whitespace = |unit| {
        matches!(unit, 0x9..=0xd | 0x20 | 0xa0 | 0x1680 | 0x2000..=0x200a |
        0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
    };
    let start = query
        .iter()
        .position(|unit| !whitespace(*unit))
        .unwrap_or(query.len());
    let end = query
        .iter()
        .rposition(|unit| !whitespace(*unit))
        .map_or(start, |last| last + 1);
    &query[start..end]
}

fn fold(units: &[u16]) -> Vec<u16> {
    let mut folded = Vec::with_capacity(units.len());
    let mut scalar_text = String::new();
    for value in char::decode_utf16(units.iter().copied()) {
        match value {
            Ok(character) => scalar_text.push(character),
            Err(unpaired) => {
                folded.extend(scalar_text.to_lowercase().encode_utf16());
                scalar_text.clear();
                folded.push(unpaired.unpaired_surrogate());
            }
        }
    }
    folded.extend(scalar_text.to_lowercase().encode_utf16());
    folded
}
