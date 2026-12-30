//! Capture the boot offer's rows before invoking external observations.
use super::{SessionFragments, Value, read_row};
use indexmap::IndexMap;
use serde_json::value::RawValue;
use std::sync::Arc;

pub struct SavedRebootRows(IndexMap<Vec<u16>, Option<Arc<RawValue>>>);

pub struct SavedBootOffer {
    rows: SavedRebootRows,
    latest_activity: Option<f64>,
}

impl SavedBootOffer {
    pub fn latest_activity(&self) -> Option<f64> {
        self.latest_activity
    }

    pub fn rows(&self) -> impl Iterator<Item = (&[u16], Option<&str>)> {
        self.rows.rows()
    }
}

impl SavedRebootRows {
    pub fn rows(&self) -> impl Iterator<Item = (&[u16], Option<&str>)> {
        self.0
            .iter()
            .map(|(id, row)| (id.as_slice(), row.as_ref().map(|row| row.get())))
    }
}

impl SessionFragments {
    pub fn capture_boot_offer(&self, ids: Vec<Vec<u16>>) -> SavedBootOffer {
        let latest_activity = self.rows.values().try_fold(0.0_f64, |latest, raw| {
            activity_stamp(raw.get()).map(|stamp| latest.max(stamp))
        });
        SavedBootOffer {
            rows: self.capture_reboot_rows(ids),
            latest_activity,
        }
    }

    /// Read only live registrations on the dispatch path. Boot activity
    /// is a separate whole-store observation made at startup.
    pub fn capture_reboot_rows(&self, ids: Vec<Vec<u16>>) -> SavedRebootRows {
        // Multiple mux observations of one ID designate one saved row, in first-seen order.
        let rows = ids
            .into_iter()
            .map(|id| {
                let original = self.rows.get(&id).cloned();
                (id, original)
            })
            .collect();
        SavedRebootRows(rows)
    }
}

fn activity_stamp(raw: &str) -> Option<f64> {
    let row = read_row(raw).ok()?;
    match row
        .get("lastActivityAt")
        .filter(|stamp| **stamp != Value::Null)
        .or_else(|| row.get("createdAt"))
    {
        Some(Value::Number(stamp)) => stamp.is_finite().then_some(*stamp),
        Some(Value::Null) | None => Some(0.0),
        // Earlier records can encode milliseconds as text. Compare numbers
        // across the snapshot without rewriting any imported field.
        Some(Value::String(text)) => String::from_utf16(text)
            .ok()?
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|stamp| stamp.is_finite()),
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
    }

    #[test]
    fn boot_offer_keeps_original_rows_and_counts_activity_outside_its_selection() {
        let mut store = SessionFragments::default();
        let original = r#"{"id":"first","lastActivityAt":null,"createdAt":7,"legacy":"\ud800"}"#;
        store.set(id("first"), original.into()).unwrap();
        store
            .set(
                id("other"),
                r#"{"id":"other","lastActivityAt":11,"createdAt":17}"#.into(),
            )
            .unwrap();
        let snapshot = store.capture_boot_offer(vec![id("first"), id("missing"), id("first")]);
        store.remove(&id("first"));
        assert_eq!(snapshot.latest_activity(), Some(11.0));
        assert_eq!(
            snapshot.rows().map(|(_, row)| row).collect::<Vec<_>>(),
            vec![Some(original), None]
        );
    }

    #[test]
    fn legacy_timestamps_compare_numerically_in_the_original_snapshot() {
        let mut store = SessionFragments::default();
        let legacy = r#"{"id":"legacy","createdAt":"999999999999"}"#;
        store.set(id("legacy"), legacy.to_owned()).unwrap();
        store
            .set(id("recent"), r#"{"lastActivityAt":"1759999999000"}"#.into())
            .unwrap();
        let original = store.capture_boot_offer(vec![id("legacy")]);
        store.remove(&id("recent"));
        assert_eq!(original.latest_activity(), Some(1_759_999_999_000.0));
        assert_eq!(original.rows().next().unwrap().1, Some(legacy));
        assert_eq!(
            store.capture_boot_offer(vec![]).latest_activity(),
            Some(999_999_999_999.0)
        );
    }

    #[test]
    fn unreadable_activity_cannot_prove_the_last_session_predated_boot() {
        let mut store = SessionFragments::default();
        store.set(id("ready"), r#"{"createdAt":1}"#.into()).unwrap();
        store
            .set(id("unknown"), r#"{"lastActivityAt":"NaN"}"#.into())
            .unwrap();
        assert_eq!(store.capture_boot_offer(vec![]).latest_activity(), None);
    }
}
