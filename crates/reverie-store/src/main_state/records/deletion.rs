//! Bind detached retirement to the exact row present during request selection.
use super::{SessionFragments, SessionRetirement, read_row, text_field};
use reverie_core::live_sessions::{LiveSessions, deletion::DetachedDeletion};
use serde_json::value::RawValue;
use std::sync::Arc;

pub struct SavedDeletion {
    request: DetachedDeletion,
    record: Option<Arc<RawValue>>,
}

impl SavedDeletion {
    pub fn id(&self) -> &[u16] {
        self.request.id()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum DetachedRetirement {
    Absent,
    Changed,
    Held,
    Preserved,
    Removed,
}

impl SessionFragments {
    pub fn select_detached(&self, request: DetachedDeletion) -> SavedDeletion {
        let record = self.rows.get(request.id()).cloned();
        SavedDeletion { request, record }
    }

    /// Byte equality cannot identify a registration after an owner change
    /// or a store reset. Keep the original allocation until this check.
    pub fn retire_detached(
        &mut self,
        live: &LiveSessions,
        selected: SavedDeletion,
    ) -> Result<DetachedRetirement, &'static str> {
        let Some(record) = selected.record else {
            return Ok(DetachedRetirement::Absent);
        };
        let request = selected.request;
        let id = request.id();
        let row = read_row(record.get())?;
        if !request.allows(text_field(&row, "owner")) {
            return Ok(DetachedRetirement::Absent);
        }
        // Legacy records can omit the embedded id. An explicit id must agree.
        if (row.get("id").is_some() && text_field(&row, "id") != Some(id))
            || !self
                .rows
                .get(id)
                .is_some_and(|current| Arc::ptr_eq(current, &record))
        {
            return Ok(DetachedRetirement::Changed);
        }
        if !request.unheld(live) {
            return Ok(DetachedRetirement::Held);
        }
        Ok(match self.retire_row(id, row)? {
            SessionRetirement::Absent => DetachedRetirement::Absent,
            SessionRetirement::Preserved => DetachedRetirement::Preserved,
            SessionRetirement::Removed => DetachedRetirement::Removed,
        })
    }
}

#[cfg(test)]
mod tests;
