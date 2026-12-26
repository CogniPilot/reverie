//! The installed plan fallback snapshot. Whole-snapshot writes require a fresh baseline.
use crate::{
    error::{Result, StoreError, StoreFault, finalized, need},
    private_document::{Document, Snapshot},
    private_fs::{Directory, Stamp, private_stamp},
};
use reverie_contracts::plan_fallback_state::{FILE_NAME, MAX_BYTES, State};
use reverie_core::plan_fallback::extra_usage_due;
use std::{path::PathBuf, sync::Mutex, time::Duration};

#[cfg(test)]
mod tests;

const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);
const FALLBACK: Document<'static> = Document {
    name: FILE_NAME,
    lock: ".plan-fallback.lock",
    temporary: ".plan-fallback-",
    bound: MAX_BYTES,
    stamp: private_stamp,
};

pub struct PlanFallbackStore {
    root: PathBuf,
    baseline: Mutex<Baseline>,
}

#[derive(Default)]
enum Baseline {
    #[default]
    Unobserved,
    Known(Option<Stamp>),
    Held,
    Unconfirmed {
        previous: Option<Stamp>,
        attempted: Vec<u8>,
    },
}

impl Baseline {
    fn accepts(&self, current: &Snapshot) -> bool {
        match self {
            Self::Unobserved => current.stamp().is_none(),
            Self::Known(previous) => current.stamp() == previous.as_ref(),
            Self::Held => false,
            Self::Unconfirmed {
                previous,
                attempted,
            } => current.stamp() == previous.as_ref() || current.existing() == Some(attempted),
        }
    }
}

impl PlanFallbackStore {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            baseline: Mutex::default(),
        }
    }

    /// Reopen the existing document, with an empty snapshot only when it is absent.
    pub fn load(&self) -> Result<State> {
        let mut baseline = self.baseline.lock().map_err(|_| INVALID)?;
        *baseline = Baseline::Held;
        let snapshot = FALLBACK.read_from(self.directory()?)?;
        let state = decode(&snapshot)?;
        *baseline = Baseline::Known(snapshot.stamp().cloned());
        Ok(state)
    }

    /// Whether this handle's confirmed baseline still represents the installed document.
    pub fn readable(&self) -> bool {
        self.current().unwrap_or(false)
    }

    fn current(&self) -> Result<bool> {
        let baseline = self.baseline.try_lock().map_err(|_| INVALID)?;
        let Baseline::Known(expected) = &*baseline else {
            return Ok(false);
        };
        let dir = self.directory()?;
        let stamped = dir
            .stamp(FILE_NAME)
            .map(|actual| actual.as_ref() == expected.as_ref());
        finalized(finalized(stamped, dir.check()), dir.close())
    }

    /// Commit the paired controller's proposed snapshot without replacing newer or unrecognized state.
    pub fn save(&self, wire: &str) -> Result<()> {
        let state = State::decode_state(wire).map_err(|_| INVALID)?;
        let next = state
            .into_document()
            .map_err(|_| StoreError::Refused(StoreFault::StoreBound))?;
        let mut baseline = self.baseline.lock().map_err(|_| INVALID)?;
        let mut observed = None;
        let mut conflict = false;
        let result = FALLBACK.transact(
            self.directory()?,
            Duration::from_millis(250),
            |dir, lock, attempted| {
                let snapshot = FALLBACK.load(dir)?;
                conflict = !baseline.accepts(&snapshot);
                need(!conflict, StoreFault::Changed)?;
                if snapshot.existing() == Some(&next) {
                    FALLBACK.confirm(dir, &snapshot)?;
                    return Ok(snapshot.stamp().cloned());
                }
                observed = Some(snapshot.stamp().cloned());
                FALLBACK
                    .publish(dir, lock, &snapshot, &next, attempted)
                    .map(|published| published.stamp().cloned())
            },
        );
        if let Ok(stamp) = &result {
            *baseline = Baseline::Known(stamp.clone());
        } else if conflict {
            *baseline = Baseline::Held;
        } else if let Some(previous) = observed
            && result.as_ref().is_err_and(|error| error.is_uncertain())
        {
            *baseline = Baseline::Unconfirmed {
                previous,
                attempted: next,
            };
        }
        result.map(|_| ())
    }

    /// Merge one observed account into the installed snapshot. A concurrent
    /// plan move or account observation remains intact.
    pub fn record_extra_usage(
        &self,
        account: Vec<u16>,
        at: f64,
        current: impl FnOnce() -> bool,
    ) -> Result<bool> {
        FALLBACK.transact(
            self.directory()?,
            Duration::from_millis(250),
            |dir, lock, attempted| {
                let snapshot = FALLBACK.load(dir)?;
                let mut state = decode(&snapshot)?;
                if !extra_usage_due(state.extra_usage_at(&account), at) {
                    return Ok(false);
                }
                state.set_extra_usage_at(account, at).map_err(|_| INVALID)?;
                let next = state
                    .into_document()
                    .map_err(|_| StoreError::Refused(StoreFault::StoreBound))?;
                FALLBACK.publish_checked(dir, lock, &snapshot, &next, attempted, || {
                    need(current(), StoreFault::Changed)
                })?;
                Ok(true)
            },
        )
    }

    fn directory(&self) -> Result<Directory> {
        Directory::open_owner_writable(&self.root)
    }
}

fn decode(snapshot: &Snapshot) -> Result<State> {
    snapshot
        .existing()
        .map(State::decode_document)
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|_| INVALID)
}
