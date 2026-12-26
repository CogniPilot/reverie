//! Measure a continuously observed decision using the Office's monotonic clock.
use reverie_contracts::boxed_provider::OriginalDecision;
use reverie_pane_activity::first_run::CrossAccountHold;
use std::time::{Duration, Instant};

const MAX_PROOF_AGE: Duration = Duration::from_secs(15);

/// A recovery-ready widget read from the exact installed provider.
pub struct BoxedDecision {
    pub(super) original: OriginalDecision,
    pub(super) binding: [u8; 32],
    observed_at: Instant,
}

impl BoxedDecision {
    pub(super) fn new(original: OriginalDecision, binding: [u8; 32], observed_at: Instant) -> Self {
        Self {
            original,
            binding,
            observed_at,
        }
    }

    fn current_at(&self, now: Instant) -> bool {
        now.checked_duration_since(self.observed_at)
            .is_some_and(|age| age <= MAX_PROOF_AGE)
    }
}

/// Single-use evidence to recheck before reserving the original provider.
pub struct BoxedExpiredDecision(BoxedDecision);

impl BoxedExpiredDecision {
    pub(super) fn matches(&self, read: &BoxedDecision) -> bool {
        self.0.binding == read.binding && self.0.original == read.original
    }

    pub(super) fn current_at(&self, now: Instant) -> bool {
        self.0.current_at(now)
    }
}

/// Start with an empty watch after a restart. Each sample consumes a new
/// worker observation so a repeated or persisted value cannot age a decision.
pub struct BoxedDecisionWatch {
    started: Instant,
    hold: CrossAccountHold<(), [u8; 32]>,
}

impl Default for BoxedDecisionWatch {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            hold: CrossAccountHold::default(),
        }
    }
}

impl BoxedDecisionWatch {
    pub fn observe(&mut self, read: Option<BoxedDecision>) -> Option<BoxedExpiredDecision> {
        self.observe_at(read, Instant::now())
    }

    pub(super) fn observe_at(
        &mut self,
        read: Option<BoxedDecision>,
        now: Instant,
    ) -> Option<BoxedExpiredDecision> {
        let read = read.filter(|read| read.current_at(now));
        let sampled = read.as_ref().map_or(now, |read| read.observed_at);
        let elapsed =
            u64::try_from(sampled.checked_duration_since(self.started)?.as_millis()).ok()?;
        let age = self.hold.observe(
            read.as_ref().map(|_| ()),
            elapsed,
            read.as_ref().map(|read| read.binding),
        )?;
        read.filter(|_| age.expired).map(BoxedExpiredDecision)
    }
}
