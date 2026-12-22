//! Ordered recovery of an owner-abandoned Docker move.
use super::{Phase, activity::Activity};
use std::future::Future;

#[derive(Clone, PartialEq, Eq)]
pub struct Key {
    pub id: String,
    pub employee: String,
    pub owner: Option<String>,
}

pub struct Record {
    pub key: Key,
    pub request_digest: Option<String>,
    pub phase: Phase,
    pub docker: bool,
    pub resource: bool,
    pub owner_abandoned: bool,
}

impl Record {
    fn closed(&self) -> bool {
        self.phase == Phase::Failed && self.owner_abandoned
    }

    fn same_request(&self, other: &Self) -> bool {
        self.key == other.key && self.request_digest == other.request_digest
    }

    fn laptop_move(&self) -> bool {
        self.docker && !self.resource
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Read,
    ReleaseCandidate,
    Commit,
    Publish,
}

impl Effect {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::ReleaseCandidate => "release-candidate",
            Self::Commit => "commit",
            Self::Publish => "publish",
        }
    }
}

pub enum Evidence {
    Record(Record),
    Acknowledged,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure<E> {
    Unknown,
    Unsupported,
    BusyWaiting,
    Busy,
    Finished,
    NotHeld,
    JournalChanged,
    Unconfirmed,
    Effect(E),
}

impl<E> Failure<E> {
    pub fn refusal(&self) -> Option<(u16, &'static str)> {
        let message = match self {
            Self::Unknown => return Some((404, "Unknown move")),
            Self::Unsupported => {
                "Only a held laptop plan move can be abandoned here; this move keeps its own recovery action"
            }
            Self::BusyWaiting => {
                "This move is still waiting for the employee to be idle; cancel it instead"
            }
            Self::Busy => {
                "This move is still working on a step; wait until it is held for recovery, then abandon it"
            }
            Self::Finished => "This move has already finished; there is nothing to abandon",
            Self::NotHeld => "Only a move that is held for recovery can be abandoned",
            Self::JournalChanged => "The original move journal changed; refresh and retry",
            Self::Unconfirmed => {
                "The move journal did not record the abandonment; the move is still held"
            }
            Self::Effect(_) => return None,
        };
        Some((409, message))
    }
}

fn admit<E>(
    activity: &Activity,
    record: &Record,
    journal_available: bool,
) -> Result<(), Failure<E>> {
    if !record.laptop_move() || !journal_available {
        return Err(Failure::Unsupported);
    }
    if activity.busy(&record.key.id) {
        return Err(if record.phase == Phase::Waiting {
            Failure::BusyWaiting
        } else {
            Failure::Busy
        });
    }
    match record.phase {
        Phase::RecoveryRequired => Ok(()),
        Phase::Completed | Phase::Failed => Err(Failure::Finished),
        _ => Err(Failure::NotHeld),
    }
}

/// The adapter checks actor authority at every effect and supplies only the
/// original journal's candidate and same-cursor write. A lost write acknowledgement
/// is recovered by reading the terminal record before any candidate stop.
pub async fn abandon<E, F>(
    activity: &Activity,
    key: &Key,
    observed: Option<Record>,
    journal_available: bool,
    mut effect: impl FnMut(Effect) -> F,
) -> Result<(), Failure<E>>
where
    F: Future<Output = Result<Evidence, E>>,
{
    let record = observed
        .filter(|record| &record.key == key)
        .ok_or(Failure::Unknown)?;
    if record.closed() {
        return Ok(());
    }
    admit(activity, &record, journal_available)?;
    let _lease = activity
        .reserve(key.id.clone(), key.employee.clone(), false)
        .ok_or(Failure::Busy)?;
    let Evidence::Record(disk) = effect(Effect::Read).await.map_err(Failure::Effect)? else {
        return Err(Failure::JournalChanged);
    };
    if !disk.same_request(&record) || !disk.laptop_move() {
        return Err(Failure::JournalChanged);
    }
    if !disk.closed() {
        // A restart can hold an interrupted move without rewriting its disk phase.
        if matches!(disk.phase, Phase::Completed | Phase::Failed) {
            return Err(Failure::JournalChanged);
        }
        finish(&disk, &mut effect).await?;
    }
    acknowledge(effect(Effect::Publish).await.map_err(Failure::Effect)?)
}

async fn finish<E, F>(disk: &Record, effect: &mut impl FnMut(Effect) -> F) -> Result<(), Failure<E>>
where
    F: Future<Output = Result<Evidence, E>>,
{
    acknowledge(
        effect(Effect::ReleaseCandidate)
            .await
            .map_err(Failure::Effect)?,
    )?;
    let Evidence::Record(saved) = effect(Effect::Commit).await.map_err(Failure::Effect)? else {
        return Err(Failure::Unconfirmed);
    };
    if saved.closed() && saved.laptop_move() && saved.same_request(disk) {
        Ok(())
    } else {
        Err(Failure::Unconfirmed)
    }
}

fn acknowledge<E>(reply: Evidence) -> Result<(), Failure<E>> {
    match reply {
        Evidence::Acknowledged => Ok(()),
        Evidence::Record(_) => Err(Failure::Unconfirmed),
    }
}

#[cfg(test)]
mod tests;
