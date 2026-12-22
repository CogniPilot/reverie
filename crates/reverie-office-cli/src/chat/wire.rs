use super::{Event, View};
use reverie_contracts::js_json::{self, Object, Value};

pub(super) fn successful_data(status: u16, raw: &str) -> Result<Object, String> {
    if !(200..300).contains(&status) {
        return Err(match status {
            401 | 403 => "Office refused this identity or action",
            404 => "No chatroom or message is visible at that address",
            0 => "Office request was not confirmed",
            _ => "Office did not accept the chat request",
        }
        .to_owned());
    }
    let value = js_json::parse(raw, 128).map_err(|_| "Unexpected Office response")?;
    let Some(reply) = object(Some(&value)) else {
        return Err("Unexpected Office response".to_owned());
    };
    if reply.get("success") != Some(&Value::Bool(true)) {
        return Err("Office did not accept the chat request".to_owned());
    }
    object(reply.get("data"))
        .cloned()
        .ok_or_else(|| "Unexpected Office response".to_owned())
}

pub(super) fn object(value: Option<&Value>) -> Option<&Object> {
    match value {
        Some(Value::Object(object)) => Some(object),
        _ => None,
    }
}

pub(super) fn units(value: Option<&Value>) -> Option<&[u16]> {
    match value {
        Some(Value::String(value)) => Some(value),
        _ => None,
    }
}

pub(super) fn text(data: &Object, field: &str) -> Option<String> {
    units(data.get(field)).and_then(|value| String::from_utf16(value).ok())
}

pub(super) fn array(value: Option<&Value>) -> Option<&[Value]> {
    match value {
        Some(Value::Array(values)) => Some(values),
        _ => None,
    }
}

pub(super) fn messages(data: &Object) -> Option<&[Value]> {
    array(data.get("messages"))
}

pub(super) fn pins_match(data: &Object, room: &str) -> bool {
    let Some(pins) = array(data.get("pins")) else {
        return false;
    };
    pins.len() <= reverie_contracts::chat_message::MAX_PINS
        && pins.iter().all(|pin| {
            let Some(message) = object(Some(pin)) else {
                return false;
            };
            text(message, "roomId").as_deref() == Some(room)
                && text(message, "id")
                    .as_deref()
                    .is_some_and(super::segment_allowed)
                && units(message.get("text")).is_some()
                && object(message.get("pinned")).is_some()
        })
}

pub(super) fn exact_message<'a>(
    data: &'a Object,
    room: &str,
    expected: &str,
) -> Option<(&'a [u16], String)> {
    let (message, token) = exact_pointer(data, room, expected)?;
    Some((units(message.get("text"))?, token))
}

pub(super) fn exact_pointer<'a>(
    data: &'a Object,
    room: &str,
    expected: &str,
) -> Option<(&'a Object, String)> {
    let message = object(data.get("message"))?;
    if text(message, "id").as_deref() != Some(expected)
        || (message.get("roomId").is_some() && text(message, "roomId").as_deref() != Some(room))
    {
        return None;
    }
    let token = text(data, "readToken")
        .filter(|token| !token.is_empty() && token.encode_utf16().count() <= 100)?;
    Some((message, token))
}

pub(super) fn set(value: &mut Object, key: &str, field: Value) {
    value.insert(key.encode_utf16().collect(), field);
}

pub(super) fn string(text: &str) -> Value {
    Value::String(text.encode_utf16().collect())
}

pub(super) fn encode(value: &Value) -> String {
    let mut output = String::new();
    js_json::stringify(value, &mut output);
    output
}

pub fn output_json(view: View, acknowledged: bool) -> String {
    let mut data = view.data;
    if view.exact
        && let Value::Object(fields) = &mut data
    {
        set(
            fields,
            "acknowledgementConfirmed",
            Value::Bool(acknowledged),
        );
    }
    format!(
        "{{\"version\":1,\"success\":true,\"data\":{}}}",
        encode(&data)
    )
}

/// Marshal the same actions to the thin JavaScript agent frontend.
pub(super) fn request_json(request: super::Request) -> String {
    let mut output = Object::default();
    set(&mut output, "kind", string("request"));
    set(&mut output, "path", string(&request.path));
    if !request.query.is_empty() {
        let mut query = Object::default();
        for (key, value) in request.query {
            let field = if key == "limit" {
                value
                    .parse::<u32>()
                    .map_or_else(|_| string(&value), |n| Value::Number(f64::from(n)))
            } else {
                string(&value)
            };
            set(&mut query, key, field);
        }
        set(&mut output, "query", Value::Object(query));
    }
    if let Some(body) = request.body {
        set(&mut output, "body", string(&body));
    }
    encode(&Value::Object(output))
}

pub(super) fn event_json(event: Event) -> String {
    let mut output = Object::default();
    match event {
        Event::Request(request) => return request_json(request),
        Event::Display(view) => {
            if view.pins {
                set(&mut output, "text", string(&super::render(&view)));
            }
            set(&mut output, "kind", string("display"));
            set(&mut output, "roomId", string(&view.room));
            set(&mut output, "members", view.members);
            set(&mut output, "data", view.data);
            set(&mut output, "exact", Value::Bool(view.exact));
            if let Some(part) = view.part {
                set(&mut output, "part", Value::Number(f64::from(part)));
            }
        }
        Event::Done {
            error,
            acknowledged,
        } => {
            set(&mut output, "kind", string("done"));
            set(&mut output, "acknowledged", Value::Bool(acknowledged));
            if let Some(error) = error {
                set(&mut output, "error", string(&error));
            }
        }
    }
    encode(&Value::Object(output))
}
