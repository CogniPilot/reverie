//! Cancellation must cover both a sleeping timer and a callback already
//! queued in the console. The store rechecks the deadline at the writer turn.
use crate::node::deadline::Deadline;
use napi::bindgen_prelude::Function;
use napi_derive::napi;
use reverie_store::main_state::SaveWake;
use std::{cell::Cell, time::Duration};
use tokio::sync::watch;

#[derive(Default)]
pub(super) struct SaveTimer(Cell<Option<watch::Sender<()>>>);

impl SaveTimer {
    pub(super) fn cancel(&self) {
        self.0.set(None);
    }

    pub(super) fn replace(&self, wake: Option<SaveWake>) -> Option<OfficeSaveWake> {
        match wake {
            Some(wake) => Some(self.start(wake)),
            None => {
                self.cancel();
                None
            }
        }
    }

    pub(super) fn start(&self, wake: SaveWake) -> OfficeSaveWake {
        // Bound the adapter delay even for invalid or discontinuous clocks.
        // A wake never grants permission to write early.
        let ms = wake.delay_ms.min(f64::from(i32::MAX)) as u64;
        let (cancel, deadline) = Deadline::start(Duration::from_millis(ms));
        self.0.set(Some(cancel));
        OfficeSaveWake {
            wake,
            deadline: Some(deadline),
            listening: false,
        }
    }
}

#[napi]
pub struct OfficeSaveWake {
    wake: SaveWake,
    deadline: Option<Deadline>,
    listening: bool,
}

#[napi]
impl OfficeSaveWake {
    #[napi(getter)]
    pub fn delay_ms(&self) -> f64 {
        self.wake.delay_ms
    }

    #[napi(getter)]
    pub fn retry(&self) -> bool {
        self.wake.retry
    }

    #[napi]
    pub fn listen(&mut self, on_elapsed: Function<'_, (), ()>) -> napi::Result<()> {
        let Some(deadline) = &self.deadline else {
            return Ok(());
        };
        if self.listening || !deadline.active() {
            return Ok(());
        }
        let callback = on_elapsed.build_threadsafe_function::<()>();
        if self.wake.retry {
            deadline.clone().listen(callback.weak::<true>().build()?);
        } else {
            deadline.clone().listen(callback.build()?);
        }
        self.listening = true;
        Ok(())
    }

    /// Reject an obsolete delivery, even if cancellation raced the event loop.
    #[napi]
    pub fn consume(&mut self) -> bool {
        self.deadline
            .take()
            .is_some_and(|deadline| deadline.active())
    }
}
