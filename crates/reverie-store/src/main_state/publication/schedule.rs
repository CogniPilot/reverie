//! Ordinary edits and checked publications share a single write queue.
//! The adapter supplies elapsed milliseconds and drives just one timer.
use super::{MainStatePublication, StoppedRevision};
use crate::error::{Result, StoreFault, need};

#[cfg(test)]
mod tests;

const SAVE_DELAY_MS: f64 = 500.0;

#[must_use]
#[derive(Debug)]
pub struct SaveWake {
    pub delay_ms: f64,
    pub retry: bool,
}

#[must_use]
#[derive(Debug)]
pub enum SaveDecision {
    Idle,
    Wait(SaveWake),
    Write,
}

#[derive(Clone, Copy)]
pub(super) enum Deadline {
    Edit(f64),
    Retry(f64),
}

impl Deadline {
    fn when(self) -> f64 {
        match self {
            Self::Edit(at) | Self::Retry(at) => at,
        }
    }

    fn wake(self, now: f64, until: f64) -> SaveWake {
        SaveWake {
            delay_ms: (self.when().max(until) - now).max(0.0).ceil(),
            retry: matches!(self, Self::Retry(_)) || until > now,
        }
    }
}

type Pending = Option<Deadline>;

/// The checked mutation can itself call save. Its provisional edits are
/// part of that transaction, never an independent ordinary save. Edits
/// made after its snapshot belong to the following batch.
pub(super) enum Schedule {
    Ordinary(Pending),
    Staging {
        prior: Pending,
        recovery: Option<StoppedRevision>,
    },
    Publishing {
        prior: Pending,
        later: Pending,
    },
}

impl Default for Schedule {
    fn default() -> Self {
        Self::Ordinary(None)
    }
}

impl Schedule {
    pub(super) fn accept(&mut self) {
        let pending = match self {
            Self::Ordinary(next) => *next,
            Self::Publishing { later, .. } => *later,
            Self::Staging { prior, .. } => *prior,
        };
        *self = Self::Ordinary(pending);
    }

    fn pending(&self) -> Pending {
        match self {
            Self::Ordinary(pending) => *pending,
            Self::Staging { .. } | Self::Publishing { .. } => None,
        }
    }

    pub(super) fn retry(&mut self, now: f64, delay: u32, until: f64) -> SaveWake {
        // A new edit can arrive while the previous snapshot is in flight.
        let retry = now + f64::from(delay);
        let next = match self.pending() {
            Some(edit @ Deadline::Edit(at)) if at <= retry => edit,
            _ => Deadline::Retry(retry),
        };
        *self = Self::Ordinary(Some(next));
        next.wake(now, until)
    }

    pub(super) fn reset_retry(&mut self, now: f64) -> Option<SaveWake> {
        let existing = self.pending()?;
        let next = Deadline::Edit(existing.when().min(now + SAVE_DELAY_MS));
        *self = Self::Ordinary(Some(next));
        Some(next.wake(now, 0.0))
    }
}

fn earlier(prior: Pending, later: Pending) -> Pending {
    match (prior, later) {
        (Some(a), Some(b)) if b.when() < a.when() => Some(b),
        (Some(a), _) => Some(a),
        (None, b) => b,
    }
}

impl MainStatePublication {
    /// Return a timer effect only if the edit needs a new wake.
    pub fn request_save(&mut self, now: f64) -> Option<SaveWake> {
        if self.held() {
            return None;
        }
        let pending = match &mut self.schedule {
            Schedule::Ordinary(pending) => pending,
            Schedule::Staging { .. } => return None,
            Schedule::Publishing { later, .. } => {
                later.get_or_insert(Deadline::Edit(now + SAVE_DELAY_MS));
                return None;
            }
        };
        let next = Deadline::Edit(now + SAVE_DELAY_MS);
        if pending.is_some_and(|current| current.when() <= next.when()) {
            return None;
        }
        *pending = Some(next);
        Some(next.wake(now, self.retry.until_ms))
    }

    /// A flush bypasses the edit delay. Neither a flush nor an obsolete
    /// timer can bypass backoff or consume an in-progress checked snapshot.
    pub fn take_save(&mut self, now: f64, timer: bool) -> SaveDecision {
        if self.require_idle().is_err() {
            return SaveDecision::Idle;
        }
        let Some(pending) = self.schedule.pending() else {
            return SaveDecision::Idle;
        };
        let wake = pending.wake(now, self.retry.until_ms);
        if self.retry_delay_ms(now) > 0.0 || (timer && wake.delay_ms > 0.0) {
            return SaveDecision::Wait(wake);
        }
        self.schedule = Schedule::default();
        SaveDecision::Write
    }

    pub(super) fn stage_checked(&mut self, recovery: Option<&StoppedRevision>) -> Result<()> {
        need(
            matches!(self.schedule, Schedule::Ordinary(_)),
            StoreFault::Changed,
        )?;
        self.schedule = Schedule::Staging {
            prior: self.schedule.pending(),
            recovery: recovery.cloned(),
        };
        Ok(())
    }

    pub(super) fn seal_checked(&mut self, submitted: Option<&StoppedRevision>) -> Result<()> {
        let Schedule::Staging {
            prior,
            ref recovery,
        } = self.schedule
        else {
            return Err(crate::StoreError::Refused(StoreFault::Changed));
        };
        let original = match (recovery.as_ref(), submitted) {
            (None, None) => true,
            (Some(selected), Some(actual)) => selected.same_recovery(actual),
            _ => false,
        };
        need(original, StoreFault::Changed)?;
        self.schedule = Schedule::Publishing { prior, later: None };
        Ok(())
    }

    /// Only a definite refusal with successful rollback can reach this edge.
    pub fn decline_checked(&mut self, now: f64) -> Option<SaveWake> {
        let restored = match self.schedule {
            Schedule::Staging { prior, .. } => prior,
            Schedule::Publishing { prior, later } => earlier(prior, later),
            Schedule::Ordinary(pending) => pending,
        };
        self.schedule = Schedule::Ordinary(restored);
        self.next_save(now)
    }

    /// A held publication is reconciled by its original operation. No timer
    /// can carry a proposed mutation past the loss of its acknowledgment.
    pub fn cancel_saves(&mut self) {
        self.schedule = Schedule::default();
    }

    #[must_use]
    pub fn next_save(&self, now: f64) -> Option<SaveWake> {
        self.schedule
            .pending()
            .map(|wake| wake.wake(now, self.retry.until_ms))
    }
}
