//! Bound the display payload of a provider event. Prompt and file bodies stay with the provider.
use crate::js_json::{self, Object, Value, truthy};

const DISPLAY_FIELDS: &[&str] = &[
    "hook_event_name",
    "tool_name",
    "tool_input",
    "session_id",
    "cwd",
    "permission_mode",
    "stop_hook_active",
    "transcript_path",
    "message",
    "prompt_id",
    "source",
];

const TOOL_FIELDS: &[(&str, usize)] = &[
    ("command", 500),
    ("file_path", 500),
    ("description", 200),
    ("query", 200),
    ("url", 500),
    ("pattern", 200),
    ("prompt", 200),
];

const MAX_DISPLAY_LEN: usize = 8192;

pub fn display_payload(payload: &str) -> String {
    let Ok(Value::Object(payload)) = js_json::parse(payload, 128) else {
        return "{}".to_owned();
    };
    let mut display = Object::default();
    for field in DISPLAY_FIELDS {
        if let Some(value) = payload
            .get(field)
            .and_then(|value| display_field(field, value))
        {
            display.set(field, value);
        }
    }
    let wire = encode(display);
    if wire.encode_utf16().take(MAX_DISPLAY_LEN + 1).count() <= MAX_DISPLAY_LEN {
        return wire;
    }
    let mut truncated = Object::default();
    if let Some(Value::String(tool)) = payload.get("tool_name") {
        truncated.set(
            "tool_name",
            Value::String(tool.iter().copied().take(500).collect()),
        );
    }
    truncated.set("_truncated", Value::Bool(true));
    encode(truncated)
}

fn display_field(field: &str, value: &Value) -> Option<Value> {
    match (field, value) {
        ("message", Value::String(text)) => {
            Some(Value::String(text.iter().copied().take(500).collect()))
        }
        ("message", _) => None,
        ("tool_input", Value::Object(fields)) => Some(Value::Object(tool_summary(fields))),
        ("tool_input", Value::Array(_)) => Some(Value::Object(Object::default())),
        _ => Some(value.clone()),
    }
}

fn tool_summary(fields: &Object) -> Object {
    let mut summary = Object::default();
    for (field, limit) in TOOL_FIELDS {
        if let Some(value) = fields.get(field).filter(|value| truthy(value)) {
            let mut preview = Vec::new();
            write_text(value, &mut preview, *limit);
            summary.set(field, Value::String(preview));
        }
    }
    summary
}

fn write_text(value: &Value, out: &mut Vec<u16>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    match value {
        Value::String(text) => out.extend(text.iter().copied().take(limit - out.len())),
        Value::Object(_) => out.extend("[object Object]".encode_utf16().take(limit - out.len())),
        Value::Array(items) => write_array(items, out, limit),
        _ => {
            let mut text = String::new();
            js_json::stringify(value, &mut text);
            out.extend(text.encode_utf16().take(limit - out.len()));
        }
    }
}

fn write_array(items: &[Value], out: &mut Vec<u16>, limit: usize) {
    for (index, item) in items.iter().enumerate() {
        if out.len() >= limit {
            break;
        }
        if index != 0 {
            out.push(b',' as u16);
        }
        if !matches!(item, Value::Null) {
            write_text(item, out, limit);
        }
    }
}

fn encode(display: Object) -> String {
    let mut wire = String::new();
    js_json::stringify(&Value::Object(display), &mut wire);
    wire
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_projects_allowed_metadata_and_tool_summaries() {
        let wire = r#"{"prompt":"private","tool_name":"Writer","tool_input":{"file_path":"x","contents":"private","query":["a",null,"b"]},"message":"display"}"#;
        assert_eq!(
            display_payload(wire),
            r#"{"tool_name":"Writer","tool_input":{"file_path":"x","query":"a,,b"},"message":"display"}"#
        );
    }

    #[test]
    fn an_oversized_tool_name_cannot_break_the_display_limit() {
        let wire = format!(r#"{{"tool_name":"{}"}}"#, "🌲".repeat(MAX_DISPLAY_LEN));
        let display = display_payload(&wire);
        assert!(display.encode_utf16().count() <= MAX_DISPLAY_LEN);
        assert!(display.contains(r#""_truncated":true"#));
    }
}
