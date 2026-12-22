//! Own the live layouts and their legacy global session order together.
use super::{LayoutResult, object, validate_value};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::session_order;

#[derive(Default)]
pub struct Layouts {
    order: Option<Value>,
    tabs: Option<Value>,
    revision: u64,
}

impl Layouts {
    pub fn read(order: Option<&str>, tabs: Option<&str>) -> LayoutResult<Self> {
        Ok(Self {
            order: order.map(parse).transpose()?,
            tabs: tabs.map(parse).transpose()?,
            revision: 0,
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn order(&self) -> Option<String> {
        self.order.as_ref().map(wire)
    }

    pub fn tabs(&self) -> Option<String> {
        self.tabs.as_ref().map(wire)
    }

    pub fn owner(&self, key: &[u16]) -> Option<String> {
        match &self.tabs {
            Some(Value::Object(layouts)) => layouts.get_units(key).map(wire),
            tabs => Object::spread(tabs.as_ref()).get_units(key).map(wire),
        }
    }

    pub fn replace_order(&mut self, order: Option<&str>) -> LayoutResult<()> {
        let order = order.map(parse).transpose()?;
        self.advance()?;
        self.order = order;
        Ok(())
    }

    pub fn replace_tabs(&mut self, tabs: Option<&str>) -> LayoutResult<()> {
        let tabs = tabs.map(parse).transpose()?;
        self.advance()?;
        self.tabs = tabs;
        Ok(())
    }

    pub fn insert(&mut self, owner: Vec<u16>, layout: &str) -> LayoutResult<()> {
        let layout = validate_value(&parse(layout)?, false)?;
        let mut tabs = Object::spread(self.tabs.as_ref());
        tabs.insert(owner, layout);
        self.advance()?;
        self.tabs = Some(Value::Object(tabs));
        Ok(())
    }

    pub fn project(&mut self, expected: u64, changes: Object, order: &str) -> LayoutResult<String> {
        if self.revision != expected {
            return Err("The tab layouts or global order changed during projection".into());
        }
        let order = match parse(order)? {
            Value::Array(ids) => normalize(ids),
            _ => Value::Array(Vec::new()),
        };
        let mut updates = Object::default();
        updates.set("sessionOrder", order.clone());
        updates.set("layouts", Value::Object(changes.clone()));
        let mut merged = Object::spread(self.tabs.as_ref());
        for (owner, layout) in changes.into_entries() {
            merged.insert(owner, layout);
        }
        self.advance()?;
        self.tabs = Some(Value::Object(merged));
        self.order = Some(order);
        Ok(wire(&Value::Object(updates)))
    }

    fn advance(&mut self) -> LayoutResult<()> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or("Tab layout revision is exhausted")?;
        Ok(())
    }
}

pub fn validate_updates(updates: &str) -> LayoutResult<Object> {
    let updates = parse(updates)?;
    let mut validated = Object::default();
    for (owner, layout) in object(&updates, "tab layouts")?.entries() {
        validated.insert(owner.clone(), validate_value(layout, false)?);
    }
    Ok(validated)
}

fn normalize(ids: Vec<Value>) -> Value {
    let strings = ids.into_iter().filter_map(|value| match value {
        Value::String(id) => Some(id),
        _ => None,
    });
    Value::Array(
        session_order::normalize(strings)
            .into_iter()
            .map(Value::String)
            .collect(),
    )
}

fn parse(text: &str) -> LayoutResult<Value> {
    js_json::parse(text, 128).map_err(|_| "Invalid saved tab layout or session order".into())
}

pub(super) fn wire(value: &Value) -> String {
    let mut result = String::new();
    js_json::stringify(value, &mut result);
    result
}
