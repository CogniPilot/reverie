//! A JSON request body read as the console's parser reads it, and the wording of the first
//! issue its zod schemas report.
use super::{Problem, read_bounded_body, read_json_body};
use hyper::{Request, body::Incoming, header};
use reverie_contracts::js_json::{self, Object, Value};

pub(super) const BAD_BODY: Problem = Problem::new(400, "Invalid Office JSON request");

/// The JSON parser of the console refuses a body that carries these keys.
fn poisoned(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(poisoned),
        Value::Object(object) => object.entries().iter().any(|(key, value)| {
            let named = |name: &str| key.iter().copied().eq(name.encode_utf16());
            named("__proto__")
                || named("constructor")
                    && matches!(value, Value::Object(inner) if inner.get("prototype").is_some())
                || poisoned(value)
        }),
        _ => false,
    }
}

fn parse(bytes: &[u8]) -> Result<Value, Problem> {
    let text = std::str::from_utf8(bytes).map_err(|_| BAD_BODY)?;
    let value = js_json::parse(text, 64).map_err(|_| BAD_BODY)?;
    if poisoned(&value) {
        return Err(BAD_BODY);
    }
    Ok(value)
}

/// The JSON value of an `application/json` request of at most `limit` bytes.
pub(super) async fn required(request: Request<Incoming>, limit: usize) -> Result<Value, Problem> {
    parse(&read_json_body(request, limit).await?)
}

/// [`required`], or nothing for a request that sent no body and named no content type: the
/// console's handler then sees no body.
pub(super) async fn optional(
    request: Request<Incoming>,
    limit: usize,
) -> Result<Option<Value>, Problem> {
    if request.headers().contains_key(header::CONTENT_TYPE) {
        return required(request, limit).await.map(Some);
    }
    if read_bounded_body(request, limit).await?.is_empty() {
        Ok(None)
    } else {
        Err(Problem::new(415, "Send an application/json request"))
    }
}

/// zod's name for what it received in place of the type it expected.
fn received(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(number)) if number.is_nan() => "NaN",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

fn expected(kind: &str, value: Option<&Value>) -> String {
    format!(
        "Invalid input: expected {kind}, received {}",
        received(value)
    )
}

/// `z.object(...)`: the object, or zod's issue for anything else.
pub(super) fn object(value: Option<&Value>) -> Result<&Object, String> {
    match value {
        Some(Value::Object(object)) => Ok(object),
        other => Err(expected("object", other)),
    }
}

/// `z.string()`: the UTF-16 units, or zod's issue for anything else.
pub(super) fn text(value: Option<&Value>) -> Result<&[u16], String> {
    match value {
        Some(Value::String(units)) => Ok(units),
        other => Err(expected("string", other)),
    }
}

/// `.min(least).max(most)` on a string, counted in UTF-16 units as JavaScript counts.
pub(super) fn length(text: &[u16], least: usize, most: usize) -> Result<(), String> {
    if text.len() < least {
        return Err(format!(
            "Too small: expected string to have >={least} characters"
        ));
    }
    if text.len() > most {
        return Err(format!(
            "Too big: expected string to have <={most} characters"
        ));
    }
    Ok(())
}

/// `.strict()`: zod's issue for the keys outside `known`, as JavaScript enumerates them: array
/// indices ascending, then the rest in the order they were sent. zod reports it after the
/// issues of the known keys.
pub(super) fn strict(object: &Object, known: &[&str]) -> Result<(), String> {
    let mut indexed: Vec<(u32, &[u16])> = Vec::new();
    let mut named: Vec<&[u16]> = Vec::new();
    for (key, _) in object.entries() {
        if known
            .iter()
            .any(|name| key.iter().copied().eq(name.encode_utf16()))
        {
            continue;
        }
        match js_json::array_index(key) {
            Some(index) => indexed.push((index, key)),
            None => named.push(key),
        }
    }
    indexed.sort_unstable_by_key(|(index, _)| *index);
    let unknown: Vec<String> = indexed
        .into_iter()
        .map(|(_, key)| key)
        .chain(named)
        .map(|key| format!("\"{}\"", String::from_utf16_lossy(key)))
        .collect();
    match unknown.len() {
        0 => Ok(()),
        1 => Err(format!("Unrecognized key: {}", unknown[0])),
        _ => Err(format!("Unrecognized keys: {}", unknown.join(", "))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Value {
        js_json::parse(text, 64).unwrap()
    }

    #[test]
    fn a_body_the_console_parser_refuses_is_refused() {
        assert!(poisoned(&parsed(r#"{"a":[{"__proto__":{}}]}"#)));
        assert!(poisoned(&parsed(r#"{"constructor":{"prototype":{}}}"#)));
        assert!(!poisoned(&parsed(
            r#"{"constructor":"x","prototype":1,"a":[1,"__proto__"]}"#
        )));
        assert!(parse(br#"{"__proto__":1}"#).is_err());
        assert!(parse(b"{").is_err());
        assert!(parse(br#"{"a":1}"#).is_ok());
    }

    #[test]
    fn the_first_issue_is_worded_as_zod_words_it() {
        let value = parsed(r#"{"code":7,"b":null,"a":[]}"#);
        let body = object(Some(&value)).unwrap();
        assert_eq!(
            text(body.get("code")).unwrap_err(),
            "Invalid input: expected string, received number"
        );
        assert_eq!(
            text(body.get("missing")).unwrap_err(),
            "Invalid input: expected string, received undefined"
        );
        assert_eq!(
            text(body.get("b")).unwrap_err(),
            "Invalid input: expected string, received null"
        );
        assert_eq!(
            object(body.get("a")).unwrap_err(),
            "Invalid input: expected object, received array"
        );
        assert_eq!(
            strict(body, &["code"]).unwrap_err(),
            r#"Unrecognized keys: "b", "a""#
        );
        assert_eq!(
            strict(body, &["code", "a"]).unwrap_err(),
            r#"Unrecognized key: "b""#
        );
        assert!(strict(body, &["code", "a", "b"]).is_ok());
        let units: Vec<u16> = "abc".encode_utf16().collect();
        assert!(length(&units, 1, 3).is_ok());
        assert_eq!(
            length(&[], 1, 3).unwrap_err(),
            "Too small: expected string to have >=1 characters"
        );
        assert_eq!(
            length(&units, 1, 2).unwrap_err(),
            "Too big: expected string to have <=2 characters"
        );
    }
}
