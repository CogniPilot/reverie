//! Own saved session records and compose the next main-state document.
mod deletion;
mod pin;
mod reboot_offer;
mod reboot_thread;
mod snapshot;
mod surviving_pane;

pub use deletion::{DetachedRetirement, SavedDeletion};
pub use pin::SavedPin;
pub use reboot_offer::{SavedBootOffer, SavedRebootRows};
pub use reboot_thread::SavedCodexThreadRepair;
pub use surviving_pane::SavedPaneRestore;

use indexmap::IndexMap;
use reverie_contracts::js_json::{self, Object, Value};
use serde_json::value::RawValue;
use std::{collections::HashSet, sync::Arc};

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
    mark_stopped(&mut row);
    Some(row)
}

fn mark_stopped(row: &mut Object) {
    row.set("status", Value::String("stopped".encode_utf16().collect()));
    row.set("pid", Value::Null);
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

#[derive(Clone)]
pub struct StaleSession {
    pub id: Vec<u16>,
    pub name: Option<Vec<u16>>,
    pub layout_owner: Vec<u16>,
}

/// An observed set of eligible rows. Holding the allocation distinguishes a
/// replacement even when it has the same ID, owner and serialized bytes.
pub struct StaleSessionSweep(Vec<StaleEntry>);

#[derive(Clone)]
struct StaleEntry {
    summary: StaleSession,
    record: Arc<RawValue>,
}

impl StaleSessionSweep {
    pub fn summaries(&self) -> impl Iterator<Item = &StaleSession> {
        self.0.iter().map(|entry| &entry.summary)
    }
}

#[derive(Default)]
pub struct SessionFragments {
    rows: IndexMap<Vec<u16>, Arc<RawValue>>,
    origin: Arc<()>,
}

impl SessionFragments {
    /// Replace one session snapshot without projecting away compatibility fields.
    pub fn set(&mut self, id: Vec<u16>, json: String) -> serde_json::Result<()> {
        self.rows
            .insert(id, Arc::from(RawValue::from_string(json)?));
        Ok(())
    }

    /// Accept the live owner's snapshot and carry forward its retired fields.
    pub fn set_from_owner(
        &mut self,
        id: Vec<u16>,
        owner: Option<&[u16]>,
        snapshot: String,
        supplied: &[String],
    ) -> Result<(), &'static str> {
        self.set_owner_snapshot(id, owner, snapshot, supplied, false)
    }

    /// Store an admitted owner snapshot, projecting an intentional stop when requested.
    pub fn set_owner_snapshot(
        &mut self,
        id: Vec<u16>,
        owner: Option<&[u16]>,
        mut snapshot: String,
        supplied: &[String],
        stopped: bool,
    ) -> Result<(), &'static str> {
        let mut row = read_row(&snapshot)?;
        if text_field(&row, "id") != Some(id.as_slice()) || !matches_owner(&row, owner) {
            return Err("Original persisted Session changed");
        }
        if stopped {
            mark_stopped(&mut row);
        }
        let retained = match self.get(&id) {
            Some(previous) => retain_retired(&mut row, &read_row(previous)?, supplied),
            None => false,
        };
        if stopped || retained {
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
        let Some(record) = self.rows.get(id) else {
            return Ok(SessionRetirement::Absent);
        };
        let row = read_row(record.get())?;
        self.retire_row(id, row)
    }

    fn retire_row(&mut self, id: &[u16], row: Object) -> Result<SessionRetirement, &'static str> {
        if let Some(stopped) = stopped_session_record(row) {
            let mut json = String::new();
            js_json::stringify(&Value::Object(stopped), &mut json);
            let record = self.rows.get_mut(id).ok_or("The saved session changed")?;
            *record = Arc::from(
                RawValue::from_string(json).map_err(|_| "Saved session could not be stopped")?,
            );
            return Ok(SessionRetirement::Preserved);
        }
        self.remove(id);
        Ok(SessionRetirement::Removed)
    }

    /// Select saved rows for layout preparation using the same policy as removal.
    pub fn plan_stale(&self, excluded: &HashSet<Vec<u16>>) -> StaleSessionSweep {
        StaleSessionSweep(
            self.ordered_rows()
                .into_iter()
                .filter(|(id, _)| !excluded.contains(*id))
                .filter_map(|(id, record)| {
                    Some(StaleEntry {
                        summary: stale_summary(id, record)?,
                        record: Arc::clone(record),
                    })
                })
                .collect(),
        )
    }

    /// After asynchronous preparation, keep only the original rows still eligible.
    pub fn confirm_stale(
        &self,
        observed: &StaleSessionSweep,
        excluded: &HashSet<Vec<u16>>,
    ) -> StaleSessionSweep {
        StaleSessionSweep(
            observed
                .0
                .iter()
                .filter(|entry| self.can_commit_stale(entry, excluded))
                .cloned()
                .collect(),
        )
    }

    /// Validate the entire selection before the companion layout write. A refused
    /// layout leaves every saved row intact. After it succeeds, removal is infallible.
    pub fn commit_stale<T, E>(
        &mut self,
        confirmed: &StaleSessionSweep,
        excluded: &HashSet<Vec<u16>>,
        publish_layout: impl FnOnce() -> Result<T, E>,
    ) -> Result<Option<T>, E> {
        if confirmed.0.is_empty()
            || !confirmed
                .0
                .iter()
                .all(|entry| self.can_commit_stale(entry, excluded))
        {
            return Ok(None);
        }
        let publication = publish_layout()?;
        for row in confirmed.summaries() {
            self.remove(&row.id);
        }
        Ok(Some(publication))
    }

    fn can_commit_stale(&self, entry: &StaleEntry, excluded: &HashSet<Vec<u16>>) -> bool {
        let id = &entry.summary.id;
        !excluded.contains(id)
            && self
                .rows
                .get(id)
                .is_some_and(|record| Arc::ptr_eq(record, &entry.record))
    }

    /// Read the original saved records, including detached panes absent from
    /// live membership. An unreadable workspace prevents destructive cleanup.
    pub fn retained_upload_workspaces(
        &self,
        needs_workspace: impl Fn(&[u16]) -> bool,
    ) -> Option<Vec<String>> {
        let mut paths = Vec::new();
        for (id, record) in &self.rows {
            if !needs_workspace(id) {
                continue;
            }
            let row = read_row(record.get()).ok()?;
            if text_field(&row, "status")
                .is_some_and(|value| value.iter().copied().eq("stopped".encode_utf16()))
            {
                continue;
            }
            match row.get("workingDir") {
                Some(Value::String(path)) if !path.is_empty() => {
                    paths.push(String::from_utf16(path).ok()?)
                }
                None | Some(Value::Null | Value::String(_)) => {}
                _ => return None,
            }
        }
        Some(paths)
    }

    pub fn sessions_json(&self) -> String {
        let mut json = String::new();
        self.write_records(&mut json);
        json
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

    fn ordered_rows(&self) -> Vec<(&Vec<u16>, &Arc<RawValue>)> {
        let mut rows: Vec<_> = self.rows.iter().collect();
        // Match ECMAScript own property order, including imported numeric session IDs.
        rows.sort_by_key(|(id, _)| js_json::array_index(id).unwrap_or(u32::MAX));
        rows
    }
}

/// Check the field names without decoding unrelated legacy extensions.
fn unique_fields(wire: &str) -> Option<IndexMap<Vec<u16>, &str>> {
    let mut fields = IndexMap::new();
    for (key, raw) in js_json::raw_members(wire).ok()? {
        if fields.insert(key, raw).is_some() {
            return None;
        }
    }
    Some(fields)
}

/// JS emits array-index keys first, then the other keys in insertion order.
pub(super) fn write_fields(
    json: &mut String,
    mut fields: IndexMap<Vec<u16>, &str>,
    mut comma: bool,
) {
    fields.sort_by_cached_key(|key, _| js_json::array_index(key).unwrap_or(u32::MAX));
    for (key, value) in fields {
        if comma {
            json.push(',');
        }
        comma = true;
        js_json::quote(json, &key);
        json.push(':');
        json.push_str(value);
    }
}

fn stale_summary(id: &[u16], record: &RawValue) -> Option<StaleSession> {
    let row = read_row(record.get()).ok()?;
    can_remove_stale_session(&row).then(|| StaleSession {
        id: id.to_vec(),
        name: text_field(&row, "name").map(<[u16]>::to_vec),
        layout_owner: text_field(&row, "owner")
            .map_or_else(|| "@single".encode_utf16().collect(), <[u16]>::to_vec),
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
    fn retained_workspaces_follow_detached_records_and_preserve_the_original_json() {
        let mut rows = SessionFragments::default();
        rows.set(vec![1], r#"{"workingDir":"/closing"}"#.into())
            .unwrap();
        rows.set(
            vec![2],
            r#"{"workingDir":"/detached","status":"idle","name":"\ud800"}"#.into(),
        )
        .unwrap();
        rows.set(
            vec![3],
            r#"{"workingDir":"/pinned","status":"stopped"}"#.into(),
        )
        .unwrap();
        let before = rows.sessions_json();
        assert_eq!(
            rows.retained_upload_workspaces(|id| id != [1]).unwrap(),
            ["/detached"]
        );
        assert_eq!(rows.sessions_json(), before);
        for record in [r#"{"workingDir":"\ud800"}"#, r#"{"workingDir":7}"#] {
            rows.set(vec![2], record.into()).unwrap();
            assert!(rows.retained_upload_workspaces(|_| true).is_none());
            assert_eq!(rows.get(&[2]), Some(record));
        }
    }

    #[test]
    fn pin_updates_only_the_admitted_saved_row_and_keeps_legacy_values() {
        let mut rows = SessionFragments::default();
        let id = vec![0xd800];
        let nested = format!("{}null{}", "[".repeat(130), "]".repeat(130));
        let legacy =
            format!(r#"{{"name":"\ud801","pinHistory":{nested},"pinned":true,"pinnedAt":12}}"#);
        rows.set(id.clone(), legacy.clone()).unwrap();

        let unpin = rows.prepare_pin(&id, None).unwrap().unwrap();
        assert!(unpin.owner().is_none());
        assert_eq!(rows.get(&id), Some(legacy.as_str()));
        assert!(rows.commit_pin(&unpin));
        let unpinned = format!(r#"{{"name":"\ud801","pinHistory":{nested}}}"#);
        assert_eq!(rows.get(&id), Some(unpinned.as_str()));

        assert!(!rows.commit_pin(&unpin));
        let pin = rows.prepare_pin(&id, Some(42.0)).unwrap().unwrap();
        assert!(rows.commit_pin(&pin));
        let pinned =
            format!(r#"{{"name":"\ud801","pinHistory":{nested},"pinned":true,"pinnedAt":42}}"#);
        assert_eq!(rows.get(&id), Some(pinned.as_str()));
    }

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
        let excluded = HashSet::new();
        let candidates = rows.plan_stale(&excluded);
        assert_eq!(
            candidates
                .summaries()
                .map(|row| &row.id)
                .collect::<Vec<_>>(),
            [&stale]
        );
        rows.set(stale.clone(), r#"{"pinned":true}"#.into())
            .unwrap();
        assert!(
            rows.confirm_stale(&candidates, &excluded)
                .summaries()
                .next()
                .is_none()
        );
        assert!(rows.get(&stale).is_some());
    }

    #[test]
    fn stale_commit_rechecks_the_entire_selection_before_calling_the_layout_writer() {
        let replace: Vec<_> = "replace".encode_utf16().collect();
        let keep: Vec<_> = "keep".encode_utf16().collect();
        let snapshot = r#"{"owner":"alice","name":"saved"}"#;
        let mut rows = SessionFragments::default();
        rows.set(replace.clone(), snapshot.into()).unwrap();
        rows.set(keep.clone(), snapshot.into()).unwrap();
        let free = HashSet::new();
        let observed = rows.plan_stale(&free);
        rows.set(replace.clone(), snapshot.into()).unwrap();
        let unauthorized =
            || -> Result<(), String> { panic!("refused sweep called the layout writer") };
        assert_eq!(
            rows.commit_stale(&observed, &free, unauthorized).unwrap(),
            None
        );
        assert_eq!(rows.get(&replace), Some(snapshot));
        let confirmed = rows.confirm_stale(&observed, &free);
        assert_eq!(
            confirmed.summaries().map(|row| &row.id).collect::<Vec<_>>(),
            [&keep]
        );
        let now_live = HashSet::from([keep.clone()]);
        assert_eq!(
            rows.commit_stale(&confirmed, &now_live, unauthorized)
                .unwrap(),
            None
        );
        assert_eq!(rows.get(&keep), Some(snapshot));
        assert_eq!(
            rows.commit_stale(&confirmed, &free, || Err::<(), _>("layout refused")),
            Err("layout refused")
        );
        assert_eq!(rows.get(&keep), Some(snapshot));
        assert_eq!(
            rows.commit_stale(&confirmed, &free, || Ok::<_, String>("published"))
                .unwrap(),
            Some("published")
        );
        assert!(rows.get(&keep).is_none());
        assert_eq!(rows.get(&replace), Some(snapshot));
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
    fn cleanup_snapshot_preserves_saved_compatibility_and_projects_an_intended_stop() {
        let id = vec![0xd800];
        let owner: Vec<_> = "owner".encode_utf16().collect();
        let mut rows = SessionFragments::default();
        let saved = r#"{"id":"\ud800","owner":"owner","respawnEnabled":true}"#;
        let snapshot = r#"{"id":"\ud800","owner":"owner","pid":5,"status":"idle","name":"\ud801"}"#;
        rows.set(id.clone(), saved.into()).unwrap();
        assert!(
            rows.set_owner_snapshot(id.clone(), None, snapshot.into(), &[], true)
                .is_err()
        );
        assert_eq!(rows.get(&id), Some(saved));
        rows.set_owner_snapshot(id.clone(), Some(&owner), snapshot.into(), &[], false)
            .unwrap();
        assert_eq!(
            rows.get(&id),
            Some(
                r#"{"id":"\ud800","owner":"owner","pid":5,"status":"idle","name":"\ud801","respawnEnabled":true}"#
            )
        );
        rows.set_owner_snapshot(id.clone(), Some(&owner), snapshot.into(), &[], true)
            .unwrap();
        assert_eq!(
            rows.get(&id),
            Some(
                r#"{"id":"\ud800","owner":"owner","pid":null,"status":"stopped","name":"\ud801","respawnEnabled":true}"#
            )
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
        let layouts =
            crate::main_state::tab_layout::state::Layouts::read(Some(r#"["42","\ud800"]"#), None)
                .unwrap();
        let usage = crate::main_state::usage::UsageHistory::read("{}", None).unwrap();
        assert_eq!(
            rows.snapshot(
                &crate::main_state::MainStateImport::fresh("{}")
                    .unwrap()
                    .metadata,
                &Default::default(),
                &usage,
                &layouts
            )
            .as_deref(),
            Some(
                r#"{"sessions":{"42":{},"\ud800":{"unknown":{"flag":true},"name":"\ud801"}},"config":{},"__providerLaunchIntentsV1":{"version":1,"kind":"observed","rows":{}},"globalStats":{},"sessionOrder":["42","\ud800"]}"#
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
