//! The file the owner publishes its state into, for the console to read in place
//! (`reverie_contracts::terminal_lane_v1::State`).
use reverie_contracts::terminal_lane_v1::{Header, SLOTS, State};
use std::{
    fs::File,
    os::unix::fs::FileExt,
    sync::{Mutex, PoisonError},
};

pub(super) struct StatePage(Mutex<Published>);

struct Published {
    file: File,
    sequence: u64,
    slot: u8,
}

impl StatePage {
    pub(super) fn new(file: File) -> Self {
        Self(Mutex::new(Published {
            file,
            sequence: 0,
            slot: 1,
        }))
    }

    /// Publish the owner's state as `state` reads it now. Publications are ordered: `state`
    /// runs with the page held, so the last one to publish read the newest memory.
    pub(super) fn publish(&self, state: impl FnOnce() -> State) {
        let mut published = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let document = state().encode();
        if !document.is_some_and(|document| published.replace(&document)) {
            // What could not be published is unknown to the console, never the state before.
            published.replace(&[]);
        }
    }
}

impl Published {
    /// Write the document into the slot no reader was pointed at, then point readers at it.
    fn replace(&mut self, document: &[u8]) -> bool {
        let slot = 1 - self.slot;
        let Ok(length) = u32::try_from(document.len()) else {
            return false;
        };
        if self
            .file
            .write_all_at(document, SLOTS[usize::from(slot)])
            .is_err()
        {
            return false;
        }
        let header = Header {
            sequence: self.sequence + 1,
            length,
            slot,
        };
        if self.file.write_all_at(&header.encode(), 0).is_err() {
            return false;
        }
        (self.sequence, self.slot) = (header.sequence, slot);
        true
    }
}
