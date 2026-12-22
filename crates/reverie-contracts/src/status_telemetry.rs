//! The subset of a Claude statusline report the Office may receive and use.
use crate::js_json::{self, Object, Value};

pub const PATH: &str = "/api/status-telemetry";
const MAX_SESSION_UNITS: usize = 100;
const MAX_JSON_DEPTH: usize = 128;

#[derive(Clone, Copy)]
enum Field {
    Number,
    Boolean,
    Text(usize),
    Object(&'static Fields),
    Array(usize),
}

type Fields = [(&'static str, Field)];

const WINDOW: &Fields = &[
    ("used_percentage", Field::Number),
    ("resets_at", Field::Number),
];
const RATE_LIMITS: &Fields = &[
    ("five_hour", Field::Object(WINDOW)),
    ("seven_day", Field::Object(WINDOW)),
];
const CONTEXT: &Fields = &[
    ("used_percentage", Field::Number),
    ("total_input_tokens", Field::Number),
    ("total_output_tokens", Field::Number),
];
const COST: &Fields = &[("total_cost_usd", Field::Number)];
const MODEL: &Fields = &[("display_name", Field::Text(100))];
const MISS_CAUSE: &Fields = &[("causes", Field::Array(20))];
const CACHE: &Fields = &[
    ("warm", Field::Boolean),
    ("caching_observed", Field::Boolean),
    ("ttl", Field::Text(usize::MAX)),
    ("expires_at", Field::Number),
    ("requests", Field::Number),
    ("misses", Field::Number),
    ("expected_rebuilds", Field::Number),
    ("hit_ratio", Field::Number),
    ("cache_write_tokens", Field::Number),
    ("miss_recache_tokens", Field::Number),
    ("last_miss_at", Field::Number),
    ("recache_tokens_if_cold", Field::Number),
    ("last_miss_cause", Field::Object(MISS_CAUSE)),
];
const REPORT: &Fields = &[
    ("rate_limits", Field::Object(RATE_LIMITS)),
    ("context_window", Field::Object(CONTEXT)),
    ("cost", Field::Object(COST)),
    ("model", Field::Object(MODEL)),
    ("prompt_cache", Field::Object(CACHE)),
];

/// Validate the complete Office request while retaining absent and null
/// fields and dropping provider keys outside the telemetry contract.
pub fn normalize(wire: &str) -> Option<String> {
    let Value::Object(envelope) = js_json::parse(wire, MAX_JSON_DEPTH).ok()? else {
        return None;
    };
    let Value::String(session) = envelope.get("sessionId")? else {
        return None;
    };
    let data = envelope.get("data");
    let data = match data {
        Some(value) => Some(project(value, Field::Object(REPORT))?),
        None => None,
    };
    envelope_json(session.clone(), data)
}

/// A worker binds the envelope to its selected session. Provider stdin
/// contributes telemetry only, even if it has its own session ID.
pub fn worker_request(session: &str, wire: &str) -> Option<String> {
    let Value::Object(data) = js_json::parse(wire, MAX_JSON_DEPTH).ok()? else {
        return None;
    };
    envelope_json(
        session.encode_utf16().collect(),
        Some(Value::Object(fields(&data, REPORT)?)),
    )
}

fn envelope_json(session: Vec<u16>, data: Option<Value>) -> Option<String> {
    if !(1..=MAX_SESSION_UNITS).contains(&session.len()) {
        return None;
    }
    let mut envelope = Object::default();
    envelope.set("sessionId", Value::String(session));
    if let Some(data) = data {
        envelope.set("data", data);
    }
    let mut wire = String::new();
    js_json::stringify(&Value::Object(envelope), &mut wire);
    Some(wire)
}

fn fields(input: &Object, shape: &Fields) -> Option<Object> {
    let mut output = Object::default();
    for &(key, field) in shape {
        if let Some(value) = input.get(key) {
            output.set(key, project(value, field)?);
        }
    }
    Some(output)
}

fn project(value: &Value, field: Field) -> Option<Value> {
    match (value, field) {
        (Value::Null, _) | (Value::Bool(_), Field::Boolean) => Some(value.clone()),
        (Value::Number(number), Field::Number) if number.is_finite() => Some(value.clone()),
        (Value::String(text), Field::Text(max)) if text.len() <= max => Some(value.clone()),
        (Value::Array(items), Field::Array(max)) if items.len() <= max => Some(value.clone()),
        (Value::Object(object), Field::Object(shape)) => fields(object, shape).map(Value::Object),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_transports_use_the_same_null_tolerant_projection() {
        let data = r#"{"sessionId":"other","model":{"display_name":"Claude","provider":"unused"},"cost":null,"prompt_cache":{"ttl":"future","last_miss_cause":{"causes":[1,"cold"],"extra":3}}}"#;
        let report = r#"{"sessionId":"worker","data":{"cost":null,"model":{"display_name":"Claude"},"prompt_cache":{"ttl":"future","last_miss_cause":{"causes":[1,"cold"]}}}}"#;
        assert_eq!(worker_request("worker", data).as_deref(), Some(report));
        assert_eq!(
            normalize(&format!(r#"{{"sessionId":"worker","data":{data}}}"#)).as_deref(),
            Some(report)
        );
        assert_eq!(
            normalize(r#"{"sessionId":"worker","data":null}"#).as_deref(),
            Some(r#"{"sessionId":"worker","data":null}"#)
        );
        assert_eq!(
            normalize(r#"{"sessionId":"worker"}"#).as_deref(),
            Some(r#"{"sessionId":"worker"}"#)
        );
    }

    #[test]
    fn rejects_wrong_types_and_excessive_known_fields() {
        for data in [
            r#"{"rate_limits":[]}"#,
            r#"{"cost":{"total_cost_usd":"1"}}"#,
            r#"{"cost":{"total_cost_usd":1e400}}"#,
            r#"{"prompt_cache":{"warm":1}}"#,
            &format!(r#"{{"model":{{"display_name":"{}"}}}}"#, "🍋".repeat(51)),
            &format!(
                r#"{{"prompt_cache":{{"last_miss_cause":{{"causes":[{}]}}}}}}"#,
                ["null"; 21].join(",")
            ),
        ] {
            assert!(worker_request("worker", data).is_none(), "{data}");
        }
        assert!(worker_request("worker", "null").is_none());
        assert!(normalize(r#"{"data":{}}"#).is_none());
    }
}
