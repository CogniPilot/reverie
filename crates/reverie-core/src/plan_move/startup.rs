//! A retained phase and receipt are observations, never a live effect lease.
use super::Phase;

const RESOURCE: &str = "Resource transactions require fresh native reconciliation after restart";
const ADOPTION: &str = "Owner recovery was interrupted before its verified acknowledgement";
const INTERRUPTED: &str =
    "The server restarted during this move; inspect both sessions before retrying";

#[derive(Debug, PartialEq, Eq)]
pub struct StartupPhase {
    pub phase: Phase,
    pub reason: Option<&'static str>,
}

impl StartupPhase {
    fn held(reason: &'static str) -> Self {
        Self {
            phase: Phase::RecoveryRequired,
            reason: Some(reason),
        }
    }

    fn keep(phase: Phase) -> Self {
        Self {
            phase,
            reason: None,
        }
    }
}

/// A storage reader preserves nonterminal history. It holds a completion when
/// its resource transaction or adoption still needs verification.
pub fn persisted(phase: Phase, resource: bool, unverified_adoption: bool) -> StartupPhase {
    match phase {
        Phase::Completed if resource => StartupPhase::held(RESOURCE),
        Phase::Completed if unverified_adoption => StartupPhase::held(ADOPTION),
        _ => StartupPhase::keep(phase),
    }
}

/// Restarted runtimes retain unfinished moves for their original recovery actor.
pub fn restarted(phase: Phase, resource: bool) -> StartupPhase {
    if resource {
        return StartupPhase::held(RESOURCE);
    }
    match phase {
        Phase::Completed | Phase::Failed => StartupPhase::keep(phase),
        _ => StartupPhase::held(INTERRUPTED),
    }
}
