//! Capture the boot offer's rows before invoking external observations.
use super::{SessionFragments, Value, read_row};
use serde_json::value::RawValue;
use std::sync::Arc;

pub struct SavedBootOffer {
    rows: Vec<(Vec<u16>, Option<Arc<RawValue>>)>,
    latest_activity: Option<f64>,
}

impl SavedBootOffer {
    pub fn latest_activity(&self) -> Option<f64> {
        self.latest_activity
    }

    pub fn rows(&self) -> impl Iterator<Item = (&[u16], Option<&str>)> {
        self.rows
            .iter()
            .map(|(id, row)| (id.as_slice(), row.as_ref().map(|row| row.get())))
    }
}

impl SessionFragments {
    pub fn capture_boot_offer(&self, ids: Vec<Vec<u16>>) -> SavedBootOffer {
        let latest_activity = self.rows.values().try_fold(0.0_f64, |latest, raw| {
            activity_stamp(raw.get()).map(|stamp| latest.max(stamp))
        });
        let rows = ids
            .into_iter()
            .map(|id| {
                let original = self.rows.get(&id).cloned();
                (id, original)
            })
            .collect();
        SavedBootOffer {
            rows,
            latest_activity,
        }
    }
}

fn activity_stamp(raw: &str) -> Option<f64> {
    let row = read_row(raw).ok()?;
    match row
        .get("lastActivityAt")
        .filter(|stamp| **stamp != Value::Null)
        .or_else(|| row.get("createdAt"))
    {
        Some(Value::Number(stamp)) => Some(*stamp),
        Some(Value::Null) | None => Some(0.0),
        // Imported nonnumeric stamps keep the original application's coercion.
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
        let snapshot = store.capture_boot_offer(vec![id("first"), id("missing")]);
        store.remove(&id("first"));
        assert_eq!(snapshot.latest_activity(), Some(11.0));
        assert_eq!(
            snapshot.rows().map(|(_, row)| row).collect::<Vec<_>>(),
            vec![Some(original), None]
        );
    }

    #[test]
    fn legacy_string_timestamp_requests_compatibility_projection() {
        let mut store = SessionFragments::default();
        store
            .set(id("legacy"), r#"{"createdAt":"123"}"#.into())
            .unwrap();
        assert_eq!(store.capture_boot_offer(vec![]).latest_activity(), None);
    }
}
