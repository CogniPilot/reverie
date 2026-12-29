//! A launch receives its own publication receipt and one matching retirement.
//! The main writer owns the opaque row bytes, including the prior denial.
use super::{Denial, Phase, Publication};
use std::sync::{Arc, OnceLock};

#[derive(Debug)]
pub(super) enum Commit {
    Independent,
    Main {
        writer: Arc<()>,
        intent: String,
        prior: Option<String>,
    },
}

#[derive(Default)]
pub(super) enum Writer {
    #[default]
    None,
    Pending(Arc<OnceLock<Commit>>),
    Unused(Commit),
    Claimed(Commit),
}

impl Writer {
    pub(super) fn admit(&mut self, recipe: [u8; 32]) -> WriterAdmission {
        let committed = Arc::default();
        *self = Self::Pending(Arc::clone(&committed));
        WriterAdmission { committed, recipe }
    }

    pub(super) fn acknowledge(&mut self) -> bool {
        let Self::Pending(pending) = std::mem::take(self) else {
            return false;
        };
        let Some(record) = Arc::into_inner(pending).and_then(OnceLock::into_inner) else {
            return false;
        };
        *self = Self::Unused(record);
        true
    }

    pub(super) fn unused(&self) -> bool {
        matches!(self, Self::Unused(_))
    }

    pub(super) fn claim(&mut self) {
        if let Self::Unused(record) = std::mem::take(self) {
            *self = Self::Claimed(record);
        }
    }
}

/// Only the admission held by the publishing transaction can supply a commit.
#[derive(Debug)]
#[must_use]
pub struct WriterAdmission {
    committed: Arc<OnceLock<Commit>>,
    recipe: [u8; 32],
}

impl WriterAdmission {
    pub fn recipe(&self) -> &[u8; 32] {
        &self.recipe
    }

    pub fn committed(self) {
        self.committed.get_or_init(|| Commit::Independent);
    }

    pub fn committed_to(self, writer: Arc<()>, intent: String, prior: Option<String>) {
        self.committed.get_or_init(|| Commit::Main {
            writer,
            intent,
            prior,
        });
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Removal {
    Unused,
    Stopped,
}

/// A pending write holds the only other reference. Dropping it without a
/// commit permits a new recovery attempt but never reopens dispatch.
#[derive(Default)]
pub(super) struct Retirements(Arc<OnceLock<Removal>>);

impl Retirements {
    pub(super) fn check_open(&self) -> Result<(), Denial> {
        match self.0.get() {
            Some(Removal::Unused) => Err(Denial::RetiredUnused),
            Some(Removal::Stopped) => Err(Denial::Stopped),
            None => Ok(()),
        }
    }
}

#[derive(Debug)]
#[must_use]
pub struct Retirement {
    result: Arc<OnceLock<Removal>>,
    kind: Removal,
}

impl Retirement {
    pub fn committed(self) {
        self.result.get_or_init(|| self.kind);
    }
}

impl Publication {
    pub fn retained_intent(&self, owner: &Arc<()>) -> Option<(&str, Option<&str>)> {
        let (Writer::Unused(record) | Writer::Claimed(record)) = &self.writer else {
            return None;
        };
        let Commit::Main {
            writer,
            intent,
            prior,
        } = record
        else {
            return None;
        };
        (Arc::ptr_eq(writer, owner) && self.retirements.check_open().is_ok())
            .then_some((intent, prior.as_deref()))
    }

    pub fn reserve_unused(&mut self) -> Result<Retirement, Denial> {
        if !self.acknowledged_unused() {
            return Err(Denial::UnusedRetirement);
        }
        self.reserve_retirement(Removal::Unused)
    }

    pub fn reserve_stopped(&mut self) -> Result<Retirement, Denial> {
        if !matches!(self.writer, Writer::Claimed(_)) {
            return Err(Denial::StoppedRetirement);
        }
        self.reserve_retirement(Removal::Stopped)
    }

    fn reserve_retirement(&mut self, kind: Removal) -> Result<Retirement, Denial> {
        self.retirements.check_open()?;
        let result = &mut self.retirements.0;
        if Arc::get_mut(result).is_none() {
            return Err(Denial::Changed);
        }
        self.phase = Phase::Held;
        Ok(Retirement {
            result: result.clone(),
            kind,
        })
    }

    pub fn retired_stopped(&self) -> bool {
        self.retirements.0.get() == Some(&Removal::Stopped)
    }
}
