//! JSON as the Node client read and wrote it: key order kept, strings in UTF-16 code units.
pub(crate) use reverie_contracts::js_json::{Object, Value};
use reverie_contracts::js_json::{parse as parse_js, stringify, stringify_indented};

/// Deeper than any office reply; a reply nested further is not one.
const MAX_DEPTH: usize = 256;

pub(crate) fn parse(text: &str) -> Option<Value> {
    parse_js(text, MAX_DEPTH).ok()
}

/// `JSON.stringify(value)`.
pub(crate) fn compact(value: &Value) -> String {
    let mut output = String::new();
    stringify(value, &mut output);
    output
}

/// `JSON.stringify(value, null, 2)`.
pub(crate) fn pretty(value: &Value) -> String {
    let mut output = String::new();
    stringify_indented(value, &mut output);
    output
}

pub(crate) fn string(text: &str) -> Value {
    Value::String(text.encode_utf16().collect())
}

pub(crate) fn number(value: impl Into<f64>) -> Value {
    Value::Number(value.into())
}

pub(crate) fn strings<'a>(items: impl IntoIterator<Item = &'a str>) -> Value {
    Value::Array(items.into_iter().map(string).collect())
}

/// An object with these properties, in this order.
pub(crate) fn object<'a>(entries: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
    let mut object = Object::default();
    for (key, value) in entries {
        object.set(key, value);
    }
    Value::Object(object)
}

/// Property access that answers `undefined` as `None`, on anything.
pub(crate) trait Lookup<'a>: Copy {
    fn field(self, key: &str) -> Option<&'a Value>;
    fn units(self) -> Option<&'a [u16]>;
    fn items(self) -> Option<&'a [Value]>;
    fn boolean(self) -> Option<bool>;

    /// The string, when the value is one. A lone surrogate reads as U+FFFD, as it prints.
    fn text(self) -> Option<String> {
        self.units().map(String::from_utf16_lossy)
    }

    fn is_text(self, expected: &str) -> bool {
        self.units()
            .is_some_and(|units| units.iter().copied().eq(expected.encode_utf16()))
    }
}

impl<'a> Lookup<'a> for &'a Value {
    fn field(self, key: &str) -> Option<&'a Value> {
        match self {
            Value::Object(object) => object.get(key),
            _ => None,
        }
    }

    fn units(self) -> Option<&'a [u16]> {
        match self {
            Value::String(units) => Some(units),
            _ => None,
        }
    }

    fn items(self) -> Option<&'a [Value]> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    fn boolean(self) -> Option<bool> {
        match self {
            Value::Bool(value) => Some(*value),
            _ => None,
        }
    }
}

impl<'a> Lookup<'a> for Option<&'a Value> {
    fn field(self, key: &str) -> Option<&'a Value> {
        self.and_then(|value| value.field(key))
    }

    fn units(self) -> Option<&'a [u16]> {
        self.and_then(Lookup::units)
    }

    fn items(self) -> Option<&'a [Value]> {
        self.and_then(Lookup::items)
    }

    fn boolean(self) -> Option<bool> {
        self.and_then(Lookup::boolean)
    }
}

/// JavaScript truthiness of a property that may be absent.
pub(crate) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => *value != 0.0 && !value.is_nan(),
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// A value as a template literal writes it.
pub(crate) fn display(value: Option<&Value>) -> String {
    match value {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::Number(_)) => compact(value.unwrap_or(&Value::Null)),
        Some(Value::String(units)) => String::from_utf16_lossy(units),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                item => display(Some(item)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".into(),
    }
}

/// `Number.isSafeInteger(value) && value >= 0`.
pub(crate) fn safe_count(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(number))
            if number.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(number) =>
        {
            Some(*number)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_what_javascript_writes() {
        let value = parse(r#"{"b":1,"a":[true,null,"x"],"n":{"k":1.5}}"#).unwrap();
        assert_eq!(
            compact(&value),
            r#"{"b":1,"a":[true,null,"x"],"n":{"k":1.5}}"#
        );
        assert_eq!(
            pretty(&value),
            "{\n  \"b\": 1,\n  \"a\": [\n    true,\n    null,\n    \"x\"\n  ],\n  \"n\": {\n    \"k\": 1.5\n  }\n}"
        );
        assert_eq!(display(value.field("a")), "true,,x");
        assert_eq!(display(value.field("missing")), "undefined");
        assert_eq!(display(value.field("n")), "[object Object]");
        assert_eq!(display(value.field("b")), "1");
    }

    #[test]
    fn counts_only_safe_non_negative_integers() {
        for (text, expected) in [
            ("0", true),
            ("9007199254740991", true),
            ("9007199254740992", false),
            ("-1", false),
            ("1.5", false),
            ("\"1\"", false),
        ] {
            let value = parse(text).unwrap();
            assert_eq!(safe_count(Some(&value)).is_some(), expected, "{text}");
        }
    }
}
