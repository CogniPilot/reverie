//! An asynchronous adapter can report a stale selection or a publication.
//! Count the latter only when the registered cleanup actually retired its slot.
use super::request::{Delete, OfficeDeletionTicket};
use napi::{Error, Result, bindgen_prelude::Function};
use reverie_core::live_sessions::deletion::ReviewedDeletion;
use std::sync::{Arc, Mutex, Weak};

enum Phase {
    Captured,
    Running,
    Claimed,
    Published,
    Closed,
}

pub(super) struct Captured {
    action: Delete,
    phase: Arc<Mutex<Phase>>,
}

pub(in super::super) struct Publication(Weak<Mutex<Phase>>);

fn unconfirmed() -> Error {
    Error::from_reason("Session cleanup required: original removal was not confirmed")
}

impl Captured {
    pub(super) fn select(
        capture: &Function<'_, OfficeDeletionTicket, Delete>,
        row: ReviewedDeletion,
    ) -> Result<Self> {
        let phase = Arc::new(Mutex::new(Phase::Captured));
        let proof = Publication(Arc::downgrade(&phase));
        let action = capture.call(OfficeDeletionTicket::new(row, proof))?;
        Ok(Self { action, phase })
    }

    pub(super) async fn run(self) -> Result<bool> {
        *self.phase.lock().map_err(|_| unconfirmed())? = Phase::Running;
        let reported = match self.action.call_async_catch(()).await {
            Ok(reply) => reply.await,
            Err(error) => Err(error),
        };
        let mut phase = self.phase.lock().map_err(|_| unconfirmed())?;
        match (std::mem::replace(&mut *phase, Phase::Closed), reported?) {
            (Phase::Running, false) => Ok(false),
            (Phase::Published, true) => Ok(true),
            _ => Err(unconfirmed()),
        }
    }
}

impl Publication {
    // The closure only claims the original Rust registration. No adapter
    // callback or terminal operation runs while this lock is held.
    pub(super) fn claim<T>(&self, acquire: impl FnOnce() -> Option<T>) -> Option<T> {
        let shared = self.0.upgrade()?;
        let mut phase = shared.lock().ok()?;
        if !matches!(*phase, Phase::Running) {
            return None;
        }
        let claim = acquire()?;
        *phase = Phase::Claimed;
        Some(claim)
    }

    pub(in super::super) fn published(&self) {
        if let Some(shared) = self.0.upgrade()
            && let Ok(mut phase) = shared.lock()
            && matches!(*phase, Phase::Claimed)
        {
            *phase = Phase::Published;
        }
    }
}
