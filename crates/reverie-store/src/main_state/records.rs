//! Own saved session records and compose the next main-state document.
use indexmap::IndexMap;
use reverie_contracts::js_json::{self, Object, Value};
use serde_json::value::RawValue;
use std::collections::HashSet;

const RETIRED_SESSION_FIELDS: &[&str] = &[
    "respawnConfig",
    "respawnEnabled",
    "ralphEnabled",
    "ralphAutoEnableDisabled",
    "ralphCompletionPhrase",
];

/// An ended pinned session retains its saved identity, resume data and settings.
fn stopped_session_record(mut row: Object) -> Option<Object> {
    if row.get("pinned") != Some(&Value::Bool(true)) {
        return None;
    }
    row.set("status", Value::String("stopped".encode_utf16().collect()));
    row.set("pid", Value::Null);
    Some(row)
}

/// Automatic cleanup cannot erase retained plan evidence or archived SSH sessions.
fn can_remove_stale_session(row: &Object) -> bool {
    row.get("pinned") != Some(&Value::Bool(true))
        && row.get("nativePlanRetiredBy").is_none()
        && matches!(row.get("remote"), None | Some(Value::Null))
}

pub enum SessionRetirement {
    Absent,
    Preserved,
    Removed,
}

pub struct StaleSession {
    pub id: Vec<u16>,
    pub name: Option<Vec<u16>>,
    pub owner: Option<Vec<u16>>,
}

#[derive(Default)]
pub struct SessionFragments {
    rows: IndexMap<Vec<u16>, Box<RawValue>>,
}

impl SessionFragments {
    /// Replace one session snapshot without projecting away compatibility fields.
    pub fn set(&mut self, id: Vec<u16>, json: String) -> serde_json::Result<()> {
        self.rows.insert(id, RawValue::from_string(json)?);
        Ok(())
    }

    /// Accept the live owner's snapshot and carry forward its retired fields.
    pub fn set_from_owner(
        &mut self,
        id: Vec<u16>,
        owner: Option<&[u16]>,
        mut snapshot: String,
        supplied: &[String],
    ) -> Result<(), &'static str> {
        let mut row = read_row(&snapshot)?;
        if text_field(&row, "id") != Some(id.as_slice()) || !matches_owner(&row, owner) {
            return Err("Original persisted Session changed");
        }
        if let Some(previous) = self.get(&id)
            && retain_retired(&mut row, &read_row(previous)?, supplied)
        {
            snapshot.clear();
            js_json::stringify(&Value::Object(row), &mut snapshot);
        }
        self.set(id, snapshot)
            .map_err(|_| "Saved session snapshot could not be stored")
    }

    pub fn get(&self, id: &[u16]) -> Option<&str> {
        self.rows.get(id).map(|record| record.get())
    }

    pub fn remove(&mut self, id: &[u16]) {
        self.rows.shift_remove(id);
    }

    /// Demote or remove the exact row currently owned by the saved registry.
    pub fn retire(&mut self, id: &[u16]) -> Result<SessionRetirement, &'static str> {
        let Some(record) = self.rows.get_mut(id) else {
            return Ok(SessionRetirement::Absent);
        };
        if let Some(stopped) = stopped_session_record(read_row(record.get())?) {
            let mut json = String::new();
            js_json::stringify(&Value::Object(stopped), &mut json);
            *record =
                RawValue::from_string(json).map_err(|_| "Saved session could not be stopped")?;
            return Ok(SessionRetirement::Preserved);
        }
        self.remove(id);
        Ok(SessionRetirement::Removed)
    }

    /// Select saved rows for layout preparation using the same policy as removal.
    pub fn stale(&self, excluded: &HashSet<Vec<u16>>) -> Vec<StaleSession> {
        self.ordered_rows()
            .into_iter()
            .filter(|(id, _)| !excluded.contains(*id))
            .filter_map(|(id, record)| stale_summary(id, record))
            .collect()
    }

    /// Apply the prepared selection, checking the current stored row again.
    pub fn remove_stale(&mut self, ids: &[Vec<u16>]) -> Vec<StaleSession> {
        let mut removed = Vec::new();
        for id in ids {
            if let Some(summary) = self
                .rows
                .get(id)
                .and_then(|record| stale_summary(id, record))
            {
                self.remove(id);
                removed.push(summary);
            }
        }
        removed
    }

    pub fn sessions_json(&self) -> String {
        let mut json = String::new();
        self.write_records(&mut json);
        json
    }

    /// Build the complete wire document in registry order. Publication remains
    /// fenced by the exact originally observed disk revision.
    pub fn snapshot(&self, metadata: &RawValue) -> Option<String> {
        let fields = metadata.get().strip_prefix('{')?.strip_suffix('}')?;
        let mut snapshot = String::from(r#"{"sessions":"#);
        self.write_records(&mut snapshot);
        if !fields.is_empty() {
            snapshot.push(',');
            snapshot.push_str(fields);
        }
        snapshot.push('}');
        Some(snapshot)
    }

    fn write_records(&self, json: &mut String) {
        json.push('{');
        for (index, (id, record)) in self.ordered_rows().into_iter().enumerate() {
            if index != 0 {
                json.push(',');
            }
            js_json::stringify(&Value::String(id.clone()), json);
            json.push(':');
            json.push_str(record.get());
        }
        json.push('}');
    }

    fn ordered_rows(&self) -> Vec<(&Vec<u16>, &RawValue)> {
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .map(|(id, record)| (id, record.as_ref()))
            .collect();
        // Match ECMAScript own property order, including imported numeric session IDs.
        rows.sort_by_key(|(id, _)| js_json::array_index(id).unwrap_or(u32::MAX));
        rows
    }
}

fn stale_summary(id: &[u16], record: &RawValue) -> Option<StaleSession> {
    let row = read_row(record.get()).ok()?;
    can_remove_stale_session(&row).then(|| StaleSession {
        id: id.to_vec(),
        name: text_field(&row, "name").map(<[u16]>::to_vec),
        owner: text_field(&row, "owner").map(<[u16]>::to_vec),
    })
}

fn read_row(wire: &str) -> Result<Object, &'static str> {
    match js_json::parse(wire, 128) {
        Ok(Value::Object(row)) => Ok(row),
        _ => Err("Saved session snapshot could not be read"),
    }
}

fn text_field<'a>(row: &'a Object, field: &str) -> Option<&'a [u16]> {
    match row.get(field)? {
        Value::String(text) => Some(text),
        _ => None,
    }
}

fn matches_owner(row: &Object, owner: Option<&[u16]>) -> bool {
    match owner {
        Some(owner) => text_field(row, "owner") == Some(owner),
        None => row.get("owner").is_none(),
    }
}

fn retain_retired(row: &mut Object, previous: &Object, supplied: &[String]) -> bool {
    let mut restored = false;
    for &field in RETIRED_SESSION_FIELDS {
        if row.get(field).is_none()
            && !supplied.iter().any(|name| name == field)
            && let Some(value) = previous.get(field)
        {
            row.set(field, value.clone());
            restored = true;
        }
    }
    let adoption = crate::boxed_recovery::ADOPTION_RECEIPT_KEY;
    if row.get(adoption).is_none()
        && let Some(receipt) = previous.get(adoption)
    {
        row.set(adoption, receipt.clone());
        restored = true;
    }
    restored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retirement_preserves_pinned_records_and_rechecks_prepared_stale_rows() {
        let mut rows = SessionFragments::default();
        let pinned: Vec<_> = "pinned".encode_utf16().collect();
        let retired: Vec<_> = "retired".encode_utf16().collect();
        let remote: Vec<_> = "remote".encode_utf16().collect();
        let stale: Vec<_> = "stale".encode_utf16().collect();
        rows.set(
            pinned.clone(),
            r#"{"pinned":true,"name":"\ud800","pid":99,"history":{"keep":true}}"#.into(),
        )
        .unwrap();
        rows.set(retired.clone(), r#"{"nativePlanRetiredBy":"move"}"#.into())
            .unwrap();
        rows.set(remote.clone(), r#"{"remote":{"host":"archive"}}"#.into())
            .unwrap();
        rows.set(stale.clone(), r#"{"name":"stale"}"#.into())
            .unwrap();
        assert!(matches!(
            rows.retire(&pinned),
            Ok(SessionRetirement::Preserved)
        ));
        assert_eq!(
            rows.get(&pinned),
            Some(
                r#"{"pinned":true,"name":"\ud800","pid":null,"history":{"keep":true},"status":"stopped"}"#
            )
        );
        let candidates = rows.stale(&HashSet::new());
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].id, stale);
        rows.set(stale.clone(), r#"{"pinned":true}"#.into())
            .unwrap();
        assert!(
            rows.remove_stale(&[pinned, retired, remote, stale])
                .is_empty()
        );
    }

    #[test]
    fn preserves_retired_fields_for_the_original_snapshot_and_honors_explicit_undefined() {
        let id: Vec<_> = "one".encode_utf16().collect();
        let owner: Vec<_> = "owner".encode_utf16().collect();
        let mut rows = SessionFragments::default();
        rows.set(id.clone(), r#"{"id":"one","owner":"owner","ralphEnabled":false,"respawnEnabled":true,"stale":true}"#.into()).unwrap();
        let snapshot = r#"{"id":"one","owner":"owner"}"#;
        assert_eq!(
            rows.set_from_owner(id.clone(), None, snapshot.into(), &[]),
            Err("Original persisted Session changed"),
        );
        rows.set_from_owner(
            id.clone(),
            Some(&owner),
            snapshot.into(),
            &["respawnEnabled".into()],
        )
        .unwrap();
        assert_eq!(
            rows.get(&id),
            Some(r#"{"id":"one","owner":"owner","ralphEnabled":false}"#)
        );
    }

    #[test]
    fn keeps_record_fields_utf16_keys_and_own_property_order() {
        let mut rows = SessionFragments::default();
        let legacy = vec![0xd800];
        let other: Vec<_> = "42".encode_utf16().collect();
        rows.set(
            legacy.clone(),
            r#"{"unknown":{"flag":true},"name":"\ud801"}"#.into(),
        )
        .unwrap();
        rows.set(other.clone(), "{}".into()).unwrap();
        let metadata =
            RawValue::from_string(r#"{"sessionOrder":["42","\ud800"],"config":{}}"#.into())
                .unwrap();
        assert_eq!(
            rows.snapshot(&metadata).as_deref(),
            Some(
                r#"{"sessions":{"42":{},"\ud800":{"unknown":{"flag":true},"name":"\ud801"}},"sessionOrder":["42","\ud800"],"config":{}}"#
            )
        );
        rows.remove(&other);
        assert!(rows.get(&other).is_none());
        assert_eq!(
            rows.sessions_json(),
            r#"{"\ud800":{"unknown":{"flag":true},"name":"\ud801"}}"#
        );
    }
}
