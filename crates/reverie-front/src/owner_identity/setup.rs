//! The installing service authorizes one first-setup window per instance.
use reverie_store::owner_account::setup::primary_is_unclaimed;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone)]
pub(crate) struct Gate {
    enabled: bool,
    seen: Arc<AtomicBool>,
}

impl Gate {
    pub(crate) fn from_environment() -> Self {
        Self {
            enabled: std::env::var_os("REVERIE_OWNER_SETUP").as_deref() == Some("1".as_ref()),
            seen: Arc::new(AtomicBool::new(false)),
        }
    }

    /// A gate the installing service opened, for a fixture that claims its own installation.
    #[cfg(test)]
    pub(crate) fn open() -> Self {
        Self {
            enabled: true,
            seen: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn available(&self, root: &Path) -> bool {
        if !self.may_open() {
            return false;
        }
        self.observe(matches!(primary_is_unclaimed(root), Ok(true)))
    }

    pub(super) fn observe(&self, unclaimed: bool) -> bool {
        if !unclaimed {
            self.close();
        }
        self.may_open()
    }

    pub(crate) fn may_open(&self) -> bool {
        self.enabled && !self.seen.load(Ordering::Acquire)
    }

    pub(crate) fn close(&self) {
        self.seen.store(true, Ordering::Release);
    }
}
