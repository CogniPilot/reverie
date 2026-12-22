//! Schedule a bounded sequence of composer observations and one-shot Enter effects.
use super::PromptEvidence;
use std::{borrow::Cow, time::Duration};

/// The first observation catches a prompt that was taken immediately. The tail
/// gives a provider whose composer accepts text before Enter a full minute.
pub const RETRY_DELAYS_MS: &[u32] = &[
    2_000, 3_000, 5_000, 5_000, 5_000, 10_000, 10_000, 10_000, 10_000,
];
pub const SETTLE_MS: u32 = RETRY_DELAYS_MS[0] + RETRY_DELAYS_MS[1];
const FINAL_LOOK_MS: u32 = 2_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Submitted,
    Stranded,
    Unverified,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    Retry {
        attempt: usize,
        limit: usize,
        elapsed: Duration,
    },
    Finish {
        outcome: Outcome,
        elapsed: Duration,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Ready,
    Waiting,
    EnterAllowed,
    EnterInFlight,
    Finished,
}

/// One verification belongs to one write. The caller owns the time source and
/// rechecks terminal authority immediately before the effect.
pub struct SubmitCheck {
    delays_ms: Cow<'static, [u32]>,
    retries: usize,
    elapsed: Duration,
    phase: Phase,
}

impl Default for SubmitCheck {
    fn default() -> Self {
        Self::new(None)
    }
}

impl SubmitCheck {
    pub fn new(delays_ms: Option<Vec<u32>>) -> Self {
        Self {
            delays_ms: delays_ms.map_or(Cow::Borrowed(RETRY_DELAYS_MS), Cow::Owned),
            retries: 0,
            elapsed: Duration::ZERO,
            phase: Phase::Ready,
        }
    }

    pub fn next_delay_ms(&mut self) -> Option<u32> {
        if self.phase != Phase::Ready {
            return None;
        }
        self.phase = Phase::Waiting;
        let Some(&delay) = self.delays_ms.get(self.retries) else {
            return Some(FINAL_LOOK_MS);
        };
        self.elapsed = self
            .elapsed
            .saturating_add(Duration::from_millis(u64::from(delay)));
        Some(delay)
    }

    pub fn observe(&mut self, evidence: PromptEvidence) -> Option<Decision> {
        if self.phase != Phase::Waiting {
            return None;
        }
        let elapsed = self.elapsed;
        let outcome = match evidence {
            PromptEvidence::Present if self.retries < self.delays_ms.len() => {
                self.retries += 1;
                self.phase = Phase::EnterAllowed;
                return Some(Decision::Retry {
                    attempt: self.retries,
                    limit: self.delays_ms.len(),
                    elapsed,
                });
            }
            PromptEvidence::Present => Outcome::Stranded,
            PromptEvidence::Empty => Outcome::Submitted,
            PromptEvidence::Unverified => Outcome::Unverified,
        };
        self.phase = Phase::Finished;
        Some(Decision::Finish { outcome, elapsed })
    }

    pub fn begin_enter(&mut self) -> bool {
        self.advance(Phase::EnterAllowed, Phase::EnterInFlight)
    }

    pub fn enter_finished(&mut self) {
        self.advance(Phase::EnterInFlight, Phase::Ready);
    }

    /// Return true when a previously unsettled write needs an unverified result.
    pub fn cancel(&mut self) -> bool {
        std::mem::replace(&mut self.phase, Phase::Finished) != Phase::Finished
    }

    fn advance(&mut self, expected: Phase, next: Phase) -> bool {
        if self.phase != expected {
            return false;
        }
        self.phase = next;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_once_per_look_and_gives_the_last_enter_a_final_observation() {
        let mut check = SubmitCheck::new(Some(vec![1_000, 4_500]));
        assert_eq!(check.observe(PromptEvidence::Present), None);
        for (index, delay) in [1_000, 4_500].into_iter().enumerate() {
            assert_eq!(check.next_delay_ms(), Some(delay));
            assert_eq!(check.next_delay_ms(), None);
            assert!(!check.begin_enter());
            assert!(
                matches!(check.observe(PromptEvidence::Present), Some(Decision::Retry { attempt, .. }) if attempt == index + 1)
            );
            assert_eq!(check.observe(PromptEvidence::Present), None);
            check.enter_finished();
            assert_eq!(check.next_delay_ms(), None);
            assert!(check.begin_enter());
            assert!(!check.begin_enter());
            check.enter_finished();
        }
        assert_eq!(check.next_delay_ms(), Some(FINAL_LOOK_MS));
        assert_eq!(
            check.observe(PromptEvidence::Present),
            Some(Decision::Finish {
                outcome: Outcome::Stranded,
                elapsed: Duration::from_millis(5_500),
            })
        );
        assert!(!check.begin_enter());
        assert!(!check.cancel());
    }

    #[test]
    fn cancellation_revokes_an_enter_and_cannot_be_reopened_by_a_completion() {
        let mut check = SubmitCheck::default();
        assert_eq!(check.next_delay_ms(), Some(2_000));
        let _ = check.observe(PromptEvidence::Present);
        assert!(check.cancel());
        assert!(!check.begin_enter());
        check.enter_finished();
        assert_eq!(check.next_delay_ms(), None);
        assert!(!check.cancel());
    }

    #[test]
    fn empty_and_ambiguous_captures_settle_without_enter() {
        for (evidence, outcome) in [
            (PromptEvidence::Empty, Outcome::Submitted),
            (PromptEvidence::Unverified, Outcome::Unverified),
        ] {
            let mut check = SubmitCheck::default();
            assert_eq!(check.next_delay_ms(), Some(2_000));
            assert_eq!(
                check.observe(evidence),
                Some(Decision::Finish {
                    outcome,
                    elapsed: Duration::from_secs(2)
                })
            );
            assert!(!check.begin_enter());
        }
        let mut observe_only = SubmitCheck::new(Some(Vec::new()));
        assert_eq!(observe_only.next_delay_ms(), Some(FINAL_LOOK_MS));
        assert!(matches!(
            observe_only.observe(PromptEvidence::Present),
            Some(Decision::Finish {
                outcome: Outcome::Stranded,
                ..
            })
        ));
    }
}
