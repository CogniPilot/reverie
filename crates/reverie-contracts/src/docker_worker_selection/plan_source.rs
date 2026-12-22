//! Bind an original plan source to the complete publication it was read from.
use super::{Binding, digest_value};
use crate::js_json;
use reverie_core::plan_move::MAX_JOURNAL_BYTES;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

#[derive(PartialEq, Eq)]
pub struct PlanSourceStamp {
    row: String,
    binding: String,
}

impl PlanSourceStamp {
    pub(super) fn from_wires(row: &str, binding: &str) -> Option<Self> {
        Some(Self {
            row: fingerprint(row)?,
            binding: fingerprint(binding)?,
        })
    }

    pub fn matches(&self, row: &str, binding: &str) -> bool {
        Self::from_wires(row, binding).is_some_and(|actual| actual == *self)
    }
}

fn fingerprint(wire: &str) -> Option<String> {
    if wire.len() > MAX_JOURNAL_BYTES as usize {
        return None;
    }
    js_json::parse_unique(wire, 128)
        .ok()
        .map(|value| digest_value(&value))
}

/// Scope and complete publication fingerprint for a retained original.
#[derive(PartialEq, Eq)]
pub struct PlanSource {
    stamp: PlanSourceStamp,
    scope: PlanSourceScope,
}

#[derive(PartialEq, Eq)]
pub struct PlanSourceScope {
    pub container: String,
    pub image: String,
    pub operation: String,
    pub employee: String,
    pub session: String,
    pub generation: u64,
    pub deployment: String,
    pub manifest: String,
    pub retained: String,
}

impl PlanSource {
    pub fn parse(row: &str, binding: &str) -> Option<Self> {
        let stamp = PlanSourceStamp::from_wires(row, binding)?;
        let binding: Binding = serde_json::from_str(binding).ok()?;
        if !binding.matches_published(row) {
            return None;
        }
        let record: Original<'_> = serde_json::from_str(row).ok()?;
        let destination: Destination = serde_json::from_str(record.destination.get()).ok()?;
        if record.worker_image.image_id != binding.image_id {
            return None;
        }
        let destination_value = js_json::parse_unique(record.destination.get(), 128).ok()?;
        let mut retained = String::new();
        js_json::stringify_sorted(&destination_value, &mut retained);
        Some(Self {
            stamp,
            scope: PlanSourceScope {
                container: binding.container_id,
                image: binding.image_id,
                operation: binding.operation_id,
                employee: record.employee_id,
                session: binding.session_id,
                generation: binding.session_generation,
                deployment: destination.deployment,
                manifest: record.worker_image.client_manifest_digest,
                retained,
            },
        })
    }

    pub fn scope(&self) -> &PlanSourceScope {
        &self.scope
    }

    pub fn into_stamp(self) -> PlanSourceStamp {
        self.stamp
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Original<'a> {
    employee_id: String,
    worker_image: RecordImage,
    #[serde(borrow)]
    destination: &'a RawValue,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecordImage {
    image_id: String,
    client_manifest_digest: String,
}

impl RecordImage {
    pub(super) fn image_id(&self) -> &str {
        &self.image_id
    }
}

#[derive(Deserialize)]
struct Destination {
    deployment: String,
}
