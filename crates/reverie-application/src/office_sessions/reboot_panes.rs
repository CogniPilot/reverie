//! Observe both registered and saved thread identities before a rebuild.
//! Only the selected registrations are relevant. A protocol lookup may
//! re-enter the store, so no reference to it can cross that lookup.
use reverie_contracts::{
    native_thread::RebootProtocol,
    reboot_restore::{LiveSessions, SavedOfferCandidate},
};
use reverie_store::main_state::{SavedRebootRows, SessionFragments};
use std::collections::{HashMap, hash_map::Entry};

type Id = Vec<u16>;

pub struct Registration {
    pub id: Id,
    pub reported: Option<Id>,
    pub selected: Option<Id>,
}

pub struct PaneSnapshot {
    saved: SavedRebootRows,
    threads: Vec<Id>,
}

#[derive(Debug)]
pub enum ObservationError<E> {
    InvalidRecord,
    Lookup(E),
}

impl PaneSnapshot {
    pub fn capture(store: &SessionFragments, panes: Vec<Registration>) -> Self {
        let mut ids = Vec::with_capacity(panes.len());
        let mut threads = Vec::new();
        for pane in panes {
            ids.push(pane.id);
            threads.extend(
                [pane.reported, pane.selected]
                    .into_iter()
                    .flatten()
                    .filter(|id| !id.is_empty()),
            );
        }
        Self {
            saved: store.capture_reboot_rows(ids),
            threads,
        }
    }

    pub fn observe<E>(
        &self,
        mut lookup: impl FnMut(Id) -> Result<RebootProtocol, E>,
    ) -> Result<LiveSessions, ObservationError<E>> {
        let mut sessions = Vec::new();
        let mut conversations = self.threads.clone();
        let mut protocols = HashMap::new();
        for (id, raw) in self.saved.rows() {
            sessions.push(id.to_vec());
            let Some(raw) = raw else { continue };
            let row =
                SavedOfferCandidate::parse(raw).map_err(|_| ObservationError::InvalidRecord)?;
            let protocol = match protocols.entry(row.effective_mode()) {
                Entry::Occupied(slot) => slot.into_mut(),
                Entry::Vacant(slot) => {
                    let value = lookup(slot.key().clone()).map_err(ObservationError::Lookup)?;
                    slot.insert(value)
                }
            };
            let thread = row
                .occupied_thread(id, protocol)
                .map_err(|_| ObservationError::InvalidRecord)?;
            conversations.extend(thread);
        }
        Ok(LiveSessions::observed(sessions, conversations))
    }
}

#[cfg(test)]
mod tests;
