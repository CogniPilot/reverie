//! Coalesce live session snapshots until the last request has been quiet for
//! 100 ms. A callback queued before cancellation cannot consume a later save.
use super::{Id, LiveSessions, SessionRegistration};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

pub const SNAPSHOT_DELAY: Duration = Duration::from_millis(100);

/// The original registration must still authorize the final saved write.
pub struct DueSnapshot {
    pub slot: u32,
    pub registration: SessionRegistration,
}

struct Pending<C> {
    snapshot: DueSnapshot,
    requested: Instant,
    ticket: Rc<()>,
    // Dropping a pending entry releases the adapter's cancellation handle.
    _cancel: C,
}

type Entries<C> = RefCell<HashMap<Id, Pending<C>>>;

pub struct SnapshotQueue<C>(Rc<Entries<C>>);

impl<C> Default for SnapshotQueue<C> {
    fn default() -> Self {
        Self(Rc::default())
    }
}

/// A timer owns no live session and cannot keep a dropped registry alive.
pub struct SnapshotAlarm<C> {
    id: Id,
    ticket: Rc<()>,
    entries: Weak<Entries<C>>,
}

impl<C> SnapshotQueue<C> {
    pub fn schedule(
        &self,
        live: &LiveSessions,
        id: Id,
        requested: Instant,
        cancel: C,
    ) -> Option<SnapshotAlarm<C>> {
        let registration = live.capture_registration(id.clone())?;
        let slot = live.get(&id)?;
        let ticket = Rc::new(());
        let pending = Pending {
            snapshot: DueSnapshot { slot, registration },
            requested,
            ticket: Rc::clone(&ticket),
            _cancel: cancel,
        };
        let superseded = self.0.borrow_mut().insert(id.clone(), pending);
        drop(superseded);
        Some(SnapshotAlarm {
            id,
            ticket,
            entries: Rc::downgrade(&self.0),
        })
    }

    pub fn cancel(&self, id: &[u16]) {
        let pending = self.0.borrow_mut().remove(id);
        drop(pending);
    }

    /// Drain the whole generation before any projection can schedule new work.
    pub fn flush(&self) -> Vec<DueSnapshot> {
        let mut pending: Vec<_> = self.0.borrow_mut().drain().map(|(_, row)| row).collect();
        pending.sort_unstable_by_key(|row| (row.requested, row.snapshot.slot));
        pending.into_iter().filter_map(Pending::current).collect()
    }

    pub fn clear(&self) {
        let pending = self.0.take();
        drop(pending);
    }
}

impl<C> Pending<C> {
    fn current(self) -> Option<DueSnapshot> {
        self.snapshot
            .registration
            .current()
            .then_some(self.snapshot)
    }
}

impl<C> SnapshotAlarm<C> {
    pub fn take(&self, now: Instant) -> Option<DueSnapshot> {
        let entries = self.entries.upgrade()?;
        let pending = {
            let mut entries = entries.borrow_mut();
            let row = entries.get(&self.id)?;
            if !Rc::ptr_eq(&self.ticket, &row.ticket)
                || now.duration_since(row.requested) < SNAPSHOT_DELAY
            {
                return None;
            }
            entries.remove(&self.id)?
        };
        pending.current()
    }
}

#[cfg(test)]
mod tests;
