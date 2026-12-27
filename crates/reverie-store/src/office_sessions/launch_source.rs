//! Decode the stored launch source once for live selection and saved recovery.
use reverie_contracts::js_json;
use reverie_core::session_terminal::runtime::launch::source::{LocalModel, Subscription};

pub fn subscription(json: String) -> Option<Subscription> {
    let value = js_json::parse_unique(&json, 128).ok()?;
    Some(Subscription::new(
        json.into(),
        text_property(&value, "id"),
        text_property(&value, "provider"),
    ))
}

pub fn local_model(json: String) -> Option<LocalModel> {
    let value = js_json::parse_unique(&json, 128).ok()?;
    let endpoint = js_json::truthy(&value).then(|| {
        text_property(&value, "endpointId").unwrap_or_else(|| "undefined".encode_utf16().collect())
    });
    Some(LocalModel::new(
        json.into(),
        endpoint,
        custom_model_keys(&value)?,
        text_property(&value, "configDir"),
        text_property(&value, "launchModel").filter(|model| !model.is_empty()),
    ))
}

fn custom_model_keys(value: &js_json::Value) -> Option<Vec<Vec<u16>>> {
    let js_json::Value::Object(object) = value else {
        return Some(Vec::new());
    };
    match object.get("envKeys") {
        None | Some(js_json::Value::Null) => Some(Vec::new()),
        Some(js_json::Value::Array(keys)) => keys
            .iter()
            .map(|key| match key {
                js_json::Value::String(units) => Some(units.clone()),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

fn text_property(value: &js_json::Value, key: &str) -> Option<Vec<u16>> {
    let js_json::Value::Object(object) = value else {
        return None;
    };
    match object.get(key) {
        Some(js_json::Value::String(value)) => Some(value.clone()),
        _ => None,
    }
}
