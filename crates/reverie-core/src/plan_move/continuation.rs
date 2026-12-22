//! Admission and redispatch for a journal-backed Docker plan move.
mod retry;
pub use retry::{Action, Attempt, Failure as RetryFailure, Reply, retry_original};

use super::{
    Phase,
    activity::{Activity, Lease},
    flight::Mode,
};
use std::future::Future;

#[derive(PartialEq, Eq)]
pub struct Target {
    pub old_session: String,
    pub new_session: Option<String>,
    pub account: String,
}

#[derive(PartialEq, Eq)]
pub struct Original {
    pub id: String,
    pub employee: String,
    pub owner: Option<Vec<u16>>,
    pub from_account: String,
    pub target: Target,
    pub request_digest: Option<String>,
    pub seed_digest: Option<String>,
}

pub struct Observation {
    pub original: Original,
    pub phase: Phase,
    pub dispatch_issued: bool,
}

pub struct Ready {
    pub lease: Lease,
    pub phase: Phase,
    pub mode: Mode,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure<E> {
    Missing,
    Unavailable,
    TargetChanged,
    Active,
    JournalChanged,
    CompletionChanged,
    FlightChanged,
    Read(E),
}

impl<E> Failure<E> {
    pub fn refusal(&self) -> Option<(u16, &'static str)> {
        let message = match self {
            Self::Missing => return Some((404, "Unknown move")),
            Self::Unavailable => "Original Docker recovery is unavailable",
            Self::TargetChanged => "The original recovery target changed",
            Self::Active => "The move is still active",
            Self::JournalChanged => "The original Docker journal changed",
            Self::CompletionChanged => "Completed Docker history changed",
            Self::FlightChanged => "The original recovery flight changed",
            Self::Read(_) => return None,
        };
        Some((409, message))
    }
}

/// Reserve the employee's laptop before the journal read. Only the freshly
/// checked row can turn that reservation into a running recovery ticket.
pub async fn admit<E, F>(
    activity: &Activity,
    requested_scope: (String, Option<Vec<u16>>),
    target: Target,
    observed: Option<Observation>,
    retirement_pending: bool,
    actor_available: bool,
    read: impl FnOnce() -> F,
) -> Result<Ready, Failure<E>>
where
    F: Future<Output = Result<Observation, E>>,
{
    let original = observed
        .filter(|row| {
            row.original.id == requested_scope.0 && row.original.owner == requested_scope.1
        })
        .ok_or(Failure::Missing)?;
    let retirement = original.phase == Phase::Completed && retirement_pending;
    if original.original.seed_digest.is_none()
        || !actor_available
        || (original.phase != Phase::RecoveryRequired && !retirement)
    {
        return Err(Failure::Unavailable);
    }
    if original.original.target != target {
        return Err(Failure::TargetChanged);
    }
    let reserved = activity
        .reserve(
            original.original.id.clone(),
            original.original.employee.clone(),
            true,
        )
        .ok_or(Failure::Active)?;
    let disk = read().await.map_err(Failure::Read)?;
    if disk.original != original.original || disk.phase == Phase::Failed {
        return Err(Failure::JournalChanged);
    }
    if retirement && disk.phase != Phase::Completed {
        return Err(Failure::CompletionChanged);
    }
    let lease = reserved.start().ok_or(Failure::FlightChanged)?;
    let phase = if retirement {
        Phase::Completed
    } else {
        Phase::RecoveryRequired
    };
    Ok(Ready {
        lease,
        phase,
        mode: Mode::resume(disk.phase, disk.dispatch_issued),
    })
}

#[cfg(test)]
mod tests;
