use reverie_contracts::js_json::{self, Object, Value};
use sha2::{Digest, Sha256};

const SOURCE_FIELDS: &[&str] = &[
    "id",
    "roomId",
    "at",
    "from",
    "to",
    "text",
    "edited",
    "deleted",
    "replyTo",
    "alsoAnswers",
    "attachments",
    "audioUrl",
    "voice",
    "spoken",
];
const POLL_FIELDS: &[&str] = &["question", "options", "multi", "closesAt", "recommended"];

pub(crate) fn source_digest(message: &Object) -> Option<String> {
    let mut source = fields(message, SOURCE_FIELDS);
    source.set("version", Value::Number(1.));
    if let Some(poll) = message.get("poll") {
        let value = match poll {
            Value::Object(object) => Value::Object(fields(object, POLL_FIELDS)),
            other => other.clone(),
        };
        source.set("poll", value);
    }
    let mut wire = String::new();
    canonical(&Value::Object(source), &mut wire)?;
    Some(format!("{:x}", Sha256::digest(wire.as_bytes())))
}

fn fields(source: &Object, names: &[&str]) -> Object {
    let mut result = Object::default();
    for key in names {
        if let Some(value) = source.get(key) {
            result.set(key, value.clone());
        }
    }
    result
}

// The installed writer uses en-US locale ordering for its known ASCII field
// names. Unknown object keys cannot prove an existing notice has been resolved.
fn canonical(value: &Value, wire: &mut String) -> Option<()> {
    match value {
        Value::Object(object) => {
            let mut keys = object
                .entries()
                .iter()
                .map(|(key, value)| {
                    let key = String::from_utf16(key).ok()?;
                    key.bytes()
                        .all(|byte| byte.is_ascii_alphabetic())
                        .then(|| (key.to_ascii_lowercase(), key, value))
                })
                .collect::<Option<Vec<_>>>()?;
            keys.sort_by(|left, right| left.0.cmp(&right.0));
            if keys.windows(2).any(|pair| pair[0].0 == pair[1].0) {
                return None;
            }
            wire.push('{');
            for (index, (_, key, value)) in keys.into_iter().enumerate() {
                if index != 0 {
                    wire.push(',');
                }
                wire.push('"');
                wire.push_str(&key);
                wire.push_str("\":");
                canonical(value, wire)?;
            }
            wire.push('}');
        }
        Value::Array(items) => {
            wire.push('[');
            for (index, value) in items.iter().enumerate() {
                if index != 0 {
                    wire.push(',');
                }
                canonical(value, wire)?;
            }
            wire.push(']');
        }
        _ => js_json::stringify(value, wire),
    }
    Some(())
}
