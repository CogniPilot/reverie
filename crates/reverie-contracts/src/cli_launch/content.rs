//! Transient launch configuration shared by session restore and mux launches.
use crate::js_json::{self, Object, Value};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidConfigContent;

#[derive(Default)]
pub struct ConfigContent<'a> {
    pub configured: Option<&'a [u16]>,
    pub selected: Option<&'a [u16]>,
    pub allow_tools: bool,
    pub model: Option<&'a [u16]>,
}

struct ConfigObject(Object);

impl ConfigObject {
    fn take(mut self) -> Object {
        std::mem::take(&mut self.0)
    }
}

impl Drop for ConfigObject {
    fn drop(&mut self) {
        js_json::discard(Value::Object(std::mem::take(&mut self.0)));
    }
}

impl ConfigContent<'_> {
    /// Selected account fields override saved fields; explicit launch preferences
    /// override both. Nothing is written back to either saved input.
    pub fn render(self) -> Result<Option<String>, InvalidConfigContent> {
        let configured = self.configured.filter(|value| !value.is_empty());
        let selected = self.selected.filter(|value| !value.is_empty());
        if configured.is_none() && selected.is_none() && !self.allow_tools {
            return Ok(None);
        }
        let mut merged = object(configured)?;
        for (key, value) in object(selected)?.take().into_entries() {
            merged.0.insert(key, value);
        }
        if self.allow_tools {
            let mut permission = Object::default();
            permission.set("*", Value::String("allow".encode_utf16().collect()));
            merged.0.set("permission", Value::Object(permission));
        }
        if let Some(model) = self.model.filter(|value| !value.is_empty()) {
            merged.0.set("model", Value::String(model.to_vec()));
        }
        let mut wire = String::new();
        let value = Value::Object(merged.take());
        js_json::stringify(&value, &mut wire);
        js_json::discard(value);
        Ok(Some(wire))
    }
}

fn object(text: Option<&[u16]>) -> Result<ConfigObject, InvalidConfigContent> {
    let Some(text) = text else {
        return Ok(ConfigObject(Object::default()));
    };
    match js_json::parse_utf16(text, usize::MAX).map_err(|_| InvalidConfigContent)? {
        Value::Object(object) => Ok(ConfigObject(object)),
        other => {
            js_json::discard(other);
            Err(InvalidConfigContent)
        }
    }
}

#[cfg(test)]
mod tests;
