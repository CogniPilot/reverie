use chrono::{DateTime, SecondsFormat};
use regex::Regex;
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::chat_message::trim;
use std::{collections::HashSet, sync::LazyLock};

const TAGS: &[&str] = &[
    "decision",
    "promise",
    "correction",
    "preference",
    "identity",
    "relationship",
    "open-question",
    "lesson",
    "personal-reflection",
];
const TOPICS: &[&str] = &[
    "Shared history",
    "People",
    "Work",
    "Memory and harness",
    "Games and play",
    "Identity",
    "Other",
];
const IMPORTANCE: &[&str] = &["notable", "important", "keystone"];
const PROVENANCE: &[&str] = &["direct", "relayed", "reconstructed", "unknown"];
const OUTCOMES: &[&str] = &["done", "dropped", "result"];
const DRAFT_FIELDS: &[&str] = &["text", "tags", "sources", "annotations"];
const ANNOTATIONS: &[&str] = &[
    "topics",
    "importance",
    "provenance",
    "supersedes",
    "related",
    "reason",
    "due",
    "outcomeOf",
];
const FIELDS: &str = "journal fields";
const SOURCE_FIELDS: &str = "source fields";

static REFERENCE_CONTROL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").expect("constant reference pattern"));

/// Parse a draft without converting its strings to UTF-8. A lone surrogate
/// still counts as one replacement character toward the API's UTF-8 limit.
pub fn validate_draft(encoded: &str) -> Result<Object, &'static str> {
    let Ok(Value::Object(draft)) = js_json::parse(encoded, 128) else {
        return Err(FIELDS);
    };
    validate(&draft)?;
    Ok(draft)
}

pub(super) fn validate(draft: &Object) -> Result<(), &'static str> {
    let (Some(text), Some(tags), Some(sources)) =
        (draft.get("text"), draft.get("tags"), draft.get("sources"))
    else {
        return Err(FIELDS);
    };
    if !fields(draft, DRAFT_FIELDS) {
        return Err(FIELDS);
    }
    if bounded(text, 1024).is_none() {
        return Err("journal text must fit 1024 UTF-8 bytes");
    }
    let Some(tags) = choices(tags, 6, TAGS) else {
        return Err("controlled journal tags");
    };
    validate_sources(sources)?;
    if let Some(annotations) = draft.get("annotations") {
        validate_annotations(annotations, tags)?;
    }
    Ok(())
}

fn validate_sources(sources: &Value) -> Result<(), &'static str> {
    let Some(sources) = bounded_array(sources, 4) else {
        return Err("one to four source quotes required");
    };
    let mut references = HashSet::new();
    let mut messages = HashSet::new();
    for source in sources {
        let Value::Object(source) = source else {
            return Err(SOURCE_FIELDS);
        };
        if let Some(reference) = source.get("ref").filter(|_| source.len() == 1) {
            let Some(reference) = bounded(reference, 256) else {
                return Err("bounded distinct source reference required");
            };
            if REFERENCE_CONTROL.is_match(&String::from_utf16_lossy(reference))
                || !references.insert(reference)
            {
                return Err("bounded distinct source reference required");
            }
        } else {
            validate_message(source, &mut messages)?;
        }
    }
    Ok(())
}

fn validate_message<'a>(
    source: &'a Object,
    messages: &mut HashSet<(&'a [u16], &'a [u16])>,
) -> Result<(), &'static str> {
    let (Some(id), Some(room), Some(quote)) =
        (source.get("id"), source.get("roomId"), source.get("quote"))
    else {
        return Err(SOURCE_FIELDS);
    };
    if source.len() != 3 {
        return Err(SOURCE_FIELDS);
    }
    let duplicate = "distinct source message ids required";
    let id = units(id).filter(|id| name(id, false)).ok_or(duplicate)?;
    let room = units(room)
        .filter(|room| name(room, false))
        .ok_or(duplicate)?;
    if !messages.insert((room, id)) {
        return Err(duplicate);
    }
    bounded(quote, 256)
        .map(|_| ())
        .ok_or("bounded exact source quote required")
}

pub(super) fn name(units: &[u16], project: bool) -> bool {
    let max = if project { 64 } else { 100 };
    !units.is_empty()
        && units.len() <= max
        && units.iter().enumerate().all(|(index, &unit)| {
            u8::try_from(unit).is_ok_and(|byte| {
                byte.is_ascii_digit()
                    || byte.is_ascii_lowercase()
                    || (!project && byte.is_ascii_uppercase())
                    || (index > 0 && matches!(byte, b'-' | b'_'))
            })
        })
}

fn validate_annotations(value: &Value, tags: &[Value]) -> Result<(), &'static str> {
    let Value::Object(meta) = value else {
        return Err("bounded journal annotations required");
    };
    if meta.is_empty() || !fields(meta, ANNOTATIONS) {
        return Err("bounded journal annotations required");
    }
    validate_labels(meta)?;
    validate_links(meta, tags)?;
    let reason = meta.get("reason");
    if reason.is_some_and(|value| bounded(value, 200).is_none()) {
        return Err("a save reason is one short line of text");
    }
    if meta
        .get("due")
        .is_some_and(|value| !has(tags, "promise") || !due(value))
    {
        return Err("due is on a promise, as a canonical UTC time like 2026-11-03T20:00:00.000Z");
    }
    if let Some(value) = meta.get("outcomeOf") {
        validate_outcome(value, reason.is_some())?;
    }
    Ok(())
}

fn validate_labels(meta: &Object) -> Result<(), &'static str> {
    if meta
        .get("topics")
        .is_some_and(|value| choices(value, 6, TOPICS).is_none())
    {
        return Err("one to six distinct topics from the curated list required");
    }
    for (key, choices, error) in [
        (
            "importance",
            IMPORTANCE,
            "importance is notable, important or keystone",
        ),
        (
            "provenance",
            PROVENANCE,
            "provenance is direct, relayed, reconstructed or unknown",
        ),
    ] {
        if meta.get(key).is_some_and(|value| !one_of(value, choices)) {
            return Err(error);
        }
    }
    Ok(())
}

fn validate_links(meta: &Object, tags: &[Value]) -> Result<(), &'static str> {
    if meta
        .get("supersedes")
        .is_some_and(|value| !has(tags, "correction") || !entry_ids(value))
    {
        return Err("a correction names one to four prior journal entries");
    }
    if meta.get("related").is_some_and(|value| !entry_ids(value)) {
        return Err("related names one to four prior journal entries");
    }
    Ok(())
}

fn validate_outcome(value: &Value, has_reason: bool) -> Result<(), &'static str> {
    let invalid = "outcomeOf names one prior entry and a status: done, dropped or result";
    let Value::Object(outcome) = value else {
        return Err(invalid);
    };
    let Some(status) = outcome
        .get("status")
        .filter(|value| one_of(value, OUTCOMES))
    else {
        return Err(invalid);
    };
    if outcome.len() != 2 || outcome.get("entry").and_then(positive_id).is_none() {
        return Err(invalid);
    }
    if equals(status, "dropped") && !has_reason {
        return Err("a dropped promise needs a reason");
    }
    Ok(())
}

fn due(value: &Value) -> bool {
    let Some(units) = units(value) else {
        return false;
    };
    canonical_due(units)
}

fn canonical_due(units: &[u16]) -> bool {
    if units.len() != 24 {
        return false;
    }
    let Ok(text) = String::from_utf16(units) else {
        return false;
    };
    ("2000-".."2101-").contains(&text.as_str())
        && DateTime::parse_from_rfc3339(&text).is_ok_and(|time| {
            // Chrono can represent leap seconds. ECMAScript's calendar cannot.
            time.timestamp_subsec_millis() < 1000
                && time.to_rfc3339_opts(SecondsFormat::Millis, true) == text
        })
}

fn fields(object: &Object, allowed: &[&str]) -> bool {
    object.entries().iter().all(|(key, _)| {
        allowed
            .iter()
            .any(|name| name.encode_utf16().eq(key.iter().copied()))
    })
}

pub(super) fn units(value: &Value) -> Option<&[u16]> {
    match value {
        Value::String(text) => Some(text),
        _ => None,
    }
}

fn bounded(value: &Value, max: usize) -> Option<&[u16]> {
    units(value).filter(|text| {
        !trim(text).is_empty()
            && char::decode_utf16(text.iter().copied())
                .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER).len_utf8())
                .sum::<usize>()
                <= max
    })
}

pub(super) fn bounded_array(value: &Value, max: usize) -> Option<&[Value]> {
    match value {
        Value::Array(values) if (1..=max).contains(&values.len()) => Some(values),
        _ => None,
    }
}

fn choices<'a>(value: &'a Value, max: usize, allowed: &[&str]) -> Option<&'a [Value]> {
    let values = bounded_array(value, max)?;
    let mut seen = HashSet::new();
    values
        .iter()
        .all(|value| one_of(value, allowed) && seen.insert(units(value)))
        .then_some(values)
}

fn one_of(value: &Value, allowed: &[&str]) -> bool {
    allowed.iter().any(|choice| equals(value, choice))
}

pub(super) fn has(tags: &[Value], tag: &str) -> bool {
    tags.iter().any(|value| equals(value, tag))
}

fn equals(value: &Value, text: &str) -> bool {
    units(value).is_some_and(|units| text.encode_utf16().eq(units.iter().copied()))
}

fn entry_ids(value: &Value) -> bool {
    let mut seen = HashSet::new();
    bounded_array(value, 4).is_some_and(|ids| {
        ids.iter()
            .all(|id| positive_id(id).is_some_and(|id| seen.insert(id)))
    })
}

pub(super) fn positive_id(value: &Value) -> Option<i64> {
    match *value {
        Value::Number(id) if (1.0..=9_007_199_254_740_991.0).contains(&id) && id.fract() == 0.0 => {
            Some(id as i64)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_utf8_byte_limits_and_js_whitespace() {
        let make = |text: &str| {
            format!(r#"{{"text":"{text}","sources":[{{"ref":"release"}}],"tags":["lesson"]}}"#)
        };
        assert!(validate_draft(&make(&"🦊".repeat(256))).is_ok());
        assert_eq!(
            validate_draft(&make(&("🦊".repeat(256) + r"\ud800"))).unwrap_err(),
            "journal text must fit 1024 UTF-8 bytes"
        );
        assert!(validate_draft(&make(r"\u0085")).is_ok());
        assert!(validate_draft(&make(r"\ufeff")).is_err());
        assert!(validate_draft(&make(r"\ud800")).is_ok());
    }

    #[test]
    fn requires_valid_calendar_time_and_rejects_reference_controls() {
        for input in [
            "2026-02-30T00:00:00.000Z",
            "2026-01-01T00:00:60.000Z",
            "2101-01-01T00:00:00.000Z",
        ] {
            assert!(!canonical_due(&input.encode_utf16().collect::<Vec<_>>()));
        }
        assert!(canonical_due(
            &"2100-01-01T00:00:00.000Z"
                .encode_utf16()
                .collect::<Vec<_>>()
        ));
        let wire = r#"{"text":"note","tags":["lesson"],"sources":[{"ref":"release\u200e"}]}"#;
        assert_eq!(
            validate_draft(wire).unwrap_err(),
            "bounded distinct source reference required"
        );
    }
}
