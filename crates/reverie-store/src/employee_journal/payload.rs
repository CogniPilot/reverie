use super::{Error, draft::units};
use reverie_contracts::js_json::{self, Object, Value};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

pub(super) struct EncodedPayload {
    pub text: String,
    pub sha256: String,
    pub private_index: String,
    pub project_index: String,
}

/// Receipts hash exactly the bytes written by the original JavaScript store.
#[cfg(test)]
fn encode_payload(wire: &str) -> Option<EncodedPayload> {
    let value = js_json::parse(wire, 16).ok()?;
    encode_value(&value)
}

pub(super) fn encode_value(value: &Value) -> Option<EncodedPayload> {
    let draft = object(value)?.get("draft").and_then(object)?;
    let mut text = String::new();
    canonical(value, &mut text);
    Some(EncodedPayload {
        sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
        text,
        private_index: build_index(draft, true)?,
        project_index: build_index(draft, false)?,
    })
}

fn canonical(value: &Value, output: &mut String) {
    match value {
        Value::Array(items) => {
            output.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                canonical(item, output);
            }
            output.push(']');
        }
        Value::Object(object) => {
            let mut entries: Vec<_> = object.entries().iter().collect();
            entries.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
            output.push('{');
            for (index, (key, value)) in entries.into_iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                js_json::quote(output, key);
                output.push(':');
                canonical(value, output);
            }
            output.push('}');
        }
        _ => js_json::stringify(value, output),
    }
}

pub(super) fn index_from_payload(wire: &str, private: bool) -> Option<String> {
    let payload = js_json::parse(wire, 16).ok()?;
    let draft = object(&payload)?.get("draft").and_then(object)?;
    build_index(draft, private)
}

fn build_index(draft: &Object, private: bool) -> Option<String> {
    let mut parts = vec![text(draft.get("text")?)?];
    add_texts(&mut parts, draft.get("tags")?)?;
    for source in array(draft.get("sources")?)? {
        let source = object(source)?;
        if let Some(reference) = source.get("ref") {
            parts.push(text(reference)?);
        } else if private {
            parts.push(text(source.get("quote")?)?);
        }
    }
    if let Some(topics) = draft
        .get("annotations")
        .and_then(object)
        .and_then(|meta| meta.get("topics"))
    {
        add_texts(&mut parts, topics)?;
    }
    Some(parts.join(" "))
}

pub(super) fn text(value: &Value) -> Option<String> {
    units(value).map(String::from_utf16_lossy)
}

pub(super) fn object(value: &Value) -> Option<&Object> {
    match value {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

pub(super) fn array(value: &Value) -> Option<&[Value]> {
    match value {
        Value::Array(items) => Some(items),
        _ => None,
    }
}

fn add_texts(parts: &mut Vec<String>, value: &Value) -> Option<()> {
    for item in array(value)? {
        parts.push(text(item)?);
    }
    Some(())
}

pub(super) fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

pub(super) fn set(object: &mut Object, name: &str, value: Value) {
    object.insert(name.encode_utf16().collect(), value);
}

pub(super) fn fields<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    let mut object = Object::default();
    for (name, value) in pairs {
        set(&mut object, name, value);
    }
    Value::Object(object)
}

pub(super) fn raw(value: &Value) -> Result<Box<RawValue>, Error> {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    Ok(RawValue::from_string(wire)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_legacy_hash_with_lone_surrogate_and_excludes_quotes_from_shared_search() {
        let wire = r#"{
          "turn":{"roomId":"r","id":"m","at":1793347200000},
          "draft":{"text":"🦊\ud800","tags":["promise"],
            "sources":[{"roomId":"r","id":"m","quote":"private words"},{"ref":"release"}],
            "annotations":{"topics":["Work"],"due":"2026-11-03T20:00:00.000Z"}},
          "classification":"source-linked agent account; interpretation is not verified fact"
        }"#;
        let record = encode_payload(wire).unwrap();
        assert_eq!(
            record.sha256,
            "e7063ae0da99c2eb98097fc34a48bf71f99b6cc97e5a5faac5fe603612a65272"
        );
        assert!(record.text.contains(r#"🦊\ud800"#));
        assert_eq!(
            record.private_index,
            "🦊� promise private words release Work"
        );
        assert_eq!(record.project_index, "🦊� promise release Work");
    }
}
