//! Session HTTP response bodies preserve the original ECMAScript strings.
use crate::js_json::{self, Object, Value};

pub fn success(data: Object) -> String {
    let mut response = Object::default();
    response.set("success", Value::Bool(true));
    response.set("data", Value::Object(data));
    wire(response)
}

pub fn missing(id: Vec<u16>) -> String {
    let mut message: Vec<_> = "Session ".encode_utf16().collect();
    message.extend(id);
    message.extend(" not found".encode_utf16());
    error("NOT_FOUND", message)
}

pub fn error(code: &str, message: Vec<u16>) -> String {
    let mut response = Object::default();
    response.set("success", Value::Bool(false));
    response.set("error", Value::String(message));
    response.set("errorCode", Value::String(code.encode_utf16().collect()));
    wire(response)
}

pub(crate) fn wire(object: Object) -> String {
    let mut output = String::new();
    js_json::stringify(&Value::Object(object), &mut output);
    output
}
