//! Own the live layouts and their legacy global session order together.
use super::super::StaleSessionSweep;
use super::{
    LayoutResult, object,
    publication::{LayoutWrites, project_order},
    validate_value,
};
use reverie_contracts::js_json::{self, Object, Value};

#[derive(Default)]
pub struct Layouts {
    order: Option<Value>,
    tabs: Option<Value>,
}

impl Layouts {
    pub fn read(order: Option<&str>, tabs: Option<&str>) -> LayoutResult<Self> {
        Ok(Self::from_values(
            order.map(parse).transpose()?,
            tabs.map(parse).transpose()?,
        ))
    }

    pub(in crate::main_state) fn from_values(order: Option<Value>, tabs: Option<Value>) -> Self {
        Self { order, tabs }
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
        self.order = order;
        Ok(())
    }

    pub fn replace_tabs(&mut self, tabs: Option<&str>) -> LayoutResult<()> {
        let tabs = tabs.map(parse).transpose()?;
        self.tabs = tabs;
        Ok(())
    }

    pub fn insert(&mut self, owner: Vec<u16>, layout: &str) -> LayoutResult<()> {
        let layout = validate_value(&parse(layout)?, false)?;
        let mut tabs = Object::spread(self.tabs.as_ref());
        tabs.insert(owner, layout);
        self.tabs = Some(Value::Object(tabs));
        Ok(())
    }

    /// Publish against the current order without invoking an application callback.
    pub fn commit(&mut self, layouts: &str, publication: &str) -> LayoutResult<String> {
        self.commit_projection(layouts, publication, None)
    }

    pub fn commit_stale(
        &mut self,
        layouts: &str,
        publication: &str,
        sweep: &StaleSessionSweep,
    ) -> LayoutResult<String> {
        self.commit_projection(layouts, publication, Some(sweep))
    }

    fn commit_projection(
        &mut self,
        layouts: &str,
        publication: &str,
        stale: Option<&StaleSessionSweep>,
    ) -> LayoutResult<String> {
        let changes = validate_updates(layouts)?;
        let mut merged = Object::spread(self.tabs.as_ref());
        let writes = LayoutWrites {
            current: &merged,
            updates: &changes,
            stale,
        };
        let mut updates = project_order(self.order.as_ref(), publication, Some(writes))?;
        updates.set("layouts", Value::Object(changes.clone()));
        for (owner, layout) in changes.into_entries() {
            merged.insert(owner, layout);
        }
        self.tabs = Some(Value::Object(merged));
        self.order = updates.get("sessionOrder").cloned();
        Ok(wire(&Value::Object(updates)))
    }
}

fn validate_updates(updates: &str) -> LayoutResult<Object> {
    let updates = parse(updates)?;
    let mut validated = Object::default();
    for (owner, layout) in object(&updates, "tab layouts")?.entries() {
        validated.insert(owner.clone(), validate_value(layout, false)?);
    }
    Ok(validated)
}

fn parse(text: &str) -> LayoutResult<Value> {
    js_json::parse(text, 128).map_err(|_| "Invalid saved tab layout or session order".into())
}

pub(super) use super::super::wire;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_a_legacy_duplicate_and_refuses_a_second_write_from_the_same_base() {
        let previous = r#"{"version":3,"groups":[],"ungrouped":[{"kind":"session","id":"s"},{"kind":"session","id":"s"}],"updatedAt":"old"}"#;
        let next = r#"{"version":4,"groups":[],"ungrouped":[{"kind":"session","id":"s"}],"updatedAt":"new"}"#;
        let mut layouts = Layouts::read(
            Some(r#"["s"]"#),
            Some(&format!(r#"{{"owner":{previous}}}"#)),
        )
        .unwrap();
        let publication = format!(
            r#"{{"owners":[{{"owner":"owner","previous":{previous},"next":{next},"metadata":[{{"kind":"session","id":"s","ownerValid":true,"visible":true}}]}}]}}"#
        );
        let updates = format!(r#"{{"owner":{next}}}"#);
        layouts.commit(&updates, &publication).unwrap();
        assert_eq!(
            layouts.commit(&updates, &publication).unwrap_err(),
            "The owner tab layout changed before publication"
        );
        assert_eq!(layouts.tabs().as_deref(), Some(updates.as_str()));
        assert_eq!(layouts.order().as_deref(), Some(r#"["s"]"#));
    }

    #[test]
    fn commits_both_layout_and_order_and_returns_only_affected_owner_notices() {
        let current = r#"["deleted","other-owner","saved","unknown"]"#;
        let previous = r#"{"version":1,"groups":[],"ungrouped":[{"kind":"session","id":"deleted"},{"kind":"session","id":"saved"}],"updatedAt":"before"}"#;
        let next = r#"{"version":2,"groups":[],"ungrouped":[{"kind":"session","id":"saved","focus":true}],"updatedAt":"after"}"#;
        let publication = format!(
            r#"{{"owners":[{{"owner":"constructor","previous":{previous},"next":{next},"metadata":[{{"kind":"session","id":"saved","visible":true,"ownerValid":true}},{{"kind":"session","id":"foreign","visible":true,"ownerValid":false}}],"excludedSessionIds":["deleted"]}}]}}"#
        );
        let mut layouts = Layouts::read(
            Some(current),
            Some(&format!(r#"{{"constructor":{previous}}}"#)),
        )
        .unwrap();
        let updates = format!(r#"{{"constructor":{next}}}"#);
        let failed = publication.replace(r#""next":{"version":2"#, r#""next":{"version":-1"#);
        assert!(layouts.commit(&updates, &failed).is_err());
        let mismatched = publication.replace(r#""next":{"version":2"#, r#""next":{"version":3"#);
        assert!(layouts.commit(&updates, &mismatched).is_err());
        assert_eq!(layouts.order().as_deref(), Some(current));
        assert_eq!(
            layouts
                .owner(&"constructor".encode_utf16().collect::<Vec<_>>())
                .as_deref(),
            Some(previous)
        );
        let accepted = layouts.commit(&updates, &publication).unwrap();
        assert_eq!(
            accepted,
            format!(
                r#"{{"globalChanged":true,"sessionOrder":["other-owner","saved","unknown"],"changedOwnerOrders":{{"constructor":["saved"]}},"layouts":{updates}}}"#
            )
        );
        assert_eq!(
            layouts.order().as_deref(),
            Some(r#"["other-owner","saved","unknown"]"#)
        );
        assert_eq!(
            layouts
                .owner(&"constructor".encode_utf16().collect::<Vec<_>>())
                .as_deref(),
            Some(next)
        );
    }
}
