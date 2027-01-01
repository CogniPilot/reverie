//! JSON with JavaScript semantics: values as ECMAScript `JSON.parse` builds them and text as V8's
//! `JSON.stringify` writes them. Strings are UTF-16 code units, so lone surrogates survive a round
//! trip. This is not the Python-compatible decoder in `legacy_json`; the two contracts differ.
mod compact;
mod parse;
mod stringify;

pub use parse::parse_utf16;
pub use parse::{ParseError, UniqueParseError, parse, parse_unique, raw_items, raw_members};
pub(crate) use stringify::stringify_object;
pub use stringify::{array_index, number, quote, stringify, stringify_indented, stringify_sorted};

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(Vec<u16>),
    Array(Vec<Value>),
    Object(Object),
}

/// Whether JavaScript treats this value as true in a conditional.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => *value != 0.0 && !value.is_nan(),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// Own properties in creation order. As `JSON.parse` defines a repeated key, it keeps its first
/// position and takes its last value; `__proto__` is an ordinary key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Object {
    entries: Vec<(Vec<u16>, Value)>,
    index: HashMap<Vec<u16>, usize>,
}

impl Object {
    /// Own enumerable properties copied by JavaScript object spread.
    pub fn spread(value: Option<&Value>) -> Self {
        let mut result = Self::default();
        match value {
            Some(Value::Object(object)) => return object.clone(),
            Some(Value::Array(items)) => {
                for (index, value) in items.iter().enumerate() {
                    result.set(&index.to_string(), value.clone());
                }
            }
            Some(Value::String(units)) => {
                for (index, unit) in units.iter().enumerate() {
                    result.set(&index.to_string(), Value::String(vec![*unit]));
                }
            }
            _ => {}
        }
        result
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.insert(key.encode_utf16().collect(), value);
    }

    pub fn insert(&mut self, key: Vec<u16>, value: Value) {
        match self.index.get(&key) {
            Some(&position) => {
                let previous = std::mem::replace(&mut self.entries[position].1, value);
                discard(previous);
            }
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        let key: Vec<u16> = key.encode_utf16().collect();
        self.get_units(&key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        let key: Vec<u16> = key.encode_utf16().collect();
        let position = *self.index.get(&key)?;
        Some(&mut self.entries[position].1)
    }

    pub fn get_units(&self, key: &[u16]) -> Option<&Value> {
        self.index
            .get(key)
            .map(|&position| &self.entries[position].1)
    }

    pub fn remove(&mut self, key: &[u16]) -> Option<Value> {
        let position = self.index.remove(key)?;
        let (_, value) = self.entries.remove(position);
        for (key, _) in &self.entries[position..] {
            if let Some(index) = self.index.get_mut(key) {
                *index -= 1;
            }
        }
        Some(value)
    }

    pub fn remove_named(&mut self, key: &str) -> Option<Value> {
        self.remove(&key.encode_utf16().collect::<Vec<_>>())
    }

    /// Entries in creation order (not the order `JSON.stringify` writes them).
    pub fn entries(&self) -> &[(Vec<u16>, Value)] {
        &self.entries
    }

    /// Consume the object and retain its property creation order.
    pub fn into_entries(self) -> Vec<(Vec<u16>, Value)> {
        self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Release a parsed value without nesting the native call stack.
pub(crate) fn discard(value: Value) {
    if !matches!(&value, Value::Array(_) | Value::Object(_)) {
        return;
    }
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Array(values) => pending.extend(values),
            Value::Object(value) => {
                pending.extend(value.into_entries().into_iter().map(|(_, value)| value));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
