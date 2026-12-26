//! The strict request for switching a persistent session's CLI.
use crate::js_json::{Value, parse};

pub fn target(request: &str) -> Option<String> {
    let Value::Object(object) = parse(request, 2).ok()? else {
        return None;
    };
    if object.len() != 1 {
        return None;
    }
    let Value::String(mode) = object.get("mode")? else {
        return None;
    };
    let mode = String::from_utf16(mode).ok()?;
    let id_byte = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let mut bytes = mode.bytes();
    ((1..=64).contains(&mode.len())
        && bytes.next().is_some_and(id_byte)
        && bytes.all(|byte| id_byte(byte) || byte == b'-'))
    .then_some(mode)
}

#[cfg(test)]
mod tests {
    use super::target;

    #[test]
    fn requires_exactly_one_valid_registry_id() {
        assert_eq!(
            target(r#"{"mode":"local-42"}"#).as_deref(),
            Some("local-42")
        );
        for request in [
            r#"{}"#,
            r#"{"mode":false}"#,
            r#"{"mode":"Claude"}"#,
            r#"{"mode":"-claude"}"#,
            r#"{"mode":"claude","force":true}"#,
            r#"{"mode":"claude\ud800"}"#,
        ] {
            assert_eq!(target(request), None, "{request}");
        }
    }
}
