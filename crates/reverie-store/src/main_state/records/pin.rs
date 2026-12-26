//! Change only the pin fields of a stopped session's saved row.
use indexmap::IndexMap;
use reverie_contracts::js_json;
use serde_json::value::RawValue;

pub(super) fn update(row: &str, pinned_at: Option<f64>) -> Result<Box<RawValue>, &'static str> {
    let fields =
        js_json::raw_members(row).map_err(|_| "Saved session snapshot could not be read")?;
    let mut fields: IndexMap<_, _> = fields.into_iter().collect();
    let pin = "pinned".encode_utf16().collect::<Vec<_>>();
    let at = "pinnedAt".encode_utf16().collect::<Vec<_>>();
    let mut timestamp = String::new();
    if let Some(time) = pinned_at {
        if !time.is_finite() {
            return Err("Invalid session pin timestamp");
        }
        js_json::number(time, &mut timestamp);
        fields.insert(pin, "true");
        fields.insert(at, timestamp.as_str());
    } else {
        fields.shift_remove(&pin);
        fields.shift_remove(&at);
    }
    fields.sort_by_cached_key(|key, _| js_json::array_index(key).unwrap_or(u32::MAX));
    let mut json = String::from("{");
    for (index, (key, value)) in fields.into_iter().enumerate() {
        if index != 0 {
            json.push(',');
        }
        js_json::quote(&mut json, &key);
        json.push(':');
        json.push_str(value);
    }
    json.push('}');
    RawValue::from_string(json).map_err(|_| "Saved session pin could not be stored")
}
