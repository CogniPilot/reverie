//! Guarded custody of the cumulative cost samples used in plan forecasts.
use crate::{
    StoreError, StoreFault,
    error::Result,
    private_document::{Document, Edit, Snapshot},
    private_fs::private_stamp,
};
use reverie_core::plan_burn::sampling::{History, merge};
use std::{path::Path, time::Duration};

pub const MAX_BYTES: usize = 16 * 1024 * 1024;

const DOCUMENT: Document<'static> = Document {
    name: "plan-agent-cost-history.json",
    lock: "plan-agent-cost-history.json.lock",
    temporary: ".plan-cost-",
    bound: MAX_BYTES,
    stamp: private_stamp,
};

pub fn read(root: &Path) -> Result<Option<History>> {
    decode(&DOCUMENT.read(root)?)
}

pub fn publish(root: &Path, pending: &History) -> Result<History> {
    DOCUMENT.update(root, Duration::from_secs(2), |before| {
        let mut history = decode(before)?.unwrap_or_default();
        merge(&mut history, pending);
        let bytes = serde_json::to_vec(&history)
            .map_err(|_| StoreError::Refused(StoreFault::StoreBound))?;
        if before.existing() == Some(bytes.as_slice()) {
            return Ok(Edit::Confirm(history));
        }
        Ok(Edit::Replace(bytes, history))
    })
}

fn decode(snapshot: &Snapshot) -> Result<Option<History>> {
    snapshot
        .existing()
        .map(serde_json::from_slice)
        .transpose()
        .map_err(|_| StoreError::Refused(StoreFault::Changed))
}
