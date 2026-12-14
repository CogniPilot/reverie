use super::{Checked, Invalid};
use crate::js_json::{Object, Value};
use reverie_core::chat_message::trim;

pub(super) enum Rule {
    Integer(u64, u64),
    Boolean,
    String { min: usize, max: usize, trim: bool },
    Choice(&'static [&'static str]),
    List(&'static Rule, usize),
    Record(&'static Rule),
    Object(&'static [Field]),
    Custom(fn(&Value) -> Checked<Value>),
}

pub(super) const TIME: Rule = Rule::Integer(0, (1 << 53) - 1);

pub(super) const fn original(min: usize, max: usize) -> Rule {
    Rule::String {
        min,
        max,
        trim: false,
    }
}

pub(super) const fn trimmed(min: usize, max: usize) -> Rule {
    Rule::String {
        min,
        max,
        trim: true,
    }
}

pub(super) const fn label(max: usize) -> Rule {
    trimmed(1, max)
}

enum Missing {
    Refuse,
    Skip,
    Default(fn() -> Value),
}

pub(super) struct Field {
    name: &'static str,
    rule: Rule,
    missing: Missing,
}

pub(super) const fn required(name: &'static str, rule: Rule) -> Field {
    Field {
        name,
        rule,
        missing: Missing::Refuse,
    }
}

pub(super) const fn optional(name: &'static str, rule: Rule) -> Field {
    Field {
        name,
        rule,
        missing: Missing::Skip,
    }
}

pub(super) const fn defaulted(name: &'static str, rule: Rule, default: fn() -> Value) -> Field {
    Field {
        name,
        rule,
        missing: Missing::Default(default),
    }
}

pub(super) fn empty_string() -> Value {
    Value::String(Vec::new())
}

pub(super) fn empty_list() -> Value {
    Value::Array(Vec::new())
}

pub(super) fn empty_map() -> Value {
    Value::Object(Object::default())
}

impl Rule {
    pub(super) fn check(&self, value: &Value) -> Checked<Value> {
        match *self {
            Self::Integer(min, max) => integer(value, min, max),
            Self::Boolean => match value {
                Value::Bool(_) => Ok(value.clone()),
                _ => Err(Invalid::new("Expected a boolean")),
            },
            Self::String { min, max, trim } => string(value, min, max, trim),
            Self::Choice(options) => choice(value, options),
            Self::List(item, max) => list(value, item, max),
            Self::Record(item) => record(value, item),
            Self::Object(fields) => object(value, fields),
            Self::Custom(check) => check(value),
        }
    }
}

pub(super) fn units(value: &Value) -> Checked<&[u16]> {
    match value {
        Value::String(text) => Ok(text),
        _ => Err(Invalid::new("Expected a string")),
    }
}

pub(super) fn fields(value: &Value) -> Checked<&Object> {
    match value {
        Value::Object(fields) => Ok(fields),
        _ => Err(Invalid::new("Expected an object")),
    }
}

fn integer(value: &Value, min: u64, max: u64) -> Checked<Value> {
    match value {
        Value::Number(n) if n.fract() == 0.0 && (min as f64..=max as f64).contains(n) => {
            Ok(value.clone())
        }
        _ => Err(Invalid::new(format!("Expected an integer in {min}–{max}"))),
    }
}

fn string(value: &Value, min: usize, max: usize, strip: bool) -> Checked<Value> {
    let text = units(value)?;
    let text = if strip { trim(text) } else { text };
    if text.len() < min {
        return Err(Invalid::new(format!("Expected at least {min} characters")));
    }
    if text.len() > max {
        return Err(Invalid::limit(format!("Expected at most {max} characters")));
    }
    Ok(Value::String(text.to_vec()))
}

fn choice(value: &Value, options: &[&str]) -> Checked<Value> {
    let text = units(value)?;
    if options
        .iter()
        .any(|option| text.iter().copied().eq(option.encode_utf16()))
    {
        return Ok(value.clone());
    }
    Err(Invalid::new(format!(
        "Expected one of {}",
        options.join(", ")
    )))
}

fn list(value: &Value, item: &Rule, max: usize) -> Checked<Value> {
    let Value::Array(items) = value else {
        return Err(Invalid::new("Expected an array"));
    };
    if items.len() > max {
        return Err(Invalid::limit(format!("Expected at most {max} entries")));
    }
    let checked = items
        .iter()
        .enumerate()
        .map(|(index, value)| {
            item.check(value)
                .map_err(|error| error.within(&index.to_string()))
        })
        .collect::<Checked<Vec<_>>>()?;
    Ok(Value::Array(checked))
}

fn record(value: &Value, item: &Rule) -> Checked<Value> {
    let mut result = Object::default();
    for (key, entry) in fields(value)?.entries() {
        if proto_key(key) {
            continue;
        }
        let checked = item
            .check(entry)
            .map_err(|error| error.within(&String::from_utf16_lossy(key)))?;
        result.insert(key.clone(), checked);
    }
    Ok(Value::Object(result))
}

pub(super) fn object(value: &Value, schema: &[Field]) -> Checked<Value> {
    let source = fields(value)?;
    let mut result = Object::default();
    for field in schema {
        if let Some(value) = field
            .read(source)
            .map_err(|error| error.within(field.name))?
        {
            result.set(field.name, value);
        }
    }
    if let Some((key, _)) = source
        .entries()
        .iter()
        .find(|(key, _)| extra_key(key, schema))
    {
        return Err(Invalid::new(format!(
            "Unrecognized key {:?}",
            String::from_utf16_lossy(key)
        )));
    }
    Ok(Value::Object(result))
}

fn extra_key(key: &[u16], schema: &[Field]) -> bool {
    !proto_key(key)
        && !schema
            .iter()
            .any(|field| key.iter().copied().eq(field.name.encode_utf16()))
}

pub(super) fn proto_key(key: &[u16]) -> bool {
    key.iter().copied().eq("__proto__".encode_utf16())
}

impl Field {
    pub(super) fn name(&self) -> &'static str {
        self.name
    }

    pub(super) fn check(&self, value: &Value) -> Checked<Value> {
        self.rule
            .check(value)
            .map_err(|error| error.within(self.name))
    }

    pub(super) fn read(&self, source: &Object) -> Checked<Option<Value>> {
        if let Some(value) = source.get(self.name) {
            return self.rule.check(value).map(Some);
        }
        match self.missing {
            Missing::Refuse => Err(Invalid::new("Required field")),
            Missing::Skip => Ok(None),
            Missing::Default(make) => Ok(Some(make())),
        }
    }
}
