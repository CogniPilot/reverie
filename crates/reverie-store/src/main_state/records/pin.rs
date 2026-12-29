//! Change only the pin fields of a stopped session's saved row.
use super::SessionFragments;
use indexmap::IndexMap;
use reverie_contracts::js_json::{self, Value};
use serde_json::value::RawValue;
use std::sync::Arc;

/// A pin edit carries only the original row and the change selected for it.
/// The application authorizes its owner before attempting publication.
pub struct SavedPin {
    id: Vec<u16>,
    owner: Option<Vec<u16>>,
    original: Arc<RawValue>,
    replacement: Arc<RawValue>,
}

impl SavedPin {
    pub fn owner(&self) -> Option<&[u16]> {
        self.owner.as_deref()
    }
}

impl SessionFragments {
    pub fn prepare_pin(
        &self,
        id: &[u16],
        pinned_at: Option<f64>,
    ) -> Result<Option<SavedPin>, &'static str> {
        let Some(original) = self.rows.get(id) else {
            return Ok(None);
        };
        let Some(fields) = super::unique_fields(original.get()) else {
            return Ok(None);
        };
        // Older rows can omit the embedded id, as for detached retirement.
        if let Some(raw) = fields.get(&"id".encode_utf16().collect::<Vec<_>>())
            && !matches!(js_json::parse(raw, 1), Ok(Value::String(key)) if key == id)
        {
            return Ok(None);
        }
        let owner = match fields.get(&"owner".encode_utf16().collect::<Vec<_>>()) {
            None => None,
            Some(raw) => match js_json::parse(raw, 1) {
                Ok(Value::String(name)) => Some(name),
                _ => return Ok(None),
            },
        };
        Ok(Some(SavedPin {
            id: id.to_vec(),
            owner,
            original: Arc::clone(original),
            replacement: Arc::from(update(fields, pinned_at)?),
        }))
    }

    pub fn commit_pin(&mut self, edit: &SavedPin) -> bool {
        let Some(row) = self.rows.get_mut(&edit.id) else {
            return false;
        };
        if !Arc::ptr_eq(row, &edit.original) {
            return false;
        }
        *row = Arc::clone(&edit.replacement);
        true
    }
}

fn update(
    fields: IndexMap<Vec<u16>, &str>,
    pinned_at: Option<f64>,
) -> Result<Box<RawValue>, &'static str> {
    let mut fields = fields;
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
    let mut json = String::from("{");
    super::write_fields(&mut json, fields, false);
    json.push('}');
    RawValue::from_string(json).map_err(|_| "Saved session pin could not be stored")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_retirement_and_other_registries_revoke_a_pin() {
        let mut rows = SessionFragments::default();
        let mut other = SessionFragments::default();
        let id = vec![0xd800];
        let row = r#"{"id":"\ud800","owner":"\ud801"}"#;
        for saved in [&mut rows, &mut other] {
            saved.set(id.clone(), row.into()).unwrap();
        }
        let edit = rows.prepare_pin(&id, Some(12.0)).unwrap().unwrap();
        assert_eq!(edit.owner(), Some([0xd801].as_slice()));
        assert!(!other.commit_pin(&edit));
        rows.remove(&id);
        assert!(!rows.commit_pin(&edit));
        rows.set(id.clone(), row.into()).unwrap();
        assert!(!rows.commit_pin(&edit));
        assert_eq!(rows.get(&id), Some(row));
        assert_eq!(other.get(&id), Some(row));
        let next = rows.prepare_pin(&id, Some(15.0)).unwrap().unwrap();
        assert!(rows.commit_pin(&next));
        assert!(!rows.commit_pin(&next));
    }

    #[test]
    fn invalid_identity_and_timestamp_cannot_change_the_saved_row() {
        let mut rows = SessionFragments::default();
        let id = "one".encode_utf16().collect::<Vec<_>>();
        assert!(rows.prepare_pin(&id, None).unwrap().is_none());
        for row in [
            r#"{"id":"two"}"#,
            r#"{"id":null}"#,
            r#"{"owner":true}"#,
            r#"{"owner":"a","own\u0065r":"b"}"#,
            r#"{"id":"two","id":"one"}"#,
        ] {
            rows.set(id.clone(), row.into()).unwrap();
            assert!(rows.prepare_pin(&id, None).unwrap().is_none());
            assert_eq!(rows.get(&id), Some(row));
        }
        rows.set(id.clone(), "{}".into()).unwrap();
        assert!(rows.prepare_pin(&id, Some(f64::NAN)).is_err());
        assert_eq!(rows.get(&id), Some("{}"));
    }
}
