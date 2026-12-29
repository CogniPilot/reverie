//! One launch can consume one durable publication. The writer supplies its
//! original acknowledgement and the adapter supplies current observations.

pub mod preparation;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Staged,
    Refused,
    Preparing,
    Writing,
    Armed,
    Claimed,
    Returned,
    Held,
    RetiredUnused,
    RetiredStopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Denial {
    Binding,
    PreparationAttempted,
    MissingAcknowledgement,
    MissingClaim,
    DirectPtyReservation,
    DirectPtyIssued,
    MuxIssued,
    RecipeChanged,
    WriterAdmission,
    WriterProof,
    ClaimProof,
    Changed,
    Refused,
    Stopped,
    RetiredUnused,
    UnusedRetirement,
    StoppedRetirement,
}

impl Denial {
    pub fn message(self) -> &'static str {
        match self {
            Self::Binding => "Provider execution does not belong to the original Session",
            Self::PreparationAttempted => "Provider launch preparation was already attempted",
            Self::MissingAcknowledgement => "Acknowledged original provider intent required",
            Self::MissingClaim => "Original provider dispatch receipt was not consumed",
            Self::DirectPtyReservation => "Original direct terminal dispatch reservation required",
            Self::DirectPtyIssued => "Original direct terminal launch was already issued",
            Self::MuxIssued => "Original mux provider launch was already issued",
            Self::RecipeChanged => "Original provider execution changed",
            Self::WriterAdmission => "Original provider writer admission required",
            Self::WriterProof => "Canonical durable provider acknowledgement required",
            Self::ClaimProof => "Original one-use durable provider acknowledgement required",
            Self::Changed => "Original provider launch configuration or authority changed",
            Self::Refused => "Original provider launch was refused before publication",
            Self::Stopped => "Original native provider launch was stopped",
            Self::RetiredUnused => "Original unused provider launch was retired",
            Self::UnusedRetirement => "Original never-claimed writer acknowledgement required",
            Self::StoppedRetirement => "Original stopped writer acknowledgement required",
        }
    }
}

#[derive(Default)]
pub struct Publication {
    phase: Phase,
    writer: Writer,
    recipe: Option<[u8; 32]>,
    execution_issued: bool,
    direct_pty_reservation: Option<Arc<()>>,
    hook_dispatch: Option<Arc<()>>,
}

/// One terminal dispatch reserved on an armed publication before the writer claim.
pub struct DirectPtyReservation(Arc<()>);

impl Publication {
    pub fn check_open(&self) -> Result<(), Denial> {
        match self.phase {
            Phase::Refused => Err(Denial::Refused),
            Phase::Held => Err(Denial::Changed),
            Phase::RetiredStopped => Err(Denial::Stopped),
            Phase::RetiredUnused => Err(Denial::RetiredUnused),
            _ => Ok(()),
        }
    }

    pub fn check_current(&mut self, current: bool) -> Result<(), Denial> {
        self.check_open()?;
        if current {
            return Ok(());
        }
        self.phase = match self.phase {
            Phase::Staged => Phase::Refused,
            _ => Phase::Held,
        };
        Err(Denial::Changed)
    }

    pub fn check_binding(&mut self, bound: bool) -> Result<(), Denial> {
        if bound {
            return Ok(());
        }
        self.phase = Phase::Held;
        Err(Denial::Binding)
    }

    pub fn check_staged(&self) -> Result<(), Denial> {
        (self.phase == Phase::Staged)
            .then_some(())
            .ok_or(Denial::PreparationAttempted)
    }

    pub fn prepare(&mut self, recipe: [u8; 32]) -> Result<(), Denial> {
        self.check_staged()?;
        self.recipe = Some(recipe);
        self.phase = Phase::Preparing;
        Ok(())
    }

    /// Give the original queued writer its only turn to publish the prepared intent.
    pub fn admit_writer(&mut self, bound: bool, current: bool) -> Result<WriterAdmission, Denial> {
        self.check_open()?;
        if self.phase != Phase::Preparing {
            return Err(Denial::WriterAdmission);
        }
        self.check_binding(bound)?;
        if !current {
            self.phase = Phase::Refused;
            return Err(Denial::Changed);
        }
        let recipe = self.recipe.ok_or(Denial::WriterAdmission)?;
        let committed = Arc::new(AtomicBool::new(false));
        self.writer = Writer::Pending(committed.clone());
        self.phase = Phase::Writing;
        Ok(WriterAdmission { committed, recipe })
    }

    /// The adapter observes the current owner. Only this launch's writer can
    /// report the durable commit, including when two recipes are identical.
    pub fn acknowledge(&mut self, current: bool) -> Result<(), Denial> {
        let committed =
            matches!(&self.writer, Writer::Pending(done) if done.load(Ordering::Acquire));
        if self.phase != Phase::Writing || !current || !committed {
            self.fail_preparation();
            return Err(Denial::WriterProof);
        }
        self.writer = Writer::Unused;
        self.phase = Phase::Armed;
        Ok(())
    }

    pub fn fail_preparation(&mut self) {
        if self.phase != Phase::Refused {
            self.phase = Phase::Held;
        }
    }

    pub fn check_armed(&self) -> Result<(), Denial> {
        (self.phase == Phase::Armed)
            .then_some(())
            .ok_or(Denial::MissingAcknowledgement)
    }

    pub fn claim(&mut self, current: bool) -> Result<(), Denial> {
        self.check_armed()?;
        if !current || !self.acknowledged_unused() {
            self.phase = Phase::Held;
            return Err(Denial::ClaimProof);
        }
        self.writer = Writer::None;
        self.phase = Phase::Claimed;
        Ok(())
    }

    pub fn require_claimed(&self, recipe: [u8; 32]) -> Result<(), Denial> {
        self.check_recipe(recipe)?;
        (self.phase == Phase::Claimed)
            .then_some(())
            .ok_or(Denial::MissingClaim)
    }

    pub fn reserve_direct_pty(&mut self, recipe: [u8; 32]) -> Result<DirectPtyReservation, Denial> {
        self.check_armed()?;
        self.check_recipe(recipe)?;
        if self.direct_pty_reservation.is_some() {
            return Err(Denial::DirectPtyReservation);
        }
        let key = Arc::new(());
        self.direct_pty_reservation = Some(Arc::clone(&key));
        Ok(DirectPtyReservation(key))
    }

    pub fn take_reserved_direct_pty(
        &mut self,
        recipe: [u8; 32],
        reservation: &DirectPtyReservation,
    ) -> Result<(), Denial> {
        if !self
            .direct_pty_reservation
            .as_ref()
            .is_some_and(|key| Arc::ptr_eq(key, &reservation.0))
        {
            return Err(Denial::DirectPtyReservation);
        }
        self.take_execution(recipe, Denial::DirectPtyIssued)
    }

    pub fn take_direct_pty(&mut self, recipe: [u8; 32]) -> Result<(), Denial> {
        self.require_unreserved_execution()?;
        self.take_execution(recipe, Denial::DirectPtyIssued)
    }

    pub fn take_mux(&mut self, recipe: [u8; 32]) -> Result<(), Denial> {
        self.require_unreserved_execution()?;
        self.take_execution(recipe, Denial::MuxIssued)
    }

    fn check_recipe(&self, recipe: [u8; 32]) -> Result<(), Denial> {
        (self.recipe == Some(recipe))
            .then_some(())
            .ok_or(Denial::RecipeChanged)
    }

    fn require_unreserved_execution(&self) -> Result<(), Denial> {
        self.direct_pty_reservation
            .is_none()
            .then_some(())
            .ok_or(Denial::DirectPtyReservation)
    }

    fn take_execution(&mut self, recipe: [u8; 32], issued: Denial) -> Result<(), Denial> {
        self.require_claimed(recipe)?;
        if std::mem::replace(&mut self.execution_issued, true) {
            return Err(issued);
        }
        Ok(())
    }

    pub fn claimed(&self) -> bool {
        self.phase == Phase::Claimed
    }

    pub fn fenced(&self) -> bool {
        !matches!(self.phase, Phase::Staged | Phase::Refused)
    }

    pub fn returned(&self) -> bool {
        self.phase == Phase::Returned
    }

    pub fn settle(&mut self, returned: bool) {
        if self.hook_dispatch.is_none() {
            self.finish(returned);
        }
    }

    pub(crate) fn bind_hook_dispatch(&mut self) -> Option<Arc<()>> {
        if self.phase != Phase::Staged || self.hook_dispatch.is_some() {
            return None;
        }
        let key = Arc::new(());
        self.hook_dispatch = Some(key.clone());
        Some(key)
    }

    pub(crate) fn owns_hook_dispatch(&self, key: &Arc<()>) -> bool {
        self.hook_dispatch
            .as_ref()
            .is_some_and(|original| Arc::ptr_eq(original, key))
    }

    pub(crate) fn settle_hook_dispatch(&mut self, key: &Arc<()>, returned: bool) {
        if self.owns_hook_dispatch(key) {
            self.finish(returned);
        }
    }

    fn finish(&mut self, returned: bool) {
        self.phase = match self.phase {
            Phase::Staged | Phase::Refused => Phase::Refused,
            Phase::RetiredUnused | Phase::RetiredStopped => self.phase,
            Phase::Claimed if returned => Phase::Returned,
            _ => Phase::Held,
        };
    }

    /// A changed execution may still have a durable unclaimed intent.
    pub fn acknowledged_unused(&self) -> bool {
        matches!(self.writer, Writer::Unused)
    }

    pub fn retire_unused(&mut self, original: bool) -> Result<(), Denial> {
        if !original || !self.acknowledged_unused() {
            return Err(Denial::UnusedRetirement);
        }
        self.writer = Writer::None;
        self.phase = Phase::RetiredUnused;
        Ok(())
    }

    pub fn retire_stopped(&mut self, acknowledged: bool) -> Result<(), Denial> {
        if !acknowledged {
            return Err(Denial::StoppedRetirement);
        }
        self.writer = Writer::None;
        self.phase = Phase::RetiredStopped;
        Ok(())
    }

    pub fn retired_stopped(&self) -> bool {
        self.phase == Phase::RetiredStopped
    }
}

#[derive(Default)]
enum Writer {
    #[default]
    None,
    Pending(Arc<AtomicBool>),
    Unused,
}

/// One admission for the native writer, consumed only on successful settlement.
/// Discarding the admission leaves the launch unable to arm.
#[derive(Debug)]
#[must_use]
pub struct WriterAdmission {
    committed: Arc<AtomicBool>,
    recipe: [u8; 32],
}

impl WriterAdmission {
    pub fn recipe(&self) -> &[u8; 32] {
        &self.recipe
    }

    pub fn committed(self) {
        self.committed.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_claim_requires_one_acknowledgement_and_the_original_recipe() {
        let mut publication = Publication::default();
        let recipe = [42; 32];
        assert_eq!(publication.claim(true), Err(Denial::MissingAcknowledgement));
        publication.prepare(recipe).unwrap();
        let writer = publication.admit_writer(true, true).unwrap();
        assert_eq!(
            publication.admit_writer(true, true).map(drop),
            Err(Denial::WriterAdmission)
        );
        writer.committed();
        publication.acknowledge(true).unwrap();
        assert_eq!(
            publication.require_claimed(recipe),
            Err(Denial::MissingClaim)
        );
        publication.claim(true).unwrap();
        assert_eq!(
            publication.require_claimed([0; 32]),
            Err(Denial::RecipeChanged)
        );
        publication.require_claimed(recipe).unwrap();
        assert_eq!(publication.claim(true), Err(Denial::MissingAcknowledgement));
        assert!(!publication.acknowledged_unused());
        assert_eq!(
            publication.retire_unused(true),
            Err(Denial::UnusedRetirement)
        );
        publication.settle(true);
        assert!(publication.returned());
        assert_eq!(
            publication.require_claimed(recipe),
            Err(Denial::MissingClaim)
        );
    }

    #[test]
    fn only_the_original_native_commit_can_arm_a_launch() {
        let mut one = Publication::default();
        let mut two = Publication::default();
        for publication in [&mut one, &mut two] {
            publication.prepare([42; 32]).unwrap();
        }
        let first = one.admit_writer(true, true).unwrap();
        let second = two.admit_writer(true, true).unwrap();
        first.committed();
        assert_eq!(two.retire_unused(true), Err(Denial::UnusedRetirement));
        assert_eq!(two.acknowledge(true), Err(Denial::WriterProof));
        second.committed();
        assert_eq!(two.acknowledge(true), Err(Denial::WriterProof));
        assert_eq!(two.claim(true), Err(Denial::MissingAcknowledgement));
        one.acknowledge(true).unwrap();
        one.claim(true).unwrap();
    }

    #[test]
    fn direct_pty_uses_the_original_claim_once() {
        let mut publication = Publication::default();
        let recipe = [42; 32];
        publication.prepare(recipe).unwrap();
        publication.admit_writer(true, true).unwrap().committed();
        publication.acknowledge(true).unwrap();
        assert_eq!(
            publication.take_direct_pty(recipe),
            Err(Denial::MissingClaim)
        );
        publication.claim(true).unwrap();
        assert_eq!(
            publication.take_direct_pty([0; 32]),
            Err(Denial::RecipeChanged)
        );
        publication.take_direct_pty(recipe).unwrap();
        assert_eq!(
            publication.take_direct_pty(recipe),
            Err(Denial::DirectPtyIssued)
        );
        assert_eq!(publication.take_mux(recipe), Err(Denial::MuxIssued));
        publication.settle(true);
        assert!(publication.returned());
    }

    #[test]
    fn reserved_direct_dispatch_requires_its_original_publication_and_claim() {
        let recipe = [42; 32];
        let mut original = Publication::default();
        let mut other = Publication::default();
        for publication in [&mut original, &mut other] {
            publication.prepare(recipe).unwrap();
            publication.admit_writer(true, true).unwrap().committed();
            publication.acknowledge(true).unwrap();
        }
        assert!(matches!(
            original.reserve_direct_pty([0; 32]),
            Err(Denial::RecipeChanged)
        ));
        let dispatch = original.reserve_direct_pty(recipe).unwrap();
        let foreign = other.reserve_direct_pty(recipe).unwrap();
        assert_eq!(
            original.take_reserved_direct_pty(recipe, &dispatch),
            Err(Denial::MissingClaim)
        );
        original.claim(true).unwrap();
        assert_eq!(
            original.take_reserved_direct_pty(recipe, &foreign),
            Err(Denial::DirectPtyReservation)
        );
        assert_eq!(
            original.take_reserved_direct_pty([0; 32], &dispatch),
            Err(Denial::RecipeChanged)
        );
        assert_eq!(
            original.take_direct_pty(recipe),
            Err(Denial::DirectPtyReservation)
        );
        assert_eq!(original.take_mux(recipe), Err(Denial::DirectPtyReservation));
        original
            .take_reserved_direct_pty(recipe, &dispatch)
            .unwrap();
        assert_eq!(
            original.take_reserved_direct_pty(recipe, &dispatch),
            Err(Denial::DirectPtyIssued)
        );
    }

    #[test]
    fn stale_preparation_keeps_a_fence_and_can_retire_only_with_original_proof() {
        let mut publication = Publication::default();
        publication.prepare([42; 32]).unwrap();
        publication.admit_writer(true, true).unwrap().committed();
        publication.acknowledge(true).unwrap();
        assert_eq!(publication.check_current(false), Err(Denial::Changed));
        publication.settle(true);
        assert!(publication.fenced());
        assert_eq!(
            publication.claim(false),
            Err(Denial::MissingAcknowledgement)
        );
        assert!(publication.acknowledged_unused());
        assert_eq!(
            publication.retire_unused(false),
            Err(Denial::UnusedRetirement)
        );
        publication.retire_unused(true).unwrap();
        assert!(!publication.acknowledged_unused());
        assert_eq!(
            publication.retire_unused(true),
            Err(Denial::UnusedRetirement)
        );
        assert_eq!(publication.check_current(true), Err(Denial::RetiredUnused));
    }

    #[test]
    fn refusal_before_preparation_never_fences_or_becomes_reusable() {
        let mut publication = Publication::default();
        assert_eq!(publication.check_current(false), Err(Denial::Changed));
        publication.settle(true);
        assert!(!publication.fenced());
        assert_eq!(publication.check_current(true), Err(Denial::Refused));
        assert_eq!(
            publication.prepare([42; 32]),
            Err(Denial::PreparationAttempted)
        );
    }

    #[test]
    fn a_queued_refusal_stays_clear_but_lost_writer_authority_stays_fenced() {
        let mut queued = Publication::default();
        queued.prepare([42; 32]).unwrap();
        assert_eq!(
            queued.admit_writer(true, false).map(drop),
            Err(Denial::Changed)
        );
        queued.fail_preparation();
        queued.settle(false);
        assert!(!queued.fenced());
        assert_eq!(
            queued.admit_writer(true, true).map(drop),
            Err(Denial::Refused)
        );
        assert_eq!(queued.claim(true), Err(Denial::MissingAcknowledgement));

        let mut writing = Publication::default();
        writing.prepare([42; 32]).unwrap();
        let _admission = writing.admit_writer(true, true).unwrap();
        assert_eq!(writing.check_current(false), Err(Denial::Changed));
        writing.fail_preparation();
        assert!(writing.fenced());
        assert_eq!(
            writing.admit_writer(true, false).map(drop),
            Err(Denial::Changed)
        );

        let mut unadmitted = Publication::default();
        unadmitted.prepare([42; 32]).unwrap();
        assert_eq!(unadmitted.acknowledge(true), Err(Denial::WriterProof));
        assert!(unadmitted.fenced());
    }
}
