//! Compact JSON serialization uses an explicit stack, including nested saved configuration.
use super::{Object, Value, number, quote, stringify::ordered};

enum Chunk<'a> {
    Value(&'a Value),
    Text(&'static str),
    Key(&'a [u16]),
}

pub(super) fn stringify(value: &Value, output: &mut String) {
    let mut pending = vec![Chunk::Value(value)];
    while let Some(chunk) = pending.pop() {
        match chunk {
            Chunk::Text(text) => output.push_str(text),
            Chunk::Key(key) => quote(output, key),
            Chunk::Value(value) => write(value, output, &mut pending),
        }
    }
}

fn write<'a>(value: &'a Value, output: &mut String, pending: &mut Vec<Chunk<'a>>) {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
        Value::Number(value) => number(*value, output),
        Value::String(value) => quote(output, value),
        Value::Array(values) => array(values, output, pending),
        Value::Object(value) => object(value, output, pending),
    }
}

fn array<'a>(values: &'a [Value], output: &mut String, pending: &mut Vec<Chunk<'a>>) {
    output.push('[');
    pending.push(Chunk::Text("]"));
    for (index, value) in values.iter().enumerate().rev() {
        pending.push(Chunk::Value(value));
        if index > 0 {
            pending.push(Chunk::Text(","));
        }
    }
}

fn object<'a>(value: &'a Object, output: &mut String, pending: &mut Vec<Chunk<'a>>) {
    output.push('{');
    pending.push(Chunk::Text("}"));
    for (index, (key, value)) in ordered(value, false).into_iter().enumerate().rev() {
        pending.push(Chunk::Value(value));
        pending.push(Chunk::Text(":"));
        pending.push(Chunk::Key(key));
        if index > 0 {
            pending.push(Chunk::Text(","));
        }
    }
}
