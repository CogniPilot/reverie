//! Merge an owner override with its shipped CLI definition.
use super::{InvalidLaunch, as_object, document, list};
use crate::js_json::{self, Object, Value};

pub fn merge_stock(stock: &str, patch: &str) -> Result<String, InvalidLaunch> {
    let stock = document(stock)?;
    let patch = js_json::parse(patch, 128).map_err(|_| InvalidLaunch)?;
    let launches_variants = as_object(&patch)
        .and_then(|patch| patch.get("launch"))
        .and_then(as_object)
        .is_some_and(|launch| {
            list(launch, "variants").is_some() && launch.get("resumeSelection").is_none()
        });
    let mut merged = merge(Some(Value::Object(stock)), patch).ok_or(InvalidLaunch)?;
    if launches_variants
        && let Value::Object(entry) = &mut merged
        && let Some(Value::Object(launch)) = entry.get_mut("launch")
    {
        launch.remove_named("resumeSelection");
    }
    let mut wire = String::new();
    js_json::stringify(&merged, &mut wire);
    Ok(wire)
}

fn merge(base: Option<Value>, patch: Value) -> Option<Value> {
    if matches!(patch, Value::Null) {
        return base;
    }
    let Value::Object(patch) = patch else {
        return Some(patch);
    };
    let Some(Value::Object(mut base)) = base else {
        return Some(Value::Object(patch));
    };
    merge_objects(&mut base, patch);
    Some(Value::Object(base))
}

fn merge_objects(base: &mut Object, patch: Object) {
    for (key, value) in patch.into_entries() {
        if ["__proto__", "constructor", "prototype"]
            .iter()
            .any(|name| super::equals(&key, name))
        {
            continue;
        }
        if let Some(value) = merge(base.get_units(&key).cloned(), value) {
            base.insert(key, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_custom_variants_without_inheriting_the_stock_selector() {
        let stock = r#"{"launch":{"resumeSelection":"claude-transcript","variants":[1,2],"params":{"a":1}},"enabled":true}"#;
        let patch = r#"{"launch":{"variants":[3],"params":{"__proto__":{},"b":2}},"enabled":null}"#;
        let observed = merge_stock(stock, patch).unwrap();
        assert_eq!(
            observed,
            r#"{"launch":{"variants":[3],"params":{"a":1,"b":2}},"enabled":true}"#
        );
    }
}
