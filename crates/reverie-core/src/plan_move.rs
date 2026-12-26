//! Deadlines and replay decisions for a laptop plan move.
pub mod abandonment;
pub mod activity;
pub mod continuation;
pub mod flight;
mod read_retry;
pub mod request;
pub mod source;
pub mod startup;
pub mod view;

use serde::Deserialize;
use std::{collections::BTreeMap, str::FromStr};

pub const MAX_JOURNAL_BYTES: u32 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Waiting,
    Creating,
    Stopping,
    Starting,
    Checking,
    Completed,
    Failed,
    RecoveryRequired,
}

impl FromStr for Phase {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(value))
            .map_err(|_| "Unknown plan move phase")
    }
}

impl Phase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Creating => "creating",
            Self::Stopping => "stopping",
            Self::Starting => "starting",
            Self::Checking => "checking",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::RecoveryRequired => "recovery-required",
        }
    }

    fn timeout_context(self) -> &'static str {
        match self {
            Self::Waiting => "in its “waiting” step",
            Self::Creating => "in its “creating” step",
            Self::Stopping => "in its “stopping” step",
            Self::Starting => "in its “starting” step",
            Self::Checking => "in its “checking” step",
            Self::Failed => "in its “failed” step",
            Self::RecoveryRequired => "while it was being continued",
            Self::Completed => "while the old terminal of the finished move was being retired",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepLimits {
    pub stall_ms: u32,
    pub phase_ms: BTreeMap<Phase, u32>,
    pub grace_ms: u32,
    pub check_ms: u32,
}

impl Default for StepLimits {
    fn default() -> Self {
        Self {
            stall_ms: 10 * 60_000,
            phase_ms: BTreeMap::from([
                (Phase::Waiting, 15 * 60_000),
                (Phase::Creating, 15 * 60_000),
                (Phase::Stopping, 15 * 60_000),
                (Phase::Starting, 45 * 60_000),
                (Phase::Checking, 45 * 60_000),
            ]),
            grace_ms: 60_000,
            check_ms: 15_000,
        }
    }
}

impl StepLimits {
    fn phase_limit(&self, phase: Phase) -> u32 {
        self.phase_ms
            .get(&phase)
            .copied()
            .or_else(|| self.phase_ms.values().copied().max())
            .unwrap_or(0)
    }
}

pub struct StepWatch {
    phase: Phase,
    phase_at: u32,
    progress_at: u32,
    interrupted: Option<Interruption>,
}

struct Interruption {
    at: u32,
    reason: String,
}

pub enum Decision {
    Wait,
    Interrupt(String),
    Release(String),
}

impl StepWatch {
    pub fn new(phase: Phase) -> Self {
        Self {
            phase,
            phase_at: 0,
            progress_at: 0,
            interrupted: None,
        }
    }

    pub fn progress(&mut self, elapsed_ms: u32) {
        self.progress_at = elapsed_ms;
    }

    pub fn check(&mut self, phase: Phase, elapsed_ms: u32, limits: &StepLimits) -> Decision {
        if phase != self.phase {
            self.phase = phase;
            self.phase_at = elapsed_ms;
        }
        if let Some(prior) = &self.interrupted {
            return if elapsed_ms.saturating_sub(prior.at) >= limits.grace_ms {
                Decision::Release(prior.reason.clone())
            } else {
                Decision::Wait
            };
        }
        let stalled_for = elapsed_ms.saturating_sub(self.progress_at);
        let phase_elapsed = elapsed_ms.saturating_sub(self.phase_at);
        let detail = if stalled_for >= limits.stall_ms {
            format!(
                "nothing came back from it for {} minutes",
                minutes(stalled_for)
            )
        } else if phase_elapsed >= limits.phase_limit(phase) {
            format!("that had lasted {} minutes", minutes(phase_elapsed))
        } else {
            return Decision::Wait;
        };
        let reason = format!(
            "The office stopped waiting for this move {}: {detail}. How far that step got is not known. The move is held as an office restart would leave it; nothing was repeated.",
            phase.timeout_context()
        );
        self.interrupted = Some(Interruption {
            at: elapsed_ms,
            reason: reason.clone(),
        });
        Decision::Interrupt(reason)
    }
}

fn minutes(milliseconds: u32) -> u32 {
    (milliseconds / 60_000 + u32::from(milliseconds % 60_000 >= 30_000)).max(1)
}

pub fn composer_wait_continues(elapsed_ms: f64, answering_first_run: bool) -> bool {
    elapsed_ms
        < if answering_first_run {
            180_000.0
        } else {
            120_000.0
        }
}

/// Reserve the full canonical record starting from a validated one-digit witness.
/// Only the decimal width of the budget field can change that witness's byte length.
pub fn settlement_bound(one_digit_bytes: u32) -> Option<u32> {
    let fixed_bytes = one_digit_bytes.checked_sub(1)?;
    let mut bound = one_digit_bytes;
    while bound <= MAX_JOURNAL_BYTES {
        let next = fixed_bytes.checked_add(bound.ilog10() + 1)?;
        if next == bound {
            return Some(bound);
        }
        bound = next;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stalled_step_holds_after_its_grace_even_if_late_progress_arrives() {
        let limits = StepLimits::default();
        let mut watch = StepWatch::new(Phase::Starting);
        assert!(matches!(
            watch.check(Phase::Starting, 599_999, &limits),
            Decision::Wait
        ));
        let Decision::Interrupt(reason) = watch.check(Phase::Starting, 600_000, &limits) else {
            panic!("the stalled step should be interrupted");
        };
        assert!(reason.contains("nothing came back from it for 10 minutes"));
        watch.progress(630_000);
        assert!(matches!(
            watch.check(Phase::Starting, 659_999, &limits),
            Decision::Wait
        ));
        assert!(
            matches!(watch.check(Phase::Starting, 660_000, &limits), Decision::Release(held) if held == reason)
        );
    }

    #[test]
    fn advancing_phases_restart_only_the_phase_limit() {
        let limits = StepLimits {
            phase_ms: BTreeMap::from([(Phase::Starting, 100), (Phase::Checking, 100)]),
            ..StepLimits::default()
        };
        let mut watch = StepWatch::new(Phase::Starting);
        assert!(matches!(
            watch.check(Phase::Checking, 80, &limits),
            Decision::Wait
        ));
        watch.progress(170);
        assert!(matches!(
            watch.check(Phase::Checking, 179, &limits),
            Decision::Wait
        ));
        assert!(
            matches!(watch.check(Phase::Checking, 180, &limits), Decision::Interrupt(reason) if reason.contains("checking"))
        );
    }

    #[test]
    fn issued_recovery_observes_the_destination_without_replaying_launch() {
        let held = "recovery-required".parse().unwrap();
        assert_eq!(flight::Mode::resume(held, false).code(), "continue");
        assert_eq!(flight::Mode::resume(held, true).code(), "adopt");
        assert_eq!(
            flight::Mode::resume(Phase::Completed, true).code(),
            "reconcile"
        );
        assert!("running".parse::<Phase>().is_err());
    }

    #[test]
    fn settlement_reserve_accounts_for_decimal_width_changes() {
        assert_eq!(settlement_bound(0), None);
        assert_eq!(settlement_bound(98), Some(99));
        assert_eq!(settlement_bound(99), Some(101));
        assert_eq!(
            settlement_bound(MAX_JOURNAL_BYTES - 6),
            Some(MAX_JOURNAL_BYTES)
        );
        assert_eq!(settlement_bound(MAX_JOURNAL_BYTES - 5), None);
    }
}
