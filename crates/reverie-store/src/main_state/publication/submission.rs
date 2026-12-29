//! A submitted snapshot has one transport, one completion and one writer.
//! The caller can report failures, but only the actual native transaction
//! can certify a commit. No completion accepts new bytes from the caller.
use super::{
    CheckedBase, MainStatePublication, MainStateWrite, ObservedRevision, Schedule, StoppedRevision,
    launch::ProviderEffect,
};
use crate::{
    error::{Result, StoreError, StoreFault, need},
    main_state::{confirm_revision, location},
};
use reverie_contracts::provider_launch::{
    LaunchHistory, LaunchScope,
    state_edit::{self, Change},
};
use reverie_core::provider_launch::WriterAdmission;
use std::{
    path::Path,
    sync::{Arc, OnceLock},
};

pub struct Submission(Arc<OnceLock<()>>);

impl Submission {
    pub fn acknowledged(&self) -> bool {
        self.0.get().is_some()
    }
}

/// The intent comes from the admitted operation. The writer epoch prevents
/// moving its projection to another writer or past a later acknowledged save.
pub struct LaunchWrite {
    epoch: Arc<()>,
    admission: WriterAdmission,
    intent: String,
}

#[derive(Clone)]
pub enum PublicationKind {
    Ordinary,
    Checked,
    BoxedAdoption,
}

#[derive(Clone)]
pub(super) enum TransferKind {
    Save(PublicationKind),
    Stopped(StoppedRevision),
}

impl TransferKind {
    fn recovery(&self) -> Option<&StoppedRevision> {
        match self {
            Self::Stopped(proof) => Some(proof),
            _ => None,
        }
    }
}

enum Hold {
    Unknown,
    Stopped {
        proof: StoppedRevision,
        receipt: Option<Arc<OnceLock<Outcome>>>,
    },
}

#[derive(Default)]
pub(super) struct Publications {
    pending: Option<Pending>,
    held: Option<Hold>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Outcome {
    Published,
    Refused,
    Uncertain,
}

struct Pending {
    ticket: Arc<OnceLock<()>>,
    kind: TransferKind,
    bytes: Arc<[u8]>,
    receipt: Option<Arc<OnceLock<Outcome>>>,
    confirmed: bool,
    effect: Option<ProviderEffect>,
    denials: LaunchHistory,
}

impl Pending {
    fn outcome(&self) -> Option<Outcome> {
        self.receipt.as_ref()?.get().copied()
    }

    fn requires_hold(&self) -> bool {
        self.receipt.is_some() && self.outcome() != Some(Outcome::Refused)
    }
}

/// This value can move to a worker thread without moving the writer. Taking it
/// consumes the only dispatch. A late result belongs to this operation alone.
pub struct MainStateTransfer {
    snapshot: MainStateWrite,
    kind: TransferKind,
    bytes: Arc<[u8]>,
    receipt: Arc<OnceLock<Outcome>>,
}

impl MainStateTransfer {
    pub fn execute(self, current: impl FnOnce() -> bool) -> Result<()> {
        let result = match self.kind {
            TransferKind::Save(PublicationKind::Ordinary) => self.snapshot.save(&self.bytes),
            ref checked => {
                let base = checked
                    .recovery()
                    .map_or(CheckedBase::Observed, CheckedBase::Reconcile);
                self.snapshot.publish_checked(&self.bytes, base, current)
            }
        };
        let outcome = match &result {
            Ok(()) => Outcome::Published,
            Err(error) if error.is_uncertain() => Outcome::Uncertain,
            Err(_) => Outcome::Refused,
        };
        need(self.receipt.set(outcome).is_ok(), StoreFault::Changed)?;
        result
    }
}

impl MainStatePublication {
    #[must_use]
    pub fn held(&self) -> bool {
        matches!(self.revision, ObservedRevision::Unavailable) || self.publications.held.is_some()
    }

    #[must_use]
    pub fn allows_recovery(&self, proof: Option<&StoppedRevision>) -> bool {
        match &self.publications.held {
            Some(Hold::Stopped {
                proof: held,
                receipt,
            }) => {
                receipt.as_ref().is_none_or(|result| result.get().is_some())
                    && proof.is_some_and(|p| held.same_recovery(p))
            }
            _ => !self.held(),
        }
    }

    pub(super) fn require_idle(&self) -> Result<()> {
        need(
            self.publications.pending.is_none()
                && !self.held()
                && matches!(self.schedule, Schedule::Ordinary(_)),
            StoreFault::Changed,
        )
    }

    pub(super) fn renew_recovery(&mut self, next: &StoppedRevision) -> Result<()> {
        need(
            self.publications.pending.is_none() && matches!(self.schedule, Schedule::Ordinary(_)),
            StoreFault::Changed,
        )?;
        if let Some(Hold::Stopped { proof, receipt }) = &mut self.publications.held {
            *proof = next.clone();
            *receipt = None;
        }
        Ok(())
    }

    /// Only the operation that owns the hold may stage a reconciliation.
    pub fn stage_publication(&mut self, recovery: Option<&StoppedRevision>) -> Result<()> {
        need(
            self.publications.pending.is_none() && self.allows_recovery(recovery),
            StoreFault::Changed,
        )?;
        if let Some(proof) = recovery {
            self.check_stopped(Some(proof))?;
        }
        self.stage_checked(recovery)
    }

    pub fn submit(&mut self, json: String, kind: PublicationKind) -> Result<Submission> {
        self.submit_snapshot(json, TransferKind::Save(kind), None)
    }

    pub fn bind_launch(
        &self,
        admission: WriterAdmission,
        scope: &LaunchScope,
        attempt: &str,
    ) -> Result<LaunchWrite> {
        self.require_idle()?;
        self.observed()?;
        Ok(LaunchWrite {
            epoch: self.epoch.clone(),
            intent: scope.intent(attempt, admission.recipe()),
            admission,
        })
    }

    pub fn submit_launch(
        &mut self,
        write: LaunchWrite,
        base: &str,
        id: &[u16],
        previous: Option<&str>,
        snapshot: &str,
    ) -> Result<(Submission, String)> {
        need(Arc::ptr_eq(&self.epoch, &write.epoch), StoreFault::Changed)?;
        self.require_observed_launch(id, previous)?;
        let change = Change::Launch {
            intent: &write.intent,
            snapshot,
        };
        let json = state_edit::project(base, id, previous, change)
            .map_err(|_| StoreError::Refused(StoreFault::Changed))?;
        let ticket = self.submit_snapshot(
            json.clone(),
            TransferKind::Save(PublicationKind::Checked),
            Some(ProviderEffect::Publish {
                admission: write.admission,
                id: id.to_vec(),
                intent: write.intent,
                prior: previous.map(str::to_owned),
            }),
        )?;
        Ok((ticket, json))
    }

    pub(super) fn submit_snapshot(
        &mut self,
        json: String,
        kind: TransferKind,
        effect: Option<ProviderEffect>,
    ) -> Result<Submission> {
        need(
            self.publications.pending.is_none() && self.allows_recovery(kind.recovery()),
            StoreFault::Changed,
        )?;
        self.observed()?;
        let selected = effect.as_ref().map(ProviderEffect::session);
        let denials = state_edit::retained_history(&json, &self.denials, selected)
            .map_err(|_| StoreError::Refused(StoreFault::Changed))?;
        match &kind {
            TransferKind::Save(PublicationKind::Ordinary) => self.require_idle()?,
            _ => self.seal_checked(kind.recovery())?,
        }
        let ticket = Arc::new(OnceLock::new());
        self.publications.pending = Some(Pending {
            ticket: ticket.clone(),
            kind,
            bytes: Arc::from(json.into_bytes()),
            receipt: None,
            confirmed: false,
            effect,
            denials,
        });
        Ok(Submission(ticket))
    }

    fn pending(&mut self, ticket: &Submission) -> Result<&mut Pending> {
        self.publications
            .pending
            .as_mut()
            .filter(|p| Arc::ptr_eq(&p.ticket, &ticket.0))
            .ok_or(StoreError::Refused(StoreFault::Changed))
    }

    pub fn dispatch(
        &mut self,
        path: &Path,
        ticket: &Submission,
        checked: bool,
    ) -> Result<MainStateTransfer> {
        let snapshot = self.prepare_write(path)?;
        let pending = self.pending(ticket)?;
        need(
            pending.receipt.is_none()
                && checked != matches!(pending.kind, TransferKind::Save(PublicationKind::Ordinary)),
            StoreFault::Changed,
        )?;
        let receipt = Arc::new(OnceLock::new());
        pending.receipt = Some(receipt.clone());
        Ok(MainStateTransfer {
            snapshot,
            kind: pending.kind.clone(),
            bytes: pending.bytes.clone(),
            receipt,
        })
    }

    /// A worker may already have read this adoption. Only the same locked
    /// state.json and the exact submitted snapshot can repair a lost reply.
    pub fn confirm_boxed(&mut self, ticket: &Submission) -> Result<bool> {
        let (root, name) = location(&self.path)?;
        if name != "state.json" {
            return Ok(false);
        }
        let root = root.to_owned();
        let pending = self.pending(ticket)?;
        if !matches!(
            pending.kind,
            TransferKind::Save(PublicationKind::BoxedAdoption)
        ) || !matches!(
            pending.outcome(),
            Some(Outcome::Published | Outcome::Uncertain)
        ) {
            return Ok(false);
        }
        pending.confirmed = confirm_revision(&root, &pending.bytes)?;
        Ok(pending.confirmed)
    }

    /// A successful caller-side guard can settle only its own completed write.
    pub fn acknowledge(&mut self, ticket: &Submission) -> Result<bool> {
        let active = self.pending(ticket)?;
        need(
            active.confirmed || active.outcome() == Some(Outcome::Published),
            StoreFault::Changed,
        )?;
        let bytes = active.bytes.clone();
        let effect = active.effect.take();
        self.denials = std::mem::take(&mut active.denials);
        self.publications = Publications::default();
        let closed = self.advance(bytes);
        if let Some(effect) = effect {
            effect.committed(self);
        }
        ticket.0.get_or_init(|| ());
        Ok(closed)
    }

    /// Definite pre-commit failure can retry. A dispatched operation without
    /// a final refusal, or an unsuccessful rollback, always blocks new writes.
    pub fn reject(&mut self, ticket: Option<&Submission>, uncertain: bool) -> Result<bool> {
        if let Some(ticket) = ticket {
            self.pending(ticket)?;
        } else {
            need(self.publications.pending.is_none(), StoreFault::Changed)?;
        }
        let pending = self.publications.pending.take();
        if uncertain || pending.as_ref().is_some_and(Pending::requires_hold) {
            let held = match pending {
                Some(Pending {
                    kind: TransferKind::Stopped(proof),
                    receipt,
                    ..
                }) => Hold::Stopped { proof, receipt },
                _ => Hold::Unknown,
            };
            self.publications.held = Some(held);
        }
        if self.held() {
            self.cancel_saves();
        }
        Ok(self.held())
    }
}
