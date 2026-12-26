//! Reconcile the installed handlers while retaining the workspace's hook settings.
use crate::js_json::{ParseError, array_index, quote, raw_items, raw_members};
use indexmap::IndexMap;
use std::borrow::Cow;
pub mod codex_trust;
mod document;
pub mod recipe;

pub use document::{DocumentChange, Edit, Provider};

const CALLBACK: &str = "/api/hook-event";

/// A refresh can update an existing Reverie install without adding a new one.
pub fn installed(hooks: &str) -> bool {
    hooks.contains(CALLBACK)
}

/// Merge JSON emitted by the settings reader and the hook recipe generator.
pub fn merge(
    existing: &str,
    generated: &str,
    marker_prefixes: &[String],
) -> Result<String, ParseError> {
    if marker_prefixes.iter().any(String::is_empty) {
        return Err(ParseError::Syntax);
    }
    let mut events: IndexMap<_, _> = object_or_empty(existing)?
        .into_iter()
        .map(|(name, wire)| (name, (Some(wire), None)))
        .collect();
    for (name, wire) in raw_members(generated)? {
        events.entry(name).or_default().1 = Some(wire);
    }
    events.sort_by_cached_key(|name, _| array_index(name).unwrap_or(u32::MAX));
    let mut hooks = String::from("{");
    for (name, (existing, generated)) in events {
        let existing = array_or_empty(existing)?;
        let event = match generated {
            Some(wire) => merge_event(existing, raw_items(wire)?, marker_prefixes)?,
            None => existing.into_iter().map(Cow::Borrowed).collect(),
        };
        append_member(&mut hooks, &name, &render_array(&event));
    }
    hooks.push('}');
    Ok(hooks)
}

fn object_or_empty(wire: &str) -> Result<Vec<(Vec<u16>, &str)>, ParseError> {
    if wire.trim_start().starts_with('{') {
        raw_members(wire)
    } else {
        Ok(Vec::new())
    }
}

fn array_or_empty(wire: Option<&str>) -> Result<Vec<&str>, ParseError> {
    wire.filter(|wire| wire.trim_start().starts_with('['))
        .map_or_else(|| Ok(Vec::new()), raw_items)
}

enum HandlerEdit {
    Retain,
    Drop,
    InsertGenerated { remainder: Option<String> },
}

fn merge_event<'a>(
    existing: Vec<&'a str>,
    generated: Vec<&'a str>,
    marker_prefixes: &[String],
) -> Result<Vec<Cow<'a, str>>, ParseError> {
    let mut entries = Vec::new();
    let mut generated = Some(generated);
    let mut insert = |entries: &mut Vec<_>| {
        entries.extend(generated.take().into_iter().flatten().map(Cow::Borrowed));
    };
    for entry in existing {
        match edit_handler(entry, marker_prefixes)? {
            HandlerEdit::Retain => entries.push(Cow::Borrowed(entry)),
            HandlerEdit::Drop => (),
            HandlerEdit::InsertGenerated { remainder } => {
                insert(&mut entries);
                entries.extend(remainder.map(Cow::Owned));
            }
        }
    }
    insert(&mut entries);
    Ok(entries)
}

fn edit_handler(entry: &str, marker_prefixes: &[String]) -> Result<HandlerEdit, ParseError> {
    let owned = |wire: &str| {
        installed(wire)
            || marker_prefixes
                .iter()
                .any(|marker| wire.contains(marker.as_str()))
    };
    if !entry.trim_start().starts_with('{') {
        return Ok(if owned(entry) {
            HandlerEdit::Drop
        } else {
            HandlerEdit::Retain
        });
    }
    let fields = raw_members(entry)?;
    let Some((index, (_, handlers))) = fields.iter().enumerate().find(|(_, (name, value))| {
        name.iter().copied().eq("hooks".encode_utf16()) && value.trim_start().starts_with('[')
    }) else {
        return Ok(if owned(entry) {
            HandlerEdit::InsertGenerated { remainder: None }
        } else {
            HandlerEdit::Retain
        });
    };
    let mut handlers = raw_items(handlers)?;
    let original = handlers.len();
    handlers.retain(|wire| !owned(wire));
    if handlers.len() == original {
        return Ok(HandlerEdit::Retain);
    }
    let remainder = (!handlers.is_empty()).then(|| render_remainder(&fields, index, &handlers));
    Ok(HandlerEdit::InsertGenerated { remainder })
}

fn render_remainder(fields: &[(Vec<u16>, &str)], hook_index: usize, handlers: &[&str]) -> String {
    let hooks = render_array(handlers);
    let mut wire = String::from("{");
    for (index, (name, original)) in fields.iter().enumerate() {
        let value = if index == hook_index {
            hooks.as_str()
        } else {
            *original
        };
        append_member(&mut wire, name, value);
    }
    wire.push('}');
    wire
}

fn render_array(items: &[impl AsRef<str>]) -> String {
    let mut wire = String::from("[");
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            wire.push(',');
        }
        wire.push_str(item.as_ref());
    }
    wire.push(']');
    wire
}

fn append_member(wire: &mut String, name: &[u16], value: &str) {
    if wire.len() > 1 {
        wire.push(',');
    }
    quote(wire, name);
    wire.push(':');
    wire.push_str(value);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_mixed_handlers_and_legacy_user_fields_during_idempotent_merge() {
        let old = r#"{"Stop":[{"matcher":"old","hooks":[{"command":"REVERIE_WAKE_V1"},{"command":"user","label":"\uD800"}]}],"__proto__":[{"user":true}]}"#;
        let new = r#"{"Stop":[{"hooks":[{"command":"REVERIE_WAKE_V2"}]}]}"#;
        let prefixes = ["REVERIE_WAKE_V".to_owned()];
        let merged = merge(old, new, &prefixes).unwrap();
        assert_eq!(
            merged,
            r#"{"Stop":[{"hooks":[{"command":"REVERIE_WAKE_V2"}]},{"matcher":"old","hooks":[{"command":"user","label":"\uD800"}]}],"__proto__":[{"user":true}]}"#
        );
        assert_eq!(merge(&merged, new, &prefixes).unwrap(), merged);
    }
}
