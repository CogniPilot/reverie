//! Opt-in first setup for the standalone loopback listener.
use super::Problem;
use reverie_store::owner_account::setup;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) const CLAIMED: Problem = Problem::new(
    409,
    "Account setup is unavailable; sign in or use host recovery",
);

#[derive(Clone)]
pub(super) struct Gate {
    enabled: bool,
    seen: Arc<AtomicBool>,
}

impl Gate {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            seen: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn available(&self, root: &Path) -> bool {
        if !self.may_open() {
            return false;
        }
        if matches!(setup::primary_is_unclaimed(root), Ok(true)) {
            return !self.seen.load(Ordering::Acquire);
        }
        self.close();
        false
    }

    pub(super) fn may_open(&self) -> bool {
        self.enabled && !self.seen.load(Ordering::Acquire)
    }

    pub(super) fn close(&self) {
        self.seen.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct Attempts(Option<(Instant, u8)>);

impl Attempts {
    /// All HTTP connections on this mode's loopback listeners share one source.
    pub(super) fn admit(&mut self) -> Result<(), Problem> {
        let now = Instant::now();
        let attempt = self.0.get_or_insert((now, 0));
        if now.duration_since(attempt.0) >= Duration::from_secs(60) {
            *attempt = (now, 0);
        }
        if attempt.1 >= 5 {
            return Err(Problem::retry(false, 60));
        }
        attempt.1 += 1;
        Ok(())
    }
}
